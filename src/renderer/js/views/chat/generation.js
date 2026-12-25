// Generating replies: everything from the Send button to a finished reply
// saved in its conversation.
//
//   - asking for a reply: `sendMessage`, `regenerateLast`, `continueLast`,
//     `swipeAt` (a reply's alternatives), `retryLast`; all of them end in
//     `generateResponse`, which registers the run, builds the prompt and sends
//     the request
//   - receiving it: the handlers of the stream events (`listenToStream`)
//   - ending it: `finishGeneration`, the one place a run is finished, with
//     `undoEmptyAttempt` for an attempt that produced nothing and `replyCost`
//     for what it used; `stopGeneration` for the Stop button
//
// A run is described in model.js (the `Run` typedef and its lifecycle), what
// is saved when in store.js. This module changes the conversation in memory,
// saves it, and asks for a repaint through `hooks`; it builds no part of the
// page itself. The text that streams in is painted by streaming.js.

import { uuid, nowISO } from '../../util.js';
import { toast } from '../../toast.js';
import { estimateTokens } from '../../tokens.js';
import { state, userName, convKey } from '../../state.js';
import { apiConfig, missingKey, missingModel, PROVIDERS, imageApiConfig, imageGenAvailable, knownModelPricing } from '../../config.js';
import { devLog } from '../../devLog.js';
import { pushUndo } from '../../undo.js';
import { runFor, runForChat, isCurrentChatGenerating, runOf } from '../../runs.js';
import { markUnread } from '../../unread.js';
import { imageFollowupAction, decorateModelError, imageHintMessage } from '../../imageFlow.js';
import {
  setShownText,
  ensureAlternatives,
  pushAlternative,
  dropLastAlternative,
  showAlternative,
  hasNewAttachments,
  lastAssistantIndex,
  lastTurnMessage,
} from '../../messages.js';
import { t } from '../../../../shared/i18n.js';
import { truncateChars } from '../../../../shared/text.js';
import { ASSISTANT_NAME } from '../../../../shared/assistant.js';
import {
  hooks,
  newMessages,
  clearDraft,
  imageModeOn,
  isImageMode,
  attachmentsFor,
  takeAttachments,
  waitForUploads,
  sendPending,
  holdSend,
  releaseSend,
  setNotice,
  patchNotice,
  currentNotice,
  currentConvKey,
  isCurrentConversation,
  isDeleted,
  isOnScreen,
  inlineEditOpen,
} from './session.js';
import { persistChat, appendToChat } from './store.js';
import { refreshConversations } from './conversations.js';
import { buildChatPrompt, resolveContextSize } from './prompt.js';
import { maybeAutoTitle, maybeCompressChat } from './background.js';
import { recordRecentModel } from './dialogs/modelSwitcher.js';
import { queueStreamRepaint, addReasoning, resetThinking } from './streaming.js';

/** @typedef {import('../../model.js').Message} Message */
/** @typedef {import('../../model.js').Conversation} Conversation */
/** @typedef {import('../../model.js').Run} Run */
/** @typedef {import('../../model.js').Source} Source */

// Generated images are saved through an async IPC round trip before they are
// attached to the message. The stream's end must not be judged (image
// placeholder handling, "did this attempt produce anything") while a save is
// still in flight, so each run tracks its saves and the finish waits for
// them — bounded, so a save that never answers cannot leave the run stuck.
const IMAGE_SAVE_WAIT_MS = 15000;
function imagesSettled(run) {
  if (!run.imageTasks?.length) return null;
  let timer;
  const timeout = new Promise((resolve) => {
    timer = setTimeout(resolve, IMAGE_SAVE_WAIT_MS);
  });
  return Promise.race([Promise.allSettled(run.imageTasks), timeout]).finally(() => clearTimeout(timer));
}

// Placeholder replies that were already handed to the image model once: a
// reply is handed over at most once, or two models that both answer with a
// placeholder would pass it back and forth for ever.
const reroutedMessages = new WeakSet();

/** Let a message be handed to the image model again: a new attempt at it is starting. */
export function forgetReroute(msg) {
  reroutedMessages.delete(msg);
}

// --- The stream events ---------------------------------------------------------
// While a request runs, the Rust side sends events that name it by
// `requestId`: any number of `llm:chunk` (more text), `llm:reasoning` (more
// thinking) and `llm:image` (an image the model produced), then one
// `llm:done` or `llm:error`. An event whose run is gone (stopped, its
// conversation deleted) is dropped: `runOf` finds nothing.

/** Start listening to the stream events. Called once, by initChat. */
export function listenToStream() {
  window.tavern.on('llm:chunk', onChunk);
  window.tavern.on('llm:reasoning', onReasoning);
  window.tavern.on('llm:done', onDone);
  window.tavern.on('llm:error', onError);
  window.tavern.on('llm:image', onImage);
}

