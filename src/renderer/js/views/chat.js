// Chat view: message list, streaming generation, swipes, editing, history,
// search, and export.

import { el, clear, uuid, nowISO, formatTime, toast, modal, confirmDialog, escapeHtml, formatUSD, formatModelPricing, estimateTokens, stripMarkdown, uiZoom, IS_MAC } from '../util.js';
import { renderMarkdown } from '../markdown.js';
import { stableBoundary } from '../streamSplit.js';
import { buildMessages, summaryAfterRemoval } from '../promptBuilder.js';
import { recallQuery, recalledForPrompt, distinctSources } from '../recall.js';
import {
  state,
  apiConfig,
  userName,
  devLog,
  pushUndo,
  popUndo,
  scheduleSettingsSave,
  PROVIDERS,
  chatSystemPrompt,
  ASSISTANT_CHARACTER,
  DEFAULT_COMPRESSION_PROMPT,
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
  rememberModelContext,
  knownModelContext,
  rememberModelPricing,
  knownModelPricing,
  fetchModels,
} from '../state.js';
import { streamingDots, iconBtn } from '../components.js';
import { icon } from '../icons.js';
import { imageFollowupAction, decorateModelError, imageHintMessage } from '../imageFlow.js';
import { t, currentLocale } from '../../../shared/i18n.js';
import { foldText, truncateChars } from '../../../shared/text.js';

const ASSISTANT_NAME = ASSISTANT_CHARACTER.card.data.name;

let cb = {}; // { renderSidebar, navigate }
let streamingMsgEl = null; // content element receiving chunks
// Unsent input, kept per conversation so switching away and back never loses
// a draft (and never leaks one into another conversation). In-memory only.
const chatDrafts = new Map(); // convKey -> {value, selStart, selEnd}
let renderedDraftKey = null; // conversation the live #chat-input belongs to
function stashDraft(key, input) {
  if (input.value) chatDrafts.set(key, { value: input.value, selStart: input.selectionStart, selEnd: input.selectionEnd });
  else chatDrafts.delete(key);
}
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
// Stop reasons that mean "truncated by the max-tokens limit" per provider
const LENGTH_REASONS = new Set(['length', 'max_tokens', 'MAX_TOKENS']);
const newMessages = new WeakSet(); // messages not yet on disk → append instead of rewrite
const reroutedMessages = new WeakSet(); // placeholder responses already re-routed to the image model — never loop

// Per-conversation notices (error banner, finish reason, trimmed count, image
// config for Retry), keyed by convKey. A background run's error must not
// bleed into the conversation on screen; it surfaces when its own
// conversation is opened.
const chatNotices = new Map(); // convKey -> {error, finishReason, trimmed, imageTurn}

function setNotice(charName, file, patch) {
  const key = convKey(charName, file);
  chatNotices.set(key, { ...(chatNotices.get(key) ?? {}), ...patch });
}

// Which character each loaded chat object belongs to. state.selectedCharacter
// changes the moment a switch STARTS, while state.currentChat follows only
// once the new chat has loaded — and a dialog opened on one conversation can
// outlive a Ctrl+Tab to another. Anything that saves, keys or builds a prompt
// for a conversation asks the chat itself, never the selection.
//
const chatCharacters = new WeakMap(); // chat -> the character it was opened for
function adoptChat(chat, character) {
  if (chat && character) chatCharacters.set(chat, character);
  return chat;
}
/** The character a chat belongs to (falls back to the selection for a chat nobody adopted). */
function characterOf(chat) {
  if (!chat) return null;
  return chatCharacters.get(chat) ?? state.selectedCharacter;
}
/** Its name — what the chat's folder, drafts and notices are keyed by. */
function ownerOf(chat) {
  return characterOf(chat)?.card.data.name ?? null;
}
/**
 * The folder name to write `chat` under: its own character's name.
 * `fallback` only serves a chat nobody adopted — never the selection, which
 * may be gone by the time a background write runs.
 */
function nameFor(chat, fallback = null) {
  const pinned = chatCharacters.get(chat);
  return pinned ? pinned.card.data.name : fallback;
}

/** The run of a stream event. */
function runOf(requestId) {
  return state.runs.get(requestId);
}
/** The name a run's conversation goes by: its chat's character, else the name it started with. */
function runName(run) {
  return nameFor(run.chat, run.charName);
}

/** Whether the conversation on screen is this character's `file` (files are per character folder). */
function isCurrentConversation(charName, file) {
  return state.currentChat?.file === file && ownerOf(state.currentChat) === charName;
}

// Conversations deleted this session. Background work that was already in
// flight for one (a compression call, a late image save) must not write it
// back to disk or repaint it; file names are unique, so entries never clash
// with a later chat.
const deletedChats = new Set(); // convKey
function isDeleted(charName, file) {
  return deletedChats.has(convKey(charName, file));
}

/** Patch a chat's notice by the chat object (no-op when its owner is unknown). */
function clearNotice(chat, patch) {
  const owner = ownerOf(chat);
  if (chat && owner != null) setNotice(owner, chat.file, patch);
}

function currentNotice() {
  const key = currentConvKey();
  return key == null ? {} : (chatNotices.get(key) ?? {});
}
// Image toggle, per conversation: while on, Send routes prompts to the image model
const imageModes = new Map(); // convKey -> true
function currentConvKey() {
  const owner = ownerOf(state.currentChat);
  if (!state.currentChat || !state.selectedCharacter || owner == null) return null;
  return convKey(owner, state.currentChat.file);
}
/** The chat is the one on screen, in the chat view. Re-check after every await. */
function isOnScreen(chat) {
  return !!chat && chat === state.currentChat && state.view === 'chat';
}
function isImageMode() {
  const key = currentConvKey();
  return key != null && imageModes.get(key) === true && imageGenAvailable();
}
// Keyboard-shortcut hints: ⌘ on macOS, Ctrl+ elsewhere (mirrors sidebar.js)
const MOD = IS_MAC ? '⌘' : 'Ctrl+';
// Monotonic selection token: async chat/character switches bail out when a
// newer selection started while they were awaiting.
let selectionSeq = 0;
/** An inline message edit is open — a full renderChat() would discard it. */
function inlineEditOpen() {
  return !!document.querySelector('#messages .msg-edit-area');
}
/** Update the toolbar title without a rebuild (used while an edit is open). */
function updateChatTitleInPlace(title) {
  const titleEl = document.querySelector('#chat-root .chat-title-text');
  if (titleEl) titleEl.textContent = title;
}
let pendingAttachments = []; // uploads staged in the input bar, sent with the next message
// Prompt-ready upload contents, LRU-capped: image entries are base64 data
// URLs that can run tens of MB each, so an unbounded cache leaks memory over
// a long session. Map iteration order doubles as recency (see resolveAttachments).
const resolvedUploads = new Map(); // upload file -> {kind, dataURL?|text?} for prompt building
const RESOLVED_UPLOADS_MAX = 32;

let renderQueued = false;

// renderChat rebuilds the full message list on every interaction, but most
// messages are unchanged between rebuilds — cache their rendered markdown and
// token estimate per message object so long chats don't re-run the parser
// (and the CJK token scan) for every message on every click.
let renderCache = new WeakMap(); // msg -> { mes, html?, tokens? }

/** Cached HTML embeds localized text (code copy-buttons) — drop it on locale change. */
export function clearRenderCache() {
  renderCache = new WeakMap();
}

function cacheFor(msg) {
  let entry = renderCache.get(msg);
  if (!entry || entry.mes !== msg.mes) {
    entry = { mes: msg.mes };
    renderCache.set(msg, entry);
  }
  return entry;
}

// Placeholder heights for offscreen messages (content-visibility: auto).
// A flat 90px placeholder made the scrollbar stutter on long chats: each
// message scrolled into view for the first time snapped from 90px to its
// real height, scrollHeight jumped, and the thumb fought scroll anchoring.
// Estimating from the text length lands close enough that the correction is
// a few pixels, and measured heights are remembered across re-renders.
const MSG_CHROME_PX = 34; // action row + gap
let heightModel = { charsPerLine: 100, linePx: 21.7 };
function updateHeightModel(main) {
  const fontPx = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--chat-font-size')) || 14;
  // .msg is capped at 760px, inside the #messages padding
  const width = Math.min(760, (main?.clientWidth || 760) - 40);
  heightModel = { charsPerLine: Math.max(20, width / (fontPx * 0.46)), linePx: fontPx * 1.55 };
}
function estimateHeight(msg) {
  const measured = cacheFor(msg).height;
  if (measured) return measured;
  let lines = 0;
  for (const para of String(msg.mes ?? '').split('\n')) {
    lines += Math.max(1, Math.ceil(para.length / heightModel.charsPerLine));
  }
  const images = msg.extra?.attachments?.length ? 160 : 0;
  return Math.round(Math.max(1, lines) * heightModel.linePx + MSG_CHROME_PX + images);
}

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

function renderedBody(msg) {
  const entry = cacheFor(msg);
  return (entry.html ??= renderMarkdown(msg.mes));
}

function renderedMarkdown(msg) {
  return thinkingHTML(msg) + renderedBody(msg);
}

