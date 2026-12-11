// What is remembered about a message between repaints, so that a long
// conversation is not parsed and measured again on every click: its rendered
// markdown, its token estimate, and its height on screen.

import { estimateTokens } from '../../util.js';
import { renderMarkdown } from '../../markdown.js';

// renderChat rebuilds the full message list on every interaction, but most
// messages are unchanged between rebuilds — cache their rendered markdown and
// token estimate per message object so long chats don't re-run the parser
// (and the CJK token scan) for every message on every click.
let renderCache = new WeakMap(); // msg -> { mes, html?, tokens? }

/** Cached HTML embeds localized text (code copy-buttons) — drop it on locale change. */
export function clearRenderCache() {
  renderCache = new WeakMap();
}

export function cacheFor(msg) {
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

export function updateHeightModel(main) {
  const fontPx = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--chat-font-size')) || 14;
  // .msg is capped at 760px, inside the #messages padding
  const width = Math.min(760, (main?.clientWidth || 760) - 40);
  heightModel = { charsPerLine: Math.max(20, width / (fontPx * 0.46)), linePx: fontPx * 1.55 };
}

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

export function renderedBody(msg) {
  const entry = cacheFor(msg);
  return (entry.html ??= renderMarkdown(msg.mes));
}

export function messageTokens(msg) {
  const entry = cacheFor(msg);
  return (entry.tokens ??= estimateTokens(msg.mes));
}
