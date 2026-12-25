// The sidebar: the search field, the conversation list (pinned first, the
// rest grouped by date, each row with its context menu), the Settings button
// at the bottom, and the button that hides and shows the whole panel.
//
// The list is painted from `state.conversations`; this module never loads or
// changes a conversation itself. Opening, renaming, exporting and deleting
// are done by the chat view, through the functions app.js lends (`hooks`).

/** @typedef {import('../model.js').ConversationListEntry} ConversationListEntry */

import { el, clear, keyboardClickable, uiZoom, IS_MAC, MOD } from '../util.js';
import { relativeDate, conversationTitle } from '../format.js';
import { confirmDialog, promptDialog } from '../dialogs.js';
import { toast } from '../toast.js';
import { state, scheduleSettingsSave } from '../state.js';
import { runFor } from '../runs.js';
import { isUnread } from '../unread.js';
import { streamingDots } from '../components.js';
import { icon } from '../icons.js';
import { t } from '../../../shared/i18n.js';
import { foldText } from '../../../shared/text.js';

/**
 * What app.js lends the sidebar (set by `initSidebar`, before anything here
 * is painted):
 *   openConversation(file), newChat()
 *   renameConversation(file, title), deleteConversation(file)
 *   exportConversation(file, format, doneKey)  format: 'markdown' | 'jsonl'; doneKey: the toast's locale key
 *   navigate(view)                             show 'chat' or 'settings'
 *   globalSearch(query)                        open the search dialog on every conversation
 */
let hooks = {};

/**
 * Called once at startup, after the settings are loaded: builds the sidebar's
 * fixed parts, paints the list, and makes the panel's edge draggable.
 */
export function initSidebar(lent) {
  hooks = lent;
  renderCollapseControls();
  renderSearch();
  renderNav();
  renderSidebar();

  // A file dropped on the sidebar does nothing (attachments are dropped on
  // the chat view); without this the window would try to open it
  const sidebar = document.getElementById('sidebar');
  sidebar.addEventListener('dragover', (e) => e.preventDefault());
  sidebar.addEventListener('drop', (e) => e.preventDefault());

  // Sidebar resize. (The chat input's resizer in views/chat.js follows the
  // same steps but is not the same rule: this one also ends the drag when the
  // window loses focus, and suspends the toggle's easing meanwhile.)
  const resizer = document.getElementById('sidebar-resizer');
  resizer.addEventListener('mousedown', (e) => {
    e.preventDefault();
    // The toggle button rides the sidebar's right edge; suspend its easing
    // so it tracks the drag 1:1
    document.body.classList.add('sidebar-resizing');
    const move = (ev) => {
      // The pointer is in viewport pixels; the width applies inside the zoomed body
      const zoom = uiZoom();
      const maxWidth = Math.max(200, Math.min(480, Math.floor((window.innerWidth / zoom) * 0.45)));
      const width = Math.round(Math.min(maxWidth, Math.max(200, ev.clientX / zoom)));
      document.documentElement.style.setProperty('--sidebar-width', `${width}px`);
      state.settings.sidebarWidth = width;
    };
    const up = () => {
      document.removeEventListener('mousemove', move);
      document.removeEventListener('mouseup', up);
      window.removeEventListener('blur', up);
      document.body.classList.remove('sidebar-resizing');
      scheduleSettingsSave();
    };
    document.addEventListener('mousemove', move);
    document.addEventListener('mouseup', up);
    window.addEventListener('blur', up);
  });
}

// Collapsible sidebar: a single toggle riding the panel's right edge; when
// the panel slides out it docks at the window's top-left (persisted in
// settings). CSS positions it per platform — macOS docks it beside the
// traffic lights, other OSes get the free corner.
const SHORTCUT_HINT = `${MOD}\\`;

function renderCollapseControls() {
  document.body.classList.toggle('platform-mac', IS_MAC);
  const btn = el('button', { id: 'sidebar-toggle', class: 'btn-icon', onclick: toggleSidebar }, icon('sidebar', 18));
  document.body.append(btn);
  applySidebarCollapsed();
}

/** Hide the sidebar, or show it again; the choice is saved (settings.sidebarCollapsed). */
export function toggleSidebar() {
  state.settings.sidebarCollapsed = !state.settings.sidebarCollapsed;
  scheduleSettingsSave();
  applySidebarCollapsed();
}

function applySidebarCollapsed() {
  const collapsed = !!state.settings?.sidebarCollapsed;
  document.getElementById('app').classList.toggle('sidebar-collapsed', collapsed);
  const sidebar = document.getElementById('sidebar');
  const btn = document.getElementById('sidebar-toggle');
  if (sidebar) {
    if (collapsed && sidebar.contains(document.activeElement)) btn?.focus();
    sidebar.inert = collapsed;
  }
  const label = t(collapsed ? 'sidebar.showSidebar' : 'sidebar.hideSidebar', { hint: SHORTCUT_HINT });
  btn.title = label;
  btn.setAttribute('aria-label', label);
  btn.setAttribute('aria-expanded', String(!collapsed));
}