function messageTokens(msg) {
  const entry = cacheFor(msg);
  return (entry.tokens ??= estimateTokens(msg.mes));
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

export function initChat(callbacks) {
  cb = callbacks;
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
    setNotice(run.charName, run.file, { finishReason: finishReason ?? null });
    // A reasoning model that hit max-tokens with no visible reply spent the
    // whole budget thinking — this notice explains what happened and how to
    // fix it. Not conditional on thinking text having arrived: Claude and
    // others think without streaming any of it, and the empty reply is then
    // the only sign.
    const producedImages = (run.msg?.extra?.attachments?.length ?? 0) > (run.baseAttachments ?? 0);
    if (LENGTH_REASONS.has(finishReason) && run.msg && !run.msg.mes.trim() && !producedImages) {
      setNotice(run.charName, run.file, { error: t('chat.thinkingExhausted') });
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
        character: run.character,
        pushedSwipe: run.pushedSwipe,
        prevMes: run.prevMes,
        prevDate: run.prevDate,
      });
      // The reroute may have bailed before sending (e.g. no image key):
      // nothing will ever finish this message, so clear the phantom
      // streaming state ourselves. generateResponse already undid the
      // attempt (restored the text, popped the swipe, or dropped a new reply).
      if (msg.__streaming && !runForChat(run.chat)) {
        delete msg.__streaming;
        newMessages.delete(msg);
        await persistChatFor(run.charName, run.chat);
        if (isOnScreen(run.chat)) renderChat();
        else cb.renderSidebar?.();
      }
      return;
    } else if (action === 'hint') {
      setNotice(run.charName, run.file, { error: imageHintMessage() });
    }
    await finishGeneration(run);
  });
  window.tavern.on('llm:error', async ({ requestId, error, aborted }) => {
    const run = runOf(requestId);
    if (!run) return;
    devLog('ERR', error);
    if (!aborted) {
      setNotice(run.charName, run.file, {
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
      if (isDeleted(runName(run), run.file)) return;
      // A run that is already gone (its wait timed out) persisted the message
      // without this image. If another run now owns the conversation, its own
      // finish writes the message — a rewrite here would put a reply that is
      // still pending append on disk twice.
      if (!state.runs.has(requestId) && !runForChat(run.chat) && run.chat.messages.includes(msg)) {
        await persistChatFor(run.charName, run.chat);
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
    const charName = ownerOf(state.currentChat);
    if (charName != null && isUnread(charName, state.currentChat.file)) {
      clearUnread(charName, state.currentChat.file);
      cb.renderSidebar?.();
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
  // The cost estimate rides on the message itself, so persisting it costs no
  // extra writes (the append below carries it). Token counts are exact when
  // the provider reported usage, chars/4 estimates otherwise. Dollars come
  // from the provider's own charge when reported (OpenRouter), else from
  // reference pricing with approximate cache discounts. A restored message
  // keeps the cost of the reply it actually holds.
  if (!failed && !undone && run.sent && msg && chat.messages.includes(msg) && msg.mes.trim() && state.settings.showCostEstimates) {
    const usage = run.usage ?? {};
    const inTokens = usage.inTokens ?? run.promptTokens ?? 0;
    const outTokens = usage.outTokens ?? estimateTokens(msg.mes);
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
    if (chat.messages.includes(msg)) await appendToChatFor(run.charName, chat, msg);
  } else {
    await persistChatFor(run.charName, chat);
  }
  // Only a reply the user could actually see counts as read — a hidden
  // window marks even the on-screen conversation unread.
  const seen = isOnScreen(chat) && !document.hidden;
  if (!seen && !failed && !undone && msg && chat.messages.includes(msg) && msg.mes.trim()) {
    // By its name as of now: the write above may have waited out a rename
    markUnread(runName(run), run.file);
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
  void maybeCompressChat(chat, runName(run));
  if (!failed && !undone) void maybeAutoTitle(run); // background; renames when done
}

/**
 * Undo what an attempt did to a message when it produced nothing (an image
 * reply with no caption still counts as content). A swipe attempt pushed a new
 * slot — pop it and show the previous one; a regenerate/continue cleared
 * existing text — put it back; a brand-new reply has nothing to keep — drop it.
 * Returns whether anything was undone.
 */
function undoEmptyAttempt(msg, chat, { pushedSwipe = false, prevMes = null, prevDate = null, baseAttachments = 0 } = {}) {
  // Images count only when THIS attempt added them: the ones a regenerated
  // or swiped message already carried say nothing about the new attempt,
  // and taking them for output would leave its text cleared for good.
  if (msg.mes.trim() || (msg.extra?.attachments?.length ?? 0) > baseAttachments) return false;
  if (pushedSwipe && msg.swipes && msg.swipes.length > 1) {
    msg.swipes.pop();
    msg.swipe_id = msg.swipes.length - 1;
    msg.mes = msg.swipes[msg.swipe_id];
    if (prevDate) msg.send_date = prevDate;
  } else if (prevMes != null) {
    msg.mes = prevMes;
    if (msg.swipes) msg.swipes[msg.swipe_id ?? 0] = prevMes;
    if (prevDate) msg.send_date = prevDate;
  } else {
    const at = chat.messages.indexOf(msg);
    if (at !== -1) chat.messages.splice(at, 1);
  }
  return true;
}

/**
 * Replace the crude first-message-slice title with a short model-written one
 * after the first exchange of a chat-mode conversation. Never overwrites a
 * manual rename: it only runs while the title is still the auto placeholder,
 * and re-checks after the call returns.
 */
async function maybeAutoTitle(run) {
  const chat = run.chat;
  if (chat.messages.length !== 2) return; // exactly the first user turn + first reply
  const placeholder = truncateChars(chat.messages.find((m) => m.is_user)?.mes ?? '', 64);
  if (chat.metadata.title && chat.metadata.title !== placeholder) return;
  const config = apiConfig(chat.metadata.model);
  if (PROVIDERS[config.provider].requiresKey && !config.apiKey) return;
  oneShotParams(config, 1024);
  const transcript = chat.messages
    .map((m) => `${m.is_user ? 'User' : 'Assistant'}: ${m.mes.slice(0, 500)}`)
    .join('\n');
  try {
    const text = (
      await completeFor(
        convKey(run.charName, run.file),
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
    if (isDeleted(run.charName, run.file)) return;
    // Reopened while the title was being written: the conversation on screen
    // is then a fresh object from disk, and a manual rename made since landed
    // on IT — the run's own copy would still show the placeholder.
    const live = isCurrentConversation(run.charName, run.file) ? state.currentChat : chat;
    if (live.metadata.title && live.metadata.title !== placeholder) return; // renamed mid-flight
    await renameConversation(chat.file, truncateChars(text, 64));
  } catch (err) {
    if (err.cancelled) return; // its conversation was deleted
    devLog('INFO', `auto-title skipped: ${err.message}`); // placeholder title remains
  }
}

/**
 * Generation parameters for a background one-shot (a title, a summary). The
 * cap is far above what the answer needs: on a reasoning model thinking is
 * billed against it first, and a cap sized for the answer alone (24 tokens
 * for a title) comes back empty. The answer itself stays as short as the
 * prompt asks, so the cap costs nothing. A raised reasoning effort is not
 * carried over: it would spend the chat's thinking budget on a title.
 */
function oneShotParams(config, maxTokens) {
  config.params.max_tokens = maxTokens;
  if (config.params.reasoning_effort !== 'none') config.params.reasoning_effort = 'auto';
}

// One-shot completions working for a conversation in the background (its
// title, its compression summary). Registered by
// conversation so that deleting it can cancel them: they have nowhere to land.
const oneShots = new Map(); // request id -> convKey
// Request ids cancelled on purpose; the rejection that follows is expected
const cancelledCompletions = new Set();

/**
 * llm.complete on behalf of the conversation `key`. A call cancelled because
 * that conversation was deleted rejects with `err.cancelled` set, so callers
 * can tell it from a real failure and stay quiet.
 */
async function completeFor(key, messages, config) {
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
function cancelOneShots(key) {
  for (const [requestId, owner] of oneShots) {
    if (owner !== key) continue;
    cancelledCompletions.add(requestId);
    window.tavern.llm.stop(requestId)?.catch?.(() => {});
  }
}

// ---------------------------------------------------------------------------
// Chat compression: once a chat outgrows the threshold, summarize the older
// messages with one cheap non-streaming call so every following turn stops
// resending the full history.

const COMPRESS_KEEP_RECENT = 16; // newest messages always sent verbatim
const COMPRESS_CONTEXT_FRACTION = 0.5; // also compress when the backlog outgrows this share of the context
const COMPRESS_MIN_BATCH = 4; // never spin up a call to fold fewer messages than this
// The transcript itself must fit the summarizer (it IS the chat model): cap
// each pass at this share of its context; a bigger backlog — e.g. a freshly
// imported SillyTavern chat with no summary yet — folds in over successive
// replies, one batch at a time.
const COMPRESS_INPUT_FRACTION = 0.4;
const COMPRESS_INPUT_FALLBACK_TOKENS = 8192; // when the context size is unknown/unlimited
let compressing = false;

async function maybeCompressChat(chat, charName) {
  const cfg = state.settings.chatCompression;
  if (!cfg?.enabled || compressing || !chat || !charName) return;
  if (isDeleted(charName, chat.file)) return;
  if (runForChat(chat)) return; // never race the chat's own generation
  const threshold = Math.max(20, cfg.afterMessages ?? 60);
  const start = Math.min(chat.metadata.summary?.upToIndex ?? 0, chat.messages.length);
  const config = apiConfig(chat.metadata.model);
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
    const transcript = slice.map((m) => `${m.name}: ${m.mes}`).join('\n\n');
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
    oneShotParams(config, 2048);
    devLog('INFO', `compressing ${slice.length}/${end - start} older messages (${overTokenBudget ? `~${backlogTokens}-token backlog > ${Math.round(COMPRESS_CONTEXT_FRACTION * 100)}% of ${contextSize}-token context` : `threshold ${threshold}`})…`);
    const text = (await completeFor(convKey(charName, chat.file), request, config))?.trim();
    if (!text) return;
    // Deleted while the summary was being written: saving it would bring the
    // conversation back to life on disk.
    if (isDeleted(charName, chatRef.file)) return;
    // If the user reopened this conversation mid-flight, state.currentChat is
    // a FRESH object loaded from disk — write the summary to the live object,
    // not the stale chatRef, or the persist would clobber newer messages.
    // Whose chat is on screen is asked of that chat, not of the selection:
    // in the middle of a character switch the selection already names the
    // next character while this conversation is still the one displayed.
    const reopened = state.currentChat !== chatRef && isCurrentConversation(charName, chatRef.file);
    const target = reopened ? state.currentChat : chatRef;
    if (runForChat(target)) return; // a generation started meanwhile — don't clobber its rewrite
    // The summary stands in for messages [0, batchEnd) by index. If anything
    // in the summarized range was deleted, edited or shifted during the call
    // (a count check alone misses a delete that leaves enough messages), the
    // boundary would hide a message the summary never saw — drop this pass;
    // the next reply compresses again from the current state.
    if ((target.metadata.summary?.upToIndex ?? 0) !== start) return;
    if ((target.metadata.summary?.text ?? undefined) !== prior) return; // edited by hand meanwhile
    if (!sliceTexts.every((mes, i) => target.messages[start + i]?.mes === mes)) return;
    target.metadata.summary = { text, upToIndex: batchEnd };
    await persistChatMetadataFor(charName, target);
    devLog('INFO', `compressed ${batchEnd - start} messages into a ~${estimateTokens(text)}-token summary`);
    // Never rebuild over an open inline edit — the new count shows on the
    // next render (the edit's save/cancel triggers one).
    if (isOnScreen(target) && !isCurrentChatGenerating() && !inlineEditOpen()) renderChat();
  } catch (err) {
    if (err.cancelled) return; // its conversation was deleted
    devLog('ERR', `chat compression failed: ${err.message}`);
  } finally {
    compressing = false;
  }
}

/**
 * Persist a metadata change without disturbing streaming state: messages
 * pending append (an in-flight reply) stay out of the rewrite so the
 * finishing run's append can't duplicate them.
 */
async function persistChatMetadataFor(charName, chat) {
  if (!chat) return false;
  // The message list is taken NOW, like the write itself used to be: if the
  // write has to wait (see saveChat), a reply that finishes meanwhile queues
  // its own append behind this one and must not also be in this snapshot.
  const messages = chat.messages.filter((m) => !newMessages.has(m)).map(({ __streaming, ...m }) => m);
  return saveChat(charName, chat, (name) => window.tavern.chats.rewrite(name, chat.file, chat.metadata, messages));
}

async function persistChatMetadata(chat) {
  const charName = ownerOf(chat);
  if (!chat || charName == null) return false;
  return persistChatMetadataFor(charName, chat);
}

/**
 * Run one chat write. Never throws: every caller goes on to repaint or to
 * finish a generation, and a rejected write (disk full, file locked) used to
 * skip all of that — leaving a Stop button with no run behind it and no word
 * to the user. The failure is reported instead; the conversation stays intact
 * in memory and the next successful rewrite carries it to disk. Writes for a
 * conversation deleted this session are dropped. Resolves to whether the
 * write happened.
 *
 * The folder name is decided here, at the moment of the write, from the
 * chat's own character as it is now — `charName` (what the caller knew when
 * it started) only serves a chat nobody adopted. A character renamed while
 * its reply was streaming thus gets the reply in its new folder; and while
 * the card is being saved (the folder is on the move), the write waits for
 * the editor's hold to be released first. With no hold there is no await
 * before `write`, so writes still go out in the order they were asked for.
 */
async function saveChat(charName, chat, write) {
  if (!chat) return false;
  const name = nameFor(chat, charName);
  if (name == null || isDeleted(name, chat.file)) return false;
  try {
    await write(name);
    return true;
  } catch (err) {
    devLog('ERR', `could not save chat ${chat.file}: ${err.message}`);
    toast(t('chat.saveFailed', { msg: err.message }), 'error');
    return false;
  }
}

/**
 * Drop everything held in memory for a chat that is being deleted. The run is
 * removed from the registry BEFORE aborting: with the run already gone, the
 * aborted llm:error event no-ops instead of persisting into (and thereby
 * resurrecting) the deleted file.
 */
function forgetChat(charName, file) {
  const key = convKey(charName, file);
  deletedChats.add(key);
  const run = runFor(charName, file);
  if (run) {
    state.runs.delete(run.requestId);
    window.tavern.llm.stop(run.requestId);
  }
  // One-shot calls still working for this conversation (its title, its
  // compression summary) have nowhere to land any more
  cancelOneShots(key);
  clearUnread(charName, file);
  chatDrafts.delete(key);
  chatNotices.delete(key);
  imageModes.delete(key);
}

async function persistChatFor(charName, chat) {
  if (!chat) return false;
  const messages = chat.messages.map(({ __streaming, ...m }) => m); // snapshot now (see persistChatMetadataFor)
  return saveChat(charName, chat, (name) => window.tavern.chats.rewrite(name, chat.file, chat.metadata, messages));
}

async function persistChat() {
  const charName = ownerOf(state.currentChat);
  if (!state.currentChat || charName == null) return false;
  return persistChatFor(charName, state.currentChat);
}

async function appendToChatFor(charName, chat, msg) {
  const { __streaming, ...clean } = msg;
  return saveChat(charName, chat, (name) => window.tavern.chats.append(name, chat.file, clean));
}

// ---------------------------------------------------------------------------
// Character / chat selection

async function selectCharacter(character) {
  const token = ++selectionSeq;
  state.selectedCharacter = character;
  state.view = 'chat';
  state.undoStack = [];
  pendingAttachments = [];
  const charName = character.card.data.name;
  const chats = await window.tavern.chats.list(charName);
  if (token !== selectionSeq) return; // a newer selection took over meanwhile
  // The list is in hand: show it now, not after the newest chat has loaded
  state.conversations = chats;
  cb.renderSidebar?.();
  if (chats.length) {
    await loadChat(chats[0].file, token, character); // reuses a live run's chat, clears unread
  } else {
    await newChat({ render: false, token, character });
    if (token !== selectionSeq) return;
    renderChat({ scrollBottom: true });
  }
  if (token !== selectionSeq) return;
  cb.renderSidebar?.();
}

// --- Conversations with the built-in assistant ------------------------------

/** Select the assistant and its latest conversation (startup, and the empty state's button). */
export async function enterChatMode() {
  await selectCharacter(ASSISTANT_CHARACTER);
  await refreshConversations();
}

// Newest list request: replies can come back out of order (every finished
// reply, rename and delete asks for the list), and an older one must not
// overwrite a newer one.
let conversationsSeq = 0;

/** Reload the sidebar's conversation list. */
export async function refreshConversations() {
  const seq = ++conversationsSeq;
  const list = await window.tavern.chats.list(ASSISTANT_NAME);
  if (seq !== conversationsSeq) return; // a newer refresh is already on its way
  state.conversations = list;
  cb.renderSidebar?.();
}

export async function selectConversation(file) {
  const token = ++selectionSeq;
  state.view = 'chat';
  state.selectedCharacter = ASSISTANT_CHARACTER;
  pendingAttachments = [];
  await loadChat(file, token, ASSISTANT_CHARACTER);
}

/**
 * Delete a conversation's file and everything held in memory for it.
 * Resolves to whether the file is gone. When the delete fails the
 * conversation is still on disk and has to stay writable: left marked as
 * deleted, every message sent in it from then on would be dropped without a
 * word (see saveChat).
 */
async function removeConversation(charName, file) {
  forgetChat(charName, file);
  try {
    await window.tavern.chats.delete(charName, file);
    return true;
  } catch (err) {
    deletedChats.delete(convKey(charName, file));
    devLog('ERR', `could not delete chat ${file}: ${err.message}`);
    toast(t('common.deleteFailed', { msg: err.message }), 'error');
    return false;
  }
}

export async function deleteConversation(file) {
  if (!(await removeConversation(ASSISTANT_NAME, file))) return;
  const pins = state.settings.pinnedConversations;
  if (pins?.includes(file)) {
    state.settings.pinnedConversations = pins.filter((f) => f !== file);
    scheduleSettingsSave();
  }
  await refreshConversations();
  // Move on only if the deleted conversation is STILL the one on screen —
  // the user may have opened another (or another character) meanwhile
  if (isCurrentConversation(ASSISTANT_NAME, file)) {
    // Not simply the first entry: if a newer list request superseded the one
    // above, the list in hand may still carry the conversation just deleted
    const next = state.conversations.find((c) => c.file !== file);
    if (next) await selectConversation(next.file);
    else await newChat({ character: ASSISTANT_CHARACTER });
  }
}

export async function renameConversation(file, title) {
  // Prefer the live in-memory chat (current or mid-stream run) so a later
  // rewrite from the run doesn't clobber the rename with stale metadata.
  const run = runFor(ASSISTANT_NAME, file);
  const chat = isCurrentConversation(ASSISTANT_NAME, file)
    ? state.currentChat
    : run?.chat ?? adoptChat(await window.tavern.chats.load(ASSISTANT_NAME, file), ASSISTANT_CHARACTER);
  chat.metadata.title = title;
  // Messages pending append (a streaming reply) are not on disk yet — leave
  // them out of the rewrite or the finishing run would append a duplicate.
  await persistChatMetadataFor(ASSISTANT_NAME, chat);
  await refreshConversations();
  if (isCurrentConversation(ASSISTANT_NAME, file) && state.view === 'chat') {
    // An open inline edit must survive the rename: patch the header only
    if (inlineEditOpen()) updateChatTitleInPlace(title);
    else renderChat();
  }
}

// ---------------------------------------------------------------------------

/**
 * Start a new chat for `character` (default: the one selected) and show it.
 * Everything after the first await works from that character, never from the
 * selection as it is by then.
 */
export async function newChat({ render = true, token = ++selectionSeq, character = state.selectedCharacter } = {}) {
  if (!character) return;
  const data = character.card.data;
  // New Chat from another view (Settings) comes back to the chat
  if (render) state.view = 'chat';
  // The conversation on screen is still empty: it IS the new chat. Creating
  // another file each time piles up blank "New conversation" rows.
  const open = state.currentChat;
  if (render && open && !open.messages.length && characterOf(open) === character && !isDeleted(data.name, open.file) && !runForChat(open)) {
    renderChat({ scrollBottom: true });
    cb.renderSidebar?.();
    document.getElementById('chat-input')?.focus();
    return;
  }
  const created = adoptChat(await window.tavern.chats.create(data.name, userName(character)), character);
  if (token !== selectionSeq) return; // user switched elsewhere while the file was created
  state.currentChat = created;
  state.undoStack = [];
  pendingAttachments = [];
  await refreshConversations(); // the new conversation joins the list
  if (token !== selectionSeq) return;
  if (render) renderChat({ scrollBottom: true });
}

/**
 * Open `file` of `character` (default: the one selected). Callers that
 * awaited before getting here pass the character they started with: by now
 * the selection may be another one, or none (a mode switch clears it).
 */
export async function loadChat(file, token = ++selectionSeq, character = state.selectedCharacter) {
  if (!character) return;
  const charName = character.card.data.name;
  // A mid-stream run keeps its chat live in memory — reuse it so the reply
  // keeps streaming in place instead of loading the stale on-disk copy.
  const run = runFor(charName, file);
  const loaded = adoptChat(run ? run.chat : await window.tavern.chats.load(charName, file), character);
  // It loaded, so it exists: a file of this name that was deleted earlier in
  // the session has come back (a data-folder import) and is writable again
  deletedChats.delete(convKey(charName, file));
  if (token !== selectionSeq) return; // a newer selection took over meanwhile
  if (state.selectedCharacter !== character) return; // ...or the selection was cleared
  state.currentChat = loaded;
  state.undoStack = [];
  pendingAttachments = [];
  clearUnread(charName, file);
  renderChat({ scrollBottom: true });
  cb.renderSidebar?.();
}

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

  if (!state.selectedCharacter) {
    main.append(
      el(
        'div',
        { class: 'empty-state' },
        el('h2', {}, t('chat.welcome')),
        el('p', {}, t('chat.welcomeChat')),
        el('button', { class: 'btn btn-primary', onclick: () => enterChatMode() }, t('sidebar.newChat'))
      )
    );
    return;
  }

  const data = state.selectedCharacter.card.data;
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
    estimateTokens((state.currentChat?.metadata?.summary?.text ?? '') + (data.description ?? ''));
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
          title: t('chat.modelChipTitle', { provider: PROVIDERS[config.provider].label, model: config.model }),
          'aria-label': t('chat.switchModel'),
          onclick: () => openModelSwitcher(),
        },
        el('span', { class: 'model-chip-label' }, config.model || t('chat.chooseModel')),
        icon('chevronDown', 12)
      ),
      iconBtn({
        class: `btn-icon${state.currentChat?.metadata?.authorsNote?.text ? ' active' : ''}`,
        title: t('chat.instructionsTitle'),
        'aria-label': t('chat.instructionsAria'),
        onclick: () => openAuthorsNote(), label: t('label.note'),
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
        el('button', { class: 'btn btn-primary btn-small', onclick: () => cb.openSettings?.('api') }, t('chat.openSettings'))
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
        el('button', { class: 'btn btn-small', onclick: () => { clearNotice(state.currentChat, { error: null }); renderChat(); } }, t('common.dismiss'))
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
        el('button', { class: 'btn btn-small', onclick: () => cb.openSettings?.('generation') }, t('chat.raiseLimit')),
        el('button', { class: 'btn btn-small', onclick: () => { clearNotice(state.currentChat, { finishReason: null }); renderChat(); } }, t('common.dismiss'))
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
    placeholder: isImageMode() ? t('chat.imagePlaceholder') : t('chat.messagePlaceholder', { name: data.name }),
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
    if (!files.length) return;
    e.preventDefault();
    for (const file of files) await stageFileObject(file);
    renderChat();
  });
  // Dropped files (anywhere on the chat) become attachments
  root.addEventListener('dragover', (e) => e.preventDefault());
  root.addEventListener('drop', async (e) => {
    e.preventDefault();
    let staged = 0;
    for (const file of e.dataTransfer.files) {
      const path = window.tavern.misc?.pathForFile?.(file);
      try {
        if (path) {
          const attachment = await window.tavern.files.importUpload(path);
          pendingAttachments.push(attachment);
          warnUnreadableAttachment(attachment);
        } else {
          await stageFileObject(file);
        }
        staged++;
      } catch (err) {
        toast(t('chat.couldNotAttach', { name: file.name, msg: err.message }), 'error');
      }
    }
    if (staged) renderChat();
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
            onclick: () => cb.openSettings?.('images'),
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

  const chips = pendingAttachments.length
    ? el(
        'div',
        { id: 'attachment-chips' },
        pendingAttachments.map((a, i) =>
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
                pendingAttachments.splice(i, 1);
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

function uploadURL(file) {
  return `tavern://data/uploads/${encodeURIComponent(file)}`;
}

/** Save an upload to disk; the dialog defaults to the Downloads folder. */
async function saveAttachmentToDisk(a) {
  try {
    const dest = await window.tavern.files.exportUpload(a.file);
    if (dest) toast(t('chat.savedTo', { dest }), 'ok');
  } catch (err) {
    toast(t('chat.saveFailed', { msg: err.message }), 'error');
  }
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
                const here = isCurrentConversation(ASSISTANT_NAME, source.ref);
                if (here || (await openChatOf(ASSISTANT_CHARACTER, source.ref))) jumpToMessage(source.seq);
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

function openImageViewer(a) {
  modal(
    el(
      'div',
      { class: 'image-viewer-box' },
      el('img', { class: 'image-viewer', src: uploadURL(a.file), alt: a.name }),
      el(
        'div',
        { class: 'modal-actions', style: { alignItems: 'center', justifyContent: 'space-between' } },
        el('span', { class: 'hint' }, a.name),
        el('button', { class: 'btn btn-primary', onclick: () => saveAttachmentToDisk(a) }, t('chat.saveImage'))
      )
    ),
    { width: 900 }
  );
}

function attachmentStrip(msg) {
  const attachments = msg.extra?.attachments ?? [];
  if (!attachments.length) return null;
  return el(
    'div',
    { class: 'msg-attachments' },
    attachments.map((a) =>
      a.kind === 'image'
        ? el(
            'div',
            { class: 'msg-attachment-frame' },
            el('img', {
              class: 'msg-attachment-img',
              src: uploadURL(a.file),
              alt: a.name,
              title: t('chat.attachmentView', { name: a.name }),
              onclick: () => openImageViewer(a),
              // Lazy: a chat with hundreds of generated images must not fetch
              // and decode them all on open. Images load after the scroll
              // position is set and grow the message under the viewport — the
              // resize observer re-anchors unless the user scrolled away.
              loading: 'lazy',
              decoding: 'async',
            }),
            iconBtn({
              class: 'btn-icon img-save-btn',
              title: t('chat.saveImageTitle'),
              'aria-label': t('chat.saveImage'),
          label: t('label.save'),
              onclick: (e) => {
                e.stopPropagation();
                saveAttachmentToDisk(a);
              },
            }, icon('download', 14))
          )
        : el('span', { class: 'attachment-chip' }, icon('file', 13), el('span', { class: 'chip-name' }, a.name))
    )
  );
}

function messageEl(msg, index, lastAssistant = lastAssistantIndex()) {
  const isUser = !!msg.is_user;

  const content = el('div', { class: 'msg-content' });
  // Dots while waiting for the first token — also for a message a regenerate
  // or swipe just cleared whose request is still being assembled
  if (!msg.mes && (msg.__streaming || currentChatRun()?.msg === msg)) {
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

const attachFilters = () => [
  { name: t('chat.filterImagesText'), extensions: ['png', 'jpg', 'jpeg', 'webp', 'gif', 'txt', 'md', 'csv', 'log', 'json', 'xml', 'yaml', 'yml', 'html', 'css', 'js', 'ts', 'py', 'pdf'] },
  { name: t('chat.filterAll'), extensions: ['*'] },
];

/**
 * Attachments the model can't read are sent as a filename mention only — say
 * so. A PDF is readable when the conversation's provider takes PDF input.
 */
function warnUnreadableAttachment(attachment) {
  if (attachment?.kind !== 'file') return;
  const provider = apiConfig(state.currentChat?.metadata?.model).provider;
  if (attachment.mime === 'application/pdf' && PROVIDERS[provider]?.pdfInput) return;
  toast(t('chat.unreadableAttachment', { name: attachment.name }));
}

async function attachFiles() {
  const files = await window.tavern.dialog.openFile({ multi: true, filters: attachFilters() });
  let staged = 0;
  for (const path of files) {
    try {
      const attachment = await window.tavern.files.importUpload(path);
      pendingAttachments.push(attachment);
      warnUnreadableAttachment(attachment);
      staged++;
    } catch (err) {
      toast(t('chat.couldNotAttachFile', { msg: err.message }), 'error');
    }
  }
  if (staged) renderChat();
}

/** Stage a File object (paste / browser-style drop) by reading it as a data URL. */
async function stageFileObject(file) {
  const dataURL = await new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result);
    reader.onerror = () => reject(new Error(t('chat.couldNotReadFile')));
    reader.readAsDataURL(file);
  });
  try {
    pendingAttachments.push(await window.tavern.files.saveUpload(file.name || 'pasted.png', dataURL));
  } catch (err) {
    toast(t('chat.couldNotAttach', { name: file.name || 'file', msg: err.message }), 'error');
  }
}

/**
 * Copy history messages, resolving upload attachments into prompt-ready data
 * (images → data URLs, text files → contents). Cached per upload file.
 * Messages that cannot survive context trimming skip resolution entirely:
 * reading and base64-encoding images that will be dropped costs disk reads,
 * IPC copies, and LRU churn on every send. Twice the window is a conservative
 * bound — attachments only ever ADD tokens, so anything past it is trimmed
 * either way.
 */
async function resolveAttachments(messages, contextSize = 0) {
  let cutoff = 0; // oldest index whose attachments still get resolved
  if (contextSize > 0) {
    let tokens = 0;
    cutoff = messages.length;
    while (cutoff > 0 && tokens < contextSize * 2) {
      tokens += estimateTokens(messages[cutoff - 1].mes ?? '');
      cutoff--;
    }
  }
  const out = [];
  for (let i = 0; i < messages.length; i++) {
    const m = messages[i];
    const attachments = m.extra?.attachments;
    if (!attachments?.length || i < cutoff) {
      out.push(m);
      continue;
    }
    const resolved = [];
    for (const a of attachments) {
      let data = resolvedUploads.get(a.file);
      if (data) {
        resolvedUploads.delete(a.file); // re-insert below to mark most-recently-used
      } else {
        try {
          data = await window.tavern.files.readUpload(a.file);
        } catch {
          data = { kind: a.kind }; // missing file → name-only mention
        }
      }
      resolvedUploads.set(a.file, data);
      if (resolvedUploads.size > RESOLVED_UPLOADS_MAX) {
        resolvedUploads.delete(resolvedUploads.keys().next().value); // evict least-recently-used
      }
      resolved.push({ ...a, ...data });
    }
    out.push({ ...m, _attachments: resolved });
  }
  return out;
}

// ---------------------------------------------------------------------------
// Sending & generation

export async function sendMessage({ asImage = false } = {}) {
  if (isCurrentChatGenerating() || !state.selectedCharacter || !state.currentChat) return;
  // Pin the conversation now: every await below is a chance for the user to
  // switch chats, and the reply must land where the message was sent. The
  // character is the CHAT's: while a character switch is still loading, the
  // selection already names the next one, but this is the chat on screen.
  const chat = state.currentChat;
  const character = characterOf(chat);
  const charName = character.card.data.name;
  const key = convKey(charName, chat.file);
  // Explicit request or the image toggle — either routes this turn to the image model
  const useImage = (asImage || imageModes.get(key) === true) && imageGenAvailable();
  const input = document.getElementById('chat-input');
  const text = input?.value.trim() ?? '';
  const attachments = pendingAttachments;
  const lastIsUser = chat.messages.at(-1)?.is_user;
  if (useImage && !text && !attachments.length) {
    toast(t('chat.describeImage'), 'error');
    return;
  }
  // Empty input only allowed to continue after a user msg
  if (!text && !attachments.length && !lastIsUser) return;

  if (text || attachments.length) {
    pushUndo();
    const userMsg = {
      name: userName(character),
      is_user: true,
      send_date: nowISO(),
      mes: text,
      ...(attachments.length ? { extra: { attachments } } : {}),
    };
    chat.messages.push(userMsg);
    pendingAttachments = [];
    if (input) input.value = '';
    chatDrafts.delete(key);
    // Title the conversation after its first message
    if (!chat.metadata.title && text) {
      chat.metadata.title = truncateChars(text, 64);
      await persistChatFor(charName, chat);
      try {
        await refreshConversations();
      } catch (err) {
        devLog('ERR', `could not refresh the conversation list: ${err.message}`);
      }
    } else {
      await appendToChatFor(charName, chat, userMsg);
    }
  }
  // The image toggle routes this turn to the dedicated image provider/model
  await generateResponse({ chat, character, ...(useImage ? { configOverride: imageApiConfig() } : {}) });
}

// How long prompt assembly may run before the pending state is painted
const PENDING_PAINT_MS = 150;

// Models whose pricing was looked up but not found this session, so an
// unpriced model (custom server) doesn't refetch the list on every send
const pricingChecked = new Set(); // "provider|model"
// Models whose context size was asked for this session. A cached 0 ("the
// provider reports none") is asked about once more per session: it may date
// from a version that could not read the size for this provider, and left
// alone it pins a 200,000-token model to the small manual context size.
const contextChecked = new Set(); // "provider|model"

/**
 * Effective context size for this request. Auto mode uses the model's
 * advertised max context; the first send with an unknown model fetches the
 * provider's model list once and the answer is cached (0 = the provider
 * doesn't report one), so later sends resolve synchronously. Falls back to
 * the manual context_size, where 0 means unlimited. The same fetch also
 * caches the model's pricing for cost estimates.
 */
async function resolveContextSize(config) {
  const p = config.params;
  const key = `${config.provider}|${config.model}`;
  let known = knownModelContext(config.provider, config.model);
  const needContext = p.context_size_auto && (known === undefined || (known === 0 && !contextChecked.has(key)));
  const needPricing =
    state.settings.showCostEstimates &&
    !knownModelPricing(config.provider, config.model) &&
    !pricingChecked.has(key);
  if (needContext || needPricing) {
    try {
      const models = await window.tavern.llm.models(config);
      const found = models.find((m) => m.id === config.model);
      if (found || known === undefined) {
        known = found?.context ?? 0;
        rememberModelContext(config.provider, config.model, known);
      }
      contextChecked.add(key);
      if (found?.pricing) rememberModelPricing(config.provider, config.model, found.pricing);
      pricingChecked.add(key);
    } catch {
      known = known ?? 0; // offline / unlistable server — retry next send, use manual for now
    }
  }
  if (!p.context_size_auto) return p.context_size;
  return known > 0 ? known : p.context_size;
}

/**
 * Assemble the prompt for a conversation: compressed messages as their
 * summary, the verbatim tail with attachments resolved, and the system
 * prompt and conversation instructions around it.
 * `historyUpTo` bounds the history (exclusive) for regenerate/continue.
 */
async function buildChatPrompt({ chat, character, config, historyUpTo = null, stats = {}, continuation = false, recall = true }) {
  const summary = chat.metadata.summary?.text ?? '';
  const summaryStart = Math.min(chat.metadata.summary?.upToIndex ?? 0, chat.messages.length);
  const fullHistory = historyUpTo === null ? chat.messages : chat.messages.slice(0, historyUpTo);
  const history = fullHistory.slice(Math.min(summaryStart, fullHistory.length));
  const chatHistory = await resolveAttachments(history.filter((m) => !m.__streaming), config.params.context_size);
  const passages = recall ? await recallPassages(chat, history, summaryStart) : [];
  const messages = buildMessages({
    character: character.card.data,
    chatHistory,
    userName: userName(character),
    systemPromptOverride: chatSystemPrompt(),
    authorsNote: chat.metadata.authorsNote?.text ?? '',
    authorsNoteDepth: chat.metadata.authorsNote?.depth ?? 4,
    summary,
    contextSize: config.params.context_size,
    maxResponseTokens: config.params.max_tokens,
    // History goes out as typed: "{{user}}" in a question about templates is
    // the user's own text, not a placeholder to fill in
    substituteHistory: false,
    continuation,
    pdfInput: !!PROVIDERS[config.provider]?.pdfInput,
    retrieved: passages.map((passage) => recalledForPrompt(passage, chat.file)),
    stats,
  });
  // What actually went into the prompt (a passage that did not fit is not a source)
  stats.sources = (stats.retrievedKept ?? []).map((i) => {
    const { kind, ref, title, seq } = passages[i];
    return { kind, ref, title, seq };
  });
  return messages;
}

// ---------------------------------------------------------------------------
// Recall: passages of earlier conversations and of saved documents that bear
// on the newest question (main process: memory.js), added to the prompt when
// the user has turned the feature on.

const RECALL_LIMIT = 6;

/**
 * Passages for the conversation's newest question, best first. `history` is
 * the part of the chat the prompt carries, starting at index `historyStart`:
 * those messages are not looked up again. Recall is an extra: any failure
 * leaves the send as it was without it.
 */
async function recallPassages(chat, history, historyStart) {
  const memory = state.settings.memory;
  if (!memory?.enabled || (!memory.conversations && !memory.documents)) return [];
  const query = recallQuery(history);
  if (!query) return [];
  try {
    return await window.tavern.memory.search({
      query,
      conversations: !!memory.conversations,
      documents: !!memory.documents,
      exclude: { file: chat.file, fromSeq: historyStart },
      limit: RECALL_LIMIT,
    });
  } catch (err) {
    devLog('WARN', `recall skipped: ${err.message}`);
    return [];
  }
}


async function generateResponse({
  historyUpTo = null,
  intoMessage = null,
  configOverride = null,
  chat = state.currentChat,
  character = characterOf(chat), // the chat's own character, not the selection
  // Failed-run cleanup hints (see finishGeneration): the swipe slot this
  // run pushed, or the text it cleared from an existing message.
  pushedSwipe = false,
  prevMes = null,
  prevDate = null,
  // The message being continued keeps its text as the final turn (a prefill)
  continuation = false,
} = {}) {
  if (!chat || !character || runForChat(chat)) return; // one run per conversation
  const charName = character.card.data.name;
  const config = configOverride ?? apiConfig(chat.metadata.model);
  const foreground = () => isOnScreen(chat);
  // Only THAT this was an image turn is remembered for Retry, never the
  // config itself: the user's fix for a failed turn is usually a new key or
  // model in Settings, and a kept config would resend the broken one.
  setNotice(charName, chat.file, { error: null, finishReason: null, imageTurn: !!configOverride });
  // Images the message already carries are not this attempt's output
  const baseAttachments = intoMessage?.extra?.attachments?.length ?? 0;
  const undoHints = { pushedSwipe, prevMes, prevDate, baseAttachments };

  if (PROVIDERS[config.provider].requiresKey && !config.apiKey) {
    setNotice(charName, chat.file, { error: t('chat.noKeyError', { label: PROVIDERS[config.provider].label }) });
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
    character,
    charName,
    file: chat.file,
    chat,
    msg: intoMessage,
    configOverride,
    pushedSwipe,
    prevMes,
    prevDate,
    baseAttachments,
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
    prompt = await buildChatPrompt({ chat, character, config, historyUpTo, stats, continuation, recall: !configOverride });
  } catch (err) {
    // Nothing was sent: unregister the placeholder run so the chat isn't
    // stuck "generating", and report instead of throwing into a click handler.
    // (If Stop got here first, the run is gone and the attempt already undone.)
    const stopped = !state.runs.delete(requestId);
    devLog('ERR', err.message);
    if (!stopped) {
      // runName, here and below: the character may have been renamed during
      // the awaits, and the notice has to be found under its current name
      setNotice(runName(run), chat.file, { error: decorateModelError(err.message, { imageTurn: !!configOverride }) });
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
  setNotice(runName(run), chat.file, { trimmed });
  if (stats.overflowTokens) {
    devLog('WARN', `prompt exceeds the context window by ~${stats.overflowTokens} tokens even after trimming — the system prompt and newest message alone don't fit`);
  }

  let msg = intoMessage;
  if (!msg) {
    msg = { name: runName(run), is_user: false, send_date: nowISO(), mes: '' };
    chat.messages.push(msg);
    newMessages.add(msg);
  }
  msg.__streaming = true;
  reasoningText.delete(msg); // a fresh attempt starts its thinking from scratch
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
  cb.renderSidebar?.(); // processing dots on the conversation row

  run.sent = true; // from here on, Stop cancels the request (see stopGeneration)
  try {
    await window.tavern.llm.send(requestId, prompt, config);
    devLog('RES', `completed · ${msg.mes.length} chars`);
  } catch (err) {
    devLog('ERR', err.message);
    setNotice(runName(run), chat.file, { error: decorateModelError(err.message, { imageTurn: !!configOverride }) });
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
    cb.renderSidebar?.();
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
  clearNotice(state.currentChat, { error: null });
  // A failed image turn retries against the image model, not the chat model —
  // with the image settings as they are NOW (see generateResponse)
  const configOverride = notice.imageTurn && imageGenAvailable() ? imageApiConfig() : undefined;
  const messages = state.currentChat?.messages ?? [];
  if (messages.at(-1)?.is_user) await generateResponse({ configOverride });
  else await regenerateLast();
}

export async function regenerateLast({ chat = state.currentChat, character = characterOf(chat) } = {}) {
  if (!chat || !character || runForChat(chat)) return;
  // The newest message is the user's and has no reply yet (it was stopped or
  // failed before any text): "regenerate" means write that reply. Rewriting
  // the last assistant message instead would replace an older, finished reply
  // and leave the user's newest message unanswered below it.
  if (chat.messages.at(-1)?.is_user) {
    await generateResponse({ chat, character });
    return;
  }
  const idx = lastAssistantIndex(chat);
  if (idx < 0) return;
  if (chat === state.currentChat) pushUndo();
  const msg = chat.messages[idx];
  const prevMes = msg.mes;
  const prevDate = msg.send_date;
  msg.mes = '';
  if (msg.swipes) msg.swipes[msg.swipe_id ?? 0] = '';
  msg.send_date = nowISO();
  await generateResponse({ historyUpTo: idx, intoMessage: msg, chat, character, prevMes, prevDate });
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
  const character = characterOf(chat);
  const charName = character.card.data.name;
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
    await persistChatFor(charName, chat);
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
    if (runForChat(chat)) return;
    await save(); // pushes the undo snapshot the rewind below shares
    if (msg.is_user) {
      if (lastIsReplyToThis) {
        await regenerateLast({ chat, character });
        return;
      }
      await rewindTo(charName, chat, index);
      await generateResponse({ chat, character });
      return;
    }
    await rewindTo(charName, chat, index);
    // Keep the edit as an alternative and stream a new one beside it
    if (!msg.swipes) {
      msg.swipes = [msg.mes];
      msg.swipe_id = 0;
    }
    const prevDate = msg.send_date;
    msg.swipes.push('');
    msg.swipe_id = msg.swipes.length - 1;
    msg.mes = '';
    msg.send_date = nowISO();
    await generateResponse({ historyUpTo: index, intoMessage: msg, pushedSwipe: true, prevDate, chat, character });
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
  clearNotice(chat, { error: null, finishReason: null });
}

/** Drop every message after `index` (the caller has pushed the undo snapshot). */
async function rewindTo(charName, chat, index) {
  const removed = chat.messages.length - index - 1;
  if (removed <= 0) return 0;
  chat.messages.splice(index + 1);
  trimSummaryAfterRemoval(chat, index + 1, removed);
  clearStaleNotices(chat);
  await persistChatFor(charName, chat);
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
  if (isCurrentChatGenerating() || !state.currentChat || !state.selectedCharacter) return;
  const chat = state.currentChat;
  const charName = ownerOf(chat);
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
  await persistChatFor(charName, chat);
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
  if (isCurrentChatGenerating() || !state.currentChat || !state.selectedCharacter) return;
  const src = state.currentChat;
  // The source chat's character, pinned for every step below
  const character = characterOf(src);
  const charName = character.card.data.name;
  const token = ++selectionSeq; // a branch is a chat switch like any other
  let branch;
  try {
    branch = await window.tavern.chats.create(charName, userName(character));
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
  const branched = adoptChat({ file: branch.file, metadata, messages }, character);
  if (!(await persistChatFor(charName, branched))) return; // reported; stay on the source chat
  // The user opened something else meanwhile (or the selection moved on to
  // another character): the branch is saved and listed, just not shown
  if (token !== selectionSeq || state.selectedCharacter !== character) {
    await refreshConversations();
    return;
  }
  state.currentChat = branched;
  state.undoStack = [];
  await refreshConversations();
  if (isOnScreen(branched)) renderChat({ scrollBottom: true });
  toast(t('chat.branched'));
}

/** Per-conversation instructions: a note injected near the end of the prompt (stored as the chat's author's note). */
function openAuthorsNote() {
  const chat = state.currentChat;
  if (!chat) return;
  const current = chat.metadata.authorsNote ?? { text: '', depth: 4 };
  const textarea = el('textarea', {
    rows: 5,
    placeholder: t('chat.instructionsPlaceholder'),
  }, current.text ?? '');
  const content = el(
    'div',
    {},
    el('h2', {}, t('chat.conversationInstructions')),
    el('p', { class: 'hint', style: { marginBottom: '10px' } }, t('chat.instructionsHint')),
    textarea,
    el(
      'div',
      { class: 'modal-actions' },
      el('button', { class: 'btn', onclick: () => overlay.close() }, t('common.cancel')),
      el('button', {
        class: 'btn btn-primary',
        onclick: async () => {
          const text = textarea.value.trim();
          // The depth (how many messages from the end the note is placed)
          // has no control here: an imported chat keeps its own
          if (text) chat.metadata.authorsNote = { text, depth: current.depth ?? 4 };
          else delete chat.metadata.authorsNote;
          await persistChatMetadata(chat); // metadata-only: never rewrites a streaming reply
          overlay.close();
          if (isOnScreen(chat)) renderChat();
          toast(text ? t('chat.authorsNoteSaved') : t('chat.authorsNoteCleared'), 'ok');
        },
      }, t('common.save'))
    )
  );
  const overlay = modal(content, { width: 540 });
  textarea.focus();
}

/** View, edit, or clear the running summary that stands in for compressed history. */
function openSummaryEditor() {
  const chat = state.currentChat;
  const summary = chat?.metadata?.summary;
  if (!chat || !summary) return;
  const textarea = el('textarea', { rows: 12 }, summary.text ?? '');
  const content = el(
    'div',
    {},
    el('h2', {}, t('chat.compressedHistory')),
    el('p', { class: 'hint', style: { marginBottom: '10px' } },
      t('chat.summaryHint', { count: Math.min(summary.upToIndex ?? 0, chat.messages.length) })),
    textarea,
    el(
      'div',
      { class: 'modal-actions', style: { justifyContent: 'space-between' } },
      el('button', {
        class: 'btn btn-danger',
        onclick: async () => {
          delete chat.metadata.summary;
          await persistChatMetadata(chat);
          overlay.close();
          if (isOnScreen(chat)) renderChat();
          toast(t('chat.summaryCleared'), 'ok');
        },
      }, t('chat.clearSummary')),
      el('div', { class: 'form-inline' },
        el('button', { class: 'btn', onclick: () => overlay.close() }, t('common.cancel')),
        el('button', {
          class: 'btn btn-primary',
          onclick: async () => {
            const text = textarea.value.trim();
            if (text) chat.metadata.summary = { ...summary, text };
            else delete chat.metadata.summary;
            await persistChatMetadata(chat);
            overlay.close();
            if (isOnScreen(chat)) renderChat();
            toast(t('chat.summaryUpdated'), 'ok');
          },
        }, t('common.save')))
    )
  );
  const overlay = modal(content, { width: 620 });
}

/** Quick model switcher on the toolbar model chip. */
function openModelSwitcher() {
  const s = state.settings;
  const content = el('div', {}, el('h2', {}, t('chat.model')));
  const results = el('div', { class: 'search-results' });
  const pick = (provider, model) => {
    s.activeAPI = provider;
    s.models = s.models ?? {};
    s.models[provider] = model;
    // The fetched list knows the model's max context/pricing — keep both
    const picked = available.find((m) => m.id === model);
    if (picked) {
      rememberModelContext(provider, model, picked.context ?? 0);
      if (picked.pricing) rememberModelPricing(provider, model, picked.pricing);
    }
    // Each conversation remembers its model; new conversations use the global
    if (state.currentChat) {
      state.currentChat.metadata.model = { provider, model };
      void persistChatMetadata(state.currentChat);
    }
    scheduleSettingsSave();
    overlay.close();
    if (state.view === 'chat') renderChat();
    toast(t('chat.switchedTo', { model }), 'ok');
  };
  const row = (provider, model, sub) =>
    el(
      'div',
      { class: 'list-row', role: 'option', tabindex: 0, onclick: () => pick(provider, model), onkeydown: activateOnEnter(() => pick(provider, model)) },
      el('div', { class: 'list-main' },
        el('div', { class: 'list-title' }, model),
        el('div', { class: 'list-sub' }, sub ?? PROVIDERS[provider].label))
    );

  const recents = (s.recentModels ?? []).filter(
    (r) => PROVIDERS[r.provider] && !(r.provider === s.activeAPI && r.model === apiConfig().model)
  );
  const filter = el('input', { type: 'text', placeholder: t('chat.searchModels') });
  let available = [];
  const renderList = () => {
    clear(results);
    const q = filter.value.trim().toLowerCase();
    if (!q && recents.length) {
      results.append(el('div', { class: 'hint', style: { margin: '6px 0' } }, t('chat.recent')));
      for (const r of recents.slice(0, 5)) results.append(row(r.provider, r.model));
    }
    const matches = available.filter((m) => !q || m.id.toLowerCase().includes(q) || (m.name ?? '').toLowerCase().includes(q));
    if (available.length) {
      results.append(el('div', { class: 'hint', style: { margin: '6px 0' } }, t('chat.providerModels', { label: PROVIDERS[s.activeAPI].label })));
      for (const m of matches.slice(0, 30)) {
        const parts = [];
        if (m.name && m.name !== m.id) parts.push(m.name);
        if (m.context) parts.push(t('chat.ctxTokens', { count: m.context.toLocaleString() }));
        const price = formatModelPricing(m.pricing);
        if (price) parts.push(price);
        results.append(row(s.activeAPI, m.id, parts.join(' · ') || undefined));
      }
      if (!matches.length) results.append(el('p', { class: 'hint' }, t('chat.noMatchingModels')));
    }
  };
  filter.addEventListener('input', renderList);
  // Session-cached (shared with Settings), so the list is there on reopen
  fetchModels(apiConfig())
    .then((models) => {
      available = models;
      renderList();
    })
    .catch((err) => {
      results.append(el('p', { class: 'hint', style: { color: 'var(--danger)' } }, t('chat.couldNotLoadModels', { msg: err.message })));
    });
  content.append(
    el('div', { class: 'form-inline' }, filter),
    results,
    el('div', { class: 'modal-actions' },
      el('button', { class: 'btn', onclick: () => { overlay.close(); cb.openSettings?.('api'); } }, t('chat.openAPISettings')))
  );
  const overlay = modal(content, { width: 520 });
  renderList();
  filter.focus();
}

/** Ctrl+Tab / Ctrl+Shift+Tab: cycle through the conversations. */
export async function cycleConversation(dir) {
  if (state.view !== 'chat') return;
  try {
    const list = state.conversations;
    if (list.length < 2) return;
    const idx = list.findIndex((c) => c.file === state.currentChat?.file);
    const next = list[(idx + dir + list.length) % list.length];
    if (next && next.file !== state.currentChat?.file) await selectConversation(next.file);
  } catch (err) {
    // Fired from a keyboard shortcut with nobody awaiting it — surface the failure
    devLog('ERR', `could not switch conversation: ${err.message}`);
    toast(err.message, 'error');
  }
}

/** Remember the chat model of each send for the quick switcher. */
function recordRecentModel(config) {
  const s = state.settings;
  const entry = { provider: config.provider, model: config.model };
  const list = (s.recentModels ?? []).filter((r) => !(r.provider === entry.provider && r.model === entry.model));
  list.unshift(entry);
  s.recentModels = list.slice(0, 8);
  scheduleSettingsSave();
}

// ---------------------------------------------------------------------------
// History & search modals

/**
 * Show `file` of `character` in the chat view, making that character the
 * selection first when it is not (a search hit or a history row can belong to
 * someone other than who is selected by the time it is clicked). Resolves to
 * whether that conversation ended up on screen.
 */
async function openChatOf(character, file) {
  const live = character;
  if (!live) return false;
  const token = ++selectionSeq;
  // Also when coming from another view: a chat painted while the app still
  // believes it is in Settings would render nothing that is sent from it
  state.view = 'chat';
  if (state.selectedCharacter !== live) {
    state.selectedCharacter = live;
    cb.renderSidebar?.();
  }
  await loadChat(file, token, live);
  return token === selectionSeq && isCurrentConversation(live.card.data.name, file);
}

export async function openHistory() {
  if (!state.selectedCharacter) return;
  // The dialog is this character's history for as long as it is open; every
  // action in it works on that character, whoever is selected by then.
  const character = state.selectedCharacter;
  const charName = character.card.data.name;
  const chats = await window.tavern.chats.list(charName);
  const content = el(
    'div',
    {},
    el(
      'div',
      { class: 'modal-head' },
      el('h2', {}, t('chat.chatHistory')),
      el('button', {
        class: 'btn btn-small',
        title: t('chat.importChatTitle'),
        onclick: async () => {
          if (await importChatFile(character)) overlay.close();
        },
      }, t('chat.importChat'))
    )
  );
  const list = el('div', { class: 'search-results' });
  if (!chats.length) list.append(el('p', { style: { color: 'var(--text-dim)' } }, t('chat.noPreviousChats')));
  for (const chatInfo of chats) {
    const isCurrent = isCurrentConversation(charName, chatInfo.file);
    const open = async () => { overlay.close(); await openChatOf(character, chatInfo.file); };
    list.append(
      el(
        'div',
        { class: 'list-row', role: 'button', tabindex: 0, onkeydown: activateOnEnter(open) },
        el(
          'div',
          { class: 'list-main', onclick: open },
          // The conversation's name, as the sidebar shows it; the date it
          // was started is the detail
          el('div', { class: 'list-title' }, `${chatInfo.metadata?.title || truncateChars(stripMarkdown(chatInfo.preview ?? ''), 40) || t('sidebar.newConversation')}${isCurrent ? t('chat.currentMarker') : ''}`),
          el('div', { class: 'list-sub' }, `${new Date(chatInfo.metadata?.create_date ?? chatInfo.mtime).toLocaleString(currentLocale())} · ${t('common.nMessages', { count: chatInfo.messageCount })}`)
        ),
        iconBtn({ class: 'btn-icon', title: t('chat.exportChat'), 'aria-label': t('chat.exportChat'), label: t('label.export'), onclick: () => openExportDialog(charName, chatInfo.file) }, icon('export')),
        iconBtn({
          class: 'btn-icon',
          title: t('chat.deleteChat'),
          'aria-label': t('chat.deleteChat'),
          label: t('label.delete'),
          onclick: async () => {
            const ok = await confirmDialog(t('chat.deleteChatConfirm'));
            if (!ok) return;
            if (!(await removeConversation(charName, chatInfo.file))) return;
            await refreshConversations();
            overlay.close();
            // Move on only if the deleted chat is the one on screen NOW (not
            // "was when the dialog opened")
            if (isCurrentConversation(charName, chatInfo.file)) {
              const remaining = await window.tavern.chats.list(charName);
              if (!isCurrentConversation(charName, chatInfo.file)) {
                // the user opened something else while the list loaded
              } else if (remaining.length) {
                await openChatOf(character, remaining[0].file);
              } else {
                await newChat({ character });
              }
            }
            toast(t('chat.chatDeleted'));
          },
        }, icon('trash'))
      )
    );
  }
  content.append(list);
  const overlay = modal(content, { width: 580 });
}

async function exportChat(charName, file, format) {
  try {
    const saved = await window.tavern.chats.export(charName, file, format);
    if (saved) toast(t('chat.chatExported'), 'ok');
  } catch (err) {
    toast(t('common.exportFailed', { msg: err.message }), 'error');
  }
}

/** Export the open chat from the toolbar (history modal covers older chats). */
function exportCurrentChat() {
  const chat = state.currentChat;
  const charName = ownerOf(chat);
  if (!chat || charName == null) return;
  openExportDialog(charName, chat.file, chat);
}

/**
 * Pick an export format for a conversation. `chat` is its loaded copy when
 * there is one (the conversation on screen): only then can it also be copied
 * to the clipboard as text.
 */
function openExportDialog(charName, file, chat = null) {
  const content = el(
    'div',
    {},
    el('h2', {}, t('chat.exportChat')),
    el(
      'div',
      { class: 'modal-actions', style: { justifyContent: 'flex-start' } },
      el('button', { class: 'btn btn-primary', onclick: () => { overlay.close(); exportChat(charName, file, 'markdown'); } }, t('chat.exportMarkdown')),
      el('button', { class: 'btn btn-primary', onclick: () => { overlay.close(); exportChat(charName, file, 'jsonl'); } }, t('chat.exportJSONL')),
      chat
        ? el('button', {
            class: 'btn',
            onclick: () => {
              navigator.clipboard.writeText(
                chat.messages.map((m) => `${m.name}: ${m.mes}`).join('\n\n')
              );
              overlay.close();
              toast(t('chat.copiedToClipboard'), 'ok');
            },
          }, t('chat.copyAsText'))
        : null
    )
  );
  const overlay = modal(content, { width: 420 });
}

/** Import a SillyTavern/OpenChat JSONL chat file as a conversation. */
async function importChatFile(character) {
  // The character the history dialog was opened for — the file picker below
  // is a long await, and the import belongs to that character throughout
  const charName = character.card.data.name;
  const files = await window.tavern.dialog.openFile({
    filters: [{ name: t('chat.filterChatJSONL'), extensions: ['jsonl'] }],
  });
  if (!files?.[0]) return false;
  try {
    const { file, badLines } = await window.tavern.chats.import(charName, files[0]);
    toast(badLines ? t('chat.chatImportedSkipped', { count: badLines }) : t('chat.chatImported'), badLines ? 'info' : 'ok');
    await refreshConversations();
    await openChatOf(character, file);
    return true;
  } catch (err) {
    toast(t('common.importFailed', { msg: err.message }), 'error');
    return false;
  }
}

export function openSearch(initialQuery = '', initialScope = 'current') {
  const content = el('div', {}, el('h2', {}, t('chat.search')));
  const input = el('input', { type: 'text', placeholder: t('chat.searchMessages'), value: initialQuery });
  const scope = el(
    'select',
    { style: { width: 'auto' } },
    el('option', { value: 'current' }, t('chat.scopeCurrent')),
    el('option', { value: 'all' }, t('chat.scopeAll'))
  );
  scope.value = initialScope;
  const results = el('div', { class: 'search-results' });
  content.append(el('div', { class: 'form-inline' }, input, scope), results);
  const overlay = modal(content, { width: 620 });

  // Query token: a slow global search that resolves after the user typed
  // more must not paint stale rows over the newer query's results.
  let querySeq = 0;
  async function run() {
    const mine = ++querySeq;
    const q = input.value.trim();
    clear(results);
    if (q.length < 2) return;
    if (scope.value === 'current' && state.currentChat) {
      const matches = [];
      const folded = foldText(q);
      const messages = state.currentChat.messages;
      // Same cap as global search: a common word in a huge chat would
      // otherwise build thousands of result rows in one synchronous pass
      for (let index = 0; index < messages.length && matches.length < 200; index++) {
        const m = messages[index];
        if (foldText(m.mes ?? '').includes(folded)) matches.push({ m, index });
      }
      if (!matches.length) results.append(el('p', { style: { color: 'var(--text-dim)' } }, t('common.noMatches')));
      const chat = state.currentChat;
      for (const { m, index } of matches) {
        results.append(
          searchRow(m.name, snippetAround(m.mes ?? '', folded), q, () => {
            overlay.close();
            if (chat !== state.currentChat) return; // the list was for another conversation
            showChatView();
            jumpToMessage(index);
          })
        );
      }
    } else {
      // "All chats" means every conversation with the assistant
      const hits = await window.tavern.chats.search(q, ASSISTANT_NAME);
      if (mine !== querySeq) return; // superseded by a newer query
      if (!hits.length) results.append(el('p', { style: { color: 'var(--text-dim)' } }, t('common.noMatches')));
      for (const hit of hits) {
        results.append(
          searchRow(`${hit.characterName} · ${hit.name}`, hit.snippet, q, async () => {
            // openChatOf brings the chat view up; the jump only happens if
            // the conversation really got on screen
            overlay.close();
            if (await openChatOf(ASSISTANT_CHARACTER, hit.file)) jumpToMessage(hit.index);
          })
        );
      }
    }
  }
  let timer;
  input.addEventListener('input', () => {
    clearTimeout(timer);
    timer = setTimeout(run, 250);
  });
  scope.addEventListener('change', run);
  if (initialQuery) run();
  input.focus();
}

/** Enter/Space on a focusable non-button row activates it like a click. */
function activateOnEnter(fn) {
  return (e) => {
    if (e.target !== e.currentTarget) return; // buttons inside the row handle their own keys
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      fn();
    }
  };
}

/** Bring the chat view back if another view (settings, characters) is showing. */
function showChatView() {
  if (state.view === 'chat') return;
  state.view = 'chat';
  renderChat();
  cb.renderSidebar?.();
}

/**
 * The stretch of `text` around its first match of the folded query — a hit
 * deep in a long message must show the hit, not the message's opening lines.
 * foldText is length-preserving, so the folded index maps onto the original.
 */
function snippetAround(text, foldedQuery) {
  const idx = foldText(text).indexOf(foldedQuery);
  if (idx < 0) return text.slice(0, 200);
  const start = Math.max(0, idx - 60);
  const end = Math.min(text.length, idx + foldedQuery.length + 120);
  return (start > 0 ? '…' : '') + text.slice(start, end) + (end < text.length ? '…' : '');
}

function searchRow(title, text, q, onclick) {
  const snippet = el('div', { class: 'list-sub search-snippet' });
  // Highlight on the RAW text and escape each segment separately: matching
  // against escaped HTML would let a query like "amp" hit inside "&amp;".
  // Matches are located in the folded text — the same case- and
  // accent-insensitive comparison the search itself uses ("jose" finds
  // "José") — and cut out of the original by index.
  const raw = (text ?? '').slice(0, 260);
  const folded = foldText(raw);
  const needle = foldText(q);
  const parts = [];
  let at = 0;
  for (let hit = needle ? folded.indexOf(needle) : -1; hit !== -1; hit = folded.indexOf(needle, at)) {
    parts.push(escapeHtml(raw.slice(at, hit)), `<mark>${escapeHtml(raw.slice(hit, hit + needle.length))}</mark>`);
    at = hit + needle.length;
  }
  parts.push(escapeHtml(raw.slice(at)));
  snippet.innerHTML = parts.join('');
  return el(
    'div',
    { class: 'list-row', role: 'button', tabindex: 0, onclick, onkeydown: activateOnEnter(onclick) },
    el('div', { class: 'list-main' }, el('div', { class: 'list-title' }, title), snippet)
  );
}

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
    settleSeq++; // ...and the render's own position hold must not undo the jump
    target.scrollIntoView({ block: 'center' });
    // content-visibility resolves real heights only as regions come into
    // view: the first jump into a far part of a long chat lands on estimated
    // coordinates, then everything above re-sizes and shifts the target.
    // Re-align after layout settles (twice — estimates can cascade).
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        target.scrollIntoView({ block: 'center' });
        setTimeout(() => target.scrollIntoView({ block: 'center' }), 120);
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
