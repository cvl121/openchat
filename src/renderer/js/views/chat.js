// The chat view's top layer: painting the conversation (renderChat, messageEl,
// the streaming repaint, scrolling), generating replies (send, regenerate,
// continue, alternatives, the llm:* stream events) and editing (edit, delete,
// undo, branch).
//
// Everything else of the view is in views/chat/ (see AGENTS.md for the
// layers); those modules never import this file. They ask for a repaint
// through session.js's hooks, which initChat fills in. app.js imports the
// chat view only from here.

import { el, clear, uuid, nowISO, formatTime, toast, modal, escapeHtml, formatUSD, estimateTokens, uiZoom } from '../util.js';
import { renderMarkdown } from '../markdown.js';
import { stableBoundary } from '../streamSplit.js';
import { summaryAfterRemoval } from '../promptBuilder.js';
import { distinctSources } from '../recall.js';
import {
  state,
  apiConfig,
  userName,
  devLog,
  pushUndo,
  popUndo,
  scheduleSettingsSave,
  PROVIDERS,
  isCliAgent,
  imageApiConfig,
  imageProviderId,
  imageGenAvailable,
  convKey,
  runFor,
  runForChat,
  currentChatRun,
  isCurrentChatGenerating,
  markUnread,
  clearUnread,
  isUnread,
  knownModelPricing,
} from '../state.js';
import { streamingDots, iconBtn } from '../components.js';
import { icon } from '../icons.js';
import { imageFollowupAction, decorateModelError, imageHintMessage } from '../imageFlow.js';
import { t } from '../../../shared/i18n.js';
import { truncateChars } from '../../../shared/text.js';
import { ASSISTANT_NAME } from '../../../shared/assistant.js';
import {
  hooks,
  nextSelection,
  isLatestSelection,
  LENGTH_REASONS,
  BLOCKED_REASONS,
  MOD,
  newMessages,
  chatDrafts,
  stashDraft,
  imageModes,
  attachmentsFor,
  addAttachment,
  removeAttachment,
  takeAttachments,
  rerender,
  setNotice,
  patchNotice,
  currentNotice,
  runOf,
  currentConvKey,
  isCurrentConversation,
  isDeleted,
  isOnScreen,
  isImageMode,
  inlineEditOpen,
} from './chat/session.js';
import { cacheFor, renderedBody, messageTokens, updateHeightModel, estimateHeight } from './chat/messageCache.js';

import { persistChat, appendToChat } from './chat/store.js';
import { attachFiles, stageFileObject, warnUnreadableAttachment, attachmentStrip } from './chat/attachments.js';
import { refreshConversations, openConversation, newChat } from './chat/conversations.js';
import { buildChatPrompt, resolveContextSize } from './chat/prompt.js';
import { exportCurrentChat, openHistory } from './chat/dialogs/history.js';
import { maybeAutoTitle, maybeCompressChat } from './chat/background.js';
import { openConversationInstructions, openSummaryEditor } from './chat/dialogs/notes.js';
import { openModelSwitcher, recordRecentModel } from './chat/dialogs/modelSwitcher.js';
import { openSearch } from './chat/dialogs/search.js';

// What app.js uses of the chat view, whichever module holds it
export { clearRenderCache } from './chat/messageCache.js';
export {
  refreshConversations,
  openLatestConversation,
  openConversation,
  newChat,
  deleteConversation,
  renameConversation,
  cycleConversation,
} from './chat/conversations.js';
export { openHistory } from './chat/dialogs/history.js';
export { openSearch } from './chat/dialogs/search.js';

let streamingMsgEl = null; // content element receiving chunks
let renderedDraftKey = null; // conversation the live #chat-input belongs to
// Whether the view is anchored to the newest message. Distinct from a "near
// bottom" proximity check: an attachment image finishing its async load can
// grow a message by hundreds of pixels, leaving the viewport far from the
// bottom even though the user never scrolled away — intent has to be tracked,
// not inferred from distance. Cleared only by the user scrolling up.
let followingBottom = true;
// Windowed message rendering (huge-chat support): how many of the newest
// messages get DOM nodes up front, and how many more per scroll-up expansion.
const RENDER_WINDOW = 150;
const RENDER_BATCH = 150;
let renderWindowStart = Infinity; // first rendered index; shrinks as the user scrolls up
// Bumped by every render, user wheel and search jump: the frames-long loops
// that hold a restored scroll position stop as soon as it changes
let settleSeq = 0;
let renderWindowConv = null; // window resets when the conversation changes
let messagesResizeObserver = null; // re-anchors on message growth while following
const reroutedMessages = new WeakSet(); // placeholder responses already re-routed to the image model — never loop

let renderQueued = false;

// Reasoning-model thinking, per message, session-only (never persisted).
// Keyed weakly so deleted messages release their (possibly large) thought text.
const reasoningText = new WeakMap();
// Messages whose thinking block the user toggled by hand mid-stream; their
// choice wins over the auto open-while-thinking/close-on-reply behavior.
const thinkingToggled = new WeakSet();

/**
 * Collapsible thinking block shown above a reasoning model's reply. Open while
 * the model is still thinking with no visible content yet — this is what makes
 * a long GLM/R1 thinking phase look alive instead of hung.
 */
function thinkingHTML(msg) {
  const text = reasoningText.get(msg);
  if (!text || state.settings.showThinking === false) return '';
  const open = msg.__streaming && !msg.mes;
  const label = t('chat.thinking', { tokens: estimateTokens(text).toLocaleString() });
  return (
    `<details class="thinking-block"${open ? ' open' : ''}>` +
    `<summary>${escapeHtml(label)}</summary>` +
    `<div class="thinking-text">${escapeHtml(text)}</div></details>`
  );
}

/**
 * Repaint the streaming message. The thinking block is updated IN PLACE, not
 * rebuilt: replacing its DOM every frame would eat real clicks on the summary
 * (mousedown and mouseup must land on the same node for the click — and the
 * <details> toggle — to fire, and a press spans several frames) and would
 * reset the disclosure state and inner scroll position. Only the markdown
 * body after the block is replaced per frame.
 */
function repaintStreaming(msg) {
  const host = streamingMsgEl;
  let block = host.querySelector(':scope > .thinking-block');
  const text = reasoningText.get(msg);
  if (!text || state.settings.showThinking === false) {
    // No thinking, or thinking hidden
    block?.remove();
    paintStreamBody(host, msg);
    return;
  }
  if (!block) {
    // First paint with thinking: build the block; the body follows it
    host.innerHTML = thinkingHTML(msg);
    paintStreamBody(host, msg);
    return;
  }
  // Auto-open while thinking with no reply yet, auto-close once the reply
  // starts; a manual toggle wins for the rest of the stream.
  if (!thinkingToggled.has(msg)) block.open = !msg.mes;
  block.querySelector('summary').textContent = t('chat.thinking', { tokens: estimateTokens(text).toLocaleString() });
  const textEl = block.querySelector('.thinking-text');
  // Follow the newest text unless the user scrolled up (the message list's
  // contract); a closed block skips this and the reopen handler catches up.
  const follow = textEl.scrollTop + textEl.clientHeight >= textEl.scrollHeight - 4;
  textEl.textContent = text;
  if (block.open && follow) textEl.scrollTop = textEl.scrollHeight;
  paintStreamBody(host, msg);
}

// How far each streaming message's body is already rendered for good:
// msg -> { marker, stable, length }. Everything before the marker node is
// finished HTML; only what follows it is replaced as text arrives.
const streamPaint = new WeakMap();

function htmlNodes(html) {
  const template = document.createElement('template');
  template.innerHTML = html;
  return template.content;
}

/**
 * Paint the markdown body of a streaming message into `host`, after its
 * thinking block if it has one. Re-parsing the whole reply on every frame
 * costs more with each kilobyte and replaces nodes the user may be selecting
 * or clicking; instead the text up to the last blank line outside a code
 * fence is rendered once (see streamSplit.js) and only the unfinished tail is
 * redone. The full render after the stream ends is the reference result.
 */
function paintStreamBody(host, msg) {
  const mes = msg.mes ?? '';
  let paint = streamPaint.get(msg);
  // Start over on a fresh element (a rebuild of the view), and when the text
  // is not the one painted so far with more added (a regenerate cleared it)
  if (!paint || paint.marker.parentNode !== host || mes.length < paint.length) {
    const block = host.querySelector(':scope > .thinking-block');
    while (host.lastChild && host.lastChild !== block) host.lastChild.remove();
    paint = { marker: document.createComment('tail'), stable: 0, length: 0 };
    host.append(paint.marker);
    streamPaint.set(msg, paint);
  }
  const cut = stableBoundary(mes, paint.stable);
  if (cut > paint.stable) {
    paint.marker.before(htmlNodes(renderMarkdown(mes.slice(paint.stable, cut))));
    paint.stable = cut;
  }
  paint.length = mes.length;
  while (paint.marker.nextSibling) paint.marker.nextSibling.remove();
  paint.marker.after(htmlNodes(renderMarkdown(mes.slice(cut))));
}