let searchQuery = '';

function renderSearch() {
  const host = document.getElementById('sidebar-search');
  clear(host);
  const searchLabel = t('sidebar.searchConversations');
  const input = el('input', {
    type: 'text',
    placeholder: searchLabel,
    'aria-label': searchLabel,
    value: searchQuery,
  });
  input.addEventListener('input', () => {
    searchQuery = input.value;
    renderConversationList();
  });
  input.addEventListener('keydown', (e) => {
    // Enter that commits an IME composition is not a search
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === 'Enter' && searchQuery.trim()) {
      hooks.globalSearch(searchQuery.trim());
    }
  });
  host.append(input);
}

/**
 * Repaint the sidebar from `state`: the conversation list (which one is
 * selected, generating, unread, pinned), the Settings button, and every label
 * in the current language. Cheap enough to call after any change to the list,
 * to `state.view` or to a run; what the user typed in the search field stays.
 */
export function renderSidebar() {
  // Keep the search placeholder in sync when the locale changes
  const search = document.querySelector('#sidebar-search input');
  if (search) {
    const searchLabel = t('sidebar.searchConversations');
    search.placeholder = searchLabel;
    search.setAttribute('aria-label', searchLabel);
  }
  renderConversationList();
  renderNav();
  applySidebarCollapsed(); // toggle label follows the current locale/state
}

// --- Conversation list --------------------------------------------------------

/** Sidebar bucket for a conversation's last-activity time. */
function dateGroupLabel(mtime) {
  const now = new Date();
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  if (mtime >= startOfToday) return t('dates.today');
  if (mtime >= startOfToday - 86400e3) return t('dates.yesterday');
  if (mtime >= startOfToday - 7 * 86400e3) return t('dates.previous7Days');
  return t('dates.older');
}

function togglePinConversation(file) {
  const pins = state.settings.pinnedConversations ?? [];
  state.settings.pinnedConversations = pins.includes(file)
    ? pins.filter((f) => f !== file)
    : [...pins, file];
  scheduleSettingsSave();
  renderSidebar();
}

/**
 * Right-aligned row indicator: animated dots while a response streams,
 * an accent dot for a finished reply not yet opened. Rendered only at run
 * start/finish — the pulse itself is pure CSS, so streaming costs no
 * sidebar re-renders.
 */
function rowIndicator({ processing, unread }) {
  if (processing) return el('span', { class: 'conv-indicator' }, streamingDots());
  if (unread) return el('span', { class: 'conv-indicator unread-dot' });
  return null;
}

function renderConversationList() {
  const host = document.getElementById('sidebar-list');
  clear(host);

  host.append(
    el(
      'button',
      { class: 'new-chat-btn', onclick: () => hooks.newChat() },
      icon('plus'),
      el('span', {}, t('sidebar.newChat'))
    )
  );

  const q = foldText(searchQuery.trim());
  let convos = state.conversations;
  if (q) {
    convos = convos.filter(
      (c) =>
        foldText(conversationTitle(c)).includes(q) ||
        foldText(c.preview ?? '').includes(q)
    );
  }
  if (!convos.length) {
    host.append(
      el('div', { class: 'sidebar-section-title' }, t('sidebar.conversations')),
      el(
        'div',
        { style: { padding: '14px 8px', color: 'var(--text-dim)', fontSize: '12px' } },
        q ? t('common.noMatches') : t('sidebar.noConversationsYet')
      )
    );
    return;
  }

  const pins = new Set(state.settings?.pinnedConversations ?? []);
  const pinnedConvos = convos.filter((c) => pins.has(c.file));
  const rest = convos.filter((c) => !pins.has(c.file));
  if (pinnedConvos.length) {
    host.append(el('div', { class: 'sidebar-section-title' }, t('sidebar.pinned')));
    for (const convo of pinnedConvos) host.append(conversationRow(convo, true));
  }
  // Already mtime-sorted, so group titles appear as the bucket changes
  let lastGroup = null;
  for (const convo of rest) {
    const group = dateGroupLabel(convo.mtime);
    if (group !== lastGroup) {
      host.append(el('div', { class: 'sidebar-section-title' }, group));
      lastGroup = group;
    }
    host.append(conversationRow(convo, false));
  }
}