/**
 * `llm:chunk`: more text of a reply. Chunks can arrive far faster than 60fps;
 * re-rendering markdown per token is O(n²) over a long response, so the
 * repaint is coalesced to one per animation frame (streaming.js).
 */
function onChunk({ requestId, text }) {
  const run = runOf(requestId);
  if (!run) return;
  const msg = run.msg;
  msg.mes += text;
  if (msg.swipes) msg.swipes[msg.swipe_id ?? 0] = msg.mes;
  // Background conversations accumulate text only; no DOM to update
  if (run.chat !== state.currentChat) return;
  queueStreamRepaint(run);
}

/**
 * `llm:reasoning`: more of a reasoning model's thinking. It is accumulated
 * per message and the open thinking block repainted with the same
 * frame-coalescing as content chunks.
 */
function onReasoning({ requestId, text }) {
  const run = runOf(requestId);
  if (!run) return;
  const msg = run.msg;
  addReasoning(msg, text);
  if (run.chat !== state.currentChat) return;
  // Hidden thinking still accumulates (for the budget-exhausted notice),
  // but the streaming dots stay up instead of an empty repaint.
  if (state.settings.showThinking === false) return;
  queueStreamRepaint(run);
}

/**
 * `llm:done`: the request has ended without an error. Decides what the reply
 * amounts to before it is finished: cut off at the token limit, nothing but
 * an image placeholder (handed to the image model, once), empty or blocked.
 */
async function onDone({ requestId, finishReason, usage }) {
  const run = runOf(requestId);
  if (!run) return;
  if (usage) run.usage = usage; // provider-reported token counts, when available
  // An image that arrived just before the end is still being saved: wait,
  // or a "<image>" echo next to a real image would be taken for a failed
  // image turn and re-routed (a second, paid generation).
  const pendingImages = imagesSettled(run);
  if (pendingImages) {
    await pendingImages;
    if (!state.runs.has(requestId)) return; // stopped or deleted meanwhile
  }
  setNotice(run.file, { finishReason: finishReason ?? null });
  // A reasoning model that hit max-tokens with no visible reply spent the
  // whole budget thinking — this notice explains what happened and how to
  // fix it. Not conditional on thinking text having arrived: Claude and
  // others think without streaming any of it, and the empty reply is then
  // the only sign.
  const producedImages = hasNewAttachments(run.msg, run.baseAttachments);
  if (LENGTH_REASONS.has(finishReason) && run.msg && !run.msg.mes.trim() && !producedImages) {
    setNotice(run.file, { error: t('chat.thinkingExhausted') });
  }
  if (LENGTH_REASONS.has(finishReason)) {
    devLog('INFO', `response truncated by max-tokens limit (finish_reason: ${finishReason})`);
  }
  // Image-capable chat models asked for an image in a text-only request
  // answer with a bare "<image>" placeholder instead of text. Strip the
  // token when a real image also arrived; otherwise re-run the turn against
  // the configured image model so the user gets what they asked for.
  const msg = run.msg;
  const action = imageFollowupAction(msg?.mes, {
    // Images THIS attempt produced — not ones a regenerated message kept
    hasImages: hasNewAttachments(msg, run.baseAttachments),
    // Only re-route to a provider that can actually draw
    imageGenEnabled: imageGenAvailable(),
    alreadyRerouted: msg ? reroutedMessages.has(msg) : false,
  });
  if (action !== 'none') devLog('INFO', `image placeholder response ("${msg.mes.trim()}") → ${action}`);
  if (action === 'strip') {
    setShownText(msg, '');
  } else if (action === 'reroute') {
    reroutedMessages.add(msg);
    setShownText(msg, '');
    const idx = run.chat.messages.indexOf(msg);
    state.runs.delete(requestId);
    // The re-routed attempt inherits what the original one did to the
    // message (pushed a swipe slot, cleared existing text): if it fails
    // too, the cleanup has to undo THAT — without the hints the message
    // would look brand new and be dropped, swipes and all.
    await generateResponse({
      historyUpTo: idx,
      intoMessage: msg,
      configOverride: imageApiConfig(),
      chat: run.chat,
      pushedSwipe: run.pushedSwipe,
      prevMes: run.prevMes,
      prevDate: run.prevDate,
      prevSources: run.prevSources,
      prevAttachments: run.prevAttachments,
      prevCost: run.prevCost,
    });
    // The reroute may have bailed before sending (e.g. no image key):
    // nothing will ever finish this message, so clear the phantom
    // streaming state ourselves. generateResponse already undid the
    // attempt (restored the text, popped the swipe, or dropped a new reply).
    if (msg.__streaming && !runFor(run.file)) {
      delete msg.__streaming;
      newMessages.delete(msg);
      await persistChat(run.chat);
      if (isOnScreen(run.chat)) hooks.renderChat();
      else hooks.renderSidebar();
    }
    return;
  } else if (action === 'hint') {
    if (msg) setShownText(msg, msg.mes.slice(0, run.baseLength ?? 0));
    setNotice(run.file, { finishReason: null, error: imageHintMessage() });
    await finishGeneration(run, { failed: true });
    return;
  }
  // Nothing came back and the token limit is not why (that has its own
  // notice above): say so, and take it for a failed attempt. A blank reply
  // is not kept, and one that was being replaced is put back.
  const addedText = msg ? msg.mes.slice(run.baseLength ?? 0).trim() : '';
  const empty = !!msg && !addedText && !producedImages && !LENGTH_REASONS.has(finishReason);
  if (empty) {
    setNotice(run.file, {
      finishReason: null,
      error: BLOCKED_REASONS.has(finishReason) ? t('chat.replyBlocked', { reason: finishReason }) : t('chat.replyEmpty'),
    });
  }
  await finishGeneration(run, { failed: empty });
}