function renderedMarkdown(msg) {
  return thinkingHTML(msg) + renderedBody(msg);
}

/** Repaint the streaming message at most once per animation frame. */
function queueStreamRepaint(run) {
  // Another view (settings, characters) replaced #main: the element is
  // detached, and re-rendering markdown into it every frame is wasted work.
  // Text keeps accumulating on the message; coming back re-renders it.
  if (renderQueued || !streamingMsgEl || state.view !== 'chat' || !streamingMsgEl.isConnected) return;
  renderQueued = true;
  requestAnimationFrame(() => {
    renderQueued = false;
    // The user may have switched conversations or views during the frame
    if (state.runs.has(run.requestId) && isOnScreen(run.chat) && streamingMsgEl?.isConnected) {
      repaintStreaming(run.msg);
      scrollToBottom(false);
    }
  });
}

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

/**
 * Called once at startup. `callbacks` are what the app shell lends this view
 * ({ renderSidebar, openSettings }); together with this file's own repaint
 * and jump they become the hooks every module of the view uses. Also
 * registers the handlers for a reply's stream events (llm:*).
 */
export function initChat(callbacks) {
  Object.assign(hooks, callbacks, { renderChat, jumpToMessage });
  // Chunks can arrive far faster than 60fps; re-rendering markdown per token
  // is O(n²) over a long response. Coalesce to one render per animation frame.
  window.tavern.on('llm:chunk', ({ requestId, text }) => {
    const run = runOf(requestId);
    if (!run) return;
    const msg = run.msg;
    msg.mes += text;
    if (msg.swipes) msg.swipes[msg.swipe_id ?? 0] = msg.mes;
    // Background conversations accumulate text only; no DOM to update
    if (run.chat !== state.currentChat) return;
    queueStreamRepaint(run);
  });
  // Reasoning-model thinking: accumulate per message and repaint the open
  // thinking block with the same frame-coalescing as content chunks.
  window.tavern.on('llm:reasoning', ({ requestId, text }) => {
    const run = runOf(requestId);
    if (!run) return;
    const msg = run.msg;
    reasoningText.set(msg, (reasoningText.get(msg) ?? '') + text);
    if (run.chat !== state.currentChat) return;
    // Hidden thinking still accumulates (for the budget-exhausted notice),
    // but the streaming dots stay up instead of an empty repaint.
    if (state.settings.showThinking === false) return;
    queueStreamRepaint(run);
  });
  window.tavern.on('llm:done', async ({ requestId, finishReason, usage }) => {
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
    const producedImages = (run.msg?.extra?.attachments?.length ?? 0) > (run.baseAttachments ?? 0);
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
      hasImages: (msg?.extra?.attachments?.length ?? 0) > (run.baseAttachments ?? 0),
      // Only re-route to a provider that can actually draw
      imageGenEnabled: imageGenAvailable(),
      alreadyRerouted: msg ? reroutedMessages.has(msg) : false,
    });
    if (action !== 'none') devLog('INFO', `image placeholder response ("${msg.mes.trim()}") → ${action}`);
    if (action === 'strip') {
      msg.mes = '';
      if (msg.swipes) msg.swipes[msg.swipe_id ?? 0] = '';
    } else if (action === 'reroute') {
      reroutedMessages.add(msg);
      msg.mes = '';
      if (msg.swipes) msg.swipes[msg.swipe_id ?? 0] = '';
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
      });
      // The reroute may have bailed before sending (e.g. no image key):
      // nothing will ever finish this message, so clear the phantom
      // streaming state ourselves. generateResponse already undid the
      // attempt (restored the text, popped the swipe, or dropped a new reply).
      if (msg.__streaming && !runFor(run.file)) {
        delete msg.__streaming;
        newMessages.delete(msg);
        await persistChat(run.chat);
        if (isOnScreen(run.chat)) renderChat();
        else hooks.renderSidebar();
      }
      return;
    } else if (action === 'hint') {
      setNotice(run.file, { error: imageHintMessage() });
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
  });
  window.tavern.on('llm:error', async ({ requestId, error, aborted }) => {
    const run = runOf(requestId);
    if (!run) return;
    devLog('ERR', error);
    if (!aborted) {
      setNotice(run.file, {
        error: decorateModelError(error, { imageTurn: !!run.configOverride }),
      });
    }
    await finishGeneration(run, { failed: !aborted, aborted });
  });
  // Image outputs from image-capable models: persist to uploads/ and attach
  window.tavern.on('llm:image', async ({ requestId, dataURL }) => {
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
      if (isOnScreen(run.chat) && !inlineEditOpen()) renderChat();
    } catch (err) {
      devLog('ERR', `Could not save generated image: ${err.message}`);
    }
  });
  // A reply that finished while the window was hidden marked even the
  // on-screen conversation unread; the window becoming visible is the read.
  document.addEventListener('visibilitychange', () => {
    if (document.hidden || state.view !== 'chat' || !state.currentChat) return;
    if (isUnread(state.currentChat.file)) {
      clearUnread(state.currentChat.file);
      hooks.renderSidebar();
    }
  });
}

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
  const addedImages = msg ? (msg.extra?.attachments?.length ?? 0) > (run.baseAttachments ?? 0) : false;
  const hasOutput = !!msg && (!!newText.trim() || addedImages);
  // The cost estimate rides on the message itself, so persisting it costs no
  // extra writes (the append below carries it). Token counts are exact when
  // the provider reported usage, chars/4 estimates otherwise. Dollars come
  // from the provider's own charge when reported (OpenRouter), else from
  // reference pricing with approximate cache discounts. A restored message
  // keeps the cost of the reply it actually holds.
  if (!failed && !undone && run.sent && hasOutput && chat.messages.includes(msg) && state.settings.showCostEstimates) {
    const usage = run.usage ?? {};
    const inTokens = usage.inTokens ?? run.promptTokens ?? 0;
    const outTokens = usage.outTokens ?? estimateTokens(newText);
    const cached = usage.cachedTokens ?? 0;
    const cacheWrite = usage.cacheWriteTokens ?? 0;
    const pricing = knownModelPricing(run.provider, run.model);
    let usd;
    let exact = false;
    if (usage.costUSD != null) {
      usd = usage.costUSD;
      exact = true;
    } else if (pricing) {
      // Approximate cache rates vs. the base input price: Anthropic reads
      // 0.1× / writes 1.25×, OpenAI cached 0.5×, Gemini cached 0.25×
      const readMult = { claude: 0.1, openai: 0.5, gemini: 0.25 }[run.provider] ?? 1;
      const writeMult = run.provider === 'claude' ? 1.25 : 1;
      const freshIn = Math.max(0, inTokens - cached - cacheWrite);
      usd =
        ((freshIn + cached * readMult + cacheWrite * writeMult) * pricing.inPerM +
          outTokens * pricing.outPerM) /
        1e6;
    }
    msg.extra = msg.extra ?? {};
    msg.extra.cost = {
      model: run.model,
      inTokens,
      outTokens,
      ...(cached ? { cachedTokens: cached } : {}),
      ...(cacheWrite ? { cacheWriteTokens: cacheWrite } : {}),
      ...(usd != null ? { usd } : {}),
      ...(exact ? { exact: true } : {}),
    };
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
  if (isOnScreen(chat)) renderChat();
  // Compress backgrounded conversations too — long chats are then already
  // compact when the user returns. Re-renders only if the chat is on-screen.
  if (!failed && !aborted && !undone) void maybeCompressChat(chat);
  if (!failed && !undone) void maybeAutoTitle(run); // background; renames when done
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
  { pushedSwipe = false, prevMes = null, prevDate = null, prevSources = undefined, baseAttachments = 0, baseLength = 0 } = {}
) {
  // Images count only when THIS attempt added them: the ones a regenerated
  // or swiped message already carried say nothing about the new attempt,
  // and taking them for output would leave its text cleared for good.
  if (msg.mes.slice(baseLength).trim() || (msg.extra?.attachments?.length ?? 0) > baseAttachments) return false;
  const restoreSources = () => {
    if (prevSources !== undefined) {
      msg.extra = msg.extra ?? {};
      msg.extra.sources = prevSources;
    } else if (msg.extra?.sources) {
      delete msg.extra.sources;
    }
  };
  if (pushedSwipe && msg.swipes && msg.swipes.length > 1) {
    msg.swipes.pop();
    msg.swipe_id = msg.swipes.length - 1;
    msg.mes = msg.swipes[msg.swipe_id];
    if (prevDate) msg.send_date = prevDate;
    restoreSources();
  } else if (prevMes != null) {
    msg.mes = prevMes;
    if (msg.swipes) msg.swipes[msg.swipe_id ?? 0] = prevMes;
    if (prevDate) msg.send_date = prevDate;
    restoreSources();
  } else {
    const at = chat.messages.indexOf(msg);
    if (at !== -1) chat.messages.splice(at, 1);
  }
  return true;
}

