// The first-run setup: a dialog in two steps (pick a local server or cloud
// API provider; connect and test it) that gets a new user to a working chat
// without a trip through Settings. Shown once, by app.js, while
// settings.onboardingComplete is not set; closing it in any way sets it.

import { el, clear, debounce } from './util.js';
import { modal } from './dialogs.js';
import { toast } from './toast.js';
import { combobox, externalLink } from './components.js';
import { modelDetails } from './format.js';
import { t } from '../../shared/i18n.js';
import { state, scheduleSettingsSave, saveSettingsNow } from './state.js';
import { LOCAL_SERVER_PRESETS, PROVIDERS, chatProviderIds, isCliAgent, rememberModelContext } from './config.js';
import { signInControl } from './openrouterSignIn.js';

/**
 * First-run wizard: pick a provider, paste a key (or point at a server),
 * test, done — without a detour through the full Settings page.
 */
export function showOnboarding() {
  const s = state.settings;
  const body = el('div', {});
  let closed = false;
  let stepSeq = 0; // a sequence token (see views/chat/session.js): an answer for a step the user has left is dropped
  let finishTimer = null;
  let hasSignIn = false;
  const cancelPending = () => {
    clearTimeout(finishTimer);
    finishTimer = null;
    if (hasSignIn) {
      hasSignIn = false;
      window.tavern.openrouter.cancelSignIn().catch(() => {});
    }
  };
  const overlay = modal(el('div', {}, el('h2', {}, t('onboarding.title')), body), {
    width: 540,
    onClose: () => {
      closed = true;
      stepSeq++;
      cancelPending();
      s.onboardingComplete = true;
      scheduleSettingsSave();
    },
  });

  function stepProvider() {
    const mine = ++stepSeq;
    cancelPending();
    clear(body);
    // API chat providers only: image-only providers are set up under Settings →
    // Images, and command-line agents are switched on under Settings →
    // Developer, after a native confirmation.
    const providers = chatProviderIds().filter((id) => !isCliAgent(id));
    const localProviders = providers.filter((id) => !PROVIDERS[id].requiresKey);
    const cloudProviders = providers.filter((id) => PROVIDERS[id].requiresKey);
    const providerButton = (id, { primary = false } = {}) =>
      el(
        'button',
        { class: `onboarding-provider list-row${primary ? ' primary' : ''}`, onclick: () => stepConnect(id) },
        el('div', { class: 'list-main' },
          el('div', { class: 'list-title' },
            PROVIDERS[id].label,
            id === 'openrouter' ? el('span', { class: 'mode-badge', style: { marginLeft: '8px' } }, t('onboarding.recommended')) : null),
          el('div', { class: 'list-sub' }, t(`onboarding.blurb.${id}`)))
      );
    body.append(
      el('p', { style: { lineHeight: 1.6, marginBottom: '12px' } }, t('onboarding.intro')),
      ...localProviders.map((id) => providerButton(id, { primary: true })),
      el('div', { class: 'onboarding-section-label' }, t('onboarding.cloudProviders')),
      ...cloudProviders.map((id) => providerButton(id)),
      el('div', { class: 'modal-actions' },
        el('button', { class: 'btn', onclick: () => overlay.close() }, t('onboarding.skip')))
    );
    if (mine === stepSeq) body.querySelector('.onboarding-provider')?.focus();
  }

  function stepConnect(providerId) {
    const mine = ++stepSeq;
    cancelPending();
    clear(body);
    const provider = PROVIDERS[providerId];
    const isLocal = !provider.requiresKey;
    const keyInput = el('input', {
      type: 'password',
      value: isLocal ? (s.apiKeys[providerId] ?? '') : '',
      placeholder: isLocal
        ? t('settings.optionalKeyPlaceholder')
        : t('settings.keyPlaceholder', { label: provider.label }),
    });
    const status = el('p', { class: 'hint', style: { minHeight: '18px', marginTop: '10px' } });
    const isCurrent = () => !closed && mine === stepSeq;

    let urlInput = null;
    let modelCombo = null;
    let loadedModels = [];

    body.append(el('p', { style: { lineHeight: 1.6, marginBottom: '12px' } }, el('strong', {}, provider.label)));

    if (isLocal) {
      const currentURL = s.baseURLs?.[providerId] || provider.baseURL;
      urlInput = el('input', {
        type: 'text',
        value: currentURL,
        placeholder: provider.baseURL,
        spellcheck: 'false',
      });
      const presetButtons = new Map();
      const syncPresetHighlight = () => {
        const trimmed = (urlInput.value.trim() || provider.baseURL).replace(/\/+$/, '');
        for (const [id, btn] of presetButtons) {
          const preset = LOCAL_SERVER_PRESETS.find((p) => p.id === id);
          btn.classList.toggle('active', !!preset && preset.baseURL === trimmed);
        }
      };
      modelCombo = combobox({
        value: s.models?.[providerId] ?? '',
        placeholder: t('settings.modelID'),
        emptyText: t('chat.noMatchingModels'),
      });
      const modelHint = el('div', { class: 'hint' });
      let modelSeq = 0;
      const loadLocalModels = async ({ switchPreset = false } = {}) => {
        const token = ++modelSeq;
        modelHint.style.color = '';
        modelHint.textContent = t('settings.loadingModels');
        try {
          const models = await window.tavern.llm.models({
            provider: providerId,
            apiKey: keyInput.value.trim(),
            baseURL: urlInput.value.trim() || provider.baseURL,
          });
          if (!isCurrent() || token !== modelSeq) return;
          loadedModels = models;
          modelCombo.setItems(models.map((m) => ({ value: m.id, sub: modelDetails(m) })));
          const cur = modelCombo.input.value.trim();
          if (models.length && (!cur || (switchPreset && !models.some((m) => m.id === cur)))) {
            modelCombo.input.value = models[0].id;
          }
          modelHint.textContent = models.length
            ? t('settings.modelsAvailable', { count: models.length })
            : t('settings.localEnterModelHint');
        } catch (err) {
          if (!isCurrent() || token !== modelSeq) return;
          loadedModels = [];
          modelCombo.setItems([]);
          modelHint.style.color = 'var(--danger)';
          modelHint.textContent = t('chat.couldNotLoadModels', { msg: err.message });
        }
      };
      const debouncedLoad = debounce(() => loadLocalModels(), 600);
      urlInput.addEventListener('input', () => {
        syncPresetHighlight();
        debouncedLoad();
      });
      keyInput.addEventListener('input', debouncedLoad);

      const presetsBar = el(
        'div',
        { class: 'server-presets' },
        ...LOCAL_SERVER_PRESETS.map((preset) => {
          const btn = el(
            'button',
            {
              type: 'button',
              class: 'btn btn-small server-preset-btn',
              title: preset.baseURL,
              onclick: () => {
                urlInput.value = preset.baseURL;
                syncPresetHighlight();
                void loadLocalModels({ switchPreset: true });
              },
            },
            preset.label
          );
          presetButtons.set(preset.id, btn);
          return btn;
        })
      );
      syncPresetHighlight();

      body.append(
        el('div', { class: 'form-row' },
          el('label', {}, t('settings.serverURL')),
          urlInput,
          presetsBar,
          el('div', { class: 'hint' }, t('settings.localServerHint'))),
        el('div', { class: 'form-row' },
          el('label', {}, t('chat.model')),
          modelCombo.root,
          modelHint),
        el('div', { class: 'form-row' },
          el('label', {}, t('settings.apiKeyOptional')),
          keyInput,
          el('div', { class: 'hint' }, t('settings.localKeyHint')))
      );
      void loadLocalModels();
    } else {
      body.append(
        el('div', { class: 'form-row' },
          el('label', {}, t('settings.apiKey')),
          keyInput,
          el('div', { class: 'hint' },
            t('onboarding.getKeyAt'),
            externalLink(provider.keyURL)))
      );
    }
    body.append(status);

    const apply = () => {
      s.activeAPI = providerId;
      if (isLocal) {
        s.baseURLs = s.baseURLs ?? {};
        const url = urlInput.value.trim();
        if (url) s.baseURLs[providerId] = url;
        else delete s.baseURLs[providerId];

        s.models = s.models ?? {};
        const model = modelCombo.input.value.trim();
        if (model) {
          s.models[providerId] = model;
          const picked = loadedModels.find((m) => m.id === model);
          if (picked) rememberModelContext(providerId, model, picked.context ?? 0);
        } else {
          delete s.models[providerId];
        }

        const key = keyInput.value.trim();
        if (key) s.apiKeys[providerId] = key;
        else delete s.apiKeys[providerId];
      } else if (keyInput.value.trim()) {
        s.apiKeys[providerId] = keyInput.value.trim();
      }
    };
    const finish = () => {
      if (!isCurrent()) return;
      clearTimeout(finishTimer);
      finishTimer = null;
      overlay.close();
      toast(t('onboarding.done'), 'ok');
    };
    // A browser sign-in, where the provider has one, replaces pasting a key:
    // the key it returns is already known to work, so it finishes the wizard
    const signIn = signInControl(providerId, async (key) => {
      if (!isCurrent()) return;
      keyInput.value = key;
      apply();
      await saveSettingsNow();
      finish();
    });
    if (signIn) {
      hasSignIn = true;
      body.insertBefore(signIn, body.querySelector('.form-row'));
    }
    body.append(
      el('div', { class: 'modal-actions' },
        el('button', { class: 'btn', onclick: () => stepProvider() }, t('common.back')),
        el('button', {
          class: 'btn btn-primary',
          onclick: async (e) => {
            const btn = e.currentTarget;
            // Disabled before the first await so a second click can't start
            // a second test
            btn.disabled = true;
            apply();
            status.textContent = t('onboarding.testing');
            status.style.color = '';
            try {
              await saveSettingsNow();
              // Built here and not with config.js's apiConfig(): this tests the
              // provider being set up, whatever else the settings say, and
              // asks the model for text only
              const config = {
                provider: providerId,
                apiKey: s.apiKeys[providerId] ?? '',
                baseURL: s.baseURLs?.[providerId] ?? '',
                model: s.models?.[providerId] || provider.defaultModel,
                params: { ...s.generationParams },
              };
              const result = await window.tavern.llm.test(config);
              if (!isCurrent()) return;
              status.textContent = t('onboarding.connected', { ms: result.latencyMs });
              status.style.color = 'var(--ok)';
              finishTimer = setTimeout(finish, 600);
            } catch (err) {
              if (!isCurrent()) return;
              status.textContent = err.message;
              status.style.color = 'var(--danger)';
              btn.disabled = false;
            }
          },
        }, t('onboarding.testFinish')),
        el('button', { class: 'btn', onclick: () => { apply(); saveSettingsNow(); finish(); } }, t('common.finish')))
    );
    (urlInput ?? keyInput).focus();
  }

  stepProvider();
}