/** `llm:error`: the request failed, or was stopped (`aborted`, which is no failure to report). */
async function onError({ requestId, error, aborted }) {
  const run = runOf(requestId);
  if (!run) return;
  devLog('ERR', error);
  if (!aborted) {
    setNotice(run.file, {
      error: decorateModelError(error, { imageTurn: !!run.configOverride }),
    });
  }
  await finishGeneration(run, { failed: !aborted, aborted });
}

/** `llm:image`: an image the model produced. It is saved to uploads/ and attached to the reply. */
async function onImage({ requestId, dataURL }) {
  const run = runOf(requestId);
  if (!run) return;
  const msg = run.msg;
  if (!msg || msg.is_user) return;
  const save = window.tavern.files.saveUpload('generated', dataURL).then((saved) => {
    msg.extra = msg.extra ?? {};
    (msg.extra.attachments ??= []).push({ file: saved.file, name: saved.name, mime: saved.mime, kind: 'image' });
  });
  // The run's finish waits for this (see imagesSettled); never rejects there
  (run.imageTasks ??= []).push(save.catch(() => {}));
  try {
    await save;
    if (isDeleted(run.file)) return;
    // A run that is already gone (its wait timed out) persisted the message
    // without this image. If another run now owns the conversation, its own
    // finish writes the message — a rewrite here would put a reply that is
    // still pending append on disk twice.
    if (!state.runs.has(requestId) && !runForChat(run.chat) && run.chat.messages.includes(msg)) {
      await persistChat(run.chat);
    }
    if (isOnScreen(run.chat) && !inlineEditOpen()) hooks.renderChat();
  } catch (err) {
    devLog('ERR', `Could not save generated image: ${err.message}`);
  }
}

/**
 * End a run: the one place a reply is finished, whether it completed, failed
 * or was stopped. Takes the run out of `state.runs`, decides what is kept of
 * its message, records the cost, saves, and repaints.
 *
 * `failed`: the request produced no usable reply (an error; an empty or
 * blocked reply). `aborted`: the user stopped it. In both cases an attempt
 * that added nothing is undone (`undoEmptyAttempt`); text that had arrived
 * before the stop or the error is kept and saved.
 *
 * Called by the `llm:done` and `llm:error` handlers, by generateResponse
 * when `send` rejects, and by stopGeneration. An error can arrive as the
 * event and as the rejection both: only the first call finds the run still
 * registered and does the work.
 *
 * In order: wait for images still being saved; unregister the run; clear
 * `__streaming`; undo an empty attempt; put the cost on the message; save
 * (a new message is appended, anything else rewrites the file: see
 * store.js); mark the conversation unread if the user is not looking at
 * it; reload the conversation list; repaint if the conversation is on
 * screen; then, in the background, compression and the automatic title.
 *
 * @param {Run} run
 * @param {{failed?: boolean, aborted?: boolean}} [outcome]
 */