// ---------------------------------------------------------------------------
// Chat compression: once a chat outgrows the threshold, summarize the older
// messages with one cheap non-streaming call so every following turn stops
// resending the full history.

// ---------------------------------------------------------------------------
// Saving

// ---------------------------------------------------------------------------
// Opening, creating, deleting and renaming conversations

// ---------------------------------------------------------------------------
// Rendering

export function renderChat({ scrollBottom = false } = {}) {
  const main = document.getElementById('main');
  // Decided before the rebuild (which detaches whatever was focused inside
  // #main): may this render put the cursor in the chat input?
  const mayFocusInput = inputMayTakeFocus(main, { navigating: scrollBottom });
  // Reset before the rebuild: a stale element from a previously viewed
  // streaming chat must never receive another conversation's chunks.
  // messageEl re-assigns it when the current chat has a streaming message.
  streamingMsgEl = null;

  // Carry the user's draft, cursor, and scroll position across the rebuild —
  // a render must never eat text typed while a response was streaming, nor
  // yank the view to the bottom while reading older messages.
  const prevMessages = document.getElementById('messages');
  let prevScroll = null;
  if (prevMessages) {
    const top = prevMessages.scrollTop;
    prevScroll = { top, anchorIndex: null, anchorOffset: 0 };
    // Anchor the restore to the first visible message, not a pixel offset:
    // content-visibility only estimates offscreen heights on a rebuild, so a
    // raw scrollTop gets clamped against the too-small scrollHeight and the
    // view lands near the top of long chats. First message whose TOP is
    // inside the viewport: positioning by its top keeps its own height
    // estimate out of the equation, so it can't drift when the real height
    // replaces the 90px placeholder.
    for (const child of prevMessages.children) {
      if (child.dataset?.index != null && child.offsetTop >= top) {
        prevScroll.anchorIndex = child.dataset.index;
        prevScroll.anchorOffset = child.offsetTop - top;
        break;
      }
    }
  }
  // Drafts live in chatDrafts (updated on every keystroke), not in the DOM:
  // another view (settings, characters) clears #main, so by the time the
  // user comes back there is no previous textarea to read the text from.
  // Snapshot the live textarea here anyway so the cursor position is fresh.
  const prevInput = document.getElementById('chat-input');
  if (prevInput && renderedDraftKey != null) stashDraft(renderedDraftKey, prevInput);
  const draftKey = currentConvKey();
  renderedDraftKey = draftKey;
  const draft = draftKey ? (chatDrafts.get(draftKey) ?? null) : null;

  clear(main);

  const config = apiConfig(state.currentChat?.metadata?.model);
  const notice = currentNotice();
  const chatTitle = state.currentChat?.metadata?.title || t('sidebar.newConversation');

  const allMessages = state.currentChat?.messages ?? [];
  // Estimate what actually gets sent: summary stands in for compressed messages
  const compressedCount = Math.min(state.currentChat?.metadata?.summary?.upToIndex ?? 0, allMessages.length);
  const costTotal = state.settings.showCostEstimates
    ? allMessages.reduce((sum, m) => sum + (m.extra?.cost?.usd ?? 0), 0)
    : 0;
  // Per-message sums hit the render cache; joining every message into one
  // string would allocate O(chat size) on every rebuild.
  const tokenEstimate =
    allMessages.slice(compressedCount).reduce((sum, m) => sum + messageTokens(m), 0) +
    estimateTokens(state.currentChat?.metadata?.summary?.text ?? '');
  const root = el('div', { id: 'chat-root' });
  root.append(
    el(
      'div',
      { class: 'chat-toolbar' },
      el(
        'div',
        { class: 'chat-title' },
        el('span', { class: 'chat-title-text' }, chatTitle),
        el(
          'span',
          { class: 'chat-meta' },
          // An empty conversation has nothing to count yet
          allMessages.length ? t('chat.meta', { count: allMessages.length, tokens: tokenEstimate.toLocaleString() }) : null,
          compressedCount > 0
            ? el(
                'span',
                {
                  class: 'meta-link',
                  role: 'button',
                  tabindex: 0,
                  title: t('chat.compressedTitle'),
                  onclick: () => openSummaryEditor(),
                  onkeydown: (e) => {
                    if (e.key === 'Enter' || e.key === ' ') {
                      e.preventDefault();
                      openSummaryEditor();
                    }
                  },
                },
                t('chat.compressedCount', { count: compressedCount })
              )
            : null,
          notice.trimmed > 0 ? t('chat.trimmedNotice', { count: notice.trimmed }) : null,
          costTotal > 0 ? ` · ~${formatUSD(costTotal)}` : null
        )
      ),
      el(
        'button',
        {
          class: 'model-chip',
          title: t('chat.modelChipTitle', { provider: PROVIDERS[config.provider].label, model: config.model || t('settings.agentDefaultModel') }),
          'aria-label': t('chat.switchModel'),
          onclick: () => openModelSwitcher(),
        },
        // A command-line agent with no model named runs the one it is set to: show the program
        el('span', { class: 'model-chip-label' }, config.model || (isCliAgent(config.provider) ? PROVIDERS[config.provider].label : t('chat.chooseModel'))),
        icon('chevronDown', 12)
      ),
      iconBtn({
        class: `btn-icon${state.currentChat?.metadata?.authorsNote?.text ? ' active' : ''}`,
        title: t('chat.instructionsTitle'),
        'aria-label': t('chat.instructionsAria'),
        onclick: () => openConversationInstructions(), label: t('label.note'),
      }, icon('note')),
      iconBtn({ class: 'btn-icon', title: t('chat.searchTitle', { mod: MOD }), 'aria-label': t('chat.search'), label: t('label.search'), onclick: () => openSearch() }, icon('search')),
      iconBtn({ class: 'btn-icon', title: t('chat.historyTitle', { mod: MOD }), 'aria-label': t('chat.history'), label: t('label.history'), onclick: () => openHistory() }, icon('history')),
      iconBtn({ class: 'btn-icon', title: t('chat.exportThisChat'), 'aria-label': t('chat.exportThisChat'), label: t('label.export'), onclick: () => exportCurrentChat() }, icon('export')),
      // The sidebar has its own New Chat; this one shows while the sidebar is hidden
      iconBtn({ class: 'btn-icon toolbar-new', title: t('chat.newChatTitle', { mod: MOD }), 'aria-label': t('chat.newChat'), label: t('label.new'), onclick: () => newChat() }, icon('plus'))
    )
  );

  // Nothing configured yet: point straight at Settings instead of failing on send
  if (PROVIDERS[config.provider].requiresKey && !config.apiKey) {
    root.append(
      el(
        'div',
        { class: 'notice-banner' },
        el('span', {}, t('chat.addKeyBanner', { label: PROVIDERS[config.provider].label })),
        el('button', { class: 'btn btn-primary btn-small', onclick: () => hooks.openSettings('api') }, t('chat.openSettings'))
      )
    );
  }

  const messagesEl = el('div', { id: 'messages' });
  const messages = state.currentChat?.messages ?? [];
  // Computed once: lastAssistantIndex scans the tail — O(n²) over a long
  // chat otherwise
  const lastAssistant = lastAssistantIndex();
  updateHeightModel(main);
  // Windowed rendering: only the newest RENDER_WINDOW messages get DOM nodes;
  // scrolling near the top prepends earlier batches seamlessly (see the
  // scroll listener below). Data — search, token estimates, prompts — always
  // uses the full array; only DOM construction is windowed. The window floor
  // persists per conversation so re-renders keep whatever the user expanded.
  const conv = draftKey;
  // Back at the newest message, the window shrinks to the newest batch again:
  // without this, one trip to the top of a long chat (or a search hit there)
  // made every later rebuild construct the whole conversation.
  if (conv !== renderWindowConv || followingBottom) {
    renderWindowConv = conv;
    renderWindowStart = Infinity;
  }
  renderWindowStart = Math.min(renderWindowStart, Math.max(0, messages.length - RENDER_WINDOW));
  for (let index = renderWindowStart; index < messages.length; index++) {
    messagesEl.append(messageEl(messages[index], index, lastAssistant));
  }
  if (!messages.length && state.currentChat) {
    messagesEl.append(el('div', { class: 'empty-chat-hint hint', style: { textAlign: 'center', margin: 'auto', opacity: 0.7 } }, t('chat.emptyChatHint')));
  }
  if (notice.error) {
    messagesEl.append(
      el(
        'div',
        { class: 'error-banner' },
        el('span', {}, notice.error),
        el('button', { class: 'btn btn-primary btn-small', onclick: () => retryLast() }, t('chat.retry')),
        el('button', { class: 'btn btn-small', onclick: () => { patchNotice(state.currentChat, { error: null }); renderChat(); } }, t('common.dismiss'))
      )
    );
  }
  // The provider stopped mid-response at the max-tokens limit — say so,
  // instead of letting the text look mysteriously cut off.
  if (!isCurrentChatGenerating() && LENGTH_REASONS.has(notice.finishReason) && lastAssistantIndex() === messages.length - 1 && messages.length) {
    messagesEl.append(
      el(
        'div',
        { class: 'notice-banner' },
        el('span', {}, t('chat.limitBanner', { limit: config.params.max_tokens.toLocaleString() })),
        el('button', { class: 'btn btn-primary btn-small', onclick: () => continueLast() }, t('chat.continue')),
        el('button', { class: 'btn btn-small', onclick: () => hooks.openSettings('generation') }, t('chat.raiseLimit')),
        el('button', { class: 'btn btn-small', onclick: () => { patchNotice(state.currentChat, { finishReason: null }); renderChat(); } }, t('common.dismiss'))
      )
    );
  }
  root.append(messagesEl);

  // Floating scroll-to-bottom button for long chats
  const scrollBtn = el(
    'button',
    { id: 'scroll-bottom-btn', title: t('chat.jumpToLatest'), 'aria-label': t('chat.jumpToLatest'), onclick: () => scrollToBottom(true) },
    icon('arrowDown')
  );
  root.append(scrollBtn);
  // Intent tracking, not proximity: our own scrolls only ever move DOWN to
  // the bottom, so any upward movement is the user — unfollow immediately,
  // with no distance threshold (one slow wheel notch is enough; the old
  // 160px "near bottom" zone made streaming chunks yank slow scrollers back
  // to the bottom until they scrolled fast enough to escape it). Re-follow
  // only when the user themselves reaches the bottom.
  let lastScrollTop = messagesEl.scrollTop;
  let expandUp = null; // assigned below, after the resize observer exists
  messagesEl.addEventListener('wheel', (e) => {
    if (e.deltaY < 0) followingBottom = false;
    settleSeq++; // the user is scrolling: stop holding the restored position
  }, { passive: true });
  messagesEl.addEventListener('scroll', () => {
    const distance = messagesEl.scrollHeight - messagesEl.scrollTop - messagesEl.clientHeight;
    scrollBtn.classList.toggle('visible', distance > 300);
    // At the bottom counts as following even when scrollTop went DOWN to get
    // there: a message that shrinks (the thinking block closing as the reply
    // starts) clamps the position, and that is not the user scrolling up.
    if (distance < 2) followingBottom = true;
    else if (messagesEl.scrollTop < lastScrollTop) followingBottom = false;
    lastScrollTop = messagesEl.scrollTop;
    if (messagesEl.scrollTop < 400) expandUp?.();
  });
  // While following the newest message, any growth in a message re-anchors
  // the view: streamed text, attachment images finishing their async load,
  // and content-visibility re-estimating offscreen sizes all land here.
  messagesResizeObserver?.disconnect();
  // Coalesced to one scroll write per frame, and skipped when already at the
  // bottom: scrollTop writes change which messages are visible, which changes
  // content-visibility size estimates, which fires resizes — an unthrottled
  // callback turns that into a resize↔scroll feedback loop on long chats.
  let resizeScrollQueued = false;
  messagesResizeObserver = new ResizeObserver((entries, observer) => {
    // Another view replaced #main: this list is gone for good, stop watching
    // it (the next renderChat builds a new observer for its own list)
    if (!messagesEl.isConnected) {
      observer.disconnect();
      return;
    }
    // Remember real heights so the next render's placeholders are exact.
    // Skipped (offscreen) messages report their placeholder size — ignore.
    for (const entry of entries) {
      const node = entry.target;
      const h = entry.borderBoxSize?.[0]?.blockSize ?? entry.contentRect.height;
      if (h > 0 && node.checkVisibility?.({ contentVisibilityAuto: true })) {
        const msg = msgForNode.get(node);
        if (msg && !msg.__streaming) {
          cacheFor(msg).height = h;
          node.style.containIntrinsicSize = `auto ${Math.round(h)}px`;
        }
      }
    }
    if (!followingBottom || resizeScrollQueued) return;
    resizeScrollQueued = true;
    requestAnimationFrame(() => {
      resizeScrollQueued = false;
      if (!followingBottom) return;
      if (messagesEl.scrollHeight - messagesEl.scrollTop - messagesEl.clientHeight > 1) scrollToBottom(true);
    });
  });
  for (const child of messagesEl.children) messagesResizeObserver.observe(child, { box: 'border-box' });

  // Seamless upward expansion: prepend the previous batch of messages when
  // the user scrolls near the top, keeping the viewport anchored on what they
  // were reading. No full re-render — existing nodes (and any in-progress
  // stream) are untouched.
  let expandingUp = false;
  expandUp = () => {
    if (expandingUp || renderWindowStart <= 0) return;
    expandingUp = true;
    const from = Math.max(0, renderWindowStart - RENDER_BATCH);
    const prevHeight = messagesEl.scrollHeight;
    const frag = document.createDocumentFragment();
    for (let i = from; i < renderWindowStart; i++) {
      frag.append(messageEl(messages[i], i, lastAssistant));
    }
    messagesEl.prepend(frag);
    for (let node = messagesEl.firstElementChild, n = renderWindowStart - from; node && n > 0; node = node.nextElementSibling, n--) {
      messagesResizeObserver.observe(node, { box: 'border-box' });
    }
    renderWindowStart = from;
    messagesEl.scrollTop += messagesEl.scrollHeight - prevHeight;
    lastScrollTop = messagesEl.scrollTop;
    expandingUp = false;
  };

  // Input bar — auto-grows with content from a user-resizable base height
  // (drag the handle above the bar; double-click resets)
  const input = el('textarea', {
    id: 'chat-input',
    placeholder: isImageMode() ? t('chat.imagePlaceholder') : t('chat.messagePlaceholder', { name: ASSISTANT_NAME }),
    rows: 1,
  });
  const baseInputHeight = () =>
    Math.max(38, Math.min(state.settings.chatInputHeight ?? 38, Math.round((window.innerHeight * 0.5) / uiZoom())));
  const autoGrow = () => {
    const base = baseInputHeight();
    input.style.height = 'auto';
    input.style.height = `${Math.min(Math.max(input.scrollHeight + 2, base), Math.max(280, base))}px`;
  };
  input.addEventListener('input', autoGrow);
  input.addEventListener('input', () => { if (draftKey) stashDraft(draftKey, input); });
  const inputResizer = el('div', { id: 'input-resizer', title: t('chat.resizeInputTitle') });
  inputResizer.addEventListener('mousedown', (e) => {
    e.preventDefault();
    // Pointer travel, the measured height and the window height are viewport
    // pixels; the stored height applies inside the zoomed body (see uiZoom)
    const zoom = uiZoom();
    const startY = e.clientY;
    const startH = input.getBoundingClientRect().height;
    const move = (ev) => {
      state.settings.chatInputHeight = Math.round(
        Math.max(38, Math.min(startH + (startY - ev.clientY), window.innerHeight * 0.5) / zoom)
      );
      autoGrow();
    };
    const up = () => {
      document.removeEventListener('mousemove', move);
      document.removeEventListener('mouseup', up);
      scheduleSettingsSave();
    };
    document.addEventListener('mousemove', move);
    document.addEventListener('mouseup', up);
  });
  inputResizer.addEventListener('dblclick', () => {
    state.settings.chatInputHeight = 38;
    scheduleSettingsSave();
    autoGrow();
  });
  input.addEventListener('keydown', (e) => {
    // Never send while an IME composition is active (CJK input confirms
    // conversions with Enter; keyCode 229 covers older Chromium quirks)
    if (e.key === 'Enter' && (e.isComposing || e.keyCode === 229)) return;
    const sendKey = state.settings.sendOnEnter
      ? e.key === 'Enter' && !e.shiftKey
      : e.key === 'Enter' && (e.metaKey || e.ctrlKey);
    if (sendKey) {
      e.preventDefault();
      sendMessage();
      return;
    }
    // ArrowUp in an empty input edits your last message (standard chat idiom)
    if (e.key === 'ArrowUp' && !input.value && !isCurrentChatGenerating()) {
      const messages = state.currentChat?.messages ?? [];
      for (let i = messages.length - 1; i >= 0; i--) {
        if (messages[i].is_user) {
          e.preventDefault();
          editMessage(messages[i], i);
          return;
        }
      }
    }
  });

  // Pasted images become attachments
  input.addEventListener('paste', async (e) => {
    const files = [...(e.clipboardData?.files ?? [])].filter((f) => f.type.startsWith('image/'));
    const chat = state.currentChat;
    if (!files.length || !chat) return;
    e.preventDefault();
    let staged = 0;
    for (const file of files) {
      if (isDeleted(chat.file)) break;
      if (await stageFileObject(file, chat)) staged++;
    }
    if (staged) rerender(chat);
  });
  // Dropped files (anywhere on the chat) become attachments
  root.addEventListener('dragover', (e) => e.preventDefault());
  root.addEventListener('drop', async (e) => {
    e.preventDefault();
    const chat = state.currentChat;
    if (!chat) return;
    let staged = 0;
    for (const file of e.dataTransfer.files) {
      if (isDeleted(chat.file)) break;
      const path = window.tavern.misc?.pathForFile?.(file);
      try {
        if (path) {
          const attachment = await window.tavern.files.importUpload(path);
          if (isDeleted(chat.file)) break;
          addAttachment(chat.file, attachment);
          warnUnreadableAttachment(attachment, chat);
          staged++;
        } else if (await stageFileObject(file, chat)) {
          staged++;
        }
      } catch (err) {
        toast(t('chat.couldNotAttach', { name: file.name, msg: err.message }), 'error');
      }
    }
    if (staged) rerender(chat);
  });

  // The key hints live in the send button's tooltip instead of a line of
  // their own under the input
  const sendHint = state.settings.sendOnEnter ? t('chat.hintEnter') : t('chat.hintMetaEnter', { mod: MOD });
  const sendBtn = isCurrentChatGenerating()
    ? iconBtn({ class: 'btn-icon send-btn stop', title: t('chat.stop'), 'aria-label': t('chat.stop'), label: t('chat.stop'), onclick: () => stopGeneration() }, icon('stop'))
    : iconBtn({ class: 'btn-icon send-btn', title: sendHint, 'aria-label': t('chat.send'), label: t('chat.send'), onclick: () => sendMessage() }, icon('arrowUp'));
  const attachBtn = iconBtn({ class: 'btn-icon attach-btn', title: t('chat.attachTitle'), 'aria-label': t('chat.attachTitle'), label: t('label.attach'), onclick: () => attachFiles() },
    icon('attach')
  );
  const imageGen = state.settings.imageGen ?? {};
  if (!imageGen.enabled) imageModes.clear();
  const imageMode = isImageMode();
  // Image generation is on but set to "Same as chat" with a chat provider
  // that cannot draw: an image turn would only get prose back from a text
  // model. The button says so and leads to the setting that fixes it.
  const noImageProvider = imageGen.enabled && !imageGenAvailable();
  const noImageNotice = noImageProvider
    ? t('settings.chatProviderNoImages', { label: PROVIDERS[imageProviderId()]?.label ?? '' })
    : '';
  const imageBtn = !imageGen.enabled
    ? null
    : noImageProvider
      ? iconBtn({
            class: 'btn-icon attach-btn img-toggle',
            'aria-label': noImageNotice,
            title: noImageNotice,
            label: t('label.image'),
            onclick: () => hooks.openSettings('images'),
          },
          icon('image')
        )
      : iconBtn({
            class: `btn-icon attach-btn img-toggle${imageMode ? ' active' : ''}`,
            'aria-label': imageMode ? t('chat.imageModeOnAria') : t('chat.imageModeOffAria'),
            title: imageMode
              ? t('chat.imageModeOnTitle', { model: imageApiConfig().model })
              : t('chat.imageModeOffTitle', { model: imageApiConfig().model }),
            label: t('label.image'),
            onclick: () => {
              if (draftKey == null) return;
              if (imageModes.get(draftKey)) imageModes.delete(draftKey);
              else imageModes.set(draftKey, true);
              renderChat();
            },
          },
          icon('image')
        );

  const stagedAttachments = attachmentsFor(state.currentChat?.file);
  const chips = stagedAttachments.length
    ? el(
        'div',
        { id: 'attachment-chips' },
        stagedAttachments.map((a, i) =>
          el(
            'span',
            { class: 'attachment-chip' },
            icon(a.kind === 'image' ? 'image' : 'file', 13),
            el('span', { class: 'chip-name' }, a.name),
            el('button', {
              class: 'chip-remove',
              title: t('chat.remove'),
              'aria-label': `${t('chat.remove')} ${a.name}`,
              onclick: () => {
                removeAttachment(state.currentChat?.file, i);
                renderChat();
              },
            }, icon('close', 12))
          )
        )
      )
    : null;
  // One card holds the staged attachments, the input and its buttons; a click
  // on the card's own padding lands in the input
  const composer = el('div', { class: 'composer' }, chips, el('div', { id: 'chat-input-bar' }, attachBtn, imageBtn, input, sendBtn));
  composer.addEventListener('click', (e) => {
    if (!e.target.closest('button, textarea')) input.focus();
  });
  // Live token estimate for the draft
  const draftTokens = el('span', { id: 'draft-tokens' });
  const updateDraftTokens = () => {
    draftTokens.textContent = input.value.trim()
      ? t('chat.draftTokens', { count: estimateTokens(input.value).toLocaleString() })
      : '';
  };
  input.addEventListener('input', updateDraftTokens);
  root.append(el('div', { id: 'composer-dock' }, inputResizer, composer, el('div', { class: 'input-hint' }, draftTokens)));

  main.append(root);
  const settleToken = ++settleSeq;
  if (draft?.value) input.value = draft.value;
  autoGrow();
  updateDraftTokens();
  // Restore scroll unless explicitly jumping (chat switch) or the user was
  // already following the bottom.
  if (scrollBottom || !prevScroll || followingBottom) {
    scrollToBottom(true);
    // Right after a rebuild, layout keeps settling for a few frames (image
    // decode, content-visibility estimates). Hold the anchor while it does;
    // a user scrolling away flips followingBottom and stops the pinning.
    const settle = (frames) => {
      if (frames <= 0 || !followingBottom || settleToken !== settleSeq) return;
      scrollToBottom(true);
      requestAnimationFrame(() => settle(frames - 1));
    };
    requestAnimationFrame(() => settle(12));
  } else {
    const anchorEl =
      prevScroll.anchorIndex != null
        ? messagesEl.querySelector(`[data-index="${prevScroll.anchorIndex}"]`)
        : null;
    const restore = () => {
      messagesEl.scrollTop = anchorEl
        ? anchorEl.offsetTop - prevScroll.anchorOffset
        : prevScroll.top;
    };
    restore();
    followingBottom = false;
    // Re-apply while content-visibility height estimates settle, same as the
    // bottom-anchored path; a user scroll to the bottom flips followingBottom
    // and stops the hold.
    const settleAnchor = (frames) => {
      if (frames <= 0 || followingBottom || settleToken !== settleSeq) return;
      restore();
      requestAnimationFrame(() => settleAnchor(frames - 1));
    };
    requestAnimationFrame(() => settleAnchor(12));
  }
  // Also while a reply streams: the next message can be typed meanwhile
  // (sending waits for the reply to finish)
  if (mayFocusInput) input.focus();
  if (draft?.value) {
    input.setSelectionRange(draft.selStart ?? input.value.length, draft.selEnd ?? input.value.length);
  }
}

