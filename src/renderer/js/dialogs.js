// Modal dialogs: `modal` shows any content as a dialog (overlay, focus trap,
// Escape, a stack so that a dialog can open another), and three ready-made
// ones are built on it: `promptDialog` asks for a line of text,
// `confirmDialog` asks yes or no, and `confirmDiscard` guards an editor's
// unsaved text. `isModalOpen` is what the page's shortcuts ask before acting.
//
// The dialogs of the views (search, history, the model switcher, …) build
// their content themselves and hand it to `modal`.

import { el } from './util.js';
import { t } from '../../shared/i18n.js';

const FOCUSABLE = 'a[href], button:not([disabled]), textarea:not([disabled]), input:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex="-1"])';

// Open modals, bottom → top. Escape and the Tab trap act only on the topmost
// one, so a confirm dialog over an editor doesn't close both at once.
const modalStack = [];
function topModal() {
  // Callers may drop an overlay via overlay.remove() instead of close()
  while (modalStack.length && !document.contains(modalStack[modalStack.length - 1])) modalStack.pop();
  return modalStack[modalStack.length - 1];
}

/** Whether any modal dialog is open (global shortcuts stand down while one is). */
export function isModalOpen() {
  return !!topModal();
}

let modalTitleSeq = 0;

/**
 * Show `contentNode` as a modal dialog. Returns the overlay element; close
 * the dialog with `overlay.close()`. Escape and a click outside the box close
 * it too. While it is open, Tab stays inside it and the page's shortcuts stand
 * down (`isModalOpen`); when it closes, focus goes back to where it was.
 * The dialog is named, for a screen reader, after the first `h2` or
 * `.confirm-message` in its content.
 *
 * Options:
 *   - `width`: the box's greatest width in CSS pixels
 *   - `onClose`: called once, whichever way the dialog closed
 *   - `confirmClose`: `() => boolean | Promise<boolean>`, asked before Escape
 *     or an outside click closes the dialog (false keeps it open), for editors
 *     whose draft would otherwise vanish on one stray key. `overlay.close()`
 *     never asks.
 */
export function modal(contentNode, { width = 520, onClose, confirmClose } = {}) {
  const overlay = el('div', { class: 'modal-overlay' });
  const box = el(
    'div',
    { class: 'modal-box', role: 'dialog', 'aria-modal': 'true', tabindex: '-1', style: { maxWidth: `${width}px` } },
    contentNode
  );
  // Name the dialog after its heading (or, for confirm/prompt, its message)
  const title = contentNode.querySelector?.('h2, .confirm-message');
  if (title) {
    if (!title.id) title.id = `modal-title-${++modalTitleSeq}`;
    box.setAttribute('aria-labelledby', title.id);
  }
  overlay.append(box);
  const prevFocus = document.activeElement;
  let closed = false;
  const close = () => {
    if (closed) return;
    closed = true;
    overlay.remove();
    const i = modalStack.indexOf(overlay);
    if (i !== -1) modalStack.splice(i, 1);
    document.removeEventListener('keydown', keyHandler);
    if (prevFocus instanceof HTMLElement && document.contains(prevFocus)) prevFocus.focus();
    onClose?.();
  };
  let asking = false;
  const requestClose = async () => {
    if (!confirmClose) return close();
    if (asking) return; // the question is already on screen
    asking = true;
    try {
      if (await confirmClose()) close();
    } finally {
      asking = false;
    }
  };
  const keyHandler = (e) => {
    if (topModal() !== overlay) return;
    if (e.key === 'Escape') {
      // Escape during an IME composition dismisses the candidate window,
      // not the dialog
      if (e.isComposing || e.keyCode === 229) return;
      e.stopPropagation();
      requestClose();
      return;
    }
    // Keep Tab focus inside the dialog
    if (e.key !== 'Tab' || !document.contains(box)) return;
    const focusables = [...box.querySelectorAll(FOCUSABLE)].filter((node) =>
      typeof node.checkVisibility === 'function' ? node.checkVisibility() : node.offsetParent !== null
    );
    if (!focusables.length) {
      e.preventDefault();
      box.focus();
      return;
    }
    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    if (!box.contains(document.activeElement) || document.activeElement === box) {
      e.preventDefault();
      (e.shiftKey ? last : first).focus();
    } else if (e.shiftKey && document.activeElement === first) {
      e.preventDefault();
      last.focus();
    } else if (!e.shiftKey && document.activeElement === last) {
      e.preventDefault();
      first.focus();
    }
  };
  overlay.addEventListener('mousedown', (e) => {
    if (e.target === overlay) requestClose();
  });
  document.addEventListener('keydown', keyHandler);
  document.body.append(overlay);
  modalStack.push(overlay);
  if (!box.contains(document.activeElement)) box.focus();
  overlay.close = close;
  return overlay;
}

