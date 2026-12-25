// Settings → API: which provider answers, and how the app reaches it. For a
// provider reached over an API: its key or browser sign-in, the model (the
// list loads by itself once there is a key), the OpenRouter balance, in
// Advanced mode the base URL override, and "Test Connection". For a
// command-line agent (see `agentSwitches` in ./developer.js for how one comes
// to be on offer): the program that was found, how to sign in with it, and the
// model it is asked for.
//
// Relies on config.js for the provider table, the request config and the
// model lists, on ./providerControls.js for the key row and the agent status
// line (Images and Developer show those too), and on ./context.js for the
// repaint.

import { el, debounce } from '../../util.js';
import { state, isAdvanced, scheduleSettingsSave, saveSettingsNow } from '../../state.js';
import {
  PROVIDERS,
  chatProviderIds,
  isCliAgent,
  apiConfig,
  rememberModelContext,
  rememberModelPricing,
  fetchModels,
} from '../../config.js';
import { devLog } from '../../devLog.js';
import { textRow, selectRow, combobox, fieldId } from '../../components.js';
import { t } from '../../../../shared/i18n.js';
import { hooks } from './context.js';
import { apiKeyRow, localServerRow, comboItems, agentStatusLine } from './providerControls.js';

/** Build the API section: the provider picker, then the rows of the provider that is picked. */
export function apiSection() {
  const s = state.settings;
  const root = el('section', {}, el('h2', {}, t('settings.aiProvider')));

  root.append(providerRow(s));

  const providerId = s.activeAPI;
  // A command-line agent has no key and no address: the user signs in with the program itself
  if (isCliAgent(providerId)) {
    root.append(...agentRows(s), connectionTestRow());
    return root;
  }
  const picker = modelPickerRow(s, providerId, root);
  if (providerId === 'local') {
    root.append(
      localServerRow(s, {
        onInput: () => picker.keySettled(),
        onSelectPreset: () => picker.reloadForServerChange(),
      }),
      picker.row,
      apiKeyRow(s, providerId, () => picker.keySettled()),
      connectionTestRow()
    );
    return root;
  }
  // Once typing settles, the model list refreshes in place
  root.append(apiKeyRow(s, providerId, () => picker.keySettled()));
  root.append(picker.row);

  // Prepaid balance (OpenRouter exposes a credits endpoint)
  if (s.activeAPI === 'openrouter' && s.apiKeys.openrouter) root.append(openrouterBalanceRow());

  if (isAdvanced()) root.append(baseURLRow(s));

  root.append(connectionTestRow());

  return root;
}

/**
 * The provider picker. Choosing another provider repaints the page: every row under it depends on
 * the provider.
 */
function providerRow(s) {
  return selectRow(t('settings.provider'), {
    // Image-only providers (NovelAI) are not on offer here: they are picked in the Images section
    options: chatProviderIds().map((id) => [id, PROVIDERS[id].label]),
    get: () => s.activeAPI,
    set: (v) => {
      if (s.activeAPI !== v && !s.imageGen?.provider && s.imageGen?.model) {
        s.imageGen.model = '';
      }
      s.activeAPI = v;
      scheduleSettingsSave();
      hooks.renderSettings();
    },
    hint: t('settings.providerHint'),
  });
}

/**
 * The model picker of the provider `providerId`: a combobox, "Refresh list",
 * and a line under them that says how the list is doing. The list loads at
 * once when there is a key, and is emptied when there is none.
 *
 * Returns `{ row, keySettled }`. `keySettled()` is for the key field to call
 * on every keystroke: once typing has paused it brings the list in line with
 * the key, in place. `root` is the section the row goes into: an answer that
 * arrives after the section has left the page is dropped.
 */
function modelPickerRow(s, providerId, root) {
  const provider = PROVIDERS[providerId];
  let listedModels = []; // last fetched list, to cache the picked model's context
  const rememberPicked = () => {
    const picked = listedModels.find((m) => m.id === (s.models?.[providerId] ?? '').trim());
    if (picked) {
      rememberModelContext(providerId, picked.id, picked.context ?? 0);
      if (picked.pricing) rememberModelPricing(providerId, picked.id, picked.pricing);
    }
  };
  const modelCombo = combobox({
    value: s.models?.[providerId] || provider.defaultModel,
    placeholder: t('settings.modelID'),
    emptyText: t('chat.noMatchingModels'),
    onChange: (v) => {
      s.models = s.models ?? {};
      s.models[providerId] = v.trim();
      scheduleSettingsSave();
      rememberPicked();
    },
  });
  const refreshBtn = el('button', { class: 'btn' }, t('settings.refreshList'));
  const modelHint = el('div', { class: 'hint' }, '');
  let mainLoadSeq = 0; // a sequence token (see views/chat/session.js): only the newest load fills the list
  const loadMainModels = async (force, { replaceMissing = false } = {}) => {
    const seq = ++mainLoadSeq;
    try {
      const models = await fetchModels(apiConfig({ provider: providerId, model: s.models?.[providerId] || provider.defaultModel }), { force });
      if (seq !== mainLoadSeq || s.activeAPI !== providerId || !root.isConnected) return;
      listedModels = models;
      modelCombo.setItems(comboItems(models));
      if (!provider.requiresKey && models.length) {
        const current = (s.models?.[providerId] ?? '').trim();
        if (!current || (replaceMissing && !models.some((m) => m.id === current))) {
          s.models = s.models ?? {};
          s.models[providerId] = models[0].id;
          modelCombo.input.value = models[0].id;
          scheduleSettingsSave();
        }
      }
      rememberPicked();
      modelHint.textContent =
        !provider.requiresKey && !models.length
          ? t('settings.localEnterModelHint')
          : t('settings.modelsAvailable', { count: models.length });
      modelHint.style.color = '';
    } catch (err) {
      if (seq !== mainLoadSeq || s.activeAPI !== providerId || !root.isConnected) return;
      modelHint.textContent = t('chat.couldNotLoadModels', { msg: err.message });
      modelHint.style.color = 'var(--danger)';
    }
  };
  refreshBtn.addEventListener('click', async () => {
    refreshBtn.disabled = true;
    refreshBtn.textContent = t('settings.loading');
    await loadMainModels(true);
    refreshBtn.disabled = false;
    refreshBtn.textContent = t('settings.refreshList');
  });
  const syncModelsToKey = (opts = {}) => {
    if (s.activeAPI !== providerId) return;
    if (!provider.requiresKey || s.apiKeys[providerId]) {
      modelHint.textContent = t('settings.loadingModels');
      modelHint.style.color = '';
      loadMainModels(false, opts);
    } else {
      mainLoadSeq++;
      modelHint.textContent = t('settings.enterKeyForModels');
      modelHint.style.color = '';
      modelCombo.setItems([]);
    }
  };
  syncModelsToKey();
  const keySettled = debounce(() => {
    if (root.isConnected) syncModelsToKey();
  }, 600);
  modelCombo.input.id = fieldId();
  const row = el('div', { class: 'form-row' },
    el('label', { for: modelCombo.input.id }, t('settings.model')),
    el('div', { class: 'form-inline' }, modelCombo.root, refreshBtn),
    modelHint
  );
  return { row, keySettled, reloadForServerChange: () => syncModelsToKey({ replaceMissing: true }) };
}