/**
 * Whether a render may move keyboard focus into the chat input. Renders are
 * also triggered from the background (a reply finishing, auto-title,
 * compression, a late image), seconds after the user moved on: focus must not
 * be pulled out of an open dialog or a text field elsewhere — the rest of
 * what they were typing would land in the chat input, and Enter would send
 * it. A button or list row outside #main (the sidebar entry that opened this
 * conversation) hands focus over as before, and so does any field when the
 * render is the user opening a conversation (`navigating`).
 */
function inputMayTakeFocus(main, { navigating = false } = {}) {
  if (document.querySelector('.modal-overlay')) return false;
  const active = document.activeElement;
  if (navigating || !active || active === document.body || main.contains(active)) return true;
  const typing =
    active instanceof HTMLInputElement ||
    active instanceof HTMLTextAreaElement ||
    active instanceof HTMLSelectElement ||
    active.isContentEditable;
  return !typing;
}

/**
 * Under a reply: the earlier conversations and documents it was given
 * passages from. A conversation opens at the recalled message.
 */
function sourcesLine(msg) {
  const sources = msg.is_user ? [] : distinctSources(msg.extra?.sources);
  if (!sources.length) return null;
  const chips = [];
  for (const source of sources) {
    const name = source.title || t('sidebar.newConversation');
    if (source.kind === 'chat') {
      chips.push(
        el(
          'button',
          {
            class: 'msg-source',
            title: t('chat.openRecalled'),
            onclick: async () => {
              try {
                const here = isCurrentConversation(source.ref);
                if (here || (await openConversation(source.ref))) jumpToMessage(source.seq);
              } catch {
                toast(t('chat.recalledGone'), 'error'); // deleted since
              }
            },
          },
          icon('history', 12),
          el('span', {}, name)
        )
      );
    } else {
      chips.push(el('span', { class: 'msg-source', title: t('chat.recalledDocument') }, icon('file', 12), el('span', {}, name)));
    }
  }
  return el('div', { class: 'msg-sources' }, el('span', { class: 'msg-sources-label' }, t('chat.recalledFrom')), ...chips);
}

