// Small DOM + misc helpers shared across views.

import { t, currentLocale } from '../../shared/i18n.js';

export const IS_MAC = navigator.platform.includes('Mac');

export function el(tag, attrs = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(attrs)) {
    if (key === 'class') node.className = value;
    else if (key === 'dataset') Object.assign(node.dataset, value);
    else if (key.startsWith('on') && typeof value === 'function') {
      node.addEventListener(key.slice(2).toLowerCase(), value);
    } else if (key === 'style' && typeof value === 'object') {
      Object.assign(node.style, value);
    } else if (value !== null && value !== undefined && value !== false) {
      node.setAttribute(key, value === true ? '' : value);
    }
  }
  for (const child of children.flat()) {
    if (child === null || child === undefined || child === false) continue;
    node.append(child instanceof Node ? child : document.createTextNode(String(child)));
  }
  return node;
}

/**
 * The UI scale is a CSS zoom on <body>. Pointer positions, getBoundingClientRect
 * and window.innerWidth/innerHeight are in viewport pixels, but a length set on
 * anything inside the body is multiplied by the zoom — divide by this before
 * turning a viewport measurement into a style value.
 */
export function uiZoom() {
  return Number(document.body.style.zoom) || 1;
}

export function clear(node) {
  while (node.firstChild) node.removeChild(node.firstChild);
  return node;
}

export function escapeHtml(text) {
  return text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
}

/**
 * Trailing-edge debounce. The returned function carries flush(), which runs a
 * pending call right away (and is a no-op when nothing is pending) — for
 * saves that must not be lost when the view or the window goes away.
 */
export function debounce(fn, ms) {
  let timer = null;
  let pendingArgs = null;
  const run = () => {
    const args = pendingArgs;
    timer = null;
    pendingArgs = null;
    return fn(...args);
  };
  const debounced = (...args) => {
    clearTimeout(timer);
    pendingArgs = args;
    timer = setTimeout(run, ms);
  };
  debounced.flush = () => {
    if (timer === null) return undefined;
    clearTimeout(timer);
    return run();
  };
  // Drop a pending call without running it; true when there was one
  debounced.cancel = () => {
    if (timer === null) return false;
    clearTimeout(timer);
    timer = null;
    pendingArgs = null;
    return true;
  };
  return debounced;
}

export function uuid() {
  return crypto.randomUUID();
}

export function nowISO() {
  return new Date().toISOString();
}

// One formatter per locale — Intl constructors are expensive per call
let rtfCache = { locale: null, rtf: null };

export function relativeDate(iso) {
  const date = new Date(iso);
  if (isNaN(date)) return '';
  const diff = Date.now() - date.getTime();
  const mins = Math.floor(diff / 60000);
  if (mins < 1) return t('dates.now');
  if (rtfCache.locale !== currentLocale()) {
    rtfCache = {
      locale: currentLocale(),
      rtf: new Intl.RelativeTimeFormat(currentLocale(), { numeric: 'always', style: 'narrow' }),
    };
  }
  if (mins < 60) return rtfCache.rtf.format(-mins, 'minute');
  const hours = Math.floor(mins / 60);
  if (hours < 24) return rtfCache.rtf.format(-hours, 'hour');
  const days = Math.floor(hours / 24);
  if (days < 7) return rtfCache.rtf.format(-days, 'day');
  return date.toLocaleDateString(currentLocale());
}

// toLocaleTimeString builds a fresh Intl formatter per call — measurable when
// a long chat renders one timestamp per message (relativeDate caches likewise)
let timeFmtCache = null;

export function formatTime(iso) {
  const date = new Date(iso);
  if (isNaN(date)) return '';
  if (timeFmtCache?.locale !== currentLocale()) {
    timeFmtCache = {
      locale: currentLocale(),
      fmt: new Intl.DateTimeFormat(currentLocale(), { hour: 'numeric', minute: '2-digit' }),
    };
  }
  return timeFmtCache.fmt.format(date);
}