/**
 * The prepaid balance of the OpenRouter account, asked for with the settings as they are. Returns
 * the row at once; the amounts are filled in when the answer is back.
 */
function openrouterBalanceRow() {
  const balance = el('span', { class: 'hint' }, t('settings.checkingBalance'));
  window.tavern.llm
    .credits(apiConfig())
    .then((c) => {
      if (!c) return;
      balance.textContent = t('settings.balance', {
        remaining: c.remaining.toFixed(2),
        used: c.used.toFixed(2),
        total: c.total.toFixed(2),
      });
      if (c.remaining < 1) balance.style.color = 'var(--danger)';
    })
    .catch((err) => {
      balance.textContent = t('settings.balanceFailed', { msg: err.message });
    });
  return el('div', { class: 'form-row' }, el('label', {}, t('settings.accountBalance')), balance);
}

/**
 * Advanced: another address for the provider that is picked (a proxy, a compatible server). An
 * empty field removes the override.
 */
function baseURLRow(s) {
  return textRow(t('settings.baseURLOverride'), {
    get: () => s.baseURLs?.[s.activeAPI] ?? '',
    set: (v) => {
      s.baseURLs = s.baseURLs ?? {};
      if (v.trim()) s.baseURLs[s.activeAPI] = v.trim();
      else delete s.baseURLs[s.activeAPI];
      scheduleSettingsSave();
    },
    placeholder: t('settings.baseURLPlaceholder'),
    hint: t('settings.baseURLHint'),
  });
}

/**
 * The rows for a command-line agent, in place of key and model picker: the program, how to sign
 * in with it, and the model it is asked for (empty: the program's own default).
 */
function agentRows(s) {
  const id = s.activeAPI;
  const agent = PROVIDERS[id];
  const modelCombo = combobox({
    value: s.models?.[id] ?? '',
    placeholder: t('settings.agentDefaultModel'),
    emptyText: t('chat.noMatchingModels'),
    onChange: (v) => {
      s.models = s.models ?? {};
      if (v.trim()) s.models[id] = v.trim();
      else delete s.models[id];
      scheduleSettingsSave();
    },
  });
  modelCombo.setItems(agent.models.map((value) => ({ value, sub: '' })));
  modelCombo.input.id = fieldId();
  return [
    el('div', { class: 'form-row' },
      el('label', {}, t('settings.agentProgram')),
      agentStatusLine(id),
      el('div', { class: 'hint' }, t('settings.agentSignInHint', { label: agent.label, command: agent.signIn }))
    ),
    el('div', { class: 'form-row' },
      el('label', { for: modelCombo.input.id }, t('settings.model')),
      modelCombo.root,
      el('div', { class: 'hint' }, t('settings.agentModelHint', { label: agent.label }))
    ),
    el('p', { class: 'hint', style: { marginBottom: '14px' } }, t('settings.agentHow', { label: agent.label })),
  ];
}

/**
 * "Test Connection": one short real request with the settings as they are (saved first), and its
 * outcome beside the button and in the developer log.
 */
function connectionTestRow() {
  const testBtn = el('button', { class: 'btn btn-primary' }, t('settings.testConnection'));
  const testResult = el('span', { class: 'hint', style: { marginLeft: '10px' } });
  testBtn.addEventListener('click', async () => {
    testBtn.disabled = true;
    testResult.textContent = t('settings.testing');
    testResult.style.color = 'var(--text-dim)';
    try {
      await saveSettingsNow();
      const result = await window.tavern.llm.test(apiConfig());
      testResult.textContent = t('settings.connected', { ms: result.latencyMs, sample: result.sample.trim() });
      testResult.style.color = 'var(--ok)';
      devLog('INFO', t('settings.devlogTestOK', { ms: result.latencyMs }));
    } catch (err) {
      testResult.textContent = err.message;
      testResult.style.color = 'var(--danger)';
      devLog('ERR', t('settings.devlogTestFailed', { msg: err.message }));
    }
    testBtn.disabled = false;
  });
  return el('div', { class: 'form-row', style: { marginTop: '18px' } }, testBtn, testResult);
}