async function finishGeneration(run, { failed = false, aborted = false } = {}) {
  // An image this run produced may still be on its way to disk: wait for it
  // before deciding whether the attempt left anything worth keeping. Only
  // then — with no pending image there is no await here, and the run is
  // unregistered synchronously (stopGeneration relies on that).
  const pendingImages = imagesSettled(run);
  if (pendingImages) await pendingImages;
  // Both the llm:error push event and the rejected llm:send invoke can land
  // here for the same request — only the first one does the work.
  if (!state.runs.has(run.requestId)) return;
  state.runs.delete(run.requestId);
  const chat = run.chat;
  const msg = run.msg;
  let wasNew = false;
  // The attempt produced nothing and the message is back to what it was
  // before (or gone): nothing below may treat it as a fresh reply.
  let undone = false;
  if (msg) {
    delete msg.__streaming;
    wasNew = newMessages.has(msg);
    newMessages.delete(msg);
    // A run that failed or was stopped before any text arrived leaves nothing
    // worth keeping (an image reply with no caption still counts as content).
    if (failed || aborted) undone = undoEmptyAttempt(msg, chat, run);
  }
  const newText = msg ? msg.mes.slice(run.baseLength ?? 0) : '';
  const addedImages = hasNewAttachments(msg, run.baseAttachments);
  const hasOutput = !!msg && (!!newText.trim() || addedImages);
  // The cost estimate rides on the message itself, so persisting it costs no
  // extra writes (the append below carries it). Token counts are exact when
  // the provider reported usage, chars/4 estimates otherwise. Dollars come
  // from the provider's own charge when reported (OpenRouter), else from
  // reference pricing with approximate cache discounts. A restored message
  // keeps the cost of the reply it actually holds.
  if (!failed && !undone && run.sent && hasOutput && chat.messages.includes(msg) && state.settings.showCostEstimates) {
    msg.extra = msg.extra ?? {};
    msg.extra.cost = replyCost({
      provider: run.provider,
      model: run.model,
      usage: run.usage ?? {},
      promptTokens: run.promptTokens,
      newText,
      pricing: knownModelPricing(run.provider, run.model),
    });
  }
  // Persist with the run's own refs — the chat may be backgrounded by now.
  // Brand-new messages append (O(message)); anything that mutated an
  // existing message (regenerate, swipe) rewrites the file.
  if (msg && wasNew) {
    if (chat.messages.includes(msg)) await appendToChat(chat, msg);
  } else {
    await persistChat(chat);
  }
  // Only a reply the user could actually see counts as read — a hidden
  // window marks even the on-screen conversation unread.
  const seen = isOnScreen(chat) && !document.hidden;
  if (!seen && !failed && !undone && hasOutput && chat.messages.includes(msg)) {
    // By its name as of now: the write above may have waited out a rename
    markUnread(run.file);
  }
  try {
    await refreshConversations(); // re-renders the sidebar
  } catch (err) {
    devLog('ERR', `could not refresh the conversation list: ${err.message}`);
  }
  // Asked again after the awaits above: the user may have opened Settings or
  // another conversation meanwhile, and painting this chat over that view
  // would leave the app showing one view while believing it is in another.
  if (isOnScreen(chat)) hooks.renderChat();
  // Compress backgrounded conversations too — long chats are then already
  // compact when the user returns. Re-renders only if the chat is on-screen.
  if (!failed && !aborted && !undone) void maybeCompressChat(chat);
  if (!failed && !undone) void maybeAutoTitle(run); // background; renames when done
}

/**
 * What a reply used and what it cost: the `Cost` record kept on the message
 * (model.js). Pure: the same arguments give the same record.
 *
 * Token counts are the provider's when it reported them (`usage`), else the
 * page's estimates: `promptTokens` for the prompt, the length of `newText`
 * for the reply. The amount is the provider's own charge when it reported one
 * (`usage.costUSD`, marked `exact`), else worked out from `pricing` with the
 * provider's cache discount, and left out when the model's price is not known.
 *
 * @param {object} args
 * @param {string} args.provider  decides the cache rates
 * @param {string} args.model
 * @param {object} args.usage     what the provider reported, each field optional: inTokens, outTokens,
 *   cachedTokens, cacheWriteTokens, costUSD (the `usage` of a `Run`, model.js); {} for nothing
 * @param {number} [args.promptTokens]  the estimated size of the prompt that was sent
 * @param {string} args.newText   the text this attempt added
 * @param {{inPerM: number, outPerM: number}|null} args.pricing  USD per million tokens
 * @returns {import('../../model.js').Cost}
 */
export function replyCost({ provider, model, usage, promptTokens, newText, pricing }) {
  const inTokens = usage.inTokens ?? promptTokens ?? 0;
  const outTokens = usage.outTokens ?? estimateTokens(newText);
  const cached = usage.cachedTokens ?? 0;
  const cacheWrite = usage.cacheWriteTokens ?? 0;
  let usd;
  let exact = false;
  if (usage.costUSD != null) {
    usd = usage.costUSD;
    exact = true;
  } else if (pricing) {
    // Approximate cache rates vs. the base input price: Anthropic reads
    // 0.1× / writes 1.25×, OpenAI cached 0.5×, Gemini cached 0.25×
    const readMult = { claude: 0.1, openai: 0.5, gemini: 0.25 }[provider] ?? 1;
    const writeMult = provider === 'claude' ? 1.25 : 1;
    const freshIn = Math.max(0, inTokens - cached - cacheWrite);
    usd =
      ((freshIn + cached * readMult + cacheWrite * writeMult) * pricing.inPerM +
        outTokens * pricing.outPerM) /
      1e6;
  }
  return {
    model,
    inTokens,
    outTokens,
    ...(cached ? { cachedTokens: cached } : {}),
    ...(cacheWrite ? { cacheWriteTokens: cacheWrite } : {}),
    ...(usd != null ? { usd } : {}),
    ...(exact ? { exact: true } : {}),
  };
}