/** Replace {{char}} / {{user}} template variables (SillyTavern convention). */
export function replaceTemplateVars(text, charName, userName) {
  if (!text) return '';
  // Function replacers: as replacement *strings* the names would have `$$`,
  // `$&` and friends interpreted ("A$$AP" would come out as "A$AP")
  const char = () => charName;
  const user = () => userName;
  return text
    .replace(/\{\{char\}\}/gi, char)
    .replace(/\{\{user\}\}/gi, user)
    .replace(/<BOT>/g, char)
    .replace(/<USER>/g, user);
}

// CJK codepoints (Han, kana, Hangul, full-width forms, plane-2 ideographs).
// These tokenize at roughly one token per character, unlike Latin-ish text at
// ~4 characters per token — a single chars/4 heuristic underestimates CJK
// chats ~4x, which matters because this estimate drives context-window
// trimming in promptBuilder, not just the UI counters.
const CJK_RE =
  // Hangul Jamo & syllables, CJK radicals/kana/Han/Yi, compat ideographs & forms,
  // full-width forms, plane-2 Han
  /[\u1100-\u11FF\u2E80-\uA4CF\uAC00-\uD7A3\uF900-\uFAFF\uFE30-\uFE4F\uFF00-\uFFEF\u{20000}-\u{2FA1F}]/gu;

/** Flatten markdown to plain text for one-line previews and title fallbacks. */
export function stripMarkdown(text) {
  return (text ?? '')
    .replace(/```[\s\S]*?```/g, ' [code] ')
    .replace(/`([^`]*)`/g, '$1')
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/^[#>\s]+|[*_~]+/gm, '')
    .replace(/\s+/g, ' ')
    .trim();
}

/** "$1.25 in · $5.00 out /M" (localized), "free", or null when pricing is unknown. */
export function formatModelPricing(pricing) {
  if (!pricing) return null;
  if (!pricing.inPerM && !pricing.outPerM) return t('pricing.free');
  const fmt = (v) => (v >= 1 ? `$${v.toFixed(2)}` : `$${v.toPrecision(2)}`);
  return t('pricing.perMillion', { in: fmt(pricing.inPerM), out: fmt(pricing.outPerM) });
}

/** "$0.0031" below a cent, "$1.24" above. */
export function formatUSD(usd) {
  return usd >= 0.1 ? `$${usd.toFixed(2)}` : `$${usd.toPrecision(2)}`;
}

/** Rough token estimate: CJK chars count as 1 token, everything else as 1/4. */
export function estimateTokens(text) {
  const s = text ?? '';
  const cjk = (s.match(CJK_RE) ?? []).length;
  return Math.ceil(cjk + (s.length - cjk) / 4);
}

let toastTimer = null;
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
 * Modal helper: returns the overlay element; close via overlay.close().
 * dismissOnOverlay: false keeps a click outside the box from closing it —
 * for editors holding a multi-field draft. Escape and explicit close still work.
 * confirmClose: () => boolean | Promise<boolean>, asked before Escape or an
 * outside click closes the dialog (false keeps it open) — for editors whose
 * draft would otherwise vanish on one stray key. overlay.close() never asks.
 */
export function modal(contentNode, { width = 520, onClose, dismissOnOverlay = true, confirmClose } = {}) {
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
    if (dismissOnOverlay && e.target === overlay) requestClose();
  });
  document.addEventListener('keydown', keyHandler);
  document.body.append(overlay);
  modalStack.push(overlay);
  if (!box.contains(document.activeElement)) box.focus();
  overlay.close = close;
  return overlay;
}

/**
 * Make a clickable non-button element keyboard operable: focusable, exposed
 * as a button, Enter/Space trigger its click, and Shift+F10 / the ContextMenu
 * key open its context menu (when it has one) anchored at the element.
 */
export function keyboardClickable(node, { onContextMenu } = {}) {
  node.setAttribute('tabindex', '0');
  node.setAttribute('role', 'button');
  node.addEventListener('keydown', (e) => {
    if (e.target !== node) return; // inner buttons handle their own keys
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      node.click();
    } else if (onContextMenu && (e.key === 'ContextMenu' || (e.key === 'F10' && e.shiftKey))) {
      e.preventDefault();
      const r = node.getBoundingClientRect();
      onContextMenu({ x: r.left + Math.min(40, r.width / 2), y: r.top + r.height / 2 });
    }
  });
  return node;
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