function conversationRow(convo, isPinned) {
  const selected = state.currentChat?.file === convo.file && state.view === 'chat';
  const row = el(
    'div',
    {
      class: `conv-row${selected ? ' selected' : ''}`,
      // One line per conversation: the date heading above places it in time,
      // and the exact age and size are a hover away
      title: `${relativeDate(convo.mtime)} · ${t('common.nMessages', { count: convo.messageCount })}`,
      onclick: () => {
        Promise.resolve(hooks.openConversation(convo.file)).catch((err) => {
          toast(t('chat.openFailed', { name: conversationTitle(convo), msg: err.message }), 'error');
        });
      },
    },
    el('div', { class: 'conv-name' }, conversationTitle(convo)),
    rowIndicator({
      processing: !!runFor(convo.file),
      unread: isUnread(convo.file),
    })
  );
  const openMenu = (at) =>
    showMenu(at, [
      [t(isPinned ? 'sidebar.unpin' : 'sidebar.pin'), () => togglePinConversation(convo.file)],
      [t('common.rename'), async () => {
        const title = await promptDialog(t('sidebar.renameConversation'), { value: conversationTitle(convo), confirmLabel: t('common.rename') });
        if (title?.trim()) await hooks.renameConversation(convo.file, title.trim());
      }],
      [t('sidebar.exportMarkdown'), () => hooks.exportConversation(convo.file, 'markdown', 'sidebar.conversationExported')],
      [t('sidebar.exportJSONL'), () => hooks.exportConversation(convo.file, 'jsonl', 'sidebar.conversationExported')],
      [t('common.delete'), async () => {
        const ok = await confirmDialog(t('sidebar.deleteConversationConfirm'));
        if (ok) await hooks.deleteConversation(convo.file);
      }, true],
    ]);
  row.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    openMenu({ x: e.clientX, y: e.clientY });
  });
  keyboardClickable(row, { onContextMenu: openMenu });
  return row;
}

let dismissActiveMenu = null;

/** Context menu at viewport point {x, y}; clamped on-screen, closes on Escape. */
function showMenu({ x, y }, items) {
  dismissActiveMenu?.();
  // x/y, the measured rect and the window size are viewport pixels; left/top
  // apply inside the zoomed body (see uiZoom)
  const zoom = uiZoom();
  const menu = el(
    'div',
    { class: 'ctx-menu', role: 'menu', style: { left: `${x / zoom}px`, top: `${y / zoom}px` } },
    items.map(([label, action, danger]) => {
      const item = el('div', { class: `ctx-menu-item${danger ? ' danger' : ''}`, role: 'menuitem', tabindex: '-1' }, label);
      item.addEventListener('click', () => {
        dismiss();
        action();
      });
      return item;
    })
  );
  document.body.append(menu);
  // Measure after append and pull the menu back inside the viewport
  const rect = menu.getBoundingClientRect();
  const margin = 6;
  if (rect.right > window.innerWidth - margin) menu.style.left = `${Math.max(margin, window.innerWidth - rect.width - margin) / zoom}px`;
  if (rect.bottom > window.innerHeight - margin) menu.style.top = `${Math.max(margin, window.innerHeight - rect.height - margin) / zoom}px`;
  const prevFocus = document.activeElement;
  let dismissed = false;
  const dismiss = ({ restoreFocus = true } = {}) => {
    if (dismissed) return;
    dismissed = true;
    if (dismissActiveMenu === dismiss) dismissActiveMenu = null;
    menu.remove();
    document.removeEventListener('mousedown', onDown, true);
    document.removeEventListener('keydown', onKey, true);
    document.removeEventListener('scroll', onScroll, true);
    window.removeEventListener('blur', onBlur);
    // Hand focus back to the trigger however the menu closed (item click,
    // outside click, Escape) — a following click on a focusable target still
    // moves focus there through the browser's default mousedown behavior
    if (restoreFocus && prevFocus instanceof HTMLElement && document.contains(prevFocus)) prevFocus.focus();
  };
  dismissActiveMenu = dismiss;
  const onBlur = () => dismiss({ restoreFocus: false });
  const onScroll = () => dismiss({ restoreFocus: false });
  const onDown = (e) => {
    if (!menu.contains(e.target)) dismiss();
  };
  const onKey = (e) => {
    const rows = [...menu.querySelectorAll('.ctx-menu-item')];
    const cur = rows.indexOf(document.activeElement);
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      dismiss();
    } else if (e.key === 'Tab') {
      dismiss({ restoreFocus: false });
    } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      const delta = e.key === 'ArrowDown' ? 1 : -1;
      rows[(cur + delta + rows.length) % rows.length]?.focus();
    } else if ((e.key === 'Enter' || e.key === ' ') && cur >= 0) {
      e.preventDefault();
      rows[cur].click();
    }
  };
  document.addEventListener('mousedown', onDown, true);
  document.addEventListener('keydown', onKey, true);
  document.addEventListener('scroll', onScroll, true);
  window.addEventListener('blur', onBlur);
  menu.querySelector('.ctx-menu-item')?.focus();
}

/** The Settings button under the list, marked while Settings is the view on screen. */
function renderNav() {
  const host = document.getElementById('sidebar-nav');
  clear(host);
  const active = state.view === 'settings';
  host.append(
    el(
      'button',
      {
        class: `nav-btn${active ? ' active' : ''}`,
        'aria-current': active ? 'page' : null,
        onclick: () => hooks.navigate('settings'),
      },
      el('span', {}, icon('settings')),
      t('nav.settings')
    )
  );
}
