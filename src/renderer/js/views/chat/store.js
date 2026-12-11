// Writing a conversation to disk. Three kinds of write, one rule: none of
// them throws, and none of them brings back a conversation deleted in this
// session (see saveChat).

import { toast } from '../../util.js';
import { state, devLog } from '../../state.js';
import { t } from '../../../../shared/i18n.js';
import { isDeleted, newMessages } from './session.js';

/**
 * Run one write of a conversation. Never throws: every caller goes on to
 * repaint or to finish a generation, and a rejected write (disk full, file
 * locked) used to skip all of that — leaving a Stop button with no run behind
 * it and no word to the user. The failure is reported instead; the
 * conversation stays intact in memory and the next successful rewrite carries
 * it to disk. Writes for a conversation deleted this session are dropped.
 * Resolves to whether the write happened.
 */
export async function saveChat(chat, write) {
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

/** Rewrite the conversation's file from memory (default: the one on screen). */
export async function persistChat(chat = state.currentChat) {
  if (!chat) return false;
  // The message list is taken now, not when the write runs: the two can be apart
  const messages = chat.messages.map(({ __streaming, ...m }) => m);
  return saveChat(chat, () => window.tavern.chats.rewrite(chat.file, chat.metadata, messages));
}

/**
 * Save a change to the conversation's metadata (title, instructions, summary,
 * model) without disturbing a reply being streamed: a message still waiting
 * to be appended stays out of the rewrite, so that the finishing run's append
 * cannot write it a second time.
 */
export async function persistChatMetadata(chat) {
  if (!chat) return false;
  const messages = chat.messages.filter((m) => !newMessages.has(m)).map(({ __streaming, ...m }) => m);
  return saveChat(chat, () => window.tavern.chats.rewrite(chat.file, chat.metadata, messages));
}

/** Add one message to the end of the conversation's file. */
export async function appendToChat(chat, msg) {
  const { __streaming, ...clean } = msg;
  return saveChat(chat, () => window.tavern.chats.append(chat.file, clean));
}
