// App bootstrap: loads data, wires views together, applies appearance,
// handles routing, keyboard shortcuts, menu events, and first-run onboarding.

import { el, clear, modal, toast, isModalOpen } from './util.js';
import { t, setLocale, resolveLocale, currentLocale } from '../../shared/i18n.js';
import { compareVersions } from '../../shared/version.js';
import { notesSince } from '../../shared/whatsnew.js';
import { APP_NAME } from '../../shared/appInfo.js';
import { state, loadAll, scheduleSettingsSave, saveSettingsNow, flushSettingsSave, isCurrentChatGenerating, PROVIDERS, chatProviderIds, isCliAgent } from './state.js';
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
  newChat,
  chatUndo,
  openHistory,
  openSearch,
  regenerateLast,
  stopGeneration,
  cycleConversation,
} from './views/chat.js';
import { initSettings, renderSettings, showSettingsSection } from './views/settings.js';
import { signInControl } from './openrouterSignIn.js';
import { icon } from './icons.js';
import { initTooltips } from './tooltips.js';

const VIEWS = {
  chat: renderChat,
  settings: renderSettings,
};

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
  window.tavern.i18n?.setLocale?.(locale);
  clearRenderCache(); // cached message HTML embeds localized copy-buttons
}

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

async function reloadPresets() {
  state.presets = await window.tavern.presets.list();
}

async function reloadAll() {
  await loadAll();
  await refreshConversations(); // repaints the sidebar
}

/**
 * First-run wizard: pick a provider, paste a key (or point at a server),
 * test, done — without a detour through the full Settings page.
 */
function showOnboarding() {
  const s = state.settings;
  const body = el('div', {});
  let closed = false;
  let stepSeq = 0;
  let finishTimer = null;
  let hasSignIn = false;
  const cancelPending = () => {
    clearTimeout(finishTimer);
    finishTimer = null;
    if (hasSignIn) {
      hasSignIn = false;
      window.tavern.openrouter.cancelSignIn().catch(() => {});
    }
  };
  const overlay = modal(el('div', {}, el('h2', {}, t('onboarding.title')), body), {
    width: 540,
    onClose: () => {
      closed = true;
      stepSeq++;
      cancelPending();
      s.onboardingComplete = true;
      scheduleSettingsSave();
    },
  });

  function stepProvider() {
    const mine = ++stepSeq;
    cancelPending();
    clear(body);
    // API chat providers only — image-only providers live under Images, and CLI
    // agents are enabled under Settings → API after a native confirmation.
    const providers = chatProviderIds().filter((id) => !isCliAgent(id));
    body.append(
      el('p', { style: { lineHeight: 1.6, marginBottom: '12px' } }, t('onboarding.intro')),
      ...providers.map((id) =>
        el(
          'button',
          { class: 'onboarding-provider list-row', onclick: () => stepConnect(id) },
          el('div', { class: 'list-main' },
            el('div', { class: 'list-title' },
              PROVIDERS[id].label,
              id === 'openrouter' ? el('span', { class: 'mode-badge', style: { marginLeft: '8px' } }, t('onboarding.recommended')) : null),
            el('div', { class: 'list-sub' }, t(`onboarding.blurb.${id}`)))
        )
      ),
      el('div', { class: 'modal-actions' },
        el('button', { class: 'btn', onclick: () => overlay.close() }, t('onboarding.skip')))
    );
    if (mine === stepSeq) body.querySelector('.onboarding-provider')?.focus();
  }

  function stepConnect(providerId) {
    const mine = ++stepSeq;
    cancelPending();
    clear(body);
    const provider = PROVIDERS[providerId];
    const keyInput = el('input', {
      type: 'password',
      placeholder: t('settings.keyPlaceholder', { label: provider.label }),
    });
    const status = el('p', { class: 'hint', style: { minHeight: '18px', marginTop: '10px' } });

    body.append(el('p', { style: { lineHeight: 1.6, marginBottom: '12px' } }, el('strong', {}, provider.label)));
    body.append(
      el('div', { class: 'form-row' },
        el('label', {}, t('settings.apiKey')),
        keyInput,
        el('div', { class: 'hint' },
          t('onboarding.getKeyAt'),
          el('a', {
            href: '#',
            style: { color: 'var(--accent)' },
            onclick: (e) => {
              e.preventDefault();
              window.tavern.misc.openExternal(provider.keyURL);
            },
          }, provider.keyURL)))
    );
    body.append(status);

    const isCurrent = () => !closed && mine === stepSeq;
    const apply = () => {
      s.activeAPI = providerId;
      if (keyInput.value.trim()) s.apiKeys[providerId] = keyInput.value.trim();
    };
    const finish = () => {
      if (!isCurrent()) return;
      clearTimeout(finishTimer);
      finishTimer = null;
      overlay.close();
      toast(t('onboarding.done'), 'ok');
    };
    // A browser sign-in, where the provider has one, replaces pasting a key:
    // the key it returns is already known to work, so it finishes the wizard
    const signIn = signInControl(providerId, async (key) => {
      if (!isCurrent()) return;
      keyInput.value = key;
      apply();
      await saveSettingsNow();
      finish();
    });
    if (signIn) {
      hasSignIn = true;
      body.insertBefore(signIn, body.querySelector('.form-row'));
    }
    body.append(
      el('div', { class: 'modal-actions' },
        el('button', { class: 'btn', onclick: () => stepProvider() }, t('common.back')),
        el('button', {
          class: 'btn btn-primary',
          onclick: async (e) => {
            const btn = e.currentTarget;
            // Disabled before the first await so a second click can't start
            // a second test
            btn.disabled = true;
            apply();
            status.textContent = t('onboarding.testing');
            status.style.color = '';
            try {
              await saveSettingsNow();
              const config = {
                provider: providerId,
                apiKey: s.apiKeys[providerId] ?? '',
                baseURL: s.baseURLs?.[providerId] ?? '',
                model: s.models?.[providerId] || provider.defaultModel,
                params: { ...s.generationParams },
              };
              const result = await window.tavern.llm.test(config);
              if (!isCurrent()) return;
              status.textContent = t('onboarding.connected', { ms: result.latencyMs });
              status.style.color = 'var(--ok)';
              finishTimer = setTimeout(finish, 600);
            } catch (err) {
              if (!isCurrent()) return;
              status.textContent = err.message;
              status.style.color = 'var(--danger)';
              btn.disabled = false;
            }
          },
        }, t('onboarding.testFinish')),
        el('button', { class: 'btn', onclick: () => { apply(); saveSettingsNow(); finish(); } }, t('common.finish')))
    );
    keyInput.focus();
  }

  stepProvider();
}

