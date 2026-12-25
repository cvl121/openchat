// Where the page starts (`main`, at the end of this file): it loads the
// settings, applies the language and the appearance, lends the three views
// what they need of each other, binds the keyboard shortcuts and the
// application menu's events, opens the newest conversation, and shows the
// first-run setup or the What's New dialog.
//
// The modules of src/renderer/js/, one line each:
//   bridge.js         `window.tavern`: every command of the Rust side the page can call
//   windowChrome.js   what the window does around the page (dragging it, which menu a right-click gets)
//   app.js            this file
//   model.js          the shapes of a conversation, a message, a run, and a glossary; no code
//
//   state.js          the shared `state` object, how settings are saved, `convKey`
//   config.js         the provider table, the request config, model lists and what is remembered of models
//   prompts.js        the system prompt and the compression prompt, with their defaults
//   runs.js           finding the replies being generated
//   undo.js           the undo stack of the conversation on screen
//   unread.js         which conversations have a reply the user has not seen
//   devLog.js         the developer log
//
//   util.js           `el()` and the other DOM basics, `debounce`, `MOD`
//   dialogs.js        modal dialogs: `modal`, `confirmDialog`, `promptDialog`
//   toast.js          the toast
//   components.js     form rows, `iconBtn`, the combobox, `externalLink`
//   icons.js          the icon set
//   tooltips.js       hover text for every control
//   format.js         dates, prices, a conversation's title and a model's details as text
//   tokens.js         the token estimate
//   markdown.js       message text to HTML
//   streamSplit.js    how much of a streaming reply is already final
//
//   promptBuilder.js  the messages a model is sent for a conversation
//   recall.js         what to look up for a question, how a found passage reads in the prompt
//   imageFlow.js      what to do when a model answers an image request with a placeholder
//
//   onboarding.js     the first-run setup
//   whatsNewDialog.js the What's New dialog after an update
//   updateBanner.js   the banner that offers an update
//   openrouterSignIn.js  the "Sign in with OpenRouter" control
//   views/chat.js     the conversation: painting it, generating replies, editing (its parts: views/chat/)
//   views/sidebar.js  the conversation list
//   views/settings.js the Settings page
// The page also imports from src/shared/ (translations, the provider and agent
// tables, version comparison), which the Rust side reads too.
//
// Which view fills #main is `state.view`; `navigate` below changes it. A view
// never imports another view: what it needs of the others, and of this file,
// it is handed at startup as its `hooks` (see `main`).

import { el } from './util.js';
import { isModalOpen } from './dialogs.js';
import { toast } from './toast.js';
import { t, setLocale, resolveLocale } from '../../shared/i18n.js';
import { APP_NAME } from '../../shared/appInfo.js';
import { state, loadAll, flushSettingsSave } from './state.js';
import { isCurrentChatGenerating } from './runs.js';
import { initSidebar, renderSidebar, toggleSidebar } from './views/sidebar.js';
import {
  initChat,
  renderChat,
  clearRenderCache,
  openLatestConversation,
  refreshConversations,
  openConversation,
  deleteConversation,
  renameConversation,
  exportConversation,
  newChat,
  chatUndo,
  openHistory,
  openSearch,
  regenerateLast,
  stopGeneration,
  cycleConversation,
} from './views/chat.js';
import { initSettings, renderSettings, showSettingsSection } from './views/settings.js';
import { showOnboarding } from './onboarding.js';
import { maybeShowWhatsNew } from './whatsNewDialog.js';
import { showUpdateBanner } from './updateBanner.js';
import { initTooltips } from './tooltips.js';

const VIEWS = {
  chat: renderChat,
  settings: renderSettings,
};

/** Show a view ('chat' or 'settings') in #main, and mark it in the sidebar. */
function navigate(view) {
  state.view = view;
  VIEWS[view]();
  renderSidebar();
}

