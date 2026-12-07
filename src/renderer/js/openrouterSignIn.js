// The "Sign in with <provider>" control shown next to an API-key field for
// providers that offer a browser sign-in (PROVIDERS[id].authURL). The main
// process runs the flow; this is the button, its waiting state, and Cancel.

import { el, toast } from './util.js';
import { PROVIDERS } from '../../shared/providers.js';
import { t } from '../../shared/i18n.js';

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
  const setWaiting = (waiting) => {
    button.disabled = waiting;
    button.textContent = waiting ? t('settings.signInWaiting') : t('settings.signInWith', label);
    cancel.style.display = waiting ? '' : 'none';
  };

  button.addEventListener('click', async () => {
    setWaiting(true);
    try {
      const key = await window.tavern.openrouter.signIn();
      setWaiting(false);
      toast(t('settings.signedIn', label), 'ok');
      await onKey(key);
    } catch (err) {
      setWaiting(false);
      // Cancelling (here, or by starting another sign-in) needs no report
      if (err.message !== t('errors.signInCancelled')) toast(err.message, 'error');
    }
  });
  cancel.addEventListener('click', () => window.tavern.openrouter.cancelSignIn());

  return el(
    'div',
    { class: 'sign-in-control' },
    el('div', { class: 'form-inline' }, button, cancel),
    el('div', { class: 'hint' }, t('settings.signInHint', label))
  );
}
