// Conversation sidebar: search, pinned + recent conversations, bottom navigation.

import { el, clear, relativeDate, toast, confirmDialog, promptDialog, stripMarkdown, keyboardClickable, uiZoom, IS_MAC } from '../util.js';
import { state, scheduleSettingsSave, runFor, isUnread, ASSISTANT_CHARACTER } from '../state.js';
import { streamingDots } from '../components.js';
import { t } from '../../../shared/i18n.js';
import { foldText, truncateChars } from '../../../shared/text.js';

const ASSISTANT_NAME = ASSISTANT_CHARACTER.card.data.name;

let callbacks = {}; // { selectConversation, deleteConversation, renameConversation, newChat, navigate, globalSearch }

export function initSidebar(cb) {
  callbacks = cb;
  renderCollapseControls();
  renderSearch();
  renderNav();
  renderSidebar();

  // A file dropped on the sidebar does nothing (attachments are dropped on
  // the chat view); without this the window would try to open it
  const sidebar = document.getElementById('sidebar');
  sidebar.addEventListener('dragover', (e) => e.preventDefault());
  sidebar.addEventListener('drop', (e) => e.preventDefault());

  // Sidebar resize
  const resizer = document.getElementById('sidebar-resizer');
  resizer.addEventListener('mousedown', (e) => {
    e.preventDefault();
    // The toggle button rides the sidebar's right edge; suspend its easing
    // so it tracks the drag 1:1
    document.body.classList.add('sidebar-resizing');
    const move = (ev) => {
      // The pointer is in viewport pixels; the width applies inside the zoomed body
      const width = Math.round(Math.min(480, Math.max(200, ev.clientX / uiZoom())));
      document.documentElement.style.setProperty('--sidebar-width', `${width}px`);
      state.settings.sidebarWidth = width;
    };
    const up = () => {
      document.removeEventListener('mousemove', move);
      document.removeEventListener('mouseup', up);
      document.body.classList.remove('sidebar-resizing');
      scheduleSettingsSave();
    };
    document.addEventListener('mousemove', move);
    document.addEventListener('mouseup', up);
  });
}

// Collapsible sidebar: a single toggle riding the panel's right edge; when
// the panel slides out it docks at the window's top-left (persisted in
// settings). CSS positions it per platform — macOS docks it beside the
// traffic lights, other OSes get the free corner.
const SHORTCUT_HINT = IS_MAC ? '⌘\\' : 'Ctrl+\\';

function renderCollapseControls() {
  document.body.classList.toggle('platform-mac', IS_MAC);
  const btn = el('button', { id: 'sidebar-toggle', class: 'btn-icon', onclick: toggleSidebar });
  btn.innerHTML =
    '<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><line x1="9" y1="4" x2="9" y2="20"/></svg>';
  document.body.append(btn);
  applySidebarCollapsed();
}

export function toggleSidebar() {
  state.settings.sidebarCollapsed = !state.settings.sidebarCollapsed;
  scheduleSettingsSave();
  applySidebarCollapsed();
}

function applySidebarCollapsed() {
  const collapsed = !!state.settings?.sidebarCollapsed;
  document.getElementById('app').classList.toggle('sidebar-collapsed', collapsed);
  const btn = document.getElementById('sidebar-toggle');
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
    renderList();
  });
  input.addEventListener('keydown', (e) => {
    // Enter that commits an IME composition is not a search
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === 'Enter' && searchQuery.trim()) {
      callbacks.globalSearch?.(searchQuery.trim());
    }
  });
  host.append(input);
}

export function renderSidebar() {
  // Keep the search placeholder in sync when the locale changes
  const search = document.querySelector('#sidebar-search input');
  if (search) {
    const searchLabel = t('sidebar.searchConversations');
    search.placeholder = searchLabel;
    search.setAttribute('aria-label', searchLabel);
  }
  renderList();
  renderNav();
  applySidebarCollapsed(); // toggle label follows the current locale/state
}

function renderList() {
  renderConversationList();
}

// --- Conversation list --------------------------------------------------------

function conversationTitle(convo) {
  return convo.metadata?.title || truncateChars(stripMarkdown(convo.preview ?? ''), 40) || t('sidebar.newConversation');
}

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
      { class: 'btn btn-primary new-chat-btn', onclick: () => callbacks.newChat?.() },
      t('sidebar.newChat')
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
        { style: { padding: '14px 10px', color: 'var(--text-dim)', fontSize: '12px' } },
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
      onclick: () => callbacks.selectConversation?.(convo.file),
    },
    el(
      'div',
      { class: 'conv-info' },
      el('div', { class: 'conv-name' }, conversationTitle(convo)),
      el(
        'div',
        { class: 'conv-sub' },
        `${relativeDate(convo.mtime)} · ${t('common.nMessages', { count: convo.messageCount })}`
      )
    ),
    rowIndicator({
      processing: !!runFor(ASSISTANT_NAME, convo.file),
      unread: isUnread(ASSISTANT_NAME, convo.file),
    })
  );
  const openMenu = (at) =>
    showMenu(at, [
      [t(isPinned ? 'sidebar.unpin' : 'sidebar.pin'), () => togglePinConversation(convo.file)],
      [t('common.rename'), async () => {
        const title = await promptDialog(t('sidebar.renameConversation'), { value: conversationTitle(convo), confirmLabel: t('common.rename') });
        if (title?.trim()) await callbacks.renameConversation?.(convo.file, title.trim());
      }],
      [t('sidebar.exportMarkdown'), () => exportConversation(convo.file, 'markdown')],
      [t('sidebar.exportJSONL'), () => exportConversation(convo.file, 'jsonl')],
      [t('common.delete'), async () => {
        const ok = await confirmDialog(t('sidebar.deleteConversationConfirm'));
        if (ok) await callbacks.deleteConversation?.(convo.file);
      }, true],
    ]);
  row.addEventListener('contextmenu', (e) => {
    e.preventDefault();
    openMenu({ x: e.clientX, y: e.clientY });
  });
  keyboardClickable(row, { onContextMenu: openMenu });
  return row;
}

async function exportConversation(file, format) {
  try {
    const saved = await window.tavern.chats.export(ASSISTANT_NAME, file, format);
    if (saved) toast(t('sidebar.conversationExported'), 'ok');
  } catch (err) {
    toast(t('common.exportFailed', { msg: err.message }), 'error');
  }
}

/** Context menu at viewport point {x, y}; clamped on-screen, closes on Escape. */
function showMenu({ x, y }, items) {
  document.querySelector('.ctx-menu')?.remove();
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
  const dismiss = () => {
    menu.remove();
    document.removeEventListener('mousedown', onDown, true);
    document.removeEventListener('keydown', onKey, true);
    // Hand focus back to the trigger however the menu closed (item click,
    // outside click, Escape) — a following click on a focusable target still
    // moves focus there through the browser's default mousedown behavior
    if (prevFocus instanceof HTMLElement && document.contains(prevFocus)) prevFocus.focus();
  };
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
  menu.querySelector('.ctx-menu-item')?.focus();
}

function renderNav() {
  const host = document.getElementById('sidebar-nav');
  clear(host);
  const items = [['settings', '⚙️', t('nav.settings')]];
  for (const [view, icon, label] of items) {
    host.append(
      el(
        'button',
        {
          class: `nav-btn${state.view === view ? ' active' : ''}`,
          'aria-current': state.view === view ? 'page' : null,
          onclick: () => callbacks.navigate?.(view),
        },
        el('span', {}, icon),
        label
      )
    );
  }
}
