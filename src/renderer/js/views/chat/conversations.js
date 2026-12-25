// Conversations as a set: the list, and opening, creating, deleting,
// renaming and exporting one. Everything here ends in a repaint of the chat view or the
// sidebar, asked for through session.js's hooks.
//
// Whoever puts another conversation on screen does it with session.js's
// `setCurrentChat` and sets `state.view` to 'chat'.
//
// Deleting has three steps, each a function: `dropFromMemory` (the run, the
// background requests, the per-conversation state), `deleteConversationFile`
// (that, and the file), and `deleteConversation`, the one the controls call
// (that, the pin, the list, and what is shown next).

import { toast } from '../../toast.js';
import { state, convKey, userName, scheduleSettingsSave } from '../../state.js';
import { runFor, runForChat } from '../../runs.js';
import { clearUnread } from '../../unread.js';
import { devLog } from '../../devLog.js';
import { t } from '../../../../shared/i18n.js';
import { hooks, setCurrentChat, nextSelection, isLatestSelection, isCurrentConversation, isDeleted, markDeleted, unmarkDeleted, inlineEditOpen, updateChatTitleInPlace } from './session.js';
import { cancelOneShots } from './oneShot.js';
import { persistChatMetadata } from './store.js';

/**
 * Drop everything held in memory for a chat that is being deleted. The run is
 * removed from the registry BEFORE aborting: with the run already gone, the
 * aborted llm:error event no-ops instead of persisting into (and thereby
 * resurrecting) the deleted file.
 */
function dropFromMemory(file) {
  markDeleted(file);
  const run = runFor(file);
  if (run) {
    state.runs.delete(run.requestId);
    window.tavern.llm.stop(run.requestId);
  }
  // One-shot calls still working for this conversation (its title, its
  // compression summary) have nowhere to land any more
  cancelOneShots(convKey(file));
  clearUnread(file);
}

// Newest list request: answers can come back out of order (every finished
// reply, rename and delete asks for the list), and an older one must not
// overwrite a newer one. A sequence token: see session.js.
let conversationsSeq = 0;

/** Load the conversation list again into `state.conversations` and repaint the sidebar. */
export async function refreshConversations() {
  const seq = ++conversationsSeq;
  const list = await window.tavern.chats.list();
  if (seq !== conversationsSeq) return; // a newer refresh is already on its way
  state.conversations = list;
  hooks.renderSidebar();
}

/**
 * At startup: show the chat view on the newest conversation, or on a new one
 * when there is none. A conversation that cannot be read or drawn is reported
 * and passed over for the next: it would otherwise keep the app from starting,
 * every time, for as long as it is the newest.
 */
export async function openLatestConversation() {
  const token = nextSelection();
  state.view = 'chat';
  await refreshConversations();
  if (!isLatestSelection(token)) return; // the user already opened something
  for (const { file, metadata } of state.conversations) {
    try {
      await openConversation(file, token);
      return;
    } catch (err) {
      devLog('ERR', `could not open chat ${file}: ${err.message}`);
      toast(t('chat.openFailed', { name: metadata?.title || file, msg: err.message }), 'error');
      if (!isLatestSelection(token)) return;
      state.currentChat = null; // it may have been loaded and only failed to draw
    }
  }
  await newChat({ token });
}

/**
 * Show the conversation stored as `file` in the chat view. Resolves to
 * whether it is now on screen: a newer request to open something else wins.
 */
export async function openConversation(file, token = nextSelection()) {
  const prevView = state.view;
  state.view = 'chat';
  // Re-opening the conversation that is already live in memory keeps its undo
  // stack and session thinking blocks intact instead of reloading from disk.
  if (isCurrentConversation(file) && state.currentChat && !isDeleted(file)) {
    clearUnread(file);
    if (prevView !== 'chat') hooks.renderChat();
    hooks.renderSidebar();
    return true;
  }
  // A mid-stream run keeps its chat live in memory — reuse it so the reply
  // keeps streaming in place instead of loading the stale on-disk copy.
  const run = runFor(file);
  const wasDeletedBefore = isDeleted(file);
  const loaded = run ? run.chat : await window.tavern.chats.load(file);
  // If the chat was deleted while chats.load was awaiting, never resurrect it.
  // Otherwise, loading a file that was deleted earlier (e.g. re-imported) makes
  // it writable again.
  if (!wasDeletedBefore && isDeleted(file)) return false;
  if (wasDeletedBefore) unmarkDeleted(file);
  if (!isLatestSelection(token) || state.view !== 'chat') return false;
  const prevChat = state.currentChat;
  const prevUndo = state.undoStack;
  setCurrentChat(loaded);
  try {
    hooks.renderChat({ scrollBottom: true });
  } catch (err) {
    state.currentChat = prevChat;
    state.undoStack = prevUndo;
    throw err;
  }
  clearUnread(file);
  hooks.renderSidebar();
  return true;
}

