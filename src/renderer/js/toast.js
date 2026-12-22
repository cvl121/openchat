// The toast: one short message at the edge of the window that goes away by
// itself. For what the user should know but need not answer; a question is a
// dialog (dialogs.js).

import { el } from './util.js';

let toastTimer = null;
/**
 * Show a short message at the edge of the window; a new one replaces the one
 * showing. `kind` is 'info' (the default), 'ok' or 'error' and picks the
 * colour (`.toast-<kind>` in styles.css). It goes away by itself after 3.2
 * seconds, an error after longer, and at once on a click. An error is
 * announced to a screen reader immediately, anything else when it is idle.
 */
export function toast(message, kind = 'info') {
  let node = document.getElementById('toast');
  if (!node) {
    node = el('div', { id: 'toast', role: 'status' });
    // A click puts it away early (a long error stays up for a while)
    node.addEventListener('click', () => node.classList.remove('visible'));
    document.body.append(node);
  }
  // Set the politeness before the text changes so the announcement uses it
  node.setAttribute('aria-live', kind === 'error' ? 'assertive' : 'polite');
  node.textContent = message;
  node.className = `toast-${kind} visible`;
  clearTimeout(toastTimer);
  // An error is read, not glanced at, and a provider's can run to a
  // paragraph: it stays in proportion to its length, up to 12 seconds
  const text = String(message ?? '');
  const duration = kind === 'error' ? Math.min(12000, 3200 + text.length * 40) : 3200;
  toastTimer = setTimeout(() => node.classList.remove('visible'), duration);
}