/**
 * Undo what an attempt did to a message when it produced nothing (an image
 * reply with no caption still counts as content). A swipe attempt pushed a new
 * slot — pop it and show the previous one; a regenerate/continue cleared
 * existing text — put it back; a brand-new reply has nothing to keep — drop it.
 * Returns whether anything was undone.
 */
function undoEmptyAttempt(
  msg,
  chat,
  {
    pushedSwipe = false,
    prevMes = null,
    prevDate = null,
    prevSources = undefined,
    prevAttachments = undefined,
    prevCost = undefined,
    baseAttachments = 0,
    baseLength = 0,
  } = {}
) {
  // Images count only when THIS attempt added them: the ones a regenerated
  // or swiped message already carried say nothing about the new attempt,
  // and taking them for output would leave its text cleared for good.
  if (msg.mes.slice(baseLength).trim() || hasNewAttachments(msg, baseAttachments)) return false;
  const restoreMetadata = () => {
    if (prevSources !== undefined) {
      msg.extra = msg.extra ?? {};
      msg.extra.sources = prevSources;
    } else if (msg.extra?.sources) {
      delete msg.extra.sources;
    }
    if (prevAttachments !== undefined) {
      if (prevAttachments) {
        msg.extra = msg.extra ?? {};
        msg.extra.attachments = prevAttachments;
      } else if (msg.extra?.attachments) {
        delete msg.extra.attachments;
      }
    }
    if (prevCost !== undefined) {
      if (prevCost) {
        msg.extra = msg.extra ?? {};
        msg.extra.cost = prevCost;
      } else if (msg.extra?.cost) {
        delete msg.extra.cost;
      }
    }
  };
  if (pushedSwipe && msg.swipes && msg.swipes.length > 1) {
    dropLastAlternative(msg);
    if (prevDate) msg.send_date = prevDate;
    restoreMetadata();
  } else if (prevMes != null) {
    setShownText(msg, prevMes);
    if (prevDate) msg.send_date = prevDate;
    restoreMetadata();
  } else {
    const at = chat.messages.indexOf(msg);
    if (at !== -1) chat.messages.splice(at, 1);
  }
  return true;
}

// Stop reasons that mean "truncated by the max-tokens limit" per provider
export const LENGTH_REASONS = new Set(['length', 'max_tokens', 'MAX_TOKENS']);

// Stop reasons that mean "the provider would not answer this" per provider
const BLOCKED_REASONS = new Set([
  'refusal', 'content_filter', 'SAFETY', 'PROHIBITED_CONTENT', 'BLOCKLIST', 'RECITATION', 'SPII', 'IMAGE_SAFETY',
]);

export { sendPending, holdSend, releaseSend };

/** Whether the conversation on screen is generating or saving a send/edit ahead of its run. */
function isCurrentChatBusy() {
  return isCurrentChatGenerating() || sendPending(currentConvKey());
}

/**
 * The Send button and the send key: add what is in the input, with the
 * staged attachments, to the conversation on screen as the user's message,
 * save it, and ask for the reply. With the conversation's image toggle on,
 * the message goes to the image model.
 *
 * An empty input sends nothing, with one exception: when the newest message
 * is the user's and has no reply, it asks for that reply. Refused while the
 * conversation is generating or a send in it is still being saved.
 */
export async function sendMessage() {
  if (isCurrentChatBusy() || !state.currentChat) return;
  // Pin the conversation now: every await below is a chance for the user to
  // switch chats, and the reply must land where the message was sent.
  let chat = state.currentChat;
  const key = convKey(chat.file);
  if (sendPending(key) || runFor(chat.file)) return;
  // If an image/file was just pasted or dropped, wait for it to finish staging
  await waitForUploads(chat.file);
  if (isDeleted(chat.file) || sendPending(key) || runFor(chat.file)) return;
  if (isCurrentConversation(chat.file) && state.currentChat !== chat) chat = state.currentChat;
  // The image toggle routes this turn to the image model
  const useImage = imageModeOn(key) && imageGenAvailable();
  const input = document.getElementById('chat-input');
  const text = input?.value.trim() ?? '';
  const attachments = attachmentsFor(chat.file);
  const lastIsUser = !!lastTurnMessage(chat)?.is_user;
  if (useImage && !text && !attachments.length) {
    toast(t('chat.describeImage'), 'error');
    return;
  }
  // Empty input only allowed to continue after a user msg
  if (!text && !attachments.length && !lastIsUser) return;

  holdSend(key);
  try {
    if (text || attachments.length) {
      pushUndo();
      const taken = takeAttachments(chat.file);
      const userMsg = {
        name: userName(),
        is_user: true,
        send_date: nowISO(),
        mes: text,
        ...(taken.length ? { extra: { attachments: taken } } : {}),
      };
      chat.messages.push(userMsg);
      if (input) input.value = '';
      clearDraft(key);
      // Title the conversation after its first message
      if (!chat.metadata.title && text) {
        chat.metadata.title = truncateChars(text, 64);
        await persistChat(chat);
        try {
          await refreshConversations();
        } catch (err) {
          devLog('ERR', `could not refresh the conversation list: ${err.message}`);
        }
      } else {
        await appendToChat(chat, userMsg);
      }
    }
    if (isDeleted(chat.file) || runFor(chat.file)) return;
    // If the user switched away and reopened this chat during persist, attach
    // the run to the live on-screen object instead of a stale split-brain copy.
    if (isCurrentConversation(chat.file) && state.currentChat !== chat) chat = state.currentChat;
    await generateResponse({ chat, ...(useImage ? { configOverride: imageApiConfig() } : {}) });
  } finally {
    releaseSend(key);
  }
}

