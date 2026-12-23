// The prompts the app itself supplies: the system prompt every conversation
// is sent with, and what the model is told when it compresses a conversation.
// Each has a default, used while the user has set none in Settings.

import { state } from './state.js';

/** The system prompt while the user has set none (Settings → General); see `chatSystemPrompt`. */
export const DEFAULT_CHAT_SYSTEM_PROMPT =
  'You are a helpful assistant. Answer clearly and concisely, using markdown when it helps.';

/**
 * What the model is told when it folds older messages into a conversation's
 * summary, while the user has set no prompt of their own (views/chat/background.js).
 *
 * Structured sections survive repeated re-folding far better than free prose:
 * each compression pass rewrites the summary, and prose drifts while labeled
 * facts mostly carry over verbatim. The sections are those of a working
 * conversation with an assistant: what is being done, what was settled, what
 * was produced, and what is still open.
 */
export const DEFAULT_COMPRESSION_PROMPT =
  'Compress the conversation into a structured brief so that it can continue seamlessly. Use exactly these sections:\n' +
  'GOAL: what the user is working on or trying to find out, and any background they gave about themselves.\n' +
  'FACTS: established facts, decisions, preferences, and constraints, one per line.\n' +
  'WORK: code, text, or other results produced so far, with their current state. ' +
  'Keep exact names, identifiers, numbers, commands, file paths, and URLs.\n' +
  'OPEN: unanswered questions, pending tasks, and agreed next steps.\n' +
  'LATEST: what the most recent messages were about.\n' +
  'Leave out a section that has nothing to say. ' +
  'When folding in an existing summary, keep its still-relevant lines and update the rest. ' +
  'No commentary outside the sections. Keep it under 350 words.';

/** The system prompt every conversation is sent with: the user's, or the default. Never empty. */
export function chatSystemPrompt() {
  return state.settings?.chatSystemPrompt?.trim() || DEFAULT_CHAT_SYSTEM_PROMPT;
}
