// The first-run setup: a dialog in two steps (pick a provider; paste its key
// or sign in, and test it) that gets a new user to a working chat without a
// trip through Settings. Shown once, by app.js, while
// settings.onboardingComplete is not set; closing it in any way sets it.

import { el, clear } from './util.js';
import { modal } from './dialogs.js';
import { toast } from './toast.js';
import { externalLink } from './components.js';
import { t } from '../../shared/i18n.js';
import { state, scheduleSettingsSave, saveSettingsNow } from './state.js';
import { PROVIDERS, chatProviderIds, isCliAgent } from './config.js';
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
    body.append(
      el('p', { style: { lineHeight: 1.6, marginBottom: '12px' } }, t('onboarding.intro')),
      ...providers.map((id) =>
        el(
          'button',
          { class: 'onboarding-provider list-row', onclick: () => stepConnect(id) },
          el('div', { class: 'list-main' },
            el('div', { class: 'list-title' },
              PROVIDERS[id].label,
              id === 'openrouter' ? el('span', { class: 'mode-badge', style: { marginLeft: '8px' } }, t('onboarding.recommended')) : null),
            el('div', { class: 'list-sub' }, t(`onboarding.blurb.${id}`)))
        )
      ),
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
    const keyInput = el('input', {
      type: 'password',
      placeholder: t('settings.keyPlaceholder', { label: provider.label }),
    });
    const status = el('p', { class: 'hint', style: { minHeight: '18px', marginTop: '10px' } });

    body.append(el('p', { style: { lineHeight: 1.6, marginBottom: '12px' } }, el('strong', {}, provider.label)));
    body.append(
      el('div', { class: 'form-row' },
        el('label', {}, t('settings.apiKey')),
        keyInput,
        el('div', { class: 'hint' },
          t('onboarding.getKeyAt'),
          externalLink(provider.keyURL)))
    );
    body.append(status);

    const isCurrent = () => !closed && mine === stepSeq;
    const apply = () => {
      s.activeAPI = providerId;
      if (keyInput.value.trim()) s.apiKeys[providerId] = keyInput.value.trim();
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
    keyInput.focus();
  }

  stepProvider();
}
