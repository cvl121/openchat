// Undo for the conversation on screen: snapshots of its messages, taken
// before each change the user can take back (send, edit, delete, regenerate),
// and put back by Undo. The stack is `state.undoStack`; it belongs to the
// conversation on screen and is emptied when another one takes its place
// (views/chat/session.js `setCurrentChat`). No DOM.

import { state } from './state.js';

// Depth-capped AND byte-capped: each snapshot is a full copy of the chat, so
// ten snapshots of a 20 MB conversation would quietly retain 200 MB.
const UNDO_MAX_DEPTH = 10;
const UNDO_MAX_BYTES = 50 * 1024 * 1024;

// Each snapshot keeps a reference to the live message object next to its
// serialized fields, so popUndo can restore *in place*: chat.js caches
// rendered markdown, measured heights and reasoning text in WeakMaps keyed
// by message identity, and swapping in a fresh clone would orphan them all.
//
// The compression summary rides along: it stands in for messages by index
// (upToIndex), so it is only meaningful next to the message list it was
// written for. Deletes and rewinds shift or drop it; undoing them has to put
// back the summary that matched the restored messages.

/**
 * Remember the messages (and the summary) of the conversation on screen as
 * they are now. Call it before a change the user can undo. The stack belongs
 * to the conversation on screen: whoever replaces `state.currentChat` empties it.
 */
export function pushUndo() {
  if (!state.currentChat) return;
  const snapshot = state.currentChat.messages.map((msg) => ({ msg, json: JSON.stringify(msg) }));
  snapshot.summary = JSON.stringify(state.currentChat.metadata?.summary ?? null);
  snapshot.bytes = snapshot.reduce((sum, s) => sum + s.json.length, 0) + snapshot.summary.length;
  state.undoStack.push(snapshot);
  if (state.undoStack.length > UNDO_MAX_DEPTH) state.undoStack.shift();
  let bytes = state.undoStack.reduce((sum, s) => sum + s.bytes, 0);
  while (state.undoStack.length > 1 && bytes > UNDO_MAX_BYTES) {
    bytes -= state.undoStack.shift().bytes;
  }
}

/**
 * Put the conversation on screen back to the newest snapshot, in memory only:
 * the caller saves and repaints. Returns false when there was nothing to undo.
 */
export function popUndo() {
  if (!state.undoStack.length || !state.currentChat) return false;
  const snapshot = state.undoStack.pop();
  state.currentChat.messages = snapshot.map(({ msg, json }) => {
    const fields = JSON.parse(json);
    for (const key of Object.keys(msg)) if (!(key in fields)) delete msg[key];
    return Object.assign(msg, fields);
  });
  const summary = snapshot.summary ? JSON.parse(snapshot.summary) : null;
  if (state.currentChat.metadata) {
    if (summary) state.currentChat.metadata.summary = summary;
    else delete state.currentChat.metadata.summary;
  }
  return true;
}
