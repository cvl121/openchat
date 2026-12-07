// Where a reply that is still streaming can be cut so the part before the cut
// never has to be rendered again.
//
// renderMarkdown drops every piece of block state (paragraph, list, quote,
// table) at a blank line outside a code fence, so the text up to such a line
// renders to the same HTML whether or not more text follows it. The chat view
// renders that part once and re-renders only what comes after, instead of
// re-parsing the whole reply on every frame.

/**
 * Index just past the last blank line outside a code fence in `text`, looking
 * only at complete lines from `from` on. `from` must itself be such a cut (or
 * 0). Returns `from` when there is no later one.
 */
export function stableBoundary(text, from = 0) {
  let boundary = from;
  let inFence = false;
  let lineStart = from;
  for (;;) {
    const lineEnd = text.indexOf('\n', lineStart);
    if (lineEnd === -1) break; // the last line is still being written
    const line = text.slice(lineStart, lineEnd).trim();
    // The same fence rule as renderMarkdown: any line starting with ```
    if (line.startsWith('```')) inFence = !inFence;
    else if (!inFence && line === '') boundary = lineEnd + 1;
    lineStart = lineEnd + 1;
  }
  return boundary;
}