// How long prompt assembly may run before the pending state is painted
const PENDING_PAINT_MS = 150;

/**
 * Generate one reply in a conversation: register a run, build the prompt,
 * send the request. Every way of asking for a reply ends here: Send,
 * regenerate, continue, a new alternative, Retry, and the hand-over of an
 * image request to the image model.
 *
 * Resolves when the request has ended, or earlier when nothing was sent (no
 * key, the prompt could not be built, Stop). The reply itself arrives through
 * the stream events (`listenToStream`) and is finished by finishGeneration. A
 * request that fails is reported as the conversation's notice, not thrown.
 * Does nothing when the conversation was deleted or already has a run: one
 * run per conversation.
 *
 * Without `intoMessage` a new, empty reply is added to the end of the
 * conversation. With it the reply is written into that message, which the
 * caller has prepared (cleared its text, or added an empty alternative); the
 * `prev…` options say what it was, so that an attempt that produces nothing
 * can put it back (`undoEmptyAttempt`).
 *
 * @param {object} [options]
 * @param {Conversation} [options.chat]  default: the conversation on screen. Pass the one the user
 *   acted in whenever an await lies between their action and this call.
 * @param {Message|null} [options.intoMessage]  the existing message to write into
 * @param {number|null} [options.historyUpTo]  the prompt carries the messages before this index:
 *   the index of the message being rewritten, or one past the message being continued. null: all.
 * @param {object|null} [options.configOverride]  the image model's request config (config.js
 *   `imageApiConfig`), which makes this an image turn: no recall, and Retry goes to the image
 *   model again. null: the conversation's chat model.
 * @param {boolean} [options.continuation]  `intoMessage` keeps its text and the model goes on from it
 * @param {boolean} [options.pushedSwipe]   the caller added an alternative to `intoMessage` for this reply
 * @param {string|null} [options.prevMes]   the text the caller cleared from `intoMessage`
 * @param {string|null} [options.prevDate]  the `send_date` the caller replaced
 * @param {Source[]} [options.prevSources]  the sources `intoMessage` had, when an earlier attempt at
 *   the same reply has already replaced them (the image hand-over); otherwise they are read from it
 */
