// Settings: API connection, image generation, general preferences,
// appearance (UI + chat text), generation parameters, presets, prompt
// overrides, data import/export, and developer tools.
//
// The Regular/Advanced split lives here: Regular mode shows provider, key,
// model, and the three essential generation controls. Advanced mode unlocks
// full sampler customization, presets, prompt overrides, base URLs, and the
// developer log.

import { el, clear, toast, confirmDialog, formatModelPricing, debounce } from '../util.js';
import {
  state,
  PROVIDERS,
  chatProviderIds,
  imageProviderIds,
  isCliAgent,
  isAdvanced,
  apiConfig,
  scheduleSettingsSave,
  saveSettingsNow,
  devLog,
  DEFAULT_CHAT_SYSTEM_PROMPT,
  DEFAULT_COMPRESSION_PROMPT,
  rememberModelContext,
  knownModelContext,
  rememberModelPricing,
  fetchModels,
} from '../state.js';
import { sliderRow, checkboxRow, textRow, textareaRow, selectRow, combobox, iconBtn, fieldId } from '../components.js';
import { t, LOCALES, LOCALE_LABELS } from '../../../shared/i18n.js';
import { signInControl } from '../openrouterSignIn.js';
import { icon } from '../icons.js';
import { NOVELAI_SIZES, NOVELAI_SAMPLERS, NOVELAI_DEFAULTS, NOVELAI_STEPS, NOVELAI_SCALE } from '../../../shared/providers.js';

let cb = {}; // { applyAppearance, reloadAll, renderSidebar }
let section = 'api';

export function initSettings(callbacks) {
  cb = callbacks;
}

/**
 * Re-render after an async step (import, preset save, key reset) — unless the
 * user has left Settings meanwhile: a long import must not paint this page
 * over whatever view they moved on to.
 */
function refreshIfVisible() {
  if (state.view === 'settings') renderSettings();
}

/** Pre-select a section before navigating here (e.g. the chat model chip → 'api'). */
export function showSettingsSection(id) {
  section = id;
}

const SECTIONS = () => [
  ['api', t('settings.sectionAPI')],
  ['images', t('settings.sectionImages')],
  ['general', t('settings.sectionGeneral')],
  ['appearance', t('settings.sectionAppearance')],
  ['generation', t('settings.sectionGeneration')],
  ['memory', t('settings.sectionMemory')],
  ...(isAdvanced() ? [['presets', t('settings.sectionPresets')]] : []),
  ['data', t('settings.sectionData')],
  ...(isAdvanced() && state.settings.developerMode ? [['developer', t('settings.sectionDeveloper')]] : []),
];

let renderedSection = null;

export function renderSettings() {
  const main = document.getElementById('main');
  // A toggle that re-renders the page (many do) must not throw the reader
  // back to the top of the section they were in
  const prevScroll = renderedSection === section ? (main.querySelector('.settings-content')?.scrollTop ?? 0) : 0;
  clear(main);

  const nav = el('div', { class: 'settings-nav' });
  const sections = SECTIONS();
  if (!sections.some(([id]) => id === section)) section = 'api';
  for (const [id, label] of sections) {
    nav.append(
      el(
        'button',
        {
          class: `nav-btn${section === id ? ' active' : ''}`,
          onclick: () => {
            section = id;
            renderSettings();
          },
        },
        label
      )
    );
  }

  const content = el('div', { class: 'settings-content' });
  const renderers = {
    api: renderAPI,
    images: renderImages,
    general: renderGeneral,
    appearance: renderAppearance,
    generation: renderGeneration,
    memory: renderMemory,
    presets: renderPresets,
    data: renderData,
    developer: renderDeveloper,
  };
  content.append(renderers[section]());

  main.append(el('div', { class: 'settings-layout' }, nav, content));
  renderedSection = section;
  content.scrollTop = prevScroll;
}

// ---------------------------------------------------------------------------
// API


/** Model list → combobox items, matching the chat model switcher's rows. */
function comboItems(models) {
  return models.map((m) => {
    const parts = [];
    if (m.name && m.name !== m.id) parts.push(m.name);
    if (m.context) parts.push(t('chat.ctxTokens', { count: m.context.toLocaleString() }));
    const price = formatModelPricing(m.pricing);
    if (price) parts.push(price);
    return { value: m.id, sub: parts.join(' · ') };
  });
}

/**
 * API-key row for one provider: masked input, show/hide toggle, and the
 * where-to-get-a-key link. onInput fires on every keystroke — callers debounce
 * it to refresh model lists in place (a full re-render on `change` swallowed
 * the next click on Show / Test connection).
 */
function apiKeyRow(s, providerId, onInput) {
  const provider = PROVIDERS[providerId];
  const keyInput = el('input', {
    type: 'password',
    id: fieldId(),
    value: s.apiKeys[providerId] ?? '',
    placeholder: t('settings.keyPlaceholder', { label: provider.label }),
  });
  keyInput.addEventListener('input', () => {
    s.apiKeys[providerId] = keyInput.value.trim();
    scheduleSettingsSave();
    onInput?.();
  });
  const toggle = el('button', { class: 'btn' }, t('common.show'));
  toggle.addEventListener('click', () => {
    const hidden = keyInput.type === 'password';
    keyInput.type = hidden ? 'text' : 'password';
    toggle.textContent = hidden ? t('common.hide') : t('common.show');
  });
  // Providers with a browser sign-in get it above the field; the key it
  // returns lands in the same place a pasted one would
  const signIn = signInControl(providerId, async (key) => {
    s.apiKeys[providerId] = key;
    await saveSettingsNow();
    // The browser round trip takes a while: the user may have left Settings
    if (state.view === 'settings') renderSettings();
  });
  return el(
    'div',
    { class: 'form-row' },
    el('label', { for: keyInput.id }, t('settings.apiKey')),
    signIn,
    el('div', { class: 'form-inline' }, keyInput, toggle),
    s.apiKeysDecryptFailed ? undecryptableKeysNotice() : null,
    el('div', { class: 'hint' },
      t('settings.keyStoredProvider'),
      el('a', {
        href: '#',
        style: { color: 'var(--accent)' },
        onclick: (e) => {
          e.preventDefault();
          window.tavern.misc.openExternal(provider.keyURL);
        },
      }, provider.keyURL)
    ),
    // NovelAI keys aren't on a "keys" page: the token lives in account settings
    ...(providerId === 'novelai' ? [el('div', { class: 'hint' }, t('settings.novelaiKeyNote'))] : [])
  );
}

