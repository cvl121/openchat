// What happens to a conversation behind the user's back once a reply has
// landed: it gets a title, and when it has grown long its older part is
// folded into a summary. Both are one-shot requests (oneShot.js), and both
// give way silently if the conversation is deleted meanwhile.

import { convKey, state } from '../../state.js';
import { DEFAULT_COMPRESSION_PROMPT } from '../../prompts.js';
import { apiConfig, knownModelContext, missingKey, missingModel } from '../../config.js';
import { devLog } from '../../devLog.js';
import { isCurrentChatGenerating, runFor } from '../../runs.js';
import { completeFor, setOneShotParams } from './oneShot.js';
import { estimateTokens } from '../../tokens.js';
import { messagesAsText } from '../../format.js';
import { hooks, inlineEditOpen, isCurrentConversation, isDeleted, isOnScreen, sendPending } from './session.js';
import { messageTokens } from './messageCache.js';
import { persistChatMetadata } from './store.js';
import { renameConversation } from './conversations.js';
import { truncateChars } from '../../../../shared/text.js';

/**
 * After a conversation's first exchange, replace its placeholder title (the
 * opening words of the first message) with a short one the model writes.
 * Never overwrites a manual rename: it only runs while the title is still the
 * placeholder, and checks again after the call returns.
 * @param {import('../../model.js').Run} run  the run that just finished
 */
