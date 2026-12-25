// The controls about a provider that more than one section of Settings shows:
//
//   apiKeyRow        the key field of a provider, with its sign-in where the provider has one
//                    (API, and Images for an image-only provider)
//   comboItems       a model list as the items of a model combobox (API, Images)
//   agentStatusLine  where a command-line agent's program was found (API, Developer)
//
// Relies on ./context.js for the repaint, on config.js for the provider table,
// and on state.js for how settings are saved.

import { el, clear } from '../../util.js';
import { toast } from '../../toast.js';
import { confirmDialog } from '../../dialogs.js';
import { modelDetails } from '../../format.js';
import { state, scheduleSettingsSave, saveSettingsNow } from '../../state.js';
import { PROVIDERS, LOCAL_SERVER_PRESETS } from '../../config.js';
import { fieldId, externalLink } from '../../components.js';
import { signInControl } from '../../openrouterSignIn.js';
import { t } from '../../../../shared/i18n.js';
import { hooks, refreshIfVisible } from './context.js';

/**
 * A model list (as `fetchModels` returns it) as the items of a combobox: the id, and under it the
 * same details as in the chat's model switcher.
 */
export function comboItems(models) {
  return models.map((m) => ({ value: m.id, sub: modelDetails(m) }));
}

/**
 * API-key row for one provider: masked input, show/hide toggle, and the
 * where-to-get-a-key link. onInput fires on every keystroke; callers debounce
 * it and refresh their model list in place. They must not repaint the page
 * for it: a repaint as the field loses focus replaces the button the user is
 * in the middle of clicking (Show, Test Connection), and the click is lost.
 *
 * `s` is `state.settings`: the key is kept trimmed in `s.apiKeys[providerId]`
 * and saved with the usual delay. A key that comes back from the browser
 * sign-in is saved at once, and the page is repainted for it.
 */
export function apiKeyRow(s, providerId, onInput) {
  const provider = PROVIDERS[providerId];
  const optional = !provider.requiresKey;
  const keyInput = el('input', {
    type: 'password',
    id: fieldId(),
    value: s.apiKeys[providerId] ?? '',
    placeholder: optional ? t('settings.optionalKeyPlaceholder') : t('settings.keyPlaceholder', { label: provider.label }),
  });
  keyInput.addEventListener('input', () => {
    const trimmed = keyInput.value.trim();
    if (optional && !trimmed) delete s.apiKeys[providerId];
    else s.apiKeys[providerId] = trimmed;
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
    if (state.view === 'settings') hooks.renderSettings();
  });
  return el(
    'div',
    { class: 'form-row' },
    el('label', { for: keyInput.id }, optional ? t('settings.apiKeyOptional') : t('settings.apiKey')),
    signIn,
    el('div', { class: 'form-inline' }, keyInput, toggle),
    s.apiKeysDecryptFailed ? undecryptableKeysNotice() : null,
    optional
      ? el('div', { class: 'hint' }, t('settings.localKeyHint'))
      : el('div', { class: 'hint' },
          t('settings.keyStoredProvider'),
          externalLink(provider.keyURL)
        ),
    // NovelAI keys aren't on a "keys" page: the token lives in account settings
    ...(providerId === 'novelai' ? [el('div', { class: 'hint' }, t('settings.novelaiKeyNote'))] : [])
  );
}

/**
 * Server URL row for the `local` provider: text input plus quick-fill buttons
 * for common local inference servers (Ollama, LM Studio, llama.cpp, vLLM).
 * Always visible in Settings → API (no Advanced mode needed).
 */
export function localServerRow(s, { onInput, onSelectPreset } = {}) {
  const defaultURL = PROVIDERS.local.baseURL;
  const id = fieldId();
  const urlInput = el('input', {
    type: 'text',
    id,
    value: s.baseURLs?.local || defaultURL,
    placeholder: defaultURL,
    spellcheck: 'false',
  });
  const normalize = (u) => (u || defaultURL).trim().replace(/\/+$/, '');
  const presetButtons = LOCAL_SERVER_PRESETS.map((preset) => {
    const btn = el(
      'button',
      {
        type: 'button',
        class: 'btn btn-small server-preset-btn',
        title: preset.baseURL,
        onclick: () => {
          urlInput.value = preset.baseURL;
          s.baseURLs = s.baseURLs ?? {};
          s.baseURLs.local = preset.baseURL;
          scheduleSettingsSave();
          syncPresetHighlight();
          onSelectPreset?.(preset);
        },
      },
      preset.label
    );
    return { preset, btn };
  });
  const syncPresetHighlight = () => {
    const activeURL = normalize(urlInput.value);
    for (const { preset, btn } of presetButtons) {
      btn.classList.toggle('active', normalize(preset.baseURL) === activeURL);
    }
  };
  urlInput.addEventListener('input', () => {
    s.baseURLs = s.baseURLs ?? {};
    const trimmed = urlInput.value.trim();
    if (trimmed) s.baseURLs.local = trimmed;
    else delete s.baseURLs.local;
    scheduleSettingsSave();
    syncPresetHighlight();
    onInput?.();
  });
  syncPresetHighlight();
  return el(
    'div',
    { class: 'form-row' },
    el('label', { for: id }, t('settings.serverURL')),
    urlInput,
    el('div', { class: 'server-presets' }, ...presetButtons.map((p) => p.btn)),
    el('div', { class: 'hint' }, t('settings.localServerHint'))
  );
}

/**
 * Shown under the key field when the stored key blob could not be decrypted
 * (data folder copied from another machine, keychain access denied). The
 * Rust side then refuses to overwrite the blob, so every key typed is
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

/**
 * Where the program of the command-line agent `id` was found, or how to get it. Returns the line
 * at once, saying that the app is looking; it is filled in once the Rust side has looked.
 */
export function agentStatusLine(id) {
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
        externalLink(agent.homeURL)
      );
    })
    .catch((err) => {
      line.textContent = err.message;
      line.style.color = 'var(--danger)';
    });
  return line;
}