function bindShortcuts() {
  document.addEventListener('keydown', (e) => {
    const mod = e.metaKey || e.ctrlKey;
    if (e.key === 'Escape') {
      // Escape that cancels an IME composition is not a request to stop
      if (e.isComposing || e.keyCode === 229) return;
      // A modal owns Escape while it's open; don't also stop generation
      if (isCurrentChatGenerating() && !document.querySelector('.modal-overlay')) stopGeneration();
      return;
    }
    // Ctrl+Tab / Ctrl+Shift+Tab: next / previous conversation
    if (e.key === 'Tab' && e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault();
      if (!isModalOpen()) cycleConversation(e.shiftKey ? -1 : 1);
      return;
    }
    if (!mod) return;
    // A dialog owns the keyboard while it's open: without this, ⌘R in the
    // character editor would regenerate the reply behind it, ⌘N start a chat,
    // ⌘, swap the page underneath. Returning before preventDefault also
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

/** Dismissible banner shown when a newer release is found on GitHub. */
/**
 * One-time What's New dialog after an update: shown when the app launches
 * with a version newer than the last one recorded in settings. Fresh
 * installs (and installs predating the feature) record the version silently.
 */
async function maybeShowWhatsNew() {
  let version = '';
  try {
    version = await window.tavern.misc.appVersion();
  } catch {
    return;
  }
  const s = state.settings;
  if (!version || s.lastSeenVersion === version) return;
  const prev = s.lastSeenVersion;
  s.lastSeenVersion = version;
  scheduleSettingsSave();
  if (!prev || compareVersions(version, prev) <= 0) return;
  const entries = notesSince(prev, version, currentLocale());
  if (!entries.length) return;

  const body = el(
    'div',
    {},
    el('h2', {}, t('whatsnew.title')),
    ...entries.map((entry) =>
      el(
        'div',
        {},
        el(
          'h3',
          { style: { margin: '14px 0 8px', fontSize: '12px', color: 'var(--text-dim)', textTransform: 'uppercase' } },
          t('whatsnew.version', { version: entry.version })
        ),
        el('ul', { style: { margin: '0 0 4px', paddingLeft: '20px', lineHeight: 1.7 } },
          entry.items.map((item) => el('li', {}, item)))
      )
    )
  );
  const overlay = modal(el('div', {}, body), { width: 520 });
  body.append(
    el('div', { class: 'modal-actions' },
      el('button', { class: 'btn btn-primary', onclick: () => overlay.close() }, t('whatsnew.close')))
  );
}

// Download progress lives outside the banner: the daily check and Settings →
// "Check now" both re-announce the same release, and rebuilding the banner
// from scratch would drop the progress line or the Restart button of a
// download that is running or already finished.
const updateDownload = { state: 'idle', percent: 0, error: '', onChange: null }; // idle | downloading | ready | failed

async function startUpdateDownload() {
  if (updateDownload.state === 'downloading' || updateDownload.state === 'ready') return;
  updateDownload.state = 'downloading';
  updateDownload.percent = 0;
  updateDownload.onChange?.();
  const offProgress = window.tavern.on('updates:progress', (percent) => {
    updateDownload.percent = percent;
    updateDownload.onChange?.();
  });
  try {
    await window.tavern.updates.download();
    updateDownload.state = 'ready';
  } catch (err) {
    updateDownload.state = 'failed';
    updateDownload.error = err.message;
  } finally {
    offProgress();
  }
  updateDownload.onChange?.();
}

async function showUpdateBanner({ version, url }) {
  const busy = () => updateDownload.state === 'downloading' || updateDownload.state === 'ready';
  if (busy() && document.getElementById('update-banner')) return;
  // Unpackaged runs and .deb installs can't self-update — link the release
  const supported = await window.tavern.updates.supported().catch(() => false);
  if (busy() && document.getElementById('update-banner')) return;
  document.getElementById('update-banner')?.remove();
  // A failed download gets a fresh offer with the new banner
  if (updateDownload.state === 'failed') updateDownload.state = 'idle';
  const status = el('span', { id: 'update-banner-status' });
  const actions = el('span', {});
  const viewBtn = () =>
    el('button', { class: 'btn btn-primary', onclick: () => window.tavern.misc.openExternal(url) }, t('updates.viewRelease'));
  let shown = null;
  const sync = () => {
    const { state: phase, percent, error } = updateDownload;
    if (phase === 'downloading') status.textContent = t('updates.downloading', { percent });
    else if (phase === 'ready') status.textContent = t('updates.readyToInstall');
    // Fall back to the release page so a broken feed never strands the user
    else if (phase === 'failed') status.textContent = t('updates.downloadFailed', { msg: error });
    else status.textContent = t('updates.available', { version });
    if (phase === shown) return; // progress ticks only touch the text
    shown = phase;
    clear(actions);
    if (phase === 'ready') {
      actions.append(
        el('button', { class: 'btn btn-primary', onclick: () => window.tavern.updates.install() }, t('updates.restartNow'))
      );
    } else if (phase === 'failed' || (phase === 'idle' && !supported)) {
      actions.append(viewBtn());
    } else if (phase === 'idle') {
      actions.append(el('button', { class: 'btn btn-primary', onclick: startUpdateDownload }, t('updates.downloadInstall')));
    }
  };
  sync();
  updateDownload.onChange = sync;
  const banner = el(
    'div',
    { id: 'update-banner', class: 'update-banner' },
    status,
    actions,
    el('button', {
      class: 'btn',
      onclick: () => {
        state.settings.skippedUpdateVersion = version;
        scheduleSettingsSave();
        if (updateDownload.onChange === sync) updateDownload.onChange = null;
        banner.remove();
      },
    }, t('updates.skipVersion')),
    el('button', {
      class: 'update-banner-close',
      title: t('common.dismiss'),
      'aria-label': t('common.dismiss'),
      onclick: () => {
        banner.remove();
        // If dismissed while downloading, re-show the banner once ready so the
        // finished download isn't stranded without a "Restart now" prompt.
        if (updateDownload.state === 'downloading') {
          updateDownload.onChange = () => {
            if (updateDownload.state === 'ready' && !document.getElementById('update-banner')) {
              updateDownload.onChange = sync;
              document.body.append(banner);
              sync();
            }
          };
        } else if (updateDownload.onChange === sync) {
          updateDownload.onChange = null;
        }
      },
    }, icon('close', 14))
  );
  document.body.append(banner);
}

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

  const common = {
    navigate,
    renderSidebar,
    openConversation,
    deleteConversation,
    renameConversation,
    newChat,
    reloadPresets,
    reloadAll,
    applyAppearance,
    applyLocale,
    globalSearch: (q) => openSearch(q, 'all'), // sidebar search spans every conversation
    openSettings: (sectionId) => {
      showSettingsSection(sectionId);
      navigate('settings');
    },
    showUpdateBanner,
  };

  initSidebar(common);
  initChat(common);
  initSettings(common);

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
