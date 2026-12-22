// The basics every part of the page builds on, none of which knows about
// conversations or settings: creating elements (`el`, `clear`, `escapeHtml`),
// the UI zoom (`uiZoom`), making an element work from the keyboard
// (`keyboardClickable`, `activateOnEnter`), the platform (`IS_MAC`, `MOD`),
// and three helpers with no DOM in them (`debounce`, `uuid`, `nowISO`).
//
// Its neighbours hold what is built on these: dialogs.js (modal dialogs),
// toast.js, format.js (dates, prices, titles as text) and tokens.js (the
// token estimate).
//
// `navigator` is read when the module loads; nothing else touches the DOM
// until a function is called, which is what lets tests/util.test.js load it.

/** Whether the app runs on macOS. */
export const IS_MAC = navigator.platform.includes('Mac');

/** The modifier key as a shortcut hint shows it: `${MOD}N` reads "⌘N" on macOS and "Ctrl+N" elsewhere. */
export const MOD = IS_MAC ? '⌘' : 'Ctrl+';

/**
 * Create an element: `el('button', { class: 'btn', onclick: save }, icon('plus'), 'Save')`.
 * Every view builds its DOM with this; there is no template language.
 *
 * `attrs`, by key:
 *   - `class`: the class attribute, as one string
 *   - `dataset`: an object copied onto `node.dataset`
 *   - `style`: an object copied onto `node.style` (a string is set as the attribute)
 *   - `on…` with a function value: an event listener (`onclick` listens for `click`)
 *   - anything else is set as an attribute. `true` sets it empty (`disabled: true`);
 *     `false`, `null` and `undefined` leave it out, so a condition can be written inline.
 *
 * `children` may be nodes, strings or numbers (added as text, never parsed as
 * HTML) and arrays of them, nested one level. `null`, `undefined` and `false`
 * are skipped, so `cond ? el(…) : null` works in a child list too.
 *
 * @param {string} tag
 * @param {object} [attrs]
 * @param {...(Node|string|number|null|undefined|false|Array)} children
 * @returns {HTMLElement}
 */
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

/** Remove every child of `node`. Returns `node`. */
export function clear(node) {
  while (node.firstChild) node.removeChild(node.firstChild);
  return node;
}

/**
 * Escape text for use as HTML element content: `&`, `<` and `>`. Quotes are
 * left alone, so the result is NOT safe inside an attribute value (markdown.js
 * has `attrEscape` for that).
 */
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

/** A new random id (for a request to the model). */
export function uuid() {
  return crypto.randomUUID();
}

/** The time now as a message's `send_date` has it: 2026-08-11T08:30:00.000Z. */
export function nowISO() {
  return new Date().toISOString();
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

/**
 * A `keydown` handler that calls `fn` on Enter or Space, for a focusable row
 * that sets its own role and may be activated by more than a click on itself
 * (the History rows, the model switcher's options). Keys pressed on a button
 * inside the row are left to that button. Where the element simply is a
 * button, `keyboardClickable` does the whole job.
 */
export function activateOnEnter(fn) {
  return (e) => {
    if (e.target !== e.currentTarget) return; // buttons inside the row handle their own keys
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      fn();
    }
  };
}