/** Start a new conversation and show it. */
export async function newChat({ token = nextSelection() } = {}) {
  state.view = 'chat'; // New Chat from another view (Settings) comes back to the chat
  // The conversation on screen is still empty: it IS the new chat. Creating
  // another file each time piles up blank "New conversation" rows.
  const open = state.currentChat;
  if (open && !open.messages.length && !isDeleted(open.file) && !runForChat(open)) {
    hooks.renderChat({ scrollBottom: true });
    hooks.renderSidebar();
    document.getElementById('chat-input')?.focus();
    return;
  }
  const created = await window.tavern.chats.create(userName());
  if (!isLatestSelection(token) || state.view !== 'chat') return; // user switched elsewhere while the file was created
  setCurrentChat(created);
  await refreshConversations(); // the new conversation joins the list
  if (!isLatestSelection(token) || state.view !== 'chat') return;
  hooks.renderChat({ scrollBottom: true });
}

/**
 * Delete a conversation's file and everything held in memory for it.
 * Resolves to whether the file is gone. When the delete fails the
 * conversation is still on disk and has to stay writable: left marked as
 * deleted, every message sent in it from then on would be dropped without a
 * word (see store.js's `guardedWrite`).
 */
async function deleteConversationFile(file) {
  dropFromMemory(file);
  try {
    await window.tavern.chats.delete(file);
    return true;
  } catch (err) {
    unmarkDeleted(file);
    devLog('ERR', `could not delete chat ${file}: ${err.message}`);
    toast(t('common.deleteFailed', { msg: err.message }), 'error');
    return false;
  }
}

/**
 * Delete a conversation for good: its file, its pin, its place in the list.
 * If it was the one on screen, the next one opens (or a new one, when it was
 * the last). The one way a conversation is deleted, whichever control asked.
 * Resolves to whether it was deleted.
 */
export async function deleteConversation(file) {
  if (!(await deleteConversationFile(file))) return false;
  const pins = state.settings.pinnedConversations;
  if (pins?.includes(file)) {
    state.settings.pinnedConversations = pins.filter((f) => f !== file);
    scheduleSettingsSave();
  }
  await refreshConversations();
  // Move on only if the deleted conversation is STILL the one on screen —
  // the user may have opened another meanwhile
  if (isCurrentConversation(file)) {
    // Not simply the first entry: if a newer list request superseded the one
    // above, the list in hand may still carry the conversation just deleted
    const next = state.conversations.find((c) => c.file !== file);
    if (next) await openConversation(next.file);
    else await newChat();
  }
  return true;
}

/**
 * Export a conversation to a file the user chooses, as 'markdown' or 'jsonl',
 * and confirm it with the toast `doneKey` names (a locale key: the sidebar
 * and the History dialog word it differently). Cancelling the file dialog
 * exports nothing and says nothing; a failure is reported.
 */
export async function exportConversation(file, format, doneKey) {
  try {
    const saved = await window.tavern.chats.export(file, format);
    if (saved) toast(t(doneKey), 'ok');
  } catch (err) {
    toast(t('common.exportFailed', { msg: err.message }), 'error');
  }
}

/** Give a conversation a title (the sidebar's Rename, and the automatic title). */
export async function renameConversation(file, title, { onlyIfTitle } = {}) {
  if (isDeleted(file)) return false;
  // Prefer the live in-memory chat (current or mid-stream run) so a later
  // rewrite from the run doesn't clobber the rename with stale metadata.
  const live = () => (isCurrentConversation(file) ? state.currentChat : runFor(file)?.chat);
  let chat = live();
  if (!chat) {
    const loaded = await window.tavern.chats.load(file);
    if (isDeleted(file)) return false;
    // The user may have opened the chat or started a run while load() awaited
    chat = live() ?? loaded;
  }
  if (onlyIfTitle !== undefined && chat.metadata.title && chat.metadata.title !== onlyIfTitle) {
    return false;
  }
  chat.metadata.title = title;
  await persistChatMetadata(chat);
  // If the user opened `file` concurrently while an off-screen load/persist was
  // in flight, mirror the accepted rename onto the live in-memory copy too.
  const active = live();
  if (active && active !== chat && (onlyIfTitle === undefined || !active.metadata.title || active.metadata.title === onlyIfTitle)) {
    active.metadata.title = title;
  }
  await refreshConversations();
  if (isCurrentConversation(file) && state.view === 'chat') {
    // An open inline edit must survive the rename: patch the header only
    if (inlineEditOpen()) updateChatTitleInPlace(title);
    else hooks.renderChat();
  }
  return true;
}

/** Ctrl+Tab / Ctrl+Shift+Tab: cycle through the conversations. */
export async function cycleConversation(dir) {
  if (state.view !== 'chat') return;
  try {
    const list = state.conversations;
    if (list.length < 2) return;
    const idx = list.findIndex((c) => c.file === state.currentChat?.file);
    const next = list[(idx + dir + list.length) % list.length];
    if (next && next.file !== state.currentChat?.file) await openConversation(next.file);
  } catch (err) {
    // Fired from a keyboard shortcut with nobody awaiting it — surface the failure
    devLog('ERR', `could not switch conversation: ${err.message}`);
    toast(err.message, 'error');
  }
}