function messageEl(msg, index, lastAssistant = lastAssistantIndex()) {
  const isUser = !!msg.is_user;

  const content = el('div', { class: 'msg-content' });
  // Dots while waiting for the first token (unless thinking is already
  // streaming in and visible) — also for a message a regenerate or swipe
  // just cleared whose request is still being assembled
  const hasVisibleThinking = !!(reasoningText.get(msg) && state.settings.showThinking !== false);
  if (!msg.mes && !hasVisibleThinking && (msg.__streaming || currentChatRun()?.msg === msg)) {
    content.append(streamingDots());
  } else {
    content.innerHTML = renderedMarkdown(msg);
  }
  if (msg.__streaming) {
    streamingMsgEl = content;
    content.setAttribute('aria-live', 'polite');
    // Delegated (the block is rebuilt every repaint frame): a manual toggle
    // makes the user's open/closed choice stick for the rest of the stream.
    content.addEventListener('click', (e) => {
      if (!e.target.closest('.thinking-block > summary')) return;
      thinkingToggled.add(msg);
      // Reopening mid-stream should resume at the live tail, not the top
      // (closed <details> zero out their text's scroll state). rAF: the
      // toggle's default action lands after this event, and a repaint may
      // swap the element in between — re-query the live one.
      requestAnimationFrame(() => {
        const text = content.querySelector('.thinking-block[open] > .thinking-text');
        if (text) text.scrollTop = text.scrollHeight;
      });
    });
  }
  const isLastAssistant = !isUser && index === lastAssistant;
  const actions = el(
    'div',
    { class: 'msg-actions' },
    iconBtn({ class: 'btn-icon', title: t('common.copy'), 'aria-label': t('chat.copyMessage'), label: t('label.copy'), onclick: () => { navigator.clipboard.writeText(msg.mes); toast(t('common.copied')); } }, icon('copy', 14)),
    iconBtn({ class: 'btn-icon', title: t('chat.edit'), 'aria-label': t('chat.editMessage'), label: t('label.edit'), onclick: () => editMessage(msg, index) }, icon('edit', 14)),
    isLastAssistant
      ? iconBtn({ class: 'btn-icon', title: t('chat.regenerateTitle', { mod: MOD }), 'aria-label': t('chat.regenerateAria'), label: t('label.regenerate'), onclick: () => regenerateLast() }, icon('regenerate', 14))
      : null,
    isLastAssistant && msg.mes.trim()
      ? iconBtn({ class: 'btn-icon', title: t('chat.continueResponse'), 'aria-label': t('chat.continueResponse'), label: t('label.cont'), onclick: () => continueLast() }, icon('continue', 14))
      : null,
    iconBtn({ class: 'btn-icon', title: t('chat.branch'), 'aria-label': t('chat.branch'), label: t('label.branch'), onclick: () => branchFrom(index) }, icon('branch', 14)),
    // No delete on the message still being streamed into — the run owns it
    msg.__streaming
      ? null
      : iconBtn({ class: 'btn-icon', title: t('chat.deleteTitle'), 'aria-label': t('chat.deleteMessage'), label: t('label.delete'), onclick: (e) => deleteMessage(index, { fromHere: e.shiftKey ? true : null }) }, icon('trash', 14))
  );

  // No avatar and no visible name: the side and the bubble say who is
  // speaking. The name stays for screen readers.
  const body = el('div', { class: 'msg-body' }, el('span', { class: 'sr-only' }, msg.name), attachmentStrip(msg), content, sourcesLine(msg));
  // Under the message: alternatives pager (always shown), then the actions
  // and the time, which appear on hover or keyboard focus
  const footer = el(
    'div',
    { class: 'msg-footer' },
    actions,
    el('span', {
      class: 'msg-time',
      title: msg.extra?.cost
        ? t('chat.costTooltip', {
            inTokens: msg.extra.cost.inTokens.toLocaleString(),
            outTokens: msg.extra.cost.outTokens.toLocaleString(),
          }) +
          (msg.extra.cost.cachedTokens
            ? ` · ${t('chat.costCachedTooltip', { cached: msg.extra.cost.cachedTokens.toLocaleString() })}`
            : '') +
          (msg.extra.cost.usd != null
            ? ` · ${msg.extra.cost.exact ? '' : '~'}${formatUSD(msg.extra.cost.usd)}`
            : '') +
          (msg.extra.cost.model ? ` · ${msg.extra.cost.model}` : '')
        : undefined,
    }, formatTime(msg.send_date))
  );

  // Swipe bar: the last assistant message can view and generate alternatives;
  // older messages with stored swipes can still be paged through.
  const canGenerate = isLastAssistant;
  if (!isUser && !msg.__streaming && !isCurrentChatGenerating() && (canGenerate || (msg.swipes?.length ?? 0) > 1)) {
    const count = msg.swipes?.length ?? 1;
    const current = (msg.swipe_id ?? 0) + 1;
    footer.prepend(
      el(
        'div',
        // A lone response's pager (only "generate an alternative") stays out of
        // the way with the other actions; real alternatives are always shown
        { class: `swipe-bar${count > 1 ? '' : ' solo'}` },
        iconBtn({ class: 'btn-icon', title: t('chat.prevResponse'), 'aria-label': t('chat.prevResponse'), label: t('label.prev'), disabled: current <= 1, onclick: () => swipeAt(index, -1) }, icon('chevronLeft', 14)),
        el('span', {}, `${current} / ${count}`),
        iconBtn({
          class: 'btn-icon',
          title: count > current ? t('chat.nextResponse') : t('chat.generateAlternative'),
          'aria-label': count > current ? t('chat.nextResponse') : t('chat.generateAlternative'),
          label: t('label.next'),
          disabled: !canGenerate && current >= count,
          onclick: () => swipeAt(index, 1),
        }, icon('chevronRight', 14))
      )
    );
  }

  const node = el('div', { class: `msg${isUser ? ' user' : ''}`, dataset: { index } }, body, footer);
  node.style.containIntrinsicSize = `auto ${estimateHeight(msg)}px`;
  msgForNode.set(node, msg);
  return node;
}
const msgForNode = new WeakMap(); // .msg element -> message, for height measurement