export async function maybeAutoTitle(run) {
  const chat = run.chat;
  if (chat.messages.length !== 2) return; // exactly the first user turn + first reply
  const placeholder = truncateChars(chat.messages.find((m) => m.is_user)?.mes ?? '', 64);
  if (chat.metadata.title && chat.metadata.title !== placeholder) return;
  const config = apiConfig(chat.metadata.model);
  if (missingKey(config) || missingModel(config)) return;
  setOneShotParams(config, 1024);
  // Not format.js's messagesAsText: a title needs only the start of each
  // message, and the two sides by role, whatever the names in the file
  const transcript = chat.messages
    .map((m) => `${m.is_user ? 'User' : 'Assistant'}: ${m.mes.slice(0, 500)}`)
    .join('\n');
  try {
    const text = (
      await completeFor(
        convKey(run.file),
        [
          // The conversation goes in tags and the language rule is spelled
          // out: handed a bare transcript and "the conversation's own
          // language", models answered an English chat with a Spanish title,
          // or took the transcript for the chat and wrote its next reply.
          {
            role: 'system',
            content:
              'You write titles for conversations. The user message holds one conversation inside <conversation> tags. ' +
              'Reply with a title for it of at most six words, written in the language the conversation itself is in ' +
              '(an English conversation gets an English title). Reply with the title only: no quotes, no trailing punctuation.',
          },
          { role: 'user', content: `<conversation>\n${transcript}\n</conversation>` },
        ],
        config
      )
    )
      ?.trim()
      .split('\n')[0] // a title is one line, whatever else came back
      .replace(/^["'“]+|["'”]+$/g, '');
    if (!text) return;
    if (isDeleted(run.file)) return;
    // Check against the authoritative copy (including an off-screen manual
    // rename persisted to disk while the title request was in flight).
    await renameConversation(chat.file, truncateChars(text, 64), { onlyIfTitle: placeholder });
  } catch (err) {
    if (err.cancelled) return; // its conversation was deleted
    devLog('INFO', `auto-title skipped: ${err.message}`); // placeholder title remains
  }
}

const COMPRESS_KEEP_RECENT = 16; // newest messages always sent verbatim

const COMPRESS_CONTEXT_FRACTION = 0.5; // also compress when the backlog outgrows this share of the context

const COMPRESS_MIN_BATCH = 4; // never spin up a call to fold fewer messages than this

// The transcript itself must fit the summarizer (it IS the chat model): cap
// each pass at this share of its context. A bigger backlog (a long
// conversation that was imported, or one that grew while compression was off)
// folds in over successive replies, one batch at a time.
const COMPRESS_INPUT_FRACTION = 0.4;

const COMPRESS_INPUT_FALLBACK_TOKENS = 8192; // when the context size is unknown/unlimited

// One compression at a time in the whole app, not per conversation: a reply
// that finishes in another conversation meanwhile is not compressed now, and
// gets its turn after that conversation's next reply.
let compressing = false;

/**
 * Fold the older part of a long conversation into its running summary
 * (`chat.metadata.summary`), in the background, so that later prompts stop
 * carrying it in full. Called after every finished reply; does nothing unless
 * compression is on and the conversation has outgrown the threshold. Never
 * runs while the conversation itself is generating, and gives up without a
 * trace if the messages it summarized changed while the model was writing.
 * @param {import('../../model.js').Conversation} chat
 */
export async function maybeCompressChat(chat) {
  const cfg = state.settings.chatCompression;
  if (!cfg?.enabled || compressing || !chat) return;
  if (isDeleted(chat.file)) return;
  if (runFor(chat.file) || sendPending(convKey(chat.file))) return; // never race the chat's own generation
  const threshold = Math.max(20, cfg.afterMessages ?? 60);
  const start = Math.min(chat.metadata.summary?.upToIndex ?? 0, chat.messages.length);
  const config = apiConfig(chat.metadata.model);
  if (missingKey(config) || missingModel(config)) return;
  // Message count alone under-triggers on long messages: a handful of big
  // turns can fill a small context and start silently trimming. Also compress
  // once the compressible backlog outgrows half the model's context window
  // (known from the model-list cache; the manual setting is the fallback).
  const p = config.params;
  const autoCtx = (p.context_size_auto ?? true) ? knownModelContext(config.provider, config.model) : 0;
  const contextSize = autoCtx > 0 ? autoCtx : p.context_size;
  const end = chat.messages.length - COMPRESS_KEEP_RECENT;
  if (end - start < COMPRESS_MIN_BATCH) return;
  // Measure only the compressible region: the recent tail is always sent
  // verbatim, so counting it would keep re-triggering a pointless tiny
  // compression every turn once the tail alone exceeds the budget.
  const backlogTokens = chat.messages
    .slice(start, end)
    .reduce((sum, m) => sum + messageTokens(m), 0);
  const overTokenBudget = contextSize > 0 && backlogTokens > contextSize * COMPRESS_CONTEXT_FRACTION;
  if (chat.messages.length - start <= threshold && !overTokenBudget) return;

  compressing = true;
  const chatRef = chat;
  try {
    // Cap the transcript to what the summarizer can actually read
    const inputBudget =
      contextSize > 0
        ? Math.max(2048, Math.floor(contextSize * COMPRESS_INPUT_FRACTION))
        : COMPRESS_INPUT_FALLBACK_TOKENS;
    let batchEnd = start;
    for (let used = 0; batchEnd < end; batchEnd++) {
      const cost = messageTokens(chat.messages[batchEnd]);
      if (batchEnd > start && used + cost > inputBudget) break;
      used += cost;
    }
    const slice = chat.messages.slice(start, batchEnd);
    // What the summary will be written from — compared after the call, when
    // the user may have deleted or edited messages in this range.
    const sliceTexts = slice.map((m) => m.mes);
    const prior = chat.metadata.summary?.text;
    const transcript = messagesAsText(slice);
    const request = [
      { role: 'system', content: cfg.prompt?.trim() || DEFAULT_COMPRESSION_PROMPT },
      {
        role: 'user',
        content:
          (prior ? `Existing summary of even earlier messages (fold it into the new summary):\n${prior}\n\n` : '') +
          // In tags, so it reads as material to summarize and not as a chat to continue
          `Conversation to summarize:\n\n<conversation>\n${transcript}\n</conversation>`,
      },
    ];
    setOneShotParams(config, 2048);
    devLog('INFO', `compressing ${slice.length}/${end - start} older messages (${overTokenBudget ? `~${backlogTokens}-token backlog > ${Math.round(COMPRESS_CONTEXT_FRACTION * 100)}% of ${contextSize}-token context` : `threshold ${threshold}`})…`);
    const text = (await completeFor(convKey(chat.file), request, config))?.trim();
    if (!text) return;
    // Deleted or generating while the summary was being written: never bring
    // a deleted chat back or race an active run on the same file.
    if (isDeleted(chatRef.file) || runFor(chatRef.file) || sendPending(convKey(chatRef.file))) return;
    // Resolve the authoritative chat object: if the chat is off-screen, reload
    // from disk so messages/edits/renames made during compression are kept.
    let target = isCurrentConversation(chatRef.file) ? state.currentChat : null;
    if (!target) {
      target = await window.tavern.chats.load(chatRef.file);
      if (isDeleted(chatRef.file) || runFor(chatRef.file) || sendPending(convKey(chatRef.file))) return;
      if (isCurrentConversation(chatRef.file)) target = state.currentChat;
    }
    // The summary stands in for messages [0, batchEnd) by index. If anything
    // in the summarized range was deleted, edited or shifted during the call
    // (a count check alone misses a delete that leaves enough messages), the
    // boundary would hide a message the summary never saw — drop this pass;
    // the next reply compresses again from the current state.
    const matchesRange = (c) =>
      (c.metadata.summary?.upToIndex ?? 0) === start &&
      (c.metadata.summary?.text ?? undefined) === prior &&
      sliceTexts.every((mes, i) => c.messages[start + i]?.mes === mes);
    if (!matchesRange(target)) return;
    const nextSummary = { text, upToIndex: batchEnd };
    target.metadata.summary = nextSummary;
    await persistChatMetadata(target);
    // If the user opened `chatRef.file` while `chats.load` + `persistChatMetadata`
    // were in flight, sync `state.currentChat.metadata.summary` so a later save
    // does not overwrite the new summary with stale metadata.
    if (isCurrentConversation(chatRef.file) && state.currentChat && state.currentChat !== target && matchesRange(state.currentChat)) {
      state.currentChat.metadata.summary = nextSummary;
      target = state.currentChat;
    }
    devLog('INFO', `compressed ${batchEnd - start} messages into a ~${estimateTokens(text)}-token summary`);
    // Never rebuild over an open inline edit — the new count shows on the
    // next render (the edit's save/cancel triggers one).
    if (isOnScreen(target) && !isCurrentChatGenerating() && !inlineEditOpen()) hooks.renderChat();
  } catch (err) {
    if (err.cancelled) return; // its conversation was deleted
    devLog('ERR', `chat compression failed: ${err.message}`);
  } finally {
    compressing = false;
  }
}
