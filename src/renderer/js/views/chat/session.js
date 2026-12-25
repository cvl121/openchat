// What the modules of the chat view share: which conversation is on screen
// (and the one way to change it, `setCurrentChat`), and the state kept per
// conversation that is not part of the conversation itself (its unsent draft,
// its staged attachments, its notice, whether its next message goes to the
// image model, whether it was deleted this session).
//
// This is the bottom layer of views/chat/: it imports none of the others.
// What it needs from above (a repaint, the sidebar, Settings) it is lent as
// `hooks`, which chat.js fills in at startup; that is what lets every other
// module ask for a repaint without importing the code that paints.
//
// Everything kept per conversation is keyed by `convKey(file)` (state.js) and
// lives in memory only: it is gone when the app closes.

import { state, convKey } from '../../state.js';
import { imageGenAvailable } from '../../config.js';

/** @typedef {import('../../model.js').Conversation} Conversation */
/** @typedef {import('../../model.js').Attachment} Attachment */
/** @typedef {import('../../model.js').Notice} Notice */

/**
 * Lent by the layers above:
 * renderChat(opts) repaints the conversation (see renderChat in chat.js);
 * jumpToMessage(index) scrolls to a message and marks it;
 * scrollToBottom(force) scrolls the message list to its end, without `force`
 * only while the view is following the newest message; renderSidebar()
 * repaints the sidebar; openSettings(section) shows a Settings section.
 *
 * Until `initChat` (chat.js) has run, at startup, each of them does nothing:
 * there is no view yet to repaint. `initChat` puts the real functions in
 * place, once: renderChat, jumpToMessage and scrollToBottom are chat.js's
 * own, renderSidebar and openSettings are lent by app.js.
 */
export const hooks = {
  renderChat: () => {},
  jumpToMessage: () => {},
  scrollToBottom: () => {},
  renderSidebar: () => {},
  openSettings: () => {},
};

/** Repaint `chat` if it is the conversation on screen. After an await, this is the safe way to repaint. */
export function rerender(chat, options) {
  if (isOnScreen(chat)) hooks.renderChat(options);
}

// --- The sequence token ---------------------------------------------------------
// The guard against a stale answer, used wherever the page asks for something
// asynchronously and may ask again before the answer is back: a counter is
// raised for every request, the request keeps the value it got (its token),
// and when it comes back from an await it compares. A request that finds the
// counter has moved on was overtaken and gives way without touching anything.
//
// Here it guards which conversation is on screen: opening one is asynchronous
// and the user can ask for another meanwhile. The same pattern, each with a
// counter of its own, guards the conversation list (conversations.js), the
// search dialog's results (dialogs/search.js), the first-run setup's steps
// (onboarding.js), the model lists and the balance in Settings (settings.js), and
// the scroll position a repaint holds (chat.js `settleSeq`).
let selectionSeq = 0;
/** Take a token for a request to put a conversation on screen. Every later request outdates it. */
export function nextSelection() {
  return ++selectionSeq;
}
/** Whether no other conversation was asked for since `token` was taken. Ask again after every await. */
export function isLatestSelection(token) {
  return token === selectionSeq;
}

/**
 * Make `chat` the conversation on screen. The undo stack goes with the
 * conversation that was there, so it is emptied. Changes the data only: the
 * caller repaints (and, opening a conversation, clears its unread flag).
 * @param {Conversation} chat
 */
export function setCurrentChat(chat) {
  state.currentChat = chat;
  state.undoStack = [];
}

// Unsent input, kept per conversation so switching away and back never loses
// a draft (and never leaks one into another conversation).
const chatDrafts = new Map(); // convKey -> {value, selStart, selEnd}

/**
 * Remember what is typed in `input` (the chat input: its text and cursor) as
 * the draft of the conversation `key`; an empty input forgets the draft.
 * renderChat rebuilds the input from this on every repaint.
 */
export function stashDraft(key, input) {
  if (input.value) chatDrafts.set(key, { value: input.value, selStart: input.selectionStart, selEnd: input.selectionEnd });
  else chatDrafts.delete(key);
}

