// Changing a conversation by hand: editing a message in place
// (`editMessage`), deleting one or everything from one on (`deleteMessage`),
// taking the last change back (`chatUndo`), and branching a conversation into
// a new one (`branchFrom`).
//
// Everything here changes the conversation in memory, saves it (store.js),
// and asks for a repaint through `hooks`. All of it is refused while the
// conversation is generating: a rewrite would cross the reply's own save
// (store.js says why). "Save & Regenerate" hands over to generation.js.

import { el, clear, nowISO, MOD } from '../../util.js';
import { toast } from '../../toast.js';
import { modal } from '../../dialogs.js';
import { summaryAfterRemoval } from '../../promptBuilder.js';
import { state, userName, convKey } from '../../state.js';
import { pushUndo, popUndo } from '../../undo.js';
import { runFor, isCurrentChatGenerating } from '../../runs.js';
import { setShownText, ensureAlternatives, pushAlternative, withoutStreamingFlag, lastAssistantIndex, lastTurnMessage } from '../../messages.js';
import { t } from '../../../../shared/i18n.js';
import {
  hooks,
  nextSelection,
  isLatestSelection,
  setCurrentChat,
  patchNotice,
  currentConvKey,
  inlineEditOpen,
  isCurrentConversation,
  isDeleted,
  isOnScreen,
} from './session.js';
import { persistChat } from './store.js';
import { refreshConversations } from './conversations.js';
import { generateResponse, regenerateLast, sendPending, holdSend, releaseSend, forgetReroute } from './generation.js';

/** @typedef {import('../../model.js').Message} Message */
/** @typedef {import('../../model.js').Conversation} Conversation */

/**
 * Turn the message at `index` into an editor, in place: a text area with
 * Cancel, Save & Regenerate, and Save. The editor exists in the DOM only.
 * The next repaint removes it, which is how Cancel and Save close it, and why
 * work that finishes in the background holds its repaint back while one is
 * open (session.js `inlineEditOpen`). Refused while the conversation is
 * generating.
 *
 * Save stores the new text. Save & Regenerate also asks for a new reply from
 * this message on; what happens to the messages after it is described at
 * `saveAndRegenerate` below.
 *
 * @param {Message} msg
 * @param {number} index  its place in the conversation on screen
 */
function isCurrentChatBusy() {
  return isCurrentChatGenerating() || sendPending(currentConvKey());
}

