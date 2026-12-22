// The developer log: a short record of what was sent and what came back,
// shown under Settings → Developer. Kept in memory only (`state.devLog`),
// and only while developer mode is on.

import { state } from './state.js';

/**
 * Add a line to the developer log (Settings → Developer). Does nothing unless
 * developer mode is on. `type` is 'REQ' (a request sent), 'RES' (its reply
 * finished), 'ERR', 'WARN' or 'INFO'; `message` is cut to 4,000 characters and
 * the log to its newest 500 lines. Announces the change with a
 * `devlog-updated` event on `document`.
 */
export function devLog(type, message) {
  if (!state.settings?.developerMode) return;
  state.devLog.push({ time: new Date().toISOString(), type, message: String(message).slice(0, 4000) });
  if (state.devLog.length > 500) state.devLog.splice(0, state.devLog.length - 500);
  document.dispatchEvent(new CustomEvent('devlog-updated'));
}