/** The draft of the conversation `key` ({value, selStart, selEnd}), or null when it has none. */
export function draftFor(key) {
  return chatDrafts.get(key) ?? null;
}

/** Forget the draft of the conversation `key` (its text was sent). */
export function clearDraft(key) {
  chatDrafts.delete(key);
}

/**
 * The messages that are in memory and not yet in the conversation's file: a
 * reply from the moment it is added to the conversation until it has
 * finished. Such a message is saved by appending it; store.js says what
 * follows from that.
 */
export const newMessages = new WeakSet();

// What the chat view shows about a conversation's last request besides its
// messages (see the `Notice` typedef in model.js), kept per conversation: a
// background run's error must not show in the conversation on screen; it
// shows when its own conversation is opened.
/** @type {Map<string, Notice>} convKey -> Notice */
const chatNotices = new Map();

/**
 * Change part of the notice of the conversation stored as `file`: the keys of
 * `patch` replace those of the notice, the others stay. A key set to null is
 * a banner taken down. Changes nothing on screen: the caller repaints.
 * @param {string} file
 * @param {Partial<Notice>} patch
 */
export function setNotice(file, patch) {
  const key = convKey(file);
  chatNotices.set(key, { ...(chatNotices.get(key) ?? {}), ...patch });
}

/** Change part of the notice of a conversation, given the chat object. */
export function patchNotice(chat, patch) {
  if (chat) setNotice(chat.file, patch);
}

/** The notice of the conversation on screen; an empty object when it has none. @returns {Notice} */
export function currentNotice() {
  const key = currentConvKey();
  return key == null ? {} : (chatNotices.get(key) ?? {});
}

/** Whether the conversation on screen is the one stored as `file`. */
export function isCurrentConversation(file) {
  return state.currentChat?.file === file;
}

// Conversations deleted this session. Background work that was already in
// flight for one (a compression call, a late image save) must not write it
// back to disk or repaint it; file names are unique, so entries never clash
// with a later chat.
const deletedChats = new Set(); // convKey

/**
 * Whether the conversation stored as `file` was deleted in this session.
 * Anything that awaits and then writes or repaints for a conversation asks
 * this again after the await.
 */
export function isDeleted(file) {
  return deletedChats.has(convKey(file));
}

/**
 * The conversation is being deleted: remember that, and drop its draft,
 * staged attachments, notice and image mode.
 */
export function markDeleted(file) {
  const key = convKey(file);
  deletedChats.add(key);
  chatDrafts.delete(key);
  pendingAttachments.delete(key);
  pendingUploads.delete(key);
  chatNotices.delete(key);
  imageModes.delete(key);
}

/** The conversation is on disk after all (a failed delete, or a file that came back with an import). */
export function unmarkDeleted(file) {
  deletedChats.delete(convKey(file));
}

// Conversations currently persisting a send/edit before generateResponse
// registers a run, preventing double-Enter / double-click / shortcut races.
const pendingSends = new Set(); // convKey

/** Whether a send or an edit of the conversation `key` is being saved, ahead of its run. */
export function sendPending(key) {
  return key != null && pendingSends.has(key);
}

/** Mark the conversation `key` as saving a send or an edit. The caller releases it in a `finally`. */
export function holdSend(key) {
  if (key != null) pendingSends.add(key);
}

/** The save of the conversation `key` is over, whichever way it went. */
export function releaseSend(key) {
  if (key != null) pendingSends.delete(key);
}

// In-flight paste/drop attachment uploads per conversation, so pressing Enter
// immediately after pasting an image awaits staging before sending.
const pendingUploads = new Map(); // convKey -> Set<Promise<unknown>>

/** Track a paste/drop upload task for `file` until it settles. */
export function trackUpload(file, promise) {
  if (!file) return promise;
  const key = convKey(file);
  let set = pendingUploads.get(key);
  if (!set) {
    set = new Set();
    pendingUploads.set(key, set);
  }
  const done = () => {
    set.delete(promise);
    if (!set.size) pendingUploads.delete(key);
  };
  set.add(promise);
  promise.then(done, done);
  return promise;
}

