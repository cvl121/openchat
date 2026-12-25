// Writing a conversation to disk.
//
// ## What is saved when
//
// A conversation's file is a header line (its metadata) and one line per
// message. The Rust side offers two writes: `chats.append` adds one message
// line at the end, and `chats.rewrite` replaces the whole file with the
// metadata and the messages it is handed. The page keeps the conversation in
// memory (`state.currentChat`, or a run's `chat`) and decides which to use:
//
//   - The user's message is appended the moment it is sent (generation.js
//     `sendMessage`). The first message of a conversation also gives it its
//     title, which is in the header: that send rewrites the file instead.
//   - A reply is written once, when it has finished (`finishGeneration`).
//     Nothing is saved while it streams. A new reply is appended; a reply
//     that changed a message already in the file (regenerate, continue, a new
//     alternative) rewrites the file. An attempt that produced nothing is
//     undone in memory first, and what is left is saved the same way.
//   - Editing and deleting messages, Undo, and paging to another alternative
//     rewrite the file (`persistChat`).
//   - A change to the metadata alone (title, instructions, summary, model)
//     rewrites the file through `persistChatMetadata`.
//
// From the moment a new reply is added to the conversation until it is
// appended, it is in memory only. session.js's `newMessages` holds exactly
// those messages. It is what tells `finishGeneration` to append and not to
// rewrite, and what `persistChatMetadata` leaves out of its rewrite: written
// there, the reply would be in the file twice once its append follows. For
// the same reason, everything that rewrites the messages is refused while the
// conversation is generating (generation.js and editing.js ask
// `isCurrentChatGenerating` first).
//
// The page does not wait for one write before it asks for the next:
// bridge.js hands the commands on a conversation's file to the Rust side one
// after the other, in the order the page asked, so a rewrite followed at once
// by an append reaches the file in that order.
//
// Every write goes through `guardedWrite`, which holds two rules: a write never
// throws, and it never brings back a conversation deleted in this session.

/** @typedef {import('../../model.js').Conversation} Conversation */
/** @typedef {import('../../model.js').Message} Message */

import { toast } from '../../toast.js';
import { state } from '../../state.js';
import { devLog } from '../../devLog.js';
import { runForChat } from '../../runs.js';
import { t } from '../../../../shared/i18n.js';
import { withoutStreamingFlag } from '../../messages.js';
import { isDeleted, newMessages } from './session.js';

/**
 * Run one write of a conversation: `write` is the call that does it. Never
 * throws: every caller goes on to repaint or to finish a generation, and a
 * write that rejected (disk full, file locked) would skip all of that, leaving
 * a Stop button with no run behind it and no word to the user. The failure is
 * reported instead (a toast, the developer log); the conversation stays
 * intact in memory and the next successful rewrite carries it to disk. A
 * write for a conversation deleted in this session is dropped.
 * Resolves to whether the write happened.
 * @param {Conversation} chat
 * @param {() => Promise<unknown>} write
 * @returns {Promise<boolean>}
 */
async function guardedWrite(chat, write) {
  if (!chat || isDeleted(chat.file)) return false;
  try {
    await write();
    return true;
  } catch (err) {
    devLog('ERR', `could not save chat ${chat.file}: ${err.message}`);
    toast(t('chat.saveFailed', { msg: err.message }), 'error');
    return false;
  }
}

/**
 * Rewrite the conversation's file from memory: its metadata and every message
 * (default: the conversation on screen). Not for a conversation that is
 * generating; see the header. Resolves to whether it was written.
 */
export async function persistChat(chat = state.currentChat) {
  if (!chat) return false;
  // The message list is taken now, not when the write runs: the two can be apart
  const messages = chat.messages.map((m) => withoutStreamingFlag(m));
  return guardedWrite(chat, () => window.tavern.chats.rewrite(chat.file, chat.metadata, messages));
}

/**
 * Reconstruct an existing message's pre-attempt state while a run (regenerate,
 * swipe, continue) is actively mutating it in memory, so a mid-stream metadata
 * save never commits cleared or half-streamed text to disk.
 */
function snapshotBeforeRun(msg, run) {
  const copy = structuredClone(withoutStreamingFlag(msg));
  if (run.pushedSwipe && copy.swipes?.length > 1) {
    copy.swipes.pop();
    copy.swipe_id = copy.swipes.length - 1;
    copy.mes = copy.swipes[copy.swipe_id];
  } else if (run.prevMes != null) {
    copy.mes = run.prevMes;
    if (copy.swipes) copy.swipes[copy.swipe_id ?? 0] = run.prevMes;
  }
  if (run.prevDate) copy.send_date = run.prevDate;
  if (run.prevSources !== undefined) {
    copy.extra = copy.extra ?? {};
    copy.extra.sources = structuredClone(run.prevSources);
  } else if (copy.extra?.sources) {
    delete copy.extra.sources;
  }
  if (run.prevAttachments !== undefined) {
    if (run.prevAttachments) {
      copy.extra = copy.extra ?? {};
      copy.extra.attachments = structuredClone(run.prevAttachments);
    } else if (copy.extra?.attachments) {
      delete copy.extra.attachments;
    }
  }
  if (run.prevCost !== undefined) {
    if (run.prevCost) {
      copy.extra = copy.extra ?? {};
      copy.extra.cost = structuredClone(run.prevCost);
    } else if (copy.extra?.cost) {
      delete copy.extra.cost;
    }
  }
  return copy;
}

/**
 * Save a change to the conversation's metadata (title, instructions, summary,
 * model) without disturbing a reply being streamed: a brand-new message still
 * waiting to be appended stays out of the rewrite, and an existing message
 * being regenerated/swiped/continued is written in its pre-attempt state.
 */
export async function persistChatMetadata(chat) {
  if (!chat) return false;
  const activeRun = runForChat(chat);
  const messages = chat.messages
    .filter((m) => !newMessages.has(m))
    .map((m) => (activeRun && m === activeRun.msg ? snapshotBeforeRun(m, activeRun) : withoutStreamingFlag(m)));
  return guardedWrite(chat, () => window.tavern.chats.rewrite(chat.file, chat.metadata, messages));
}

/** Add one message to the end of the conversation's file. Resolves to whether it was written. */
export async function appendToChat(chat, msg) {
  const clean = withoutStreamingFlag(msg);
  return guardedWrite(chat, () => window.tavern.chats.append(chat.file, clean));
}