export async function generateResponse({
  historyUpTo = null,
  intoMessage = null,
  configOverride = null,
  chat = state.currentChat,
  // Failed-run cleanup hints (see finishGeneration): the swipe slot this
  // run pushed, or the text it cleared from an existing message.
  pushedSwipe = false,
  prevMes = null,
  prevDate = null,
  prevSources = undefined,
  prevAttachments = undefined,
  prevCost = undefined,
  // The message being continued keeps its text as the final turn (a prefill)
  continuation = false,
} = {}) {
  if (!chat || isDeleted(chat.file) || runFor(chat.file)) return; // one run per conversation file
  const config = configOverride ?? apiConfig(chat.metadata.model);
  const foreground = () => isOnScreen(chat);
  // Only THAT this was an image turn is remembered for Retry, never the
  // config itself: the user's fix for a failed turn is usually a new key or
  // model in Settings, and a kept config would resend the broken one.
  setNotice(chat.file, { error: null, finishReason: null, imageTurn: !!configOverride });
  // Images and prior text the message already carries are not this attempt's output
  const baseAttachments = intoMessage?.extra?.attachments?.length ?? 0;
  const baseLength = continuation ? (intoMessage?.mes?.length ?? 0) : 0;
  const savedSources = prevSources !== undefined ? prevSources : intoMessage?.extra?.sources;
  const undoHints = {
    pushedSwipe,
    prevMes,
    prevDate,
    prevSources: savedSources,
    prevAttachments,
    prevCost,
    baseAttachments,
    baseLength,
  };

  if (missingKey(config)) {
    setNotice(chat.file, { error: t('chat.noKeyError', { label: PROVIDERS[config.provider].label }) });
    // The caller already cleared the message (regenerate) or pushed an empty
    // swipe for this attempt: put it back, nothing will be generated
    if (intoMessage) undoEmptyAttempt(intoMessage, chat, undoHints);
    if (foreground()) hooks.renderChat();
    return;
  }
  if (missingModel(config)) {
    setNotice(chat.file, { error: t('errors.noModelSelected') });
    if (intoMessage) undoEmptyAttempt(intoMessage, chat, undoHints);
    if (foreground()) hooks.renderChat();
    return;
  }
  // Register the run BEFORE the first await: a second Send (double-click,
  // Enter twice) during context/attachment resolution must see the chat as
  // busy, or two replies race into the same conversation.
  const requestId = uuid();
  const run = {
    requestId,
    file: chat.file,
    chat,
    msg: intoMessage,
    configOverride,
    pushedSwipe,
    prevMes,
    prevDate,
    prevSources: savedSources,
    prevAttachments,
    prevCost,
    baseAttachments,
    baseLength,
    provider: config.provider,
    model: config.model,
    promptTokens: 0,
  };
  state.runs.set(requestId, run);
  // Assembling the prompt is normally instant, but the first send with a
  // model whose context size or pricing is not cached fetches the provider's
  // model list first — seconds on a slow link. Rather than leave the input
  // cleared with nothing on screen, show the pending state (the message just
  // sent, Stop instead of Send) once the wait becomes noticeable. Not done
  // up front: that would rebuild the whole list twice on every ordinary send.
  const pendingPaint = setTimeout(() => {
    if (state.runs.has(requestId) && !run.sent && foreground()) hooks.renderChat({ scrollBottom: !intoMessage });
  }, PENDING_PAINT_MS);
  let prompt;
  let stats;
  try {
    if (!configOverride) recordRecentModel(config);
    config.params.context_size = await resolveContextSize(config);

    stats = {};
    // An image turn sends a drawing prompt, not a question to look things up for
    prompt = await buildChatPrompt({ chat, config, historyUpTo, stats, continuation, recall: !configOverride });
  } catch (err) {
    // Nothing was sent: unregister the placeholder run so the chat isn't
    // stuck "generating", and report instead of throwing into a click handler.
    // (If Stop got here first, the run is gone and the attempt already undone.)
    const stopped = !state.runs.delete(requestId);
    devLog('ERR', err.message);
    if (!stopped) {
      setNotice(chat.file, { error: decorateModelError(err.message, { imageTurn: !!configOverride }) });
      if (intoMessage) undoEmptyAttempt(intoMessage, chat, undoHints);
    }
    if (foreground()) hooks.renderChat();
    return;
  } finally {
    clearTimeout(pendingPaint);
  }
  // The chat may have been deleted or the run stopped while resolving
  if (!state.runs.has(requestId)) return;
  const trimmed = stats.trimmedCount ?? 0;
  setNotice(chat.file, { trimmed });
  if (stats.overflowTokens) {
    devLog('WARN', `prompt exceeds the context window by ~${stats.overflowTokens} tokens even after trimming — the system prompt and newest message alone don't fit`);
  }

  let msg = intoMessage;
  if (!msg) {
    msg = { name: ASSISTANT_NAME, is_user: false, send_date: nowISO(), mes: '' };
    chat.messages.push(msg);
    newMessages.add(msg);
  }
  msg.__streaming = true;
  resetThinking(msg); // a fresh attempt starts its thinking from scratch
  // What this attempt was given from memory, shown under the reply
  if (stats.sources?.length) msg.extra = { ...msg.extra, sources: stats.sources };
  else if (msg.extra?.sources) delete msg.extra.sources;
  run.msg = msg;
  run.promptTokens = stats.promptTokens ?? 0; // for the post-reply cost estimate
  // Guarded here (not just inside devLog): stringifying the last message
  // would serialize any attached images' multi-MB data URLs on every send,
  // even with developer mode off.
  if (state.settings.developerMode) {
    const { images, ...lastMsg } = prompt.at(-1) ?? {};
    const imageNote = images?.length ? `[${images.length} image(s)] ` : '';
    devLog('REQ', `${config.provider}/${config.model} · ${prompt.length} messages · ~${stats.promptTokens} tokens${trimmed ? ` · ${trimmed} trimmed` : ''} · ${imageNote}${JSON.stringify(lastMsg)?.slice(0, 300)}`);
  }
  // A fresh send jumps to the new message; continuations (regenerate,
  // continue, image reroute) keep whatever position the user is at.
  if (foreground()) hooks.renderChat({ scrollBottom: !intoMessage });
  hooks.renderSidebar(); // processing dots on the conversation row

  run.sent = true; // from here on, Stop cancels the request (see stopGeneration)
  try {
    await window.tavern.llm.send(requestId, prompt, config);
    devLog('RES', `completed · ${msg.mes.length} chars`);
  } catch (err) {
    devLog('ERR', err.message);
    setNotice(chat.file, { error: decorateModelError(err.message, { imageTurn: !!configOverride }) });
    await finishGeneration(run, { failed: true });
  }
}