// CJK faces are listed after the Latin ones so Chinese/Japanese text gets a
// matching style (mincho for serif, maru gothic for rounded) instead of the
// browser's default gothic fallback.
const APP_FONTS = {
  system: "-apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif",
  serif: "'Iowan Old Style', 'Palatino Linotype', Palatino, Georgia, 'Hiragino Mincho ProN', 'Songti SC', 'Noto Serif CJK SC', serif",
  rounded: "ui-rounded, 'SF Pro Rounded', 'Hiragino Maru Gothic ProN', Quicksand, sans-serif",
  mono: "ui-monospace, 'SF Mono', Menlo, Consolas, monospace",
};

/** Resolve and apply the UI language; the Rust side mirrors it for the menu. */
function applyLocale() {
  const locale = resolveLocale(state.settings.language, navigator.language);
  setLocale(locale);
  document.documentElement.lang = locale;
  window.tavern.i18n.setLocale(locale);
  clearRenderCache(); // cached message HTML embeds localized copy-buttons
}

/** Put the appearance settings into effect: theme, fonts, sizes, UI scale, text buttons. */
function applyAppearance() {
  const s = state.settings;
  const root = document.documentElement;
  const prefersDark = window.matchMedia('(prefers-color-scheme: dark)').matches;
  const dark = s.theme === 'dark' || (s.theme === 'system' && prefersDark);
  root.dataset.theme = dark ? 'dark' : 'light';
  root.style.setProperty('--chat-font-size', `${s.chatStyle.fontSize}px`);
  root.style.setProperty('--sidebar-width', `${s.sidebarWidth ?? 280}px`);
  root.style.setProperty('--app-font-size', `${s.appFontSize ?? 13}px`);
  root.style.setProperty('--app-font', APP_FONTS[s.appFontFamily] ?? APP_FONTS.system);
  // The stylesheet divides its viewport units by --ui-scale (see styles.css)
  root.style.setProperty('--ui-scale', String(s.uiScale ?? 1.0));
  document.body.style.zoom = s.uiScale ?? 1.0;
  document.body.classList.toggle('text-buttons', !!s.textButtons);
}

/** Load the preset list again (one was saved, imported or deleted). */
async function reloadPresets() {
  state.presets = await window.tavern.presets.list();
}

/** Load the settings, the presets and the conversation list again (a data folder was imported). */
async function reloadAll() {
  await loadAll();
  await refreshConversations(); // repaints the sidebar
}

/**
 * The keyboard shortcuts that work anywhere in the window (the chat input has its own, in
 * views/chat.js).
 */
function bindShortcuts() {
  document.addEventListener('keydown', (e) => {
    const mod = e.metaKey || e.ctrlKey;
    if (e.key === 'Escape') {
      // Escape that cancels an IME composition is not a request to stop
      if (e.isComposing || e.keyCode === 229) return;
      // A modal owns Escape while it's open, and non-chat views (Settings)
      // must not cancel background generation of `state.currentChat`
      if (state.view === 'chat' && isCurrentChatGenerating() && !document.querySelector('.modal-overlay')) stopGeneration();
      return;
    }
    // Ctrl+Tab / Ctrl+Shift+Tab: next / previous conversation
    if (e.key === 'Tab' && e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault();
      if (!isModalOpen()) cycleConversation(e.shiftKey ? -1 : 1);
      return;
    }
    if (!mod) return;
    // A dialog owns the keyboard while it's open: without this, ⌘R in a
    // dialog would regenerate the reply behind it, ⌘N start a chat, ⌘, swap
    // the page underneath. Returning before preventDefault also
    // leaves native ⌘Z / ⌘A to the dialog's fields; the menu accelerators
    // that then fire are stopped by the same check in bindMenuEvents.
    if (isModalOpen()) return;
    const inChat = state.view === 'chat';
    const key = e.key.toLowerCase();
    const plain = !e.shiftKey && !e.altKey;
    if (key === '\\' && plain) {
      e.preventDefault();
      toggleSidebar();
    } else if (key === 'n' && plain) {
      e.preventDefault();
      if (inChat && !e.repeat) newChat();
    } else if (key === 'f' && plain) {
      e.preventDefault();
      if (inChat) openSearch();
    } else if (key === 'h' && e.shiftKey && !e.altKey) {
      e.preventDefault();
      if (inChat) openHistory();
    } else if (key === 'r' && plain) {
      e.preventDefault();
      if (inChat) regenerateLast();
    } else if (key === 'z' && plain && state.view === 'chat') {
      const target = e.target;
      const editingText = target instanceof HTMLTextAreaElement || target instanceof HTMLInputElement;
      // An empty #chat-input has no native undo history worth keeping, so
      // the shortcut falls through to chat undo; with text, native undo wins.
      const emptyChatInput = target instanceof HTMLTextAreaElement && target.id === 'chat-input' && !target.value;
      if (!editingText || emptyChatInput) {
        e.preventDefault();
        chatUndo();
      }
    } else if (key === ',' && plain) {
      e.preventDefault();
      navigate('settings');
    }
  });
}

