// What the modules of the chat view share: which conversation is on screen,
// and the state kept per conversation that is not part of the conversation
// itself (its unsent draft, its notice, whether its next message goes to the
// image model, whether it was deleted this session).
//
// This is the bottom layer of views/chat/: it imports none of the others.
// What it needs from above (a repaint, the sidebar, Settings) it is lent as
// `hooks`, which chat.js fills in at startup; that is what lets every other
// module ask for a repaint without importing the code that paints.

import { IS_MAC } from '../../util.js';
import { state, convKey, imageGenAvailable } from '../../state.js';

/**
 * Lent by the layers above (see initChat in chat.js):
 * renderChat(opts) repaints the conversation; jumpToMessage(index) scrolls to
 * a message and marks it; renderSidebar() repaints the sidebar;
 * openSettings(section) shows a Settings section.
 */
export const hooks = {
  renderChat: () => {},
  jumpToMessage: () => {},
  renderSidebar: () => {},
  openSettings: () => {},
};

/** Repaint `chat` if it is the conversation on screen. After an await, this is the safe way to repaint. */
export function rerender(chat, options) {
  if (isOnScreen(chat)) hooks.renderChat(options);
}

// Opening a conversation is asynchronous and the user can ask for another one
// meanwhile. Each request takes a token; one that finds a newer token when it
// comes back from an await gives way.
let selectionSeq = 0;
export function nextSelection() {
  return ++selectionSeq;
}
export function isLatestSelection(token) {
  return token === selectionSeq;
}

// Unsent input, kept per conversation so switching away and back never loses
// a draft (and never leaks one into another conversation). In-memory only.
export const chatDrafts = new Map(); // convKey -> {value, selStart, selEnd}

export function stashDraft(key, input) {
  if (input.value) chatDrafts.set(key, { value: input.value, selStart: input.selectionStart, selEnd: input.selectionEnd });
  else chatDrafts.delete(key);
}

// Stop reasons that mean "truncated by the max-tokens limit" per provider
export const LENGTH_REASONS = new Set(['length', 'max_tokens', 'MAX_TOKENS']);

// Stop reasons that mean "the provider would not answer this" per provider
export const BLOCKED_REASONS = new Set([
  'refusal', 'content_filter', 'SAFETY', 'PROHIBITED_CONTENT', 'BLOCKLIST', 'RECITATION', 'SPII', 'IMAGE_SAFETY',
]);

export const newMessages = new WeakSet(); // messages not yet on disk → append instead of rewrite

// Per-conversation notices (error banner, finish reason, trimmed count, image
// config for Retry), keyed by convKey. A background run's error must not
// bleed into the conversation on screen; it surfaces when its own
// conversation is opened.
const chatNotices = new Map(); // convKey -> {error, finishReason, trimmed, imageTurn}

export function setNotice(file, patch) {
  const key = convKey(file);
  chatNotices.set(key, { ...(chatNotices.get(key) ?? {}), ...patch });
}

/** Change part of the notice of a conversation, given the chat object. */
export function patchNotice(chat, patch) {
  if (chat) setNotice(chat.file, patch);
}

export function currentNotice() {
  const key = currentConvKey();
  return key == null ? {} : (chatNotices.get(key) ?? {});
}

/** The run of a stream event. */
export function runOf(requestId) {
  return state.runs.get(requestId);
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

export function isDeleted(file) {
  return deletedChats.has(convKey(file));
}

/** The conversation is being deleted: remember that, and drop its draft, staged attachments, notice and image mode. */
export function markDeleted(file) {
  const key = convKey(file);
  deletedChats.add(key);
  chatDrafts.delete(key);
  pendingAttachments.delete(key);
  chatNotices.delete(key);
  imageModes.delete(key);
}

/** The conversation is on disk after all (a failed delete, or a file that came back with an import). */
export function unmarkDeleted(file) {
  deletedChats.delete(convKey(file));
}

// Staged attachments, per conversation (mirrors chatDrafts so switching away
// and back preserves staged files and async attach/drop never leaks across chats).
export const pendingAttachments = new Map(); // convKey -> Attachment[]

export function attachmentsFor(file) {
  return file ? (pendingAttachments.get(convKey(file)) ?? []) : [];
}

export function addAttachment(file, attachment) {
  if (!file) return;
  const key = convKey(file);
  const list = pendingAttachments.get(key) ?? [];
  list.push(attachment);
  pendingAttachments.set(key, list);
}

export function removeAttachment(file, index) {
  if (!file) return;
  const key = convKey(file);
  const list = pendingAttachments.get(key);
  if (!list) return;
  list.splice(index, 1);
  if (!list.length) pendingAttachments.delete(key);
}

export function takeAttachments(file) {
  if (!file) return [];
  const key = convKey(file);
  const list = pendingAttachments.get(key) ?? [];
  pendingAttachments.delete(key);
  return list;
}

// Image toggle, per conversation: while on, Send routes prompts to the image model
export const imageModes = new Map(); // convKey -> true

export function currentConvKey() {
  return state.currentChat ? convKey(state.currentChat.file) : null;
}

/** The chat is the one on screen, in the chat view. Re-check after every await. */
export function isOnScreen(chat) {
  return !!chat && chat === state.currentChat && state.view === 'chat';
}

export function isImageMode() {
  const key = currentConvKey();
  return key != null && imageModes.get(key) === true && imageGenAvailable();
}

// Keyboard-shortcut hints: ⌘ on macOS, Ctrl+ elsewhere (mirrors sidebar.js)
export const MOD = IS_MAC ? '⌘' : 'Ctrl+';

/** An inline message edit is open — a full hooks.renderChat() would discard it. */
export function inlineEditOpen() {
  return !!document.querySelector('#messages .msg-edit-area');
}

/** Update the toolbar title without a rebuild (used while an edit is open). */
export function updateChatTitleInPlace(title) {
  const titleEl = document.querySelector('#chat-root .chat-title-text');
  if (titleEl) titleEl.textContent = title;
}

/** Enter/Space on a focusable non-button row activates it like a click. */
export function activateOnEnter(fn) {
  return (e) => {
    if (e.target !== e.currentTarget) return; // buttons inside the row handle their own keys
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      fn();
    }
  };
}

/** Bring the chat view back if Settings is showing. */
export function showChatView() {
  if (state.view === 'chat') return;
  state.view = 'chat';
  hooks.renderChat();
  hooks.renderSidebar();
}
