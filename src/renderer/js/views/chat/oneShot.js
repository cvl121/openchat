// Requests made for a conversation in the background, whose answer comes in
// one piece: its title, its compression summary.

import { uuid } from '../../util.js';

/**
 * Set the generation parameters of `config` for a background one-shot (a
 * title, a summary). Changes `config.params` in place: pass a config made for
 * this request (config.js `apiConfig` returns a fresh one).
 *
 * The cap is far above what the answer needs: on a reasoning model thinking
 * is billed against it first, and a cap sized for the answer alone (24 tokens
 * for a title) comes back empty. The answer itself stays as short as the
 * prompt asks, so the cap costs nothing. A raised reasoning effort is not
 * carried over: it would spend the chat's thinking budget on a title.
 */
export function setOneShotParams(config, maxTokens) {
  config.params.max_tokens = maxTokens;
  if (config.params.reasoning_effort !== 'none') config.params.reasoning_effort = 'auto';
}

// One-shot completions working for a conversation in the background (its
// title, its compression summary). Registered by conversation so that
// deleting it can cancel them: they have nowhere to land.
const oneShots = new Map(); // request id -> convKey

// Request ids cancelled on purpose; the rejection that follows is expected
const cancelledCompletions = new Set();

/**
 * llm.complete on behalf of the conversation `key`. A call cancelled because
 * that conversation was deleted rejects with `err.cancelled` set, so callers
 * can tell it from a real failure and stay quiet.
 */
export async function completeFor(key, messages, config) {
  const requestId = uuid();
  oneShots.set(requestId, key);
  try {
    return await window.tavern.llm.complete(messages, config, requestId);
  } catch (err) {
    if (cancelledCompletions.has(requestId)) err.cancelled = true;
    throw err;
  } finally {
    oneShots.delete(requestId);
    cancelledCompletions.delete(requestId);
  }
}

/** Cancel every one-shot completion still running for the conversation `key`. */
export function cancelOneShots(key) {
  for (const [requestId, owner] of oneShots) {
    if (owner !== key) continue;
    cancelledCompletions.add(requestId);
    window.tavern.llm.stop(requestId).catch(() => {});
  }
}