export function editMessage(msg, index) {
  // No edits while this chat streams or saves a send, nor a second concurrent
  // inline editor (whose repaint on save/cancel would wipe the first editor)
  if (isCurrentChatBusy() || !state.currentChat || inlineEditOpen()) return;
  const messagesEl = document.getElementById('messages');
  const msgEl = messagesEl?.querySelector(`[data-index="${index}"] .msg-body`);
  if (!msgEl) return;
  clear(msgEl);
  // Pin the conversation: the handlers below await, and the user may switch
  // chats meanwhile — the save and the regenerated reply belong here.
  const chat = state.currentChat;
  const textarea = el('textarea', { rows: 6 }, msg.mes);
  // One save at a time: the handlers await between their steps, and a second
  // click landing in one of those gaps (a double-click on a large chat, whose
  // rewrite takes a while) would run the steps twice — two swipe slots pushed
  // for one new reply. The edit UI is torn down by the render that follows a
  // save, so the flag only ever needs clearing when a save throws.
  let saving = false;
  const once = (fn) => async () => {
    if (saving) return;
    saving = true;
    try {
      await fn();
    } finally {
      saving = false;
    }
  };
  const save = async () => {
    if (chat === state.currentChat) pushUndo();
    setShownText(msg, textarea.value);
    await persistChat(chat);
  };
  // Any message can be edited in place. "Save & Regenerate" additionally
  // re-runs the model from this point: the reply to the latest user message
  // regenerates in place (keeping its swipes); anywhere else the conversation
  // first rewinds to this message so the fresh response follows it. An edited
  // assistant message is kept as a swipe next to the new alternative.
  const messages = chat.messages;
  const lastAssistant = lastAssistantIndex(chat);
  const lastTurn = lastTurnMessage(chat);
  const lastIsReplyToThis =
    msg.is_user &&
    lastAssistant > index &&
    lastTurn === messages[lastAssistant] &&
    !messages.slice(index + 1, lastAssistant).some((m) => !m.is_system);
  const rewinds = index < messages.length - 1 && !lastIsReplyToThis;
  const regenTitle = msg.is_user
    ? rewinds
      ? t('chat.saveRegenRewindTitle', { mod: MOD })
      : t('chat.saveRegenTitle')
    : rewinds
      ? t('chat.saveRegenSwipeRewindTitle', { mod: MOD })
      : t('chat.saveRegenSwipeTitle');
  const saveAndRegenerate = once(async () => {
    const key = convKey(chat.file);
    if (isDeleted(chat.file) || runFor(chat.file) || sendPending(key)) return;
    holdSend(key);
    try {
      await save(); // pushes the undo snapshot the rewind below shares
      if (isDeleted(chat.file) || runFor(chat.file)) return;
      if (isCurrentConversation(chat.file) && state.currentChat !== chat) return;
      if (msg.is_user) {
        if (lastIsReplyToThis) {
          await regenerateLast({ chat, recordUndo: false });
          return;
        }
        await rewindTo(chat, index);
        if (isDeleted(chat.file) || runFor(chat.file)) return;
        await generateResponse({ chat });
        return;
      }
      await rewindTo(chat, index);
      if (isDeleted(chat.file) || runFor(chat.file)) return;
      // Keep the edit as an alternative and stream a new one beside it
      ensureAlternatives(msg);
      forgetReroute(msg);
      const prevDate = msg.send_date;
      pushAlternative(msg, nowISO());
      await generateResponse({ historyUpTo: index, intoMessage: msg, pushedSwipe: true, prevDate, chat });
    } finally {
      releaseSend(key);
    }
  });
  const saveOnly = once(async () => {
    const key = convKey(chat.file);
    if (isDeleted(chat.file) || runFor(chat.file) || sendPending(key)) return;
    holdSend(key);
    try {
      await save();
    } finally {
      releaseSend(key);
    }
    if (isOnScreen(chat)) hooks.renderChat();
  });
  // Escape cancels, ⌘/Ctrl+Enter saves — never during an IME composition,
  // where both keys belong to the candidate window
  textarea.addEventListener('keydown', (e) => {
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      hooks.renderChat();
    } else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      saveOnly();
    }
  });
  msgEl.append(
    el('div', { class: 'msg-edit-area' }, textarea),
    el(
      'div',
      { class: 'msg-edit-actions' },
      el('button', { class: 'btn btn-small', onclick: () => hooks.renderChat() }, t('common.cancel')),
      el('button', { class: 'btn btn-small', title: regenTitle, onclick: saveAndRegenerate }, t('chat.saveRegenerate')),
      el('button', { class: 'btn btn-primary btn-small', title: t('chat.saveOnlyTitle'), onclick: saveOnly }, t('common.save'))
    )
  );
  textarea.focus();
  // The editor is taller than the message it replaced; its buttons can end up
  // under the composer
  msgEl.scrollIntoView({ block: 'nearest' });
}

/**
 * Keep the compression summary consistent after `count` messages starting at
 * `from` were removed (call after the splice): the boundary shifts with a
 * removal inside the summarized region, and a removal that crosses it — or
 * rewinds the conversation into it — drops the summary (summaryAfterRemoval
 * has the rules). The undo snapshot the caller pushed restores it.
 */
function trimSummaryAfterRemoval(chat, from, count) {
  const summary = summaryAfterRemoval(chat.metadata.summary, from, count, chat.messages.length);
  if (summary) chat.metadata.summary = summary;
  else delete chat.metadata.summary;
}

/**
 * The message list was cut or restored by hand: the per-conversation banners
 * (failed request, reply cut off at the token limit) described a reply that
 * may no longer be the last one. Left up, "Continue" or "Retry" would act on
 * whichever older reply moved into its place.
 */
function clearStaleNotices(chat) {
  patchNotice(chat, { error: null, finishReason: null });
}

/** Drop every message after `index` (the caller has pushed the undo snapshot). */
async function rewindTo(chat, index) {
  const removed = chat.messages.length - index - 1;
  if (removed <= 0) return 0;
  chat.messages.splice(index + 1);
  trimSummaryAfterRemoval(chat, index + 1, removed);
  clearStaleNotices(chat);
  await persistChat(chat);
  toast(t('chat.rewound', { count: removed, mod: MOD }));
  return removed;
}

