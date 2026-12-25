// What the window itself does around the page: the strip at the top that
// moves the window, and which right-click gets which menu. Loaded by
// index.html next to bridge.js; needs nothing from the app's modules.

const { invoke } = window.__TAURI__.core;

// --- The title strip ---------------------------------------------------------
// The window has no title bar of its own on macOS (`titleBarStyle: "Overlay"`):
// the top of the page is where it is held to be moved (styles.css #titlebar
// marks the strip; it lets clicks through to what lies under it). Windows and
// Linux have native title bars above the webview, so dragging here is macOS-only.

const IS_MAC = /\bMac/i.test(navigator.platform ?? '');
const TITLE_STRIP_HEIGHT = 38; // styles.css #titlebar
const CLICKABLE =
  'button, a, input, textarea, select, summary, label, [role="button"], [role="menuitem"], [contenteditable], .meta-link, .modal-overlay, .ctx-menu, #sidebar-resizer, #input-resizer';

function inTitleStrip(event) {
  if (!IS_MAC || event.defaultPrevented || event.button !== 0 || event.clientY >= TITLE_STRIP_HEIGHT) return false;
  if (event.target.closest?.(CLICKABLE)) return false;
  const scrolledSettings = event.target.closest?.('.settings-content');
  if (scrolledSettings && scrolledSettings.scrollTop > 0) return false;
  return true;
}

document.addEventListener('mousedown', (event) => {
  if (!inTitleStrip(event)) return;
  // Two presses in a row are a double click: zoom, as a title bar does
  if (event.detail === 2) invoke('plugin:window|internal_toggle_maximize').catch(() => {});
  else invoke('plugin:window|start_dragging').catch(() => {});
});

// --- Right-click ---------------------------------------------------------------
// Text fields and selected text keep the webview's own menu (the system's
// clipboard, spelling and look-up items). A link gets Copy Link, from the
// Rust side (commands/app.rs context_menu_link). Everywhere else there is no
// menu. A view with a menu of its own (a sidebar row) has called
// preventDefault() by the time the event is here.

document.addEventListener('contextmenu', (event) => {
  if (event.defaultPrevented) return;
  const target = event.target;
  if (target.closest?.('input, textarea, [contenteditable]')) return;
  const link = target.closest?.('a[href]');
  if (link) {
    event.preventDefault();
    const rawHref = link.getAttribute('href') ?? '';
    if (/^https?:\/\//i.test(rawHref)) invoke('context_menu_link', { url: link.href }).catch(() => {});
    return;
  }
  if (String(window.getSelection?.() ?? '').trim()) return;
  event.preventDefault();
});