/** Single-line text prompt. Resolves to the entered string, or null on cancel. */
export function promptDialog(message, { value = '', confirmLabel = null, placeholder = '' } = {}) {
  return new Promise((resolve) => {
    const input = el('input', { type: 'text', value, placeholder });
    const content = el(
      'div',
      {},
      el('p', { class: 'confirm-message' }, message),
      input,
      el(
        'div',
        { class: 'modal-actions' },
        el('button', { class: 'btn', onclick: () => done(null) }, t('common.cancel')),
        el('button', { class: 'btn btn-primary', onclick: () => done(input.value) }, confirmLabel ?? t('common.save'))
      )
    );
    const overlay = modal(content, { width: 420, onClose: () => resolve(null) });
    input.addEventListener('keydown', (e) => {
      // Enter that commits an IME composition is not a submit
      if (e.key === 'Enter' && !e.isComposing && e.keyCode !== 229) done(input.value);
    });
    input.focus();
    input.select();
    function done(result) {
      resolve(result);
      overlay.close();
    }
  });
}

/**
 * Ask a yes-or-no question. Resolves to true when the user confirms, false
 * when they cancel or close the dialog.
 *
 * The defaults are those of a deletion: the confirming button reads "Delete",
 * is red, and focus starts on Cancel. A question that destroys nothing passes
 * `danger: false` (an ordinary primary button, which then has the focus) and
 * its own `confirmLabel`.
 */
export function confirmDialog(message, { confirmLabel = null, cancelLabel = null, danger = true } = {}) {
  return new Promise((resolve) => {
    const cancelBtn = el('button', { class: 'btn', onclick: () => done(false) }, cancelLabel ?? t('common.cancel'));
    const confirmBtn = el(
      'button',
      { class: danger ? 'btn btn-danger' : 'btn btn-primary', onclick: () => done(true) },
      confirmLabel ?? t('common.delete')
    );
    const content = el(
      'div',
      {},
      el('p', { class: 'confirm-message' }, message),
      el('div', { class: 'modal-actions' }, cancelBtn, confirmBtn)
    );
    const overlay = modal(content, { width: 400, onClose: () => resolve(false) });
    // Start on a button so Enter answers the question: the safe one when the
    // action is destructive, the confirming one otherwise
    (danger ? cancelBtn : confirmBtn).focus();
    // The Enter that opened the dialog may still be held down; its
    // auto-repeat must not answer the question
    content.addEventListener('keydown', (e) => {
      if (e.repeat && (e.key === 'Enter' || e.key === ' ')) e.preventDefault();
    });
    function done(result) {
      resolve(result); // a later resolve(false) from onClose is a no-op
      overlay.close();
    }
  });
}

/**
 * confirmClose handler for editor modals: lets a clean editor close at once
 * and asks before a dirty one drops its draft.
 */
export function confirmDiscard(isDirty) {
  return () =>
    !isDirty() ||
    confirmDialog(t('common.discardChangesConfirm'), {
      confirmLabel: t('common.discard'),
      cancelLabel: t('common.keepEditing'),
    });
}