/** Wait for any in-flight paste/drop uploads on `file` to finish staging. */
export async function waitForUploads(file) {
  if (!file) return;
  const key = convKey(file);
  while (pendingUploads.get(key)?.size) {
    await Promise.allSettled([...pendingUploads.get(key)]);
  }
}

// Staged attachments: files the user attached to the message they are
// writing, shown as chips above the input until it is sent. The files
// themselves are already in uploads/. Kept per conversation, like the draft,
// so that switching away and back keeps them and a file that finishes
// uploading late lands in the conversation it was attached to.
/** @type {Map<string, Attachment[]>} convKey -> the staged attachments */
const pendingAttachments = new Map();

/**
 * The attachments staged for the conversation stored as `file` (a list not to be changed; empty for
 * none).
 */
export function attachmentsFor(file) {
  return file ? (pendingAttachments.get(convKey(file)) ?? []) : [];
}

/** Stage an attachment (the record an upload returned) for the conversation stored as `file`. */
export function addAttachment(file, attachment) {
  if (!file) return;
  const key = convKey(file);
  const list = pendingAttachments.get(key) ?? [];
  list.push(attachment);
  pendingAttachments.set(key, list);
}

/** Unstage the attachment at `index` of the conversation's staged list (its chip's remove button). */
export function removeAttachment(file, index) {
  if (!file) return;
  const key = convKey(file);
  const list = pendingAttachments.get(key);
  if (!list) return;
  list.splice(index, 1);
  if (!list.length) pendingAttachments.delete(key);
}

/**
 * The staged attachments of the conversation, which then has none: they go onto the message being
 * sent.
 */
export function takeAttachments(file) {
  if (!file) return [];
  const key = convKey(file);
  const list = pendingAttachments.get(key) ?? [];
  pendingAttachments.delete(key);
  return list;
}

// Image toggle, per conversation: while on, Send routes prompts to the image model
const imageModes = new Map(); // convKey -> true

/**
 * Whether the image toggle of the conversation `key` is on. Whether
 * anything can draw is another matter: `isImageMode`.
 */
export function imageModeOn(key) {
  return imageModes.get(key) === true;
}

/** Flip the image toggle of the conversation `key`. */
export function toggleImageMode(key) {
  if (imageModes.get(key)) imageModes.delete(key);
  else imageModes.set(key, true);
}

/** Switch the image toggle off in every conversation (image generation was turned off in Settings). */
export function clearImageModes() {
  imageModes.clear();
}

/** The `convKey` of the conversation on screen, or null when there is none. */
export function currentConvKey() {
  return state.currentChat ? convKey(state.currentChat.file) : null;
}

/** The chat is the one on screen, in the chat view. Re-check after every await. */
export function isOnScreen(chat) {
  return !!chat && chat === state.currentChat && state.view === 'chat';
}

/**
 * Whether the next message of the conversation on screen goes to the image
 * model: its image toggle is on, and image generation is still set up so that
 * something can draw.
 */
export function isImageMode() {
  const key = currentConvKey();
  return key != null && imageModes.get(key) === true && imageGenAvailable();
}

// The next two read and write the chat view's DOM, which is otherwise the
// business of the layers that paint it. They are here because the layers
// below those need them and cannot import upwards: an inline edit exists in the DOM only, so the
// DOM is where "is one open" is known.

/** An inline message edit is open — a full hooks.renderChat() would discard it. */
export function inlineEditOpen() {
  return !!document.querySelector('#messages .msg-edit-area');
}

/** Update the toolbar title without a rebuild (used while an edit is open). */
export function updateChatTitleInPlace(title) {
  const titleEl = document.querySelector('#chat-root .chat-title-text');
  if (titleEl) titleEl.textContent = title;
}

/** Bring the chat view back if Settings is showing. */
export function showChatView() {
  if (state.view === 'chat') return;
  state.view = 'chat';
  hooks.renderChat();
  hooks.renderSidebar();
}