function lastAssistantIndex(chat = state.currentChat) {
  const messages = chat?.messages ?? [];
  for (let i = messages.length - 1; i >= 0; i--) {
    if (!messages[i].is_user && !messages[i].is_system) return i;
  }
  return -1;
}

function scrollToBottom(force) {
  const elMessages = document.getElementById('messages');
  if (!elMessages) return;
  // Non-forced calls (streaming chunks) follow the user's intent, never
  // their proximity — a user who scrolled up stays where they are
  if (force || followingBottom) {
    elMessages.scrollTop = elMessages.scrollHeight;
    followingBottom = true;
  }
}

// ---------------------------------------------------------------------------
// Attachments

// ---------------------------------------------------------------------------
// Sending & generation

// Conversations currently persisting a send/edit before generateResponse
// registers a run, preventing double-Enter / double-click races on the file.
const pendingSends = new Set(); // convKey

export async function sendMessage({ asImage = false } = {}) {
  if (isCurrentChatGenerating() || !state.currentChat) return;
  // Pin the conversation now: every await below is a chance for the user to
  // switch chats, and the reply must land where the message was sent.
  let chat = state.currentChat;
  const key = convKey(chat.file);
  if (pendingSends.has(key) || runFor(chat.file)) return;
  // Explicit request or the image toggle — either routes this turn to the image model
  const useImage = (asImage || imageModes.get(key) === true) && imageGenAvailable();
  const input = document.getElementById('chat-input');
  const text = input?.value.trim() ?? '';
  const attachments = attachmentsFor(chat.file);
  const lastIsUser = chat.messages.at(-1)?.is_user;
  if (useImage && !text && !attachments.length) {
    toast(t('chat.describeImage'), 'error');
    return;
  }
  // Empty input only allowed to continue after a user msg
  if (!text && !attachments.length && !lastIsUser) return;

  pendingSends.add(key);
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
      chatDrafts.delete(key);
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
    // The image toggle routes this turn to the dedicated image provider/model
    await generateResponse({ chat, ...(useImage ? { configOverride: imageApiConfig() } : {}) });
  } finally {
    pendingSends.delete(key);
  }
}