/**
 * Shown under the key field when the stored key blob could not be decrypted
 * (data folder copied from another machine, keychain access denied). The
 * main process then refuses to overwrite the blob, so every key typed is
 * lost at quit — say so, and offer the way out: discard the blob.
 */
function undecryptableKeysNotice() {
  const btn = el('button', { class: 'btn btn-small', style: { marginTop: '6px' } }, t('settings.discardStoredKeys'));
  btn.addEventListener('click', async () => {
    const ok = await confirmDialog(t('settings.discardStoredKeysConfirm'), { confirmLabel: t('settings.discardStoredKeys') });
    if (!ok) return;
    btn.disabled = true;
    const settings = state.settings;
    try {
      // Everything except the keys saves normally, so write pending changes
      // first; the reply is then the settings exactly as they are on disk
      await saveSettingsNow();
      const typed = { ...settings.apiKeys }; // keys entered this session
      const fresh = await window.tavern.settings.discardStoredKeys();
      if (fresh && typeof fresh === 'object' && fresh.generationParams) {
        // Replace in place: views hold on to this object
        for (const key of Object.keys(settings)) delete settings[key];
        Object.assign(settings, fresh);
      } else {
        delete settings.apiKeysDecryptFailed;
        delete settings.apiKeysEncrypted;
      }
      settings.apiKeys = { ...(settings.apiKeys ?? {}), ...typed };
      await saveSettingsNow();
      toast(t('settings.storedKeysDiscarded'), 'ok');
    } catch (err) {
      toast(err.message, 'error');
      btn.disabled = false;
      return;
    }
    refreshIfVisible();
  });
  return el('div', { class: 'hint', role: 'alert', style: { color: 'var(--danger)' } },
    t('settings.keysUndecryptable'),
    el('div', {}, btn));
}

/** "Test Connection": one short real request with the settings as they are, and its outcome beside the button. */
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

/** Where a command-line agent was found, or how to get it. Filled in once the main process has looked. */
function agentStatusLine(id) {
  const agent = PROVIDERS[id];
  const line = el('div', { class: 'hint' }, t('settings.agentLooking'));
  window.tavern.agents
    .status()
    .then((status) => {
      const found = status.agents?.[id];
      clear(line);
      if (found?.found) {
        line.append(t('settings.agentFound', { version: found.version || agent.label, path: found.path }));
        return;
      }
      // Not installed is a state, not a fault: no warning colour
      line.append(
        t('settings.agentMissing', { label: agent.label, command: agent.command }),
        ' ',
        el('a', {
          href: '#',
          style: { color: 'var(--accent)' },
          onclick: (e) => {
            e.preventDefault();
            window.tavern.misc.openExternal(agent.homeURL);
          },
        }, agent.homeURL)
      );
    })
    .catch((err) => {
      line.textContent = err.message;
      line.style.color = 'var(--danger)';
    });
  return line;
}

/** Settings → API for a command-line agent: the program, how to sign in, and the model it is asked for. */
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