/** Cancel / only this message / this and everything after. */
function deleteScopeDialog(after) {
  return new Promise((resolve) => {
    const content = el(
      'div',
      {},
      el('p', { class: 'confirm-message' }, t('chat.deleteScopeMessage', { count: after })),
      el(
        'div',
        { class: 'modal-actions' },
        el('button', { class: 'btn', onclick: () => done(null) }, t('common.cancel')),
        el('button', { class: 'btn', onclick: () => done(false) }, t('chat.deleteThisOnly')),
        el('button', { class: 'btn btn-danger', onclick: () => done(true) }, t('chat.deleteThisAndAfter', { count: after }))
      )
    );
    const overlay = modal(content, { width: 460, onClose: () => resolve(null) });
    function done(result) {
      resolve(result);
      overlay.close();
    }
  });
}

/**
 * Delete one message, or — for a message in the middle of the conversation —
 * offer to delete it together with everything after it. `fromHere` skips the
 * dialog: true deletes from here, false deletes only this message.
 */
export async function deleteMessage(index, { fromHere = null } = {}) {
  // Same rule as editMessage/swipeAt: no array mutation while this chat
  // streams — the run's append/rewrite would race the delete on disk
  if (isCurrentChatBusy() || !state.currentChat) return;
  const chat = state.currentChat;
  const target = chat.messages[index];
  if (!target) return;
  const after = chat.messages.length - index - 1;
  let scope = fromHere;
  if (scope === null) scope = after > 0 ? await deleteScopeDialog(after) : false;
  if (scope === null) return; // cancelled
  // The dialog awaited: the user may have switched chats or started a reply,
  // or the list changed under the dialog (undo and regenerate have shortcuts)
  // — the index must still name the message the trash button belonged to
  if (chat !== state.currentChat || isCurrentChatBusy() || chat.messages[index] !== target) return;
  pushUndo();
  const count = scope ? chat.messages.length - index : 1;
  chat.messages.splice(index, count);
  trimSummaryAfterRemoval(chat, index, count);
  clearStaleNotices(chat);
  await persistChat(chat);
  if (isOnScreen(chat)) hooks.renderChat();
  if (count > 1) toast(t('chat.deletedCount', { count, mod: MOD }));
}

/**
 * Undo (⌘Z / Ctrl+Z outside a text field): take back the last change to the conversation's
 * messages, and save.
 */
export async function chatUndo() {
  // Undo swaps the messages array for a snapshot clone — never while a run
  // is streaming into the live array or a send is persisting.
  if (isCurrentChatBusy() || !state.currentChat) return;
  const chat = state.currentChat;
  if (popUndo()) {
    clearStaleNotices(chat);
    await persistChat();
    if (isOnScreen(chat)) hooks.renderChat();
    toast(t('chat.undone'));
  }
}

/** Copy messages 0..index into a fresh chat file and switch to it. */
export async function branchFrom(index) {
  if (isCurrentChatBusy() || !state.currentChat) return;
  const src = state.currentChat;
  const token = nextSelection(); // a branch is a chat switch like any other
  let branch;
  try {
    branch = await window.tavern.chats.create(userName());
  } catch (err) {
    toast(t('chat.saveFailed', { msg: err.message }), 'error');
    return;
  }
  // Deep copies: the branch must not share swipe lists or attachment records
  // with the conversation it was cut from
  const messages = src.messages.slice(0, index + 1).map((m) => structuredClone(withoutStreamingFlag(m)));
  const metadata = {
    ...branch.metadata,
    ...(src.metadata.title ? { title: `${src.metadata.title}${t('chat.branchSuffix')}` } : {}),
    // The conversation's own settings carry over: its instructions and the
    // model it was talking to
    ...(src.metadata.authorsNote ? { authorsNote: structuredClone(src.metadata.authorsNote) } : {}),
    ...(src.metadata.model ? { model: structuredClone(src.metadata.model) } : {}),
    branchedFrom: { file: src.file, index },
  };
  // Branches never inherit the source's compression summary — the copied
  // messages are all present verbatim.
  delete metadata.summary;
  const branched = { file: branch.file, metadata, messages };
  if (!(await persistChat(branched))) return; // reported; stay on the source chat
  // The user opened something else meanwhile: the branch is saved and
  // listed, just not shown
  if (!isLatestSelection(token)) {
    await refreshConversations();
    return;
  }
  setCurrentChat(branched);
  await refreshConversations();
  if (isOnScreen(branched)) hooks.renderChat({ scrollBottom: true });
  toast(t('chat.branched'));
}
