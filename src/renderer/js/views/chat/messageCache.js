// What is remembered about a message between repaints, so that a long
// conversation is not parsed and measured again on every click: its rendered
// markdown, its token estimate, and its height on screen.
//
// renderChat rebuilds the whole message list on every repaint, but most
// messages are unchanged between two of them. Everything here is kept per
// message object (a WeakMap: it goes when the message does) together with the
// text it was computed from, and is computed again only when that text has
// changed. That is why code that changes a conversation keeps its message
// objects (undo.js `popUndo` restores in place).

import { estimateTokens } from '../../tokens.js';
import { renderMarkdown } from '../../markdown.js';

/** @typedef {import('../../model.js').Message} Message */

let renderCache = new WeakMap(); // msg -> { mes, html?, tokens?, height? }

/**
 * Forget every message's rendered HTML: it embeds translated text (the code blocks' Copy buttons),
 * so a change of language outdates it.
 */
export function clearRenderCache() {
  renderCache = new WeakMap();
}

/**
 * The cache entry of a message: `{ mes, html?, tokens?, height? }`, where
 * `mes` is the text the other fields were computed from. A message whose text
 * has changed gets a fresh, empty entry. `height` (CSS pixels) is written by
 * chat.js when it has measured the message on screen.
 * @param {Message} msg
 */
export function cacheFor(msg) {
  let entry = renderCache.get(msg);
  if (!entry || entry.mes !== msg.mes) {
    entry = { mes: msg.mes };
    renderCache.set(msg, entry);
  }
  return entry;
}

// Placeholder heights for offscreen messages. The stylesheet gives messages
// `content-visibility: auto`, so one that is off screen is not laid out and
// takes the height it is told (`contain-intrinsic-size`, set by messageView.js from
// `estimateHeight`). The closer that is to the real height, the less the
// scrollbar moves when a message is first scrolled into view: one flat value
// for every message makes scrollHeight jump at each of them, and the thumb
// fights scroll anchoring. An estimate from the length of the text is off by
// a few pixels, and a height that was measured is remembered across repaints.
const MSG_CHROME_PX = 34; // action row + gap

let heightModel = { charsPerLine: 100, linePx: 21.7 };

/**
 * Take the measures the height estimate works from (how many characters fit
 * on a line, how tall a line is) from the current width of `main` and the
 * chat font size. renderChat calls it before it builds the list.
 */
export function updateHeightModel(main) {
  const fontPx = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--chat-font-size')) || 14;
  // .msg is capped at 760px, inside the #messages padding
  const width = Math.min(760, (main?.clientWidth || 760) - 40);
  heightModel = { charsPerLine: Math.max(20, width / (fontPx * 0.46)), linePx: fontPx * 1.55 };
}

/**
 * The height in CSS pixels to reserve for a message that is not laid out
 * yet: the height it was last measured at, else an estimate from its text.
 * @param {Message} msg
 */
export function estimateHeight(msg) {
  const measured = cacheFor(msg).height;
  if (measured) return measured;
  let lines = 0;
  for (const para of String(msg.mes ?? '').split('\n')) {
    lines += Math.max(1, Math.ceil(para.length / heightModel.charsPerLine));
  }
  const images = msg.extra?.attachments?.length ? 160 : 0;
  return Math.round(Math.max(1, lines) * heightModel.linePx + MSG_CHROME_PX + images);
}

/** The message's text as HTML (markdown.js), rendered once per text. */
export function renderedBody(msg) {
  const entry = cacheFor(msg);
  return (entry.html ??= renderMarkdown(msg.mes));
}

/** The estimated size of the message's text in tokens, counted once per text. */
export function messageTokens(msg) {
  const entry = cacheFor(msg);
  return (entry.tokens ??= estimateTokens(msg.mes));
}