function renderAPI() {
  const s = state.settings;
  const root = el('section', {}, el('h2', {}, t('settings.aiProvider')));

  root.append(
    selectRow(t('settings.provider'), {
      // Image-only providers (NovelAI) live under Image Generation below
      options: chatProviderIds().map((id) => [id, PROVIDERS[id].label]),
      get: () => s.activeAPI,
      set: (v) => {
        s.activeAPI = v;
        scheduleSettingsSave();
        renderSettings();
      },
      hint: t('settings.providerHint'),
    })
  );

  const providerId = s.activeAPI;
  const provider = PROVIDERS[providerId];
  // A command-line agent has no key and no address: the user signs in with the program itself
  if (isCliAgent(providerId)) {
    root.append(...agentRows(s), connectionTestRow());
    return root;
  }
  let keySettled = () => {}; // assigned once the model picker exists below
  // Once typing settles, the model list refreshes in place
  root.append(apiKeyRow(s, providerId, () => keySettled()));

  // Model picker — the list loads automatically once a key is present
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
  let mainLoadSeq = 0;
  const loadMainModels = async (force) => {
    const seq = ++mainLoadSeq;
    try {
      const models = await fetchModels(apiConfig({ provider: providerId, model: s.models?.[providerId] || provider.defaultModel }), { force });
      if (seq !== mainLoadSeq || s.activeAPI !== providerId || !root.isConnected) return;
      listedModels = models;
      modelCombo.setItems(comboItems(models));
      rememberPicked();
      modelHint.textContent = t('settings.modelsAvailable', { count: models.length });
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
  const syncModelsToKey = () => {
    if (s.activeAPI !== providerId) return;
    if (s.apiKeys[providerId]) {
      modelHint.textContent = t('settings.loadingModels');
      modelHint.style.color = '';
      loadMainModels(false);
    } else {
      mainLoadSeq++;
      modelHint.textContent = t('settings.enterKeyForModels');
      modelHint.style.color = '';
      modelCombo.setItems([]);
    }
  };
  syncModelsToKey();
  keySettled = debounce(() => {
    if (root.isConnected) syncModelsToKey();
  }, 600);
  modelCombo.input.id = fieldId();
  root.append(
    el('div', { class: 'form-row' },
      el('label', { for: modelCombo.input.id }, t('settings.model')),
      el('div', { class: 'form-inline' }, modelCombo.root, refreshBtn),
      modelHint
    )
  );

  // Prepaid balance (OpenRouter exposes a credits endpoint)
  if (s.activeAPI === 'openrouter' && s.apiKeys.openrouter) {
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
    root.append(el('div', { class: 'form-row' }, el('label', {}, t('settings.accountBalance')), balance));
  }

  if (isAdvanced()) {
    root.append(
      textRow(t('settings.baseURLOverride'), {
        get: () => s.baseURLs?.[s.activeAPI] ?? '',
        set: (v) => {
          s.baseURLs = s.baseURLs ?? {};
          if (v.trim()) s.baseURLs[s.activeAPI] = v.trim();
          else delete s.baseURLs[s.activeAPI];
          scheduleSettingsSave();
        },
        placeholder: t('settings.baseURLPlaceholder'),
        hint: t('settings.baseURLHint'),
      })
    );
  }

  root.append(connectionTestRow());

  return root;
}

// ---------------------------------------------------------------------------
// Images: the image button's provider, key, model, and per-provider options

function renderImages() {
  const s = state.settings;
  const root = el('section', {}, el('h2', {}, t('settings.imageGeneration')));
  root.append(
    checkboxRow(t('settings.enableImageGen'), {
      get: () => !!s.imageGen?.enabled,
      set: (v) => {
        s.imageGen.enabled = v;
        scheduleSettingsSave();
        renderSettings();
      },
      hint: t('settings.enableImageGenHint'),
    })
  );
  if (s.imageGen?.enabled) renderImageSetup(root, s);

  // Advanced: ask the chat model itself for images on every normal turn
  if (isAdvanced() && (s.activeAPI === 'openrouter' || s.activeAPI === 'gemini')) {
    root.append(
      el('h3', {}, t('settings.chatModelImagesTitle')),
      checkboxRow(t('settings.chatModelImages'), {
        get: () => !!s.requestImageOutput,
        set: (v) => {
          s.requestImageOutput = v;
          scheduleSettingsSave();
        },
        hint: t('settings.chatModelImagesHint'),
      })
    );
  }
  return root;
}

/** Provider, key (image-only providers), model, balance, and provider options. */
function renderImageSetup(root, s) {
  const imageProvider = s.imageGen.provider || s.activeAPI;
  const info = PROVIDERS[imageProvider];
  root.append(
    selectRow(t('settings.imageProvider'), {
      options: [
        ['', t('settings.sameAsChat', { label: PROVIDERS[s.activeAPI].label })],
        ...imageProviderIds().map((id) => [id, PROVIDERS[id].label]),
      ],
      get: () => s.imageGen.provider ?? '',
      set: (v) => {
        s.imageGen.provider = v;
        // Model ids don't carry across providers; an empty box means the
        // new provider's default and the list below fills with its models
        s.imageGen.model = '';
        scheduleSettingsSave();
        renderSettings();
      },
      // Image-only providers get their own key row right below instead
      hint: info.requiresKey && !info.imageOnly && !s.apiKeys[imageProvider]
        ? t('settings.noKeyForProvider', { label: info.label })
        : undefined,
    })
  );
  // "Same as chat" only works when the chat provider can draw. With one
  // that can't, the image button would send the prompt to a text model and
  // get prose back — and nothing below (its model list) would apply.
  if (!s.imageGen.provider && !info.imageGen) {
    root.append(
      el('div', { class: 'form-row' },
        el('div', { class: 'hint', role: 'alert', style: { color: 'var(--danger)' } },
          t('settings.chatProviderNoImages', { label: info.label })))
    );
    return;
  }
  let keySettled = () => {}; // assigned once the model picker exists below
  if (info.imageOnly) root.append(apiKeyRow(s, imageProvider, () => keySettled()));

  const hint = el('div', { class: 'hint' }, t('settings.imageModelHint'));
  // A typo here (e.g. "gemini-3.1-image" instead of "google/gemini-3.1-flash-image")
  // only surfaces as a provider error mid-chat — warn right where it can be fixed.
  let imageModelIds = null; // known image-capable IDs once the provider list loads
  let baseHint = hint.textContent;
  const refreshHint = () => {
    const value = (s.imageGen.model ?? '').trim();
    const unknown = !!imageModelIds?.length && !!value && !imageModelIds.includes(value);
    hint.textContent = unknown ? t('settings.imageModelWarn', { value, label: info.label, example: imageModelIds[0] }) : baseHint;
    // A warning is told apart by its colour, as every other warning here is
    hint.style.color = unknown ? 'var(--danger)' : '';
  };
  const modelCombo = combobox({
    value: s.imageGen.model ?? '',
    // An image-only provider's default model is the one an empty box means
    placeholder: t('settings.modelExample', { model: info.imageOnly ? info.defaultModel : 'google/gemini-3.1-flash-image' }),
    emptyText: t('chat.noMatchingModels'),
    onChange: (v) => {
      s.imageGen.model = v.trim();
      scheduleSettingsSave();
      refreshHint();
    },
  });
  const imageConfig = () => ({
    provider: imageProvider,
    apiKey: s.apiKeys[imageProvider] ?? '',
    baseURL: s.baseURLs?.[imageProvider] ?? '',
  });
  let imageLoadSeq = 0;
  const loadImageModels = () => {
    const seq = ++imageLoadSeq;
    if (info.requiresKey && !s.apiKeys[imageProvider]) {
      modelCombo.setItems([]);
      return;
    }
    fetchModels(imageConfig())
      .then((models) => {
        if (seq !== imageLoadSeq || !root.isConnected) return;
        const imageModels = models.filter((m) => m.imageOutput);
        modelCombo.setItems(comboItems(imageModels.length ? imageModels : models));
        imageModelIds = imageModels.map((m) => m.id);
        baseHint = imageModels.length
          ? t('settings.imageModelsAvailable', { count: imageModels.length })
          : t('settings.imageModelsUnflagged');
        refreshHint();
      })
      .catch(() => {});
  };
  loadImageModels();
  modelCombo.input.id = fieldId();
  root.append(el('div', { class: 'form-row' }, el('label', { for: modelCombo.input.id }, t('settings.imageModel')), modelCombo.root, hint));

  // NovelAI bills images in Anlas; showing the balance here also proves the key works
  let refreshBalance = () => {};
  if (imageProvider === 'novelai') {
    const balance = el('span', { class: 'hint' });
    let balanceSeq = 0;
    refreshBalance = () => {
      const seq = ++balanceSeq;
      balance.style.color = '';
      if (!s.apiKeys.novelai) {
        balance.textContent = '';
        return;
      }
      balance.textContent = t('settings.checkingBalance');
      window.tavern.llm
        .credits(imageConfig())
        .then((c) => {
          if (seq !== balanceSeq || !root.isConnected) return;
          if (!c) return;
          balance.textContent = t('settings.anlasBalance', { anlas: c.remaining.toLocaleString() });
          if (c.remaining < 20) balance.style.color = 'var(--danger)';
        })
        .catch((err) => {
          if (seq !== balanceSeq || !root.isConnected) return;
          balance.textContent = t('settings.balanceFailed', { msg: err.message });
          balance.style.color = 'var(--danger)';
        });
    };
    refreshBalance();
    root.append(el('div', { class: 'form-row' }, el('label', {}, t('settings.accountBalance')), balance));
    root.append(renderNovelAIOptions(s));
  }
  keySettled = debounce(() => {
    if (!root.isConnected) return;
    loadImageModels();
    refreshBalance();
  }, 600);
}

/** NovelAI's per-image knobs: canvas size, steps, guidance, sampler, undesired content. */
function renderNovelAIOptions(s) {
  const o = (s.imageGen.novelai ??= { ...NOVELAI_DEFAULTS });
  const set = (key) => (v) => {
    o[key] = v;
    scheduleSettingsSave();
  };
  return el(
    'div',
    {},
    el('h3', {}, t('settings.novelaiOptions')),
    selectRow(t('settings.imageSize'), {
      options: Object.entries(NOVELAI_SIZES).map(([id, { width, height }]) => [id, `${t(`settings.size.${id}`)} · ${width}×${height}`]),
      get: () => o.size ?? NOVELAI_DEFAULTS.size,
      set: set('size'),
      hint: t('settings.imageSizeHint'),
    }),
    sliderRow(t('settings.imageSteps'), {
      min: NOVELAI_STEPS.min,
      max: NOVELAI_STEPS.max,
      step: 1,
      get: () => o.steps ?? NOVELAI_DEFAULTS.steps,
      set: set('steps'),
      hint: t('settings.imageStepsHint'),
    }),
    sliderRow(t('settings.imageGuidance'), {
      min: NOVELAI_SCALE.min,
      max: NOVELAI_SCALE.max,
      step: 0.1,
      get: () => o.scale ?? NOVELAI_DEFAULTS.scale,
      set: set('scale'),
      hint: t('settings.imageGuidanceHint'),
    }),
    selectRow(t('settings.imageSampler'), {
      options: Object.entries(NOVELAI_SAMPLERS),
      get: () => o.sampler ?? NOVELAI_DEFAULTS.sampler,
      set: set('sampler'),
    }),
    checkboxRow(t('settings.imageUcPreset'), {
      get: () => o.ucPreset !== false,
      set: set('ucPreset'),
      hint: t('settings.imageUcPresetHint'),
    }),
    textareaRow(t('settings.imageNegativePrompt'), {
      get: () => o.negativePrompt ?? '',
      set: set('negativePrompt'),
      rows: 2,
      placeholder: t('settings.imageNegativePlaceholder'),
      hint: t('settings.imageNegativeHint'),
    }),
    el('button', {
      class: 'btn',
      onclick: () => {
        Object.assign(o, NOVELAI_DEFAULTS);
        scheduleSettingsSave();
        renderSettings();
      },
    }, t('settings.resetDefaults'))
  );
}

// ---------------------------------------------------------------------------
// General

function renderGeneral() {
  const s = state.settings;
  const root = el('section', {}, el('h2', {}, t('settings.general')));

  root.append(
    selectRow(t('settings.language'), {
      options: [
        ['system', t('settings.languageSystem')],
        ...Object.keys(LOCALES).map((code) => [code, LOCALE_LABELS[code]]),
      ],
      get: () => s.language ?? 'system',
      set: (v) => {
        s.language = v;
        saveSettingsNow();
        cb.applyLocale?.();
        cb.renderSidebar?.();
        renderSettings();
      },
    })
  );

  root.append(
    checkboxRow(t('settings.updateCheck'), {
      get: () => s.updateCheck !== false,
      set: (v) => {
        s.updateCheck = v;
        scheduleSettingsSave();
      },
      hint: t('settings.updateCheckHint'),
    })
  );
  const updateBtn = el('button', { class: 'btn' }, t('settings.checkNow'));
  const updateStatus = el('span', { class: 'hint', style: { marginLeft: '10px' } });
  window.tavern.misc
    .appVersion()
    .then((v) => {
      updateStatus.textContent = t('settings.currentVersion', { version: v });
    })
    .catch((err) => toast(err.message, 'error'));
  updateBtn.addEventListener('click', async () => {
    updateBtn.disabled = true;
    updateStatus.textContent = t('settings.checking');
    try {
      const update = await window.tavern.updates.check();
      if (update) {
        updateStatus.textContent = t('settings.versionAvailable', { version: update.version });
        cb.showUpdateBanner?.(update);
      } else {
        updateStatus.textContent = t('settings.latestVersion');
      }
    } catch (err) {
      updateStatus.textContent = t('settings.checkFailed', { msg: err.message });
    }
    updateBtn.disabled = false;
  });
  root.append(
    el('div', { class: 'form-row' },
      el('label', {}, t('settings.updates')),
      el('div', { class: 'form-inline' }, updateBtn, updateStatus)
    )
  );

  root.append(
    textareaRow(t('settings.assistantPrompt'), {
      get: () => s.chatSystemPrompt,
      set: (v) => {
        s.chatSystemPrompt = v;
        scheduleSettingsSave();
      },
      rows: 3,
      placeholder: DEFAULT_CHAT_SYSTEM_PROMPT,
      hint: t('settings.assistantPromptHint'),
    })
  );

  root.append(
    selectRow(t('settings.userMode'), {
      options: [
        ['regular', t('settings.userModeRegular')],
        ['advanced', t('settings.userModeAdvanced')],
      ],
      get: () => s.uiMode,
      set: (v) => {
        s.uiMode = v;
        scheduleSettingsSave();
        renderSettings();
        toast(v === 'advanced' ? t('settings.advancedUnlocked') : t('settings.regularMode'), 'ok');
      },
      hint: t('settings.userModeHint'),
    }),
    checkboxRow(t('settings.sendOnEnter'), {
      get: () => s.sendOnEnter,
      set: (v) => {
        s.sendOnEnter = v;
        scheduleSettingsSave();
      },
    })
  );

  if (isAdvanced()) {
    root.append(
      checkboxRow(t('settings.developerMode'), {
        get: () => s.developerMode,
        set: (v) => {
          s.developerMode = v;
          scheduleSettingsSave();
          renderSettings();
        },
      })
    );
  }
  return root;
}

// ---------------------------------------------------------------------------
// Appearance: UI theme/scale/font and the chat text size

function renderAppearance() {
  const s = state.settings;
  const style = s.chatStyle;
  const root = el('section', {}, el('h2', {}, t('settings.sectionAppearance')));

  root.append(
    selectRow(t('settings.theme'), {
      options: [
        ['system', t('settings.themeSystem')],
        ['dark', t('settings.themeDark')],
        ['light', t('settings.themeLight')],
      ],
      get: () => s.theme,
      set: (v) => {
        s.theme = v;
        // Save immediately so main updates nativeTheme.themeSource without a
        // 500ms stale matchMedia flash when switching back to 'system'.
        saveSettingsNow().then(() => cb.applyAppearance?.());
        cb.applyAppearance?.();
      },
    }),
    sliderRow(t('settings.uiScale'), {
      min: 0.8,
      max: 1.4,
      step: 0.05,
      get: () => s.uiScale ?? 1.0,
      set: (v) => {
        s.uiScale = v;
        scheduleSettingsSave();
        cb.applyAppearance?.();
      },
    }),
    sliderRow(t('settings.appFontSize'), {
      min: 11,
      max: 17,
      step: 1,
      get: () => s.appFontSize ?? 13,
      set: (v) => {
        s.appFontSize = v;
        scheduleSettingsSave();
        cb.applyAppearance?.();
      },
      hint: t('settings.appFontSizeHint'),
    }),
    sliderRow(t('settings.chatFontSize'), {
      min: 11,
      max: 20,
      step: 1,
      get: () => style.fontSize,
      set: (v) => {
        style.fontSize = v;
        scheduleSettingsSave();
        cb.applyAppearance?.();
      },
    }),
    selectRow(t('settings.appFont'), {
      options: [
        ['system', t('settings.fontSystem')],
        ['serif', t('settings.fontSerif')],
        ['rounded', t('settings.fontRounded')],
        ['mono', t('settings.fontMono')],
      ],
      get: () => s.appFontFamily ?? 'system',
      set: (v) => {
        s.appFontFamily = v;
        scheduleSettingsSave();
        cb.applyAppearance?.();
      },
    }),
    checkboxRow(t('settings.textButtons'), {
      get: () => !!s.textButtons,
      set: (v) => {
        s.textButtons = v;
        scheduleSettingsSave();
        cb.applyAppearance?.();
        cb.renderSidebar?.();
        renderSettings();
      },
      hint: t('settings.textButtonsHint'),
    })
  );

  return root;
}

// ---------------------------------------------------------------------------
// Generation parameters

function renderGeneration() {
  const s = state.settings;
  const p = s.generationParams;
  const set = (key) => (v) => {
    p[key] = v;
    scheduleSettingsSave();
  };
  const root = el('section', {}, el('h2', {}, t('settings.sectionGeneration')));

  if (isAdvanced() && state.presets.length) {
    root.append(
      selectRow(t('settings.activePreset'), {
        options: state.presets.map((preset) => [preset.name, preset.name]),
        get: () => s.activePresetName ?? 'Default',
        set: (v) => {
          const preset = state.presets.find((x) => x.name === v);
          if (preset) {
            s.activePresetName = v;
            s.generationParams = { ...preset.generationParams };
            scheduleSettingsSave();
            renderSettings();
          }
        },
        hint: t('settings.activePresetHint'),
      })
    );
  }

  root.append(
    sliderRow(t('settings.temperature'), { min: 0, max: 2, step: 0.05, get: () => p.temperature, set: set('temperature'),
      hint: t('settings.temperatureHint') }),
    // softMax: models with larger output limits take a typed value above the slider
    sliderRow(t('settings.maxTokens'), { min: 64, max: 32768, step: 64, softMax: true, get: () => p.max_tokens, set: set('max_tokens'),
      hint: t('settings.maxTokensHint') }),
    checkboxRow(t('settings.streamResponses'), { get: () => p.stream_response, set: set('stream_response') }),
    selectRow(t('settings.reasoningEffort'), {
      options: [
        ['auto', t('settings.reasoningAuto')],
        ['none', t('settings.reasoningNone')],
        ['low', t('settings.reasoningLow')],
        ['medium', t('settings.reasoningMedium')],
        ['high', t('settings.reasoningHigh')],
      ],
      get: () => p.reasoning_effort ?? 'auto',
      set: set('reasoning_effort'),
      hint: t('settings.reasoningEffortHint'),
    }),
    checkboxRow(t('settings.showThinking'), {
      get: () => s.showThinking ?? true,
      set: (v) => {
        s.showThinking = v;
        scheduleSettingsSave();
      },
      hint: t('settings.showThinkingHint'),
    }),
    checkboxRow(t('settings.costEstimates'), {
      get: () => s.showCostEstimates ?? true,
      set: (v) => {
        s.showCostEstimates = v;
        scheduleSettingsSave();
      },
      hint: t('settings.costEstimatesHint'),
    })
  );

  // Chat compression — keeps long conversations from resending everything
  const comp = s.chatCompression;
  root.append(
    el('h3', {}, t('settings.chatCompression')),
    checkboxRow(t('settings.compressChats'), {
      get: () => !!comp.enabled,
      set: (v) => {
        comp.enabled = v;
        scheduleSettingsSave();
        renderSettings();
      },
      hint: t('settings.compressChatsHint'),
    })
  );
  if (comp.enabled) {
    root.append(
      sliderRow(t('settings.compressAfter'), {
        min: 20, max: 200, step: 10,
        get: () => comp.afterMessages ?? 60,
        set: (v) => {
          comp.afterMessages = v;
          scheduleSettingsSave();
        },
        hint: t('settings.compressAfterHint'),
      })
    );
    if (isAdvanced()) {
      root.append(
        textareaRow(t('settings.compressionPrompt'), {
          get: () => comp.prompt ?? '',
          set: (v) => {
            comp.prompt = v;
            scheduleSettingsSave();
          },
          rows: 3,
          placeholder: DEFAULT_COMPRESSION_PROMPT,
          hint: t('settings.compressionPromptHint'),
        })
      );
    }
  }

  if (!isAdvanced()) {
    root.append(el('p', { class: 'hint' }, t('settings.advancedTeaser')));
    return root;
  }

  root.append(
    el('h3', {}, t('settings.sampling')),
    sliderRow(t('settings.topP'), { min: 0, max: 1, step: 0.01, get: () => p.top_p, set: set('top_p') }),
    sliderRow(t('settings.topK'), { min: 0, max: 200, step: 1, get: () => p.top_k, set: set('top_k') }),
    sliderRow(t('settings.minP'), { min: 0, max: 1, step: 0.01, get: () => p.min_p, set: set('min_p') }),
    sliderRow(t('settings.topA'), { min: 0, max: 1, step: 0.01, get: () => p.top_a, set: set('top_a') }),
    el('h3', {}, t('settings.repetitionControl')),
    sliderRow(t('settings.freqPenalty'), { min: -2, max: 2, step: 0.05, get: () => p.frequency_penalty, set: set('frequency_penalty') }),
    sliderRow(t('settings.presPenalty'), { min: -2, max: 2, step: 0.05, get: () => p.presence_penalty, set: set('presence_penalty') }),
    sliderRow(t('settings.repPenalty'), { min: 0.5, max: 2, step: 0.01, get: () => p.repetition_penalty, set: set('repetition_penalty'),
      hint: t('settings.repPenaltyHint') }),
    el('h3', {}, t('settings.context')),
    checkboxRow(t('settings.autoContext'), {
      get: () => p.context_size_auto ?? true,
      set: (v) => {
        p.context_size_auto = v;
        scheduleSettingsSave();
        renderSettings();
      },
      hint: contextAutoHint(),
    }),
    sliderRow(t('settings.contextSize'), {
      min: 0, max: 1048576, step: 1024, softMax: true,
      get: () => p.context_size, set: set('context_size'),
      hint: (p.context_size_auto ?? true) ? t('settings.contextSizeHintAuto') : t('settings.contextSizeHint'),
    }),
    textRow(t('settings.stopSequences'), {
      get: () => (p.stop_sequences ?? []).join(', '),
      set: (v) => {
        p.stop_sequences = v.split(',').map((x) => x.trim()).filter(Boolean);
        scheduleSettingsSave();
      },
    }),
    textRow(t('settings.seed'), {
      get: () => String(p.seed ?? -1),
      set: (v) => {
        const n = parseInt(v, 10);
        p.seed = Number.isFinite(n) ? n : -1;
        scheduleSettingsSave();
      },
    })
  );
  return root;
}

/** Live hint for the auto-context toggle: what auto resolves to right now. */
function contextAutoHint() {
  const base = t('settings.autoContextBase');
  const config = apiConfig();
  const known = knownModelContext(config.provider, config.model);
  if (known > 0) return t('settings.autoContextKnown', { base, model: config.model, tokens: known.toLocaleString() });
  if (known === 0) return t('settings.autoContextUnreported', { base, model: config.model });
  return t('settings.autoContextUnresolved', { base });
}

// ---------------------------------------------------------------------------
// Presets (advanced)

function renderPresets() {
  const s = state.settings;
  const root = el('section', {}, el('h2', {}, t('settings.generationPresets')));
  root.append(el('p', { class: 'hint', style: { marginBottom: '14px' } }, t('settings.presetsHint')));

  const nameInput = el('input', { type: 'text', placeholder: t('settings.presetName'), 'aria-label': t('settings.presetName'), style: { maxWidth: '240px' } });
  root.append(
    el('div', { class: 'form-inline', style: { marginBottom: '16px' } },
      nameInput,
      el('button', {
        class: 'btn btn-primary',
        onclick: async () => {
          const name = nameInput.value.trim();
          if (!name) return toast(t('settings.enterPresetName'), 'error');
          try {
            await window.tavern.presets.save({ name, generationParams: { ...s.generationParams } });
            s.activePresetName = name;
            scheduleSettingsSave();
            await cb.reloadPresets?.();
            refreshIfVisible();
            toast(t('settings.presetSaved', { name }), 'ok');
          } catch (err) {
            toast(err.message, 'error');
          }
        },
      }, t('settings.savePreset')),
      el('button', {
        class: 'btn',
        onclick: async () => {
          const files = await window.tavern.dialog.openFile({ filters: [{ name: t('settings.filterPresetJSON'), extensions: ['json'] }] });
          if (!files[0]) return;
          try {
            const preset = await window.tavern.presets.import(files[0]);
            await cb.reloadPresets?.();
            refreshIfVisible();
            toast(t('settings.presetImported', { name: preset.name }), 'ok');
          } catch (err) {
            toast(err.message, 'error');
          }
        },
      }, t('common.import'))
    )
  );

  for (const preset of state.presets) {
    const isActive = s.activePresetName === preset.name;
    root.append(
      el('div', { class: 'list-row' },
        el('div', { class: 'list-main' },
          el('div', { class: 'list-title' }, preset.name, isActive ? el('span', { class: 'mode-badge', style: { marginLeft: '8px' } }, t('settings.presetActive')) : null),
          el('div', { class: 'list-sub' },
            t('settings.presetSub', {
              temp: preset.generationParams.temperature,
              topP: preset.generationParams.top_p,
              tokens: preset.generationParams.max_tokens,
            }))
        ),
        el('button', {
          class: 'btn btn-small',
          onclick: () => {
            s.activePresetName = preset.name;
            s.generationParams = { ...preset.generationParams };
            scheduleSettingsSave();
            renderSettings();
            toast(t('settings.presetLoaded', { name: preset.name }), 'ok');
          },
        }, t('settings.load')),
        iconBtn({
          class: 'btn-icon',
          title: t('common.export'),
          'aria-label': t('settings.exportPresetAria', { name: preset.name }),
          label: t('label.export'),
          onclick: async () => {
            try {
              const saved = await window.tavern.presets.export(preset.name);
              if (saved) toast(t('settings.presetExported'), 'ok');
            } catch (err) {
              toast(t('common.exportFailed', { msg: err.message }), 'error');
            }
          },
        }, icon('export')),
        preset.name !== 'Default'
          ? iconBtn({
              class: 'btn-icon',
              title: t('common.delete'),
              'aria-label': t('settings.deletePresetAria', { name: preset.name }),
          label: t('label.delete'),
              onclick: async () => {
                const ok = await confirmDialog(t('settings.deletePresetConfirm', { name: preset.name }));
                if (!ok) return;
                try {
                  await window.tavern.presets.delete(preset.name);
                  await cb.reloadPresets?.();
                } catch (err) {
                  toast(t('common.deleteFailed', { msg: err.message }), 'error');
                  return;
                }
                // A preset that no longer exists can't stay the active one
                // (the Generation picker would have no option to show for
                // it). The parameters in use are left as they are.
                if (state.settings.activePresetName === preset.name) {
                  state.settings.activePresetName = 'Default';
                  scheduleSettingsSave();
                }
                refreshIfVisible();
              },
            }, icon('trash'))
          : null
      )
    );
  }
  return root;
}

// ---------------------------------------------------------------------------
// Data

function renderData() {
  const root = el('section', {}, el('h2', {}, t('settings.data')));
  const dirHint = el('p', { class: 'hint', style: { marginBottom: '16px' } }, t('settings.loadingDataDir'));
  window.tavern.misc
    .dataDir()
    .then((dir) => {
      dirHint.textContent = t('settings.dataDirInfo', { dir });
    })
    .catch((err) => toast(err.message, 'error'));

  root.append(
    dirHint,
    el('h3', {}, t('settings.importDataFolder')),
    el('p', { class: 'hint', style: { marginBottom: '10px' } }, t('settings.importDataHint')),
    el('button', {
      class: 'btn',
      onclick: async () => {
        const dir = await window.tavern.dialog.openDirectory();
        if (!dir) return;
        try {
          const copied = await window.tavern.misc.importDataFolder(dir);
          toast(
            t('settings.dataImported', { chats: copied.chats, presets: copied.presets, documents: copied.documents }) +
              (copied.skipped ? t('settings.dataImportedSkipped', { count: copied.skipped }) : ''),
            'ok'
          );
          await cb.reloadAll?.();
          refreshIfVisible();
        } catch (err) {
          toast(err.message, 'error');
        }
      },
    }, t('settings.chooseFolder'))
  );
  return root;
}

// ---------------------------------------------------------------------------
// Memory: recall of earlier conversations and of the document library

function renderMemory() {
  const s = state.settings;
  s.memory ??= { enabled: false, conversations: true, documents: true };
  const memory = s.memory;
  const root = el(
    'section',
    {},
    el('h2', {}, t('settings.memory')),
    el('p', { class: 'hint', style: { marginBottom: '16px' } }, t('settings.memoryIntro'))
  );

  const statusLine = el('p', { class: 'hint', style: { marginBottom: '10px' } }, '');
  const showStatus = (status) => {
    statusLine.textContent = status.indexing
      ? t('settings.memoryIndexing')
      : t('settings.memoryStatus', {
          conversations: status.conversations.toLocaleString(),
          documents: status.documents.toLocaleString(),
          passages: status.passages.toLocaleString(),
        });
  };
  const refreshStatus = () => window.tavern.memory.status().then(showStatus).catch(() => {});
  // Bring the index up to date, showing progress and then the new numbers.
  // Resolves to true on success, false on error.
  const catchUp = (work) => {
    statusLine.textContent = t('settings.memoryIndexing');
    return work()
      .then((status) => {
        showStatus(status);
        return true;
      })
      .catch((err) => {
        toast(err.message, 'error');
        refreshStatus();
        return false;
      });
  };

  const save = () => scheduleSettingsSave();
  root.append(
    checkboxRow(t('settings.memoryEnable'), {
      get: () => memory.enabled,
      set: (v) => {
        memory.enabled = v;
        save();
        // The first time on, this reads every conversation: start now
        // rather than on the first message
        if (v) catchUp(() => window.tavern.memory.sync());
      },
      hint: t('settings.memoryEnableHint'),
    }),
    checkboxRow(t('settings.memoryConversations'), {
      get: () => memory.conversations,
      set: (v) => {
        memory.conversations = v;
        save();
      },
    }),
    checkboxRow(t('settings.memoryDocuments'), {
      get: () => memory.documents,
      set: (v) => {
        memory.documents = v;
        save();
      },
    })
  );

  // Documents
  const list = el('div', { class: 'document-list' });
  const renderDocuments = async () => {
    let documents = [];
    try {
      documents = await window.tavern.memory.listDocuments();
    } catch (err) {
      toast(err.message, 'error');
    }
    clear(list);
    if (!documents.length) list.append(el('p', { class: 'hint' }, t('settings.noDocuments')));
    for (const doc of documents) {
      list.append(
        el('div', { class: 'list-row static' },
          icon('file'),
          el('div', { class: 'list-main' },
            el('div', { class: 'list-title' }, doc.file),
            el('div', { class: 'list-sub' },
              `${Math.max(1, Math.round(doc.size / 1024)).toLocaleString()} KB · ${t('settings.documentPassages', { count: doc.passages.toLocaleString() })}`)
          ),
          iconBtn({
            class: 'btn-icon',
            title: t('settings.removeDocument'),
            'aria-label': t('settings.removeDocument'),
            label: t('label.delete'),
            onclick: async () => {
              const ok = await confirmDialog(t('settings.removeDocumentConfirm', { name: doc.file }), { confirmLabel: t('settings.removeDocument') });
              if (!ok) return;
              try {
                await window.tavern.memory.removeDocument(doc.file);
              } catch (err) {
                toast(t('common.deleteFailed', { msg: err.message }), 'error');
              }
              renderDocuments();
              refreshStatus();
            },
          }, icon('trash'))
        )
      );
    }
  };

  root.append(
    el('h3', {}, t('settings.documents')),
    el('p', { class: 'hint', style: { marginBottom: '10px' } }, t('settings.documentsHint')),
    el('button', {
      class: 'btn',
      style: { marginBottom: '10px' },
      onclick: async () => {
        try {
          const extensions = await window.tavern.memory.documentExtensions();
          const files = await window.tavern.dialog.openFile({ multi: true, filters: [{ name: t('settings.documents'), extensions }] });
          if (!files.length) return;
          const { added, failed } = await window.tavern.memory.addDocuments(files);
          // A refusal says which file and why; it outranks the count
          if (failed.length) toast(failed.join('\n'), 'error');
          else toast(t('settings.documentsAdded', { count: added.length }), 'ok');
        } catch (err) {
          toast(err.message, 'error');
        }
        renderDocuments();
        refreshStatus();
      },
    }, t('settings.addDocuments')),
    list,
    el('h3', {}, t('settings.memoryIndex')),
    statusLine,
    el('p', { class: 'hint', style: { marginBottom: '10px' } }, t('settings.memoryRebuildHint')),
    el('button', {
      class: 'btn',
      onclick: async (e) => {
        const btn = e.currentTarget;
        btn.disabled = true;
        try {
          const ok = await catchUp(() => window.tavern.memory.rebuild());
          if (ok) toast(t('settings.memoryRebuilt'), 'ok');
          renderDocuments();
        } finally {
          btn.disabled = false;
        }
      },
    }, t('settings.memoryRebuild'))
  );

  renderDocuments();
  refreshStatus();
  return root;
}

// ---------------------------------------------------------------------------
// Developer (advanced + developerMode)

let devlogCleanup = null;

function renderDeveloper() {
  const root = el('section', {}, el('h2', {}, t('settings.developerLog')));
  const log = el('div', { class: 'devlog' });
  const renderLog = () => {
    clear(log);
    if (!state.devLog.length) log.append(el('div', { class: 'log-INFO' }, t('settings.noLogEntries')));
    for (const entry of state.devLog.slice(-200)) {
      log.append(el('div', { class: `log-${entry.type}` }, `[${entry.time.slice(11, 19)}] ${entry.type} ${entry.message}`));
    }
    log.scrollTop = log.scrollHeight;
  };
  renderLog();
  // Self-removing: once the log node has left the DOM (the user navigated
  // away), the next event unhooks the listener instead of rendering offscreen
  const onUpdate = () => {
    if (!log.isConnected) return document.removeEventListener('devlog-updated', onUpdate);
    renderLog();
  };
  devlogCleanup?.();
  document.addEventListener('devlog-updated', onUpdate);
  devlogCleanup = () => document.removeEventListener('devlog-updated', onUpdate);
  root.append(
    log,
    el('div', { style: { marginTop: '10px' } },
      el('button', {
        class: 'btn btn-small',
        onclick: () => {
          state.devLog = [];
          renderLog();
        },
      }, t('settings.clearLog'))
    ),
    ...agentSwitches()
  );
  return root;
}

/**
 * Developer → Command-line agents: the two switches (kept by the main
 * process, which asks the user in a dialog of its own before switching one
 * on) and the programs that were found.
 */
function agentSwitches() {
  const s = state.settings;
  const current = () => s.cliAgents ?? { enabled: false, dataAccess: false };
  const change = async (next) => {
    try {
      s.cliAgents = await window.tavern.agents.configure({ ...current(), ...next });
    } catch (err) {
      toast(err.message, 'error');
    }
    // With the agents off, the provider cannot stay on one (the main process has already saved that)
    if (!s.cliAgents.enabled && isCliAgent(s.activeAPI)) s.activeAPI = chatProviderIds()[0];
    renderSettings();
  };
  const rows = [
    el('h3', {}, t('settings.agents')),
    el('p', { class: 'hint', style: { marginBottom: '10px' } }, t('settings.agentsIntro')),
    checkboxRow(t('settings.agentsEnable'), {
      get: () => current().enabled,
      set: (v) => change({ enabled: v }),
      hint: t('settings.agentsEnableHint'),
    }),
  ];
  if (!current().enabled) return rows;
  const list = el('div', { class: 'document-list', style: { marginBottom: '14px' } });
  for (const id of chatProviderIds().filter(isCliAgent)) {
    list.append(
      el('div', { class: 'list-row static' },
        icon('terminal', 16),
        el('div', { class: 'list-main' }, el('div', { class: 'list-title' }, PROVIDERS[id].label), agentStatusLine(id))
      )
    );
  }
  rows.push(
    list,
    checkboxRow(t('settings.agentsData'), {
      get: () => current().dataAccess,
      set: (v) => change({ dataAccess: v }),
      hint: t('settings.agentsDataHint'),
    }),
    el('p', { class: 'hint' }, t('settings.agentsTerms'))
  );
  return rows;
}