/** Stop the given conversation's in-flight generation (default: the one on screen). */
export function stopGeneration(chat = state.currentChat) {
  const run = runForChat(chat);
  if (!run) return;
  if (!run.msg) {
    // Still resolving context/attachments — nothing was sent yet, so just
    // unregister; generateResponse notices and bails before sending.
    state.runs.delete(run.requestId);
    if (isOnScreen(chat)) hooks.renderChat();
    hooks.renderSidebar();
    return;
  }
  if (!run.sent) {
    // A regenerate / swipe / continue still resolving: there is no request to
    // cancel yet. Finish the run as aborted — that restores the message it
    // cleared — and generateResponse bails before sending.
    void finishGeneration(run, { aborted: true });
    return;
  }
  window.tavern.llm.stop(run.requestId);
}

/**
 * The error banner's Retry: ask again for the reply that failed, of the image model if it was an
 * image turn.
 */
export async function retryLast() {
  if (isCurrentChatBusy() || !state.currentChat) return;
  const notice = currentNotice();
  patchNotice(state.currentChat, { error: null });
  // A failed image turn (or turning on image mode after an image hint) retries
  // against the image model, not the chat model — with the image settings as
  // they are NOW (see generateResponse)
  const configOverride = (notice.imageTurn || isImageMode()) && imageGenAvailable() ? imageApiConfig() : undefined;
  if (lastTurnMessage(state.currentChat)?.is_user) await generateResponse({ configOverride });
  else await regenerateLast({ configOverride });
}

/**
 * Regenerate: replace the newest reply of `chat` with a new one (its text is
 * cleared and written again, in the alternative that is showing). When the
 * newest message is the user's, write the reply it is still waiting for.
 */
export async function regenerateLast({ chat = state.currentChat, configOverride = null, recordUndo = true } = {}) {
  if (!chat || isDeleted(chat.file) || runFor(chat.file)) return;
  if (recordUndo && sendPending(convKey(chat.file))) return;
  // The newest message is the user's and has no reply yet (it was stopped or
  // failed before any text): "regenerate" means write that reply. Rewriting
  // the last assistant message instead would replace an older, finished reply
  // and leave the user's newest message unanswered below it.
  if (lastTurnMessage(chat)?.is_user) {
    await generateResponse({ chat, configOverride });
    return;
  }
  const idx = lastAssistantIndex(chat);
  if (idx < 0) return;
  if (recordUndo && chat === state.currentChat) pushUndo();
  const msg = chat.messages[idx];
  reroutedMessages.delete(msg);
  const prevMes = msg.mes;
  const prevDate = msg.send_date;
  const prevAttachments = msg.extra?.attachments ? structuredClone(msg.extra.attachments) : null;
  const prevCost = msg.extra?.cost ? structuredClone(msg.extra.cost) : null;
  if (msg.extra?.attachments) delete msg.extra.attachments;
  if (msg.extra?.cost) delete msg.extra.cost;
  setShownText(msg, '');
  msg.send_date = nowISO();
  await generateResponse({
    historyUpTo: idx,
    intoMessage: msg,
    configOverride,
    chat,
    prevMes,
    prevDate,
    prevAttachments,
    prevCost,
  });
}

/**
 * Resume a response that was truncated by the max-tokens limit: the partial
 * assistant message is sent as the last turn (a prefill for models that
 * support it) and new tokens are appended to it in place.
 */
export async function continueLast() {
  if (isCurrentChatBusy() || !state.currentChat) return;
  const idx = lastAssistantIndex(state.currentChat);
  if (idx < 0) return;
  pushUndo();
  const msg = state.currentChat.messages[idx];
  const prevMes = msg.mes;
  setShownText(msg, msg.mes.replace(/\s+$/, '')); // no trailing whitespace in a prefill
  await generateResponse({ historyUpTo: idx + 1, intoMessage: msg, prevMes, continuation: true });
}

/**
 * The pager under a reply ("2 / 3"): show the alternative before (`direction`
 * -1) or after (+1) the one showing, for the message at `idx` of the
 * conversation on screen. A step past the last alternative generates a new
 * one, which only the newest reply can do. ("Swipe" is the file format's word
 * for an alternative: `msg.swipes`, `msg.swipe_id`.)
 */
export async function swipeAt(idx, direction) {
  if (idx < 0 || isCurrentChatBusy() || !state.currentChat) return;
  const msg = state.currentChat.messages[idx];
  if (!msg || msg.is_user) return;
  ensureAlternatives(msg);
  const target = (msg.swipe_id ?? 0) + direction;
  if (target < 0) return;
  if (target < msg.swipes.length) {
    showAlternative(msg, target);
    const chat = state.currentChat;
    await persistChat();
    if (isOnScreen(chat)) hooks.renderChat();
  } else if (idx === lastAssistantIndex(state.currentChat)) {
    // Generate a brand-new alternative (only the last message can grow)
    pushUndo();
    reroutedMessages.delete(msg);
    const prevDate = msg.send_date;
    pushAlternative(msg, nowISO());
    await generateResponse({ historyUpTo: idx, intoMessage: msg, pushedSwipe: true, prevDate });
  }
}
