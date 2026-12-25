// What is done to a message and to a conversation's list of messages, as
// plain functions on the shapes of model.js: the text of a reply and its
// alternatives, which have to change together; what a reply's attachments
// say about an attempt; and what of a message is stored. No DOM and no
// state: every function works on what it is handed (tests/messages.test.js).
//
// The chat view changes messages through these, so that an invariant of the
// file format is kept in one place: a reply's `mes` is always
// `swipes[swipe_id]` once it has alternatives.

/** @typedef {import('./model.js').Message} Message */
/** @typedef {import('./model.js').Conversation} Conversation */

/**
 * Set the text of a message: `mes`, and with it the alternative that is
 * showing, when the message has alternatives.
 * @param {Message} msg
 * @param {string} text
 */
export function setShownText(msg, text) {
  msg.mes = text;
  if (msg.swipes) msg.swipes[msg.swipe_id ?? 0] = text;
}

/**
 * Give a reply its list of alternatives, if it has none yet: the text it has
 * becomes the first and only one, and the one showing.
 * @param {Message} msg
 */
export function ensureAlternatives(msg) {
  if (!msg.swipes) {
    msg.swipes = [msg.mes];
    msg.swipe_id = 0;
  }
}

/**
 * Add an empty alternative to a reply and show it: the slot a new attempt
 * writes into. The reply must have its list (`ensureAlternatives`).
 * `sendDate` becomes the reply's `send_date`.
 * @param {Message} msg
 * @param {string} sendDate  ISO 8601
 */
export function pushAlternative(msg, sendDate) {
  msg.swipes.push('');
  msg.swipe_id = msg.swipes.length - 1;
  msg.mes = '';
  msg.send_date = sendDate;
}

/**
 * Take the last alternative off a reply and show the one before it: what
 * undoes `pushAlternative` when the attempt produced nothing. The caller has
 * checked that more than one is there.
 * @param {Message} msg
 */
export function dropLastAlternative(msg) {
  msg.swipes.pop();
  msg.swipe_id = msg.swipes.length - 1;
  msg.mes = msg.swipes[msg.swipe_id];
}

/**
 * Show the alternative at `index` of a reply's list.
 * @param {Message} msg
 * @param {number} index  within `msg.swipes`
 */
export function showAlternative(msg, index) {
  msg.swipe_id = index;
  msg.mes = msg.swipes[index];
}

/**
 * Whether a message carries more attachments than `base`, the number it had
 * before an attempt: "did this attempt add an image". A message that was
 * regenerated or given a new alternative keeps the images it had, and those
 * say nothing about the new attempt. False for no message.
 * @param {Message|null|undefined} msg
 * @param {number} [base]
 */
export function hasNewAttachments(msg, base) {
  return (msg?.extra?.attachments?.length ?? 0) > (base ?? 0);
}

/**
 * A message as it is stored: a copy without `__streaming`, which says only
 * that a reply is being written in this session and is never saved.
 * @param {Message} msg
 * @returns {Message}
 */
export function withoutStreamingFlag(msg) {
  const { __streaming, ...stored } = msg;
  return stored;
}

/**
 * The newest message of the exchange (user or assistant), ignoring non-exchange
 * `is_system` notices that foreign imports may carry. null when there is none.
 * @param {Conversation|null|undefined} chat
 * @returns {Message|null}
 */
export function lastTurnMessage(chat) {
  const messages = chat?.messages ?? [];
  for (let i = messages.length - 1; i >= 0; i--) {
    if (!messages[i].is_system) return messages[i];
  }
  return null;
}

/**
 * The index of the newest reply in a conversation, or -1 when it has none
 * (or there is no conversation). A message marked `is_system` is no reply.
 * @param {Conversation|null|undefined} chat
 */
export function lastAssistantIndex(chat) {
  const messages = chat?.messages ?? [];
  for (let i = messages.length - 1; i >= 0; i--) {
    if (!messages[i].is_user && !messages[i].is_system) return i;
  }
  return -1;
}
