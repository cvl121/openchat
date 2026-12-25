// Painting a reply while it arrives. A reply that is streaming is the one
// part of the conversation that is not rebuilt for every change (see
// renderChat in ../chat.js): its element is repainted in place, at most once
// per animation frame, the finished part of its text is rendered once and
// only the unfinished tail again, and its thinking block is updated without
// being replaced.
//
// This module holds what that needs to remember: the element being painted
// into, and per message the thinking text and whether the user opened or
// closed the block by hand. The thinking text is kept for the session only;
// it is never saved.
//
// Relies on: messageView.js to say which element is the streaming one
// (`setStreamingEl`), generation.js to feed it (`addReasoning`,
// `queueStreamRepaint`), and `hooks.scrollToBottom` to keep the view at the
// newest text.

import { escapeHtml } from '../../util.js';
import { estimateTokens } from '../../tokens.js';
import { renderMarkdown } from '../../markdown.js';
import { stableBoundary } from '../../streamSplit.js';
import { state } from '../../state.js';
import { currentChatRun } from '../../runs.js';
import { t } from '../../../../shared/i18n.js';
import { hooks, isOnScreen } from './session.js';
import { renderedBody } from './messageCache.js';

/** @typedef {import('../../model.js').Message} Message */
/** @typedef {import('../../model.js').Run} Run */

let streamingMsgEl = null; // content element receiving chunks

/**
 * Name the element the streaming reply is painted into (its `.msg-content`).
 * messageView.js calls it when it builds the element of a streaming message.
 */
export function setStreamingEl(content) {
  streamingMsgEl = content;
}

/**
 * Forget the element: the conversation is about to be rebuilt, and a stale
 * element of a conversation shown before must never receive another one's text.
 */
export function forgetStreamingEl() {
  streamingMsgEl = null;
}

let renderQueued = false;

// Reasoning-model thinking, per message, session-only (never persisted).
// Keyed weakly so deleted messages release their (possibly large) thought text.
const reasoningText = new WeakMap();
// Messages whose thinking block the user toggled by hand mid-stream; their
// choice wins over the auto open-while-thinking/close-on-reply behavior.
const thinkingToggled = new WeakSet();

/** Add to the thinking text of a message (an `llm:reasoning` event). */
export function addReasoning(msg, text) {
  reasoningText.set(msg, (reasoningText.get(msg) ?? '') + text);
}

/** Forget a message's thinking, and that its block was toggled by hand: a new attempt starts from scratch. */
export function resetThinking(msg) {
  reasoningText.delete(msg);
  thinkingToggled.delete(msg);
}

/** Whether a message has thinking text and the setting shows it. */
export function thinkingVisible(msg) {
  return !!(reasoningText.get(msg) && state.settings.showThinking !== false);
}

/**
 * The user opened or closed a message's thinking block by hand: their
 * choice stands for the rest of the stream.
 */
export function markThinkingToggled(msg) {
  thinkingToggled.add(msg);
}

/**
 * Collapsible thinking block shown above a reasoning model's reply. Open while
 * the model is still thinking with no visible content yet: this is what makes
 * a thinking phase that lasts a minute look alive instead of hung.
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

/** The whole of a message as HTML: its thinking block, if it has one to show, and its text. */
export function renderedMarkdown(msg) {
  return thinkingHTML(msg) + renderedBody(msg);
}

/** Repaint the streaming message at most once per animation frame. */
export function queueStreamRepaint() {
  // Another view (Settings) replaced #main: the element is detached, and
  // re-rendering markdown into it every frame is wasted work.
  // Text keeps accumulating on the message; coming back re-renders it.
  if (renderQueued || !streamingMsgEl || state.view !== 'chat' || !streamingMsgEl.isConnected) return;
  renderQueued = true;
  requestAnimationFrame(() => {
    renderQueued = false;
    // Look up whichever run is currently on screen at paint time, so switching
    // between two streaming chats within a single frame still repaints.
    const run = currentChatRun();
    if (run?.msg && state.runs.has(run.requestId) && isOnScreen(run.chat) && streamingMsgEl?.isConnected) {
      repaintStreaming(run.msg);
      hooks.scrollToBottom(false);
    }
  });
}