/** What the application menu's items do: the Rust side sends an event per item, the page acts on it. */
function bindMenuEvents() {
  const inChat = () => state.view === 'chat';
  // Menu items act on the page, so they stand down while a dialog is open
  // (same rule as the keyboard shortcuts above)
  const onMenu = (channel, action) => window.tavern.on(channel, () => !isModalOpen() && action());
  onMenu('menu:newChat', () => inChat() && newChat());
  onMenu('menu:settings', () => navigate('settings'));
  onMenu('menu:search', () => inChat() && openSearch());
  onMenu('menu:history', () => inChat() && openHistory());
  onMenu('menu:regenerate', () => inChat() && regenerateLast());
  window.tavern.on('updates:available', showUpdateBanner);
}

async function main() {
  await loadAll();
  applyLocale();
  applyAppearance();
  window.matchMedia('(prefers-color-scheme: dark)').addEventListener('change', applyAppearance);

  // What each view is lent of the others and of this file: its `hooks`. A
  // view is handed exactly the functions it calls (each documents them where
  // it keeps them), so a member is always there and is called without `?.`.
  initSidebar({
    openConversation,
    deleteConversation,
    renameConversation,
    exportConversation,
    newChat,
    navigate,
    globalSearch: (query) => openSearch(query, 'all'), // the sidebar's search spans every conversation
  });
  initChat({
    renderSidebar,
    openSettings: (sectionId) => {
      showSettingsSection(sectionId);
      navigate('settings');
    },
  });
  initSettings({ applyAppearance, applyLocale, renderSidebar, reloadPresets, reloadAll, showUpdateBanner });

  bindShortcuts();
  initTooltips();
  bindMenuEvents();

  // A handler that rejects with nothing awaiting it would otherwise fail
  // silently — the click just appears to do nothing. Show the message; a
  // cancelled request is not a failure.
  window.addEventListener('unhandledrejection', (e) => {
    const msg = e.reason?.message ?? String(e.reason ?? '');
    if (!msg || e.reason?.name === 'AbortError') return;
    console.error(e.reason);
    toast(msg, 'error');
  });

  // Don't lose a settings change that is still waiting on its timer when the
  // window closes or the app quits: the Rust side asks before either, and
  // holds the window until this has answered (for a bounded time).
  window.tavern.on('app:beforeClose', async () => {
    await flushSettingsSave();
    window.tavern.app.readyToClose();
  });
  // The app can also be ended from outside (the Dock's Quit, a shutdown)
  // with no question asked: write a pending change as soon as the window is
  // left
  window.addEventListener('blur', flushSettingsSave);

  state.view = 'chat';
  await openLatestConversation();
  renderSidebar();

  if (!state.settings.onboardingComplete) showOnboarding();
  else maybeShowWhatsNew();
  console.log(`[${APP_NAME}] ready — view: ${state.view}`);
}

main().catch((err) => {
  document.body.append(el('pre', { style: { padding: '60px 20px', color: 'red' } }, t('common.startFailed', { msg: err.stack })));
});
