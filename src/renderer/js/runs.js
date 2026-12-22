// The replies being generated. A run is one reply (the `Run` typedef and its
// lifecycle are in model.js); `state.runs` holds the runs under way, by
// request id, and a conversation has at most one. Runs are started and
// finished by views/chat.js; this module is how everything else finds them.
// There are four ways to find a run, each for a different question:
//   - `runOf(requestId)`: a stream event names its run by request id.
//   - `runFor(file)`: is the conversation stored as `file` busy? The check to
//     make before starting anything that writes to the file, and the only one
//     that still finds the run after the conversation was loaded again as a
//     new object.
//   - `runForChat(chat)`: the run writing into this very object.
//   - `currentChatRun()` / `isCurrentChatGenerating()`: the same for the
//     conversation on screen, which is what the controls of the chat view ask.

/** @typedef {import('./model.js').Run} Run */

import { state } from './state.js';

/**
 * The run a stream event (`llm:chunk`, `llm:done`, …) belongs to, or
 * undefined when that run is over or was stopped: the event is then dropped.
 */
export function runOf(requestId) {
  return state.runs.get(requestId);
}

/** The run writing into the conversation stored as `file`, if any. */
export function runFor(file) {
  for (const run of state.runs.values()) {
    if (run.file === file) return run;
  }
  return null;
}

/** The run writing into this chat object, if any (a reloaded conversation is another object: use runFor). */
export function runForChat(chat) {
  if (!chat) return null;
  for (const run of state.runs.values()) {
    if (run.chat === chat) return run;
  }
  return null;
}

/** The run writing into the conversation on screen, if any. */
export function currentChatRun() {
  return runForChat(state.currentChat);
}

/** Whether the conversation on screen is generating. Background runs never block the UI. */
export function isCurrentChatGenerating() {
  return !!currentChatRun();
}
