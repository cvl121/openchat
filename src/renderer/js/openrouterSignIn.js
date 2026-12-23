// The "Sign in with OpenRouter" control shown next to an API-key field, in
// Settings → API and in the first-run setup. The Rust side runs the browser
// sign-in (src-tauri/crates/auth) and resolves to the key OpenRouter issues;
// this is the button, its waiting state, and Cancel.
//
// OpenRouter is the only provider with a sign-in, and the only one that may
// have one (see AGENTS.md on accounts with Anthropic and OpenAI). The control
// is offered for a provider whose table entry has an `authURL`, and it always
// starts OpenRouter's flow.

import { el } from './util.js';
import { toast } from './toast.js';
import { PROVIDERS } from '../../shared/providers.js';
import { t } from '../../shared/i18n.js';

// Shared across re-renders so navigating away from Settings → API and back
// while a browser sign-in is in flight still reflects the waiting state and
// exposes Cancel.
const waitingProviders = new Set();
const subscribers = new Set();
const notifyWaiting = () => {
  for (const fn of subscribers) fn();
};

/**
 * Returns the control for `providerId`, or null when the provider has no
 * browser sign-in. `onKey(key)` runs once a key comes back.
 */
export function signInControl(providerId, onKey) {
  const provider = PROVIDERS[providerId];
  if (!provider?.authURL) return null;

  const label = { label: provider.label };
  const button = el('button', { class: 'btn btn-primary', type: 'button' }, t('settings.signInWith', label));
  const cancel = el('button', { class: 'btn', type: 'button', style: { display: 'none' } }, t('common.cancel'));
  const sync = () => {
    if (!button.isConnected && subscribers.has(sync)) {
      subscribers.delete(sync);
      return;
    }
    const waiting = waitingProviders.has(providerId);
    button.disabled = waiting;
    button.textContent = waiting ? t('settings.signInWaiting') : t('settings.signInWith', label);
    cancel.style.display = waiting ? '' : 'none';
  };
  const root = el(
    'div',
    { class: 'sign-in-control' },
    el('div', { class: 'form-inline' }, button, cancel),
    el('div', { class: 'hint' }, t('settings.signInHint', label))
  );
  // The state as it is now (a sign-in may already be under way), then every
  // change. In that order: not yet subscribed, `sync` does not take the
  // control for one that has left the page.
  sync();
  subscribers.add(sync);

  button.addEventListener('click', async () => {
    waitingProviders.add(providerId);
    notifyWaiting();
    try {
      const key = await window.tavern.openrouter.signIn();
      waitingProviders.delete(providerId);
      notifyWaiting();
      toast(t('settings.signedIn', label), 'ok');
      await onKey(key);
    } catch (err) {
      waitingProviders.delete(providerId);
      notifyWaiting();
      // Cancelling (here, or by starting another sign-in) needs no report
      if (err.message !== t('errors.signInCancelled')) toast(err.message, 'error');
    }
  });
  cancel.addEventListener('click', () => window.tavern.openrouter.cancelSignIn());

  return root;
}
