// The unread flags: which conversations have a reply the user has not seen.
// A reply that lands while its conversation is in the background (or while
// the window is hidden) sets the flag; opening the conversation clears it.
// The sidebar shows a dot for each.
//
// Kept in the settings, so that the flags outlast the session:
// settings.unreadConversations is {"Assistant/<file>.jsonl": true}, keyed by
// `convKey`.

import { state, convKey, scheduleSettingsSave } from './state.js';

/** Flag the conversation stored as `file` as having a reply the user has not seen. */
export function markUnread(file) {
  (state.settings.unreadConversations ??= {})[convKey(file)] = true;
  scheduleSettingsSave();
}

/** Take the unread flag off the conversation stored as `file` (it was opened, or deleted). */
export function clearUnread(file) {
  const key = convKey(file);
  if (state.settings?.unreadConversations?.[key]) {
    delete state.settings.unreadConversations[key];
    scheduleSettingsSave();
  }
}

/** Whether the conversation stored as `file` has a reply the user has not seen. */
export function isUnread(file) {
  return !!state.settings?.unreadConversations?.[convKey(file)];
}
