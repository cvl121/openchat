// What the views share: the `state` object, loading it at startup, and how
// settings are saved. Also the few things read straight off it that every
// module needs: the key per-conversation state is kept under (`convKey`), the
// interface mode (`isAdvanced`) and the user's name (`userName`).
//
// What is derived from the settings for a purpose has a module of its own:
// config.js (providers, the request config, model lists and caches),
// prompts.js (the system prompt), unread.js (the unread flags), runs.js (the
// replies being generated), undo.js (the undo stack), devLog.js (the
// developer log).
//
// Nothing here touches the DOM at load (tests/state.test.js runs it under
// plain Node). The shapes named here are described in model.js.

/** @typedef {import('./model.js').Conversation} Conversation */
/** @typedef {import('./model.js').ConversationListEntry} ConversationListEntry */
/** @typedef {import('./model.js').Run} Run */

import { debounce } from './util.js';
import { ASSISTANT_NAME } from '../../shared/assistant.js';

/**
 * Everything the views share. One object, changed in place: a view reads it
 * when it paints, and whoever changes it asks for the repaint.
 */
export const state = {
  /**
   * The contents of user/settings.json, loaded once at startup (`loadAll`);
   * null until then. Every key and its default are in
   * src-tauri/crates/store/src/settings.rs (`default_settings`). See "How
   * settings are saved" below.
   * @type {object|null}
   */
  settings: null,
  /** The generation presets: [{name, generationParams}]. */
  presets: [],
  /** The conversation list, newest first, as the sidebar shows it. @type {ConversationListEntry[]} */
  conversations: [],
  /** The conversation on screen, or null before the first one is opened. @type {Conversation|null} */
  currentChat: null,
  /**
   * Which view fills #main. Three places set it, and each paints what it
   * chose: app.js (`navigate`: the Settings button, the menu, the shortcuts;
   * and startup), views/chat/conversations.js (opening or creating a
   * conversation brings the chat view up) and views/chat/session.js
   * (`showChatView`, for a search hit). Nothing else assigns it.
   * @type {'chat'|'settings'}
   */
  view: 'chat',
  /** Replies being generated, one per conversation at most (runs.js). @type {Map<string, Run>} requestId -> Run */
  runs: new Map(),
  /** Snapshots of `currentChat.messages` for Undo, oldest first (undo.js). */
  undoStack: [],
  /** The developer log, oldest first: {time, type, message} (devLog.js). */
  devLog: [],
};

// --- How settings are saved ----------------------------------------------------
// A setting is changed in place on `state.settings`, and the whole object is
// written to user/settings.json afterwards: there is no per-key save. Whoever
// changes a setting calls `scheduleSettingsSave()`; changes within half a
// second of each other become one write. Where the change has to be on disk
// before the next step (a new API key; the theme, which the Rust side applies
// to the window when it saves) the caller awaits `saveSettingsNow()` instead.
// A change still waiting on its timer is written when the window loses focus
// and before it closes (`flushSettingsSave`, wired up in app.js).
//
// The Rust side owns part of the file: it encrypts `apiKeys` on the way to
// disk, and it writes `cliAgents` as it has them, whatever the page sent
// (those switches change only through window.tavern.agents.configure).

const saveNow = () => (state.settings ? window.tavern.settings.save(state.settings) : Promise.resolve());
/**
 * Save the settings half a second after the last call. Carries `flush()` and `cancel()` (util.js
 * `debounce`).
 */
export const scheduleSettingsSave = debounce(saveNow, 500);
/** Save the settings now, in place of a save that was scheduled. Resolves when they are written. */
export const saveSettingsNow = () => {
  scheduleSettingsSave.cancel();
  return saveNow();
};
/**
 * Write a settings change that is still waiting on its timer (none: nothing is written). Never
 * rejects.
 */
export const flushSettingsSave = () => Promise.resolve(scheduleSettingsSave.flush()).catch(() => {});

/** Load what the app needs before its first paint: the settings and the presets. */
export async function loadAll() {
  const [settings, presets] = await Promise.all([
    window.tavern.settings.load(),
    window.tavern.presets.list(),
  ]);
  state.settings = settings;
  state.presets = presets;
}

/**
 * The key a conversation's per-conversation state is kept under (unread flag,
 * draft, notice). The folder name is part of it because the unread flags are
 * saved in settings.json in this form.
 */
export function convKey(file) {
  return `${ASSISTANT_NAME}/${file}`;
}

/**
 * Whether Settings shows everything (Settings → General → interface mode).
 * Regular mode hides the controls most users never touch; see the header of
 * views/settings.js for which.
 */
export function isAdvanced() {
  return state.settings?.uiMode === 'advanced';
}

/**
 * The name the user's messages are saved under, and what `{{user}}` in a
 * prompt becomes: the `userName` setting, 'User' when it is empty. (Settings
 * has no control for it.)
 */
export function userName() {
  return state.settings.userName || 'User';
}