// How long prompt assembly may run before the pending state is painted
const PENDING_PAINT_MS = 150;

// ---------------------------------------------------------------------------
// Recall: passages of earlier conversations and of saved documents that bear
// on the newest question (main process: memory.js), added to the prompt when
// the user has turned the feature on.

async function generateResponse({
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
  const undoHints = { pushedSwipe, prevMes, prevDate, prevSources: savedSources, baseAttachments, baseLength };

  if (PROVIDERS[config.provider].requiresKey && !config.apiKey) {
    setNotice(chat.file, { error: t('chat.noKeyError', { label: PROVIDERS[config.provider].label }) });
    // The caller already cleared the message (regenerate) or pushed an empty
    // swipe for this attempt: put it back, nothing will be generated
    if (intoMessage) undoEmptyAttempt(intoMessage, chat, undoHints);
    if (foreground()) renderChat();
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
    if (state.runs.has(requestId) && !run.sent && foreground()) renderChat({ scrollBottom: !intoMessage });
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
    if (foreground()) renderChat();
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
  reasoningText.delete(msg); // a fresh attempt starts its thinking from scratch
  thinkingToggled.delete(msg);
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
  if (foreground()) renderChat({ scrollBottom: !intoMessage });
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
    if (isOnScreen(chat)) renderChat();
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

/** Retry after a failed generation (error-banner button). */
async function retryLast() {
  if (isCurrentChatGenerating()) return;
  const notice = currentNotice();
  patchNotice(state.currentChat, { error: null });
  // A failed image turn retries against the image model, not the chat model —
  // with the image settings as they are NOW (see generateResponse)
  const configOverride = notice.imageTurn && imageGenAvailable() ? imageApiConfig() : undefined;
  const messages = state.currentChat?.messages ?? [];
  if (messages.at(-1)?.is_user) await generateResponse({ configOverride });
  else await regenerateLast({ configOverride });
}

export async function regenerateLast({ chat = state.currentChat, configOverride = null } = {}) {
  if (!chat || isDeleted(chat.file) || runFor(chat.file)) return;
  // The newest message is the user's and has no reply yet (it was stopped or
  // failed before any text): "regenerate" means write that reply. Rewriting
  // the last assistant message instead would replace an older, finished reply
  // and leave the user's newest message unanswered below it.
  if (chat.messages.at(-1)?.is_user) {
    await generateResponse({ chat, configOverride });
    return;
  }
  const idx = lastAssistantIndex(chat);
  if (idx < 0) return;
  if (chat === state.currentChat) pushUndo();
  const msg = chat.messages[idx];
  reroutedMessages.delete(msg);
  const prevMes = msg.mes;
  const prevDate = msg.send_date;
  msg.mes = '';
  if (msg.swipes) msg.swipes[msg.swipe_id ?? 0] = '';
  msg.send_date = nowISO();
  await generateResponse({ historyUpTo: idx, intoMessage: msg, configOverride, chat, prevMes, prevDate });
}

/**
 * Resume a response that was truncated by the max-tokens limit: the partial
 * assistant message is sent as the last turn (a prefill for models that
 * support it) and new tokens are appended to it in place.
 */
async function continueLast() {
  if (isCurrentChatGenerating()) return;
  const idx = lastAssistantIndex();
  if (idx < 0) return;
  pushUndo();
  const msg = state.currentChat.messages[idx];
  const prevMes = msg.mes;
  msg.mes = msg.mes.replace(/\s+$/, ''); // no trailing whitespace in a prefill
  if (msg.swipes) msg.swipes[msg.swipe_id ?? 0] = msg.mes;
  await generateResponse({ historyUpTo: idx + 1, intoMessage: msg, prevMes, continuation: true });
}

async function swipeAt(idx, direction) {
  if (idx < 0 || isCurrentChatGenerating()) return;
  const msg = state.currentChat.messages[idx];
  if (!msg || msg.is_user) return;
  if (!msg.swipes) {
    msg.swipes = [msg.mes];
    msg.swipe_id = 0;
  }
  const target = (msg.swipe_id ?? 0) + direction;
  if (target < 0) return;
  if (target < msg.swipes.length) {
    msg.swipe_id = target;
    msg.mes = msg.swipes[target];
    const chat = state.currentChat;
    await persistChat();
    if (isOnScreen(chat)) renderChat();
  } else if (idx === lastAssistantIndex()) {
    // Generate a brand-new alternative (only the last message can grow)
    pushUndo();
    reroutedMessages.delete(msg);
    const prevDate = msg.send_date;
    msg.swipes.push('');
    msg.swipe_id = msg.swipes.length - 1;
    msg.mes = '';
    msg.send_date = nowISO();
    await generateResponse({ historyUpTo: idx, intoMessage: msg, pushedSwipe: true, prevDate });
  }
}

// ---------------------------------------------------------------------------
// Editing / deleting / undo

function editMessage(msg, index) {
  // No edits while this chat streams: a save's rewrite would race the
  // finishing run's append and duplicate the reply on disk
  if (isCurrentChatGenerating()) return;
  const messagesEl = document.getElementById('messages');
  const msgEl = messagesEl?.querySelector(`[data-index="${index}"] .msg-body`);
  if (!msgEl) return;
  clear(msgEl);
  // Pin the conversation: the handlers below await, and the user may switch
  // chats meanwhile — the save and the regenerated reply belong here.
  const chat = state.currentChat;
  const textarea = el('textarea', { rows: 6 }, msg.mes);
  // One save at a time: the handlers await between their steps, and a second
  // click landing in one of those gaps (a double-click on a large chat, whose
  // rewrite takes a while) would run the steps twice — two swipe slots pushed
  // for one new reply. The edit UI is torn down by the render that follows a
  // save, so the flag only ever needs clearing when a save throws.
  let saving = false;
  const once = (fn) => async () => {
    if (saving) return;
    saving = true;
    try {
      await fn();
    } finally {
      saving = false;
    }
  };
  const save = async () => {
    if (chat === state.currentChat) pushUndo();
    msg.mes = textarea.value;
    if (msg.swipes) msg.swipes[msg.swipe_id ?? 0] = textarea.value;
    await persistChat(chat);
  };
  // Any message can be edited in place. "Save & Regenerate" additionally
  // re-runs the model from this point: the reply to the latest user message
  // regenerates in place (keeping its swipes); anywhere else the conversation
  // first rewinds to this message so the fresh response follows it. An edited
  // assistant message is kept as a swipe next to the new alternative.
  const messages = chat.messages;
  const lastIsReplyToThis = msg.is_user && index === messages.length - 2 && !messages.at(-1)?.is_user;
  const rewinds = index < messages.length - 1 && !lastIsReplyToThis;
  const regenTitle = msg.is_user
    ? rewinds
      ? t('chat.saveRegenRewindTitle', { mod: MOD })
      : t('chat.saveRegenTitle')
    : rewinds
      ? t('chat.saveRegenSwipeRewindTitle', { mod: MOD })
      : t('chat.saveRegenSwipeTitle');
  const saveAndRegenerate = once(async () => {
    const key = convKey(chat.file);
    if (isDeleted(chat.file) || runFor(chat.file) || pendingSends.has(key)) return;
    pendingSends.add(key);
    try {
      await save(); // pushes the undo snapshot the rewind below shares
      if (isDeleted(chat.file) || runFor(chat.file)) return;
      if (isCurrentConversation(chat.file) && state.currentChat !== chat) return;
      if (msg.is_user) {
        if (lastIsReplyToThis) {
          await regenerateLast({ chat });
          return;
        }
        await rewindTo(chat, index);
        if (isDeleted(chat.file) || runFor(chat.file)) return;
        await generateResponse({ chat });
        return;
      }
      await rewindTo(chat, index);
      if (isDeleted(chat.file) || runFor(chat.file)) return;
      // Keep the edit as an alternative and stream a new one beside it
      if (!msg.swipes) {
        msg.swipes = [msg.mes];
        msg.swipe_id = 0;
      }
      reroutedMessages.delete(msg);
      const prevDate = msg.send_date;
      msg.swipes.push('');
      msg.swipe_id = msg.swipes.length - 1;
      msg.mes = '';
      msg.send_date = nowISO();
      await generateResponse({ historyUpTo: index, intoMessage: msg, pushedSwipe: true, prevDate, chat });
    } finally {
      pendingSends.delete(key);
    }
  });
  const saveOnly = once(async () => {
    await save();
    if (isOnScreen(chat)) renderChat();
  });
  // Escape cancels, ⌘/Ctrl+Enter saves — never during an IME composition,
  // where both keys belong to the candidate window
  textarea.addEventListener('keydown', (e) => {
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      renderChat();
    } else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      saveOnly();
    }
  });
  msgEl.append(
    el('div', { class: 'msg-edit-area' }, textarea),
    el(
      'div',
      { class: 'msg-edit-actions' },
      el('button', { class: 'btn btn-small', onclick: () => renderChat() }, t('common.cancel')),
      el('button', { class: 'btn btn-small', title: regenTitle, onclick: saveAndRegenerate }, t('chat.saveRegenerate')),
      el('button', { class: 'btn btn-primary btn-small', title: t('chat.saveOnlyTitle'), onclick: saveOnly }, t('common.save'))
    )
  );
  textarea.focus();
  // The editor is taller than the message it replaced; its buttons can end up
  // under the composer
  msgEl.scrollIntoView({ block: 'nearest' });
}

/**
 * Keep the compression summary consistent after `count` messages starting at
 * `from` were removed (call after the splice): the boundary shifts with a
 * removal inside the summarized region, and a removal that crosses it — or
 * rewinds the conversation into it — drops the summary (summaryAfterRemoval
 * has the rules). The undo snapshot the caller pushed restores it.
 */
function trimSummaryAfterRemoval(chat, from, count) {
  const summary = summaryAfterRemoval(chat.metadata.summary, from, count, chat.messages.length);
  if (summary) chat.metadata.summary = summary;
  else delete chat.metadata.summary;
}

/**
 * The message list was cut or restored by hand: the per-conversation banners
 * (failed request, reply cut off at the token limit) described a reply that
 * may no longer be the last one. Left up, "Continue" or "Retry" would act on
 * whichever older reply moved into its place.
 */
function clearStaleNotices(chat) {
  patchNotice(chat, { error: null, finishReason: null });
}

/** Drop every message after `index` (the caller has pushed the undo snapshot). */
async function rewindTo(chat, index) {
  const removed = chat.messages.length - index - 1;
  if (removed <= 0) return 0;
  chat.messages.splice(index + 1);
  trimSummaryAfterRemoval(chat, index + 1, removed);
  clearStaleNotices(chat);
  await persistChat(chat);
  toast(t('chat.rewound', { count: removed, mod: MOD }));
  return removed;
}

/** Cancel / only this message / this and everything after. */
function deleteScopeDialog(after) {
  return new Promise((resolve) => {
    const content = el(
      'div',
      {},
      el('p', { class: 'confirm-message' }, t('chat.deleteScopeMessage', { count: after })),
      el(
        'div',
        { class: 'modal-actions' },
        el('button', { class: 'btn', onclick: () => done(null) }, t('common.cancel')),
        el('button', { class: 'btn', onclick: () => done(false) }, t('chat.deleteThisOnly')),
        el('button', { class: 'btn btn-danger', onclick: () => done(true) }, t('chat.deleteThisAndAfter', { count: after }))
      )
    );
    const overlay = modal(content, { width: 460, onClose: () => resolve(null) });
    function done(result) {
      resolve(result);
      overlay.close();
    }
  });
}

/**
 * Delete one message, or — for a message in the middle of the conversation —
 * offer to delete it together with everything after it. `fromHere` skips the
 * dialog: true deletes from here, false deletes only this message.
 */
async function deleteMessage(index, { fromHere = null } = {}) {
  // Same rule as editMessage/swipeAt: no array mutation while this chat
  // streams — the run's append/rewrite would race the delete on disk
  if (isCurrentChatGenerating() || !state.currentChat) return;
  const chat = state.currentChat;
  const target = chat.messages[index];
  if (!target) return;
  const after = chat.messages.length - index - 1;
  let scope = fromHere;
  if (scope === null) scope = after > 0 ? await deleteScopeDialog(after) : false;
  if (scope === null) return; // cancelled
  // The dialog awaited: the user may have switched chats or started a reply,
  // or the list changed under the dialog (undo and regenerate have shortcuts)
  // — the index must still name the message the trash button belonged to
  if (chat !== state.currentChat || isCurrentChatGenerating() || chat.messages[index] !== target) return;
  pushUndo();
  const count = scope ? chat.messages.length - index : 1;
  chat.messages.splice(index, count);
  trimSummaryAfterRemoval(chat, index, count);
  clearStaleNotices(chat);
  await persistChat(chat);
  if (isOnScreen(chat)) renderChat();
  if (count > 1) toast(t('chat.deletedCount', { count, mod: MOD }));
}

export async function chatUndo() {
  // Undo swaps the messages array for a snapshot clone — never while a run
  // is streaming into the live array.
  if (isCurrentChatGenerating()) return;
  const chat = state.currentChat;
  if (popUndo()) {
    clearStaleNotices(chat);
    await persistChat();
    if (isOnScreen(chat)) renderChat();
    toast(t('chat.undone'));
  }
}

/** Copy messages 0..index into a fresh chat file and switch to it. */
async function branchFrom(index) {
  if (isCurrentChatGenerating() || !state.currentChat) return;
  const src = state.currentChat;
  const token = nextSelection(); // a branch is a chat switch like any other
  let branch;
  try {
    branch = await window.tavern.chats.create(userName());
  } catch (err) {
    toast(t('chat.saveFailed', { msg: err.message }), 'error');
    return;
  }
  // Deep copies: the branch must not share swipe lists or attachment records
  // with the conversation it was cut from
  const messages = src.messages.slice(0, index + 1).map(({ __streaming, ...m }) => structuredClone(m));
  const metadata = {
    ...branch.metadata,
    ...(src.metadata.title ? { title: `${src.metadata.title}${t('chat.branchSuffix')}` } : {}),
    // The conversation's own settings carry over: its instructions /
    // author's note and the model it was talking to
    ...(src.metadata.authorsNote ? { authorsNote: structuredClone(src.metadata.authorsNote) } : {}),
    ...(src.metadata.model ? { model: structuredClone(src.metadata.model) } : {}),
    branchedFrom: { file: src.file, index },
  };
  // Branches never inherit the source's compression summary — the copied
  // messages are all present verbatim.
  delete metadata.summary;
  const branched = { file: branch.file, metadata, messages };
  if (!(await persistChat(branched))) return; // reported; stay on the source chat
  // The user opened something else meanwhile: the branch is saved and
  // listed, just not shown
  if (!isLatestSelection(token)) {
    await refreshConversations();
    return;
  }
  state.currentChat = branched;
  state.undoStack = [];
  await refreshConversations();
  if (isOnScreen(branched)) renderChat({ scrollBottom: true });
  toast(t('chat.branched'));
}

// ---------------------------------------------------------------------------
// History & search modals

// The message a jump last landed on, and the timer that takes its ring off
let jumpTarget = null;
let jumpTimer = null;

function jumpToMessage(index) {
  let target = document.querySelector(`#messages [data-index="${index}"]`);
  if (!target && index >= 0 && index < renderWindowStart) {
    // The hit is above the rendered window (windowed rendering) — widen the
    // window to include it, with some context above, then re-render.
    followingBottom = false; // or the render would shrink the window back to the newest messages
    renderWindowStart = Math.max(0, index - 20);
    renderChat();
    target = document.querySelector(`#messages [data-index="${index}"]`);
  }
  if (target) {
    // The post-render settle loop pins the view to the bottom while following;
    // a search jump is an explicit navigation — stop following first or the
    // pin can yank the target back down before the scroll lands.
    followingBottom = false;
    const token = ++settleSeq; // ...and the render's own position hold must not undo the jump
    target.scrollIntoView({ block: 'center' });
    // content-visibility resolves real heights only as regions come into
    // view: the first jump into a far part of a long chat lands on estimated
    // coordinates, then everything above re-sizes and shifts the target.
    // Re-align after layout settles (twice — estimates can cascade).
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        if (token !== settleSeq || !target.isConnected) return;
        target.scrollIntoView({ block: 'center' });
        setTimeout(() => {
          if (token !== settleSeq || !target.isConnected) return;
          target.scrollIntoView({ block: 'center' });
        }, 120);
      })
    );
    // One ring at a time; jumping to the same message again starts it over
    clearTimeout(jumpTimer);
    jumpTarget?.classList.remove('jump-target');
    void target.offsetWidth; // restarts the fade when it is the same message
    jumpTarget = target;
    target.classList.add('jump-target');
    jumpTimer = setTimeout(() => target.classList.remove('jump-target'), 1600);
  }
}
