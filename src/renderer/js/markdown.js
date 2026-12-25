// Message text to HTML (`renderMarkdown`): headings, bold, italic,
// strikethrough, links, inline code, code blocks (with lightweight syntax
// highlighting and a copy button), tables, blockquotes, nested lists and
// rules. It is a small line-by-line renderer for what models write in a chat,
// not a complete Markdown implementation; text it does not recognise is shown
// as typed. streamSplit.js relies on one property of it: no block (paragraph,
// list, quote, table) continues across a blank line outside a code fence.
//
// All input is HTML-escaped before any markup is generated. Links are limited
// to http(s) and open through the Rust side (misc.openExternal); the page's
// Content-Security-Policy blocks inline handlers, so clicks on links and on
// the copy buttons are handled by one delegated listener at the end of this
// file.

import { escapeHtml } from './util.js';
import { t } from '../../shared/i18n.js';

// For a value put into an attribute. The input is already escaped by
// escapeHtml, which leaves quotes alone, so only those are handled here.
const attrEscape = (s) => s.replace(/"/g, '&quot;').replace(/'/g, '&#39;');

// Code blocks are un-escaped for tokenizing, then re-escaped per token.
const unescapeEntities = (s) =>
  s.replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/&amp;/g, '&');

/** The markup inside one line or table cell: code, links, emphasis. `text` is already HTML-escaped. */
function renderInline(text) {
  const saved = [];
  const protect = (html) => {
    saved.push(html);
    return `\x00${saved.length - 1}\x00`;
  };
  const restore = (_m, i) => saved[+i] ?? '';

  let out = text.replace(/`([^`\n]+)`/g, (_m, code) => protect(`<code>${code}</code>`));

  // [label](url) — the regex itself restricts schemes to http(s). Inline code
  // in the label is already a placeholder by now, and the final restore is a
  // single pass that never looks inside restored HTML — expand it here, or
  // [`fs.readFile`](…) would render its label as a bare placeholder index.
  out = out.replace(/\[([^\]\n]+)\]\((https?:\/\/[^)\s\x00]+)\)/g, (_m, label, url) =>
    protect(`<a class='md-link' href='${attrEscape(url)}'>${label.replace(/\x00(\d+)\x00/g, restore)}</a>`)
  );

  // Bare-URL autolink
  out = out.replace(/(^|[\s(])(https?:\/\/[^\s\x00]+)/g, (m, pre, rawUrl) => {
    // A URL ends at any escaped <, > or literal quote; keep everything from
    // the earliest stop character onward as trailing text.
    let stopAt = rawUrl.length;
    for (const stop of ['&lt;', '&gt;', '"', "'"]) {
      const i = rawUrl.indexOf(stop);
      if (i !== -1 && i < stopAt) stopAt = i;
    }
    let url = rawUrl.slice(0, stopAt);
    let trail = rawUrl.slice(stopAt);
    const stripped = url.replace(/[.,;:!?]+$/, '');
    trail = url.slice(stripped.length) + trail;
    url = stripped;
    if (url.endsWith(')') && !url.includes('(')) {
      url = url.slice(0, -1);
      trail = `)${trail}`;
    }
    if (!/^https?:\/\/[^/\s]+\.[^\s]/.test(url)) return m;
    return `${pre}${protect(`<a class='md-link' href='${attrEscape(url)}'>${url}</a>`)}${trail}`;
  });

  out = out.replace(/~~([^~\n]+)~~/g, '<s>$1</s>');
  // Emphasis around a quotation, *"…"*, is taken ahead of bold. (A known
  // flaw of taking it first: **"…"** loses its inner pair of asterisks here
  // and comes out italic instead of bold.)
  out = out.replace(/\*("[^"*\n]+")\*/g, '<em>$1</em>');
  // Bold. The text may hold single asterisks (an *emphasis* inside the bold),
  // which the italic pass below then picks up. Like CommonMark, a delimiter
  // only opens before a non-space and only closes after one, so "2 * 3 * 4"
  // and "a ** b" stay as typed.
  out = out.replace(/\*\*(?![\s*])((?:[^*\n]|\*(?!\*))+?)(?<!\s)\*\*/g, '<strong>$1</strong>');
  out = out.replace(/(?<!\w)__(?![\s_])([^_\n]+?)(?<!\s)__(?!\w)/g, '<strong>$1</strong>');
  // Italic. Underscores only count at word edges, so snake_case names are
  // left alone.
  out = out.replace(/\*(?![\s*])([^*\n]+?)(?<![\s*])\*/g, '<em>$1</em>');
  out = out.replace(/(?<!\w)_(?![\s_])([^_\n]+?)(?<!\s)_(?!\w)/g, '<em>$1</em>');

  out = out.replace(/\x00(\d+)\x00/g, restore);
  return out;
}

// ---------------------------------------------------------------------------
// Syntax highlighting — a deliberately tiny tokenizer, no dependencies.

const KEYWORDS = {
  javascript:
    'const let var function return if else for while do break continue new class extends super import export from default try catch finally throw switch case async await yield typeof instanceof in of null undefined true false this static delete void interface type enum implements public private protected readonly',
  python:
    'def return if elif else for while break continue import from as class try except finally raise with lambda pass yield global nonlocal assert del not and or in is None True False async await self match case',
  json: 'true false null',
  bash: 'if then elif else fi for while until do done case esac function in select time echo exit return local export source set unset read declare readonly shift trap',
  css: '',
};

const LANG_ALIASES = {
  js: 'javascript', jsx: 'javascript', ts: 'javascript', tsx: 'javascript',
  typescript: 'javascript', node: 'javascript', mjs: 'javascript', cjs: 'javascript',
  py: 'python', python3: 'python',
  sh: 'bash', shell: 'bash', zsh: 'bash', console: 'bash',
  htm: 'html', xhtml: 'html', svg: 'html',
};

const LANG_CONFIG = {
  javascript: { lineComment: '//', blockComment: ['/*', '*/'], strings: `'"\`` },
  python: { lineComment: '#', strings: `'"` },
  json: { strings: '"' },
  bash: { lineComment: '#', strings: `'"` },
  css: { blockComment: ['/*', '*/'], strings: `'"` },
};

function normalizeLang(lang) {
  if (!lang) return '';
  const l = lang.toLowerCase();
  if (!/^[a-z0-9+#-]+$/.test(l)) return '';
  return LANG_ALIASES[l] ?? l;
}

const tok = (type, text) => `<span class='tok-${type}'>${escapeHtml(text)}</span>`;

function highlightMarkup(code) {
  const out = [];
  const re = /(<!--[\s\S]*?(?:-->|$))|(<\/?[a-zA-Z][^<>]*>?)/g;
  let last = 0;
  let m;
  while ((m = re.exec(code))) {
    out.push(escapeHtml(code.slice(last, m.index)));
    out.push(m[1] ? tok('comment', m[1]) : tok('keyword', m[2]));
    last = m.index + m[0].length;
  }
  out.push(escapeHtml(code.slice(last)));
  return out.join('');
}

function highlightCode(code, lang) {
  if (lang === 'html' || lang === 'xml') return highlightMarkup(code);
  const cfg = LANG_CONFIG[lang];
  if (!cfg) return escapeHtml(code);
  const keywords = new Set((KEYWORDS[lang] ?? '').split(' ').filter(Boolean));
  const out = [];
  let plain = '';
  const flushPlain = () => {
    if (plain) {
      out.push(escapeHtml(plain));
      plain = '';
    }
  };
  let i = 0;
  while (i < code.length) {
    const ch = code[i];
    if (cfg.lineComment && code.startsWith(cfg.lineComment, i)) {
      flushPlain();
      let end = code.indexOf('\n', i);
      if (end === -1) end = code.length;
      out.push(tok('comment', code.slice(i, end)));
      i = end;
    } else if (cfg.blockComment && code.startsWith(cfg.blockComment[0], i)) {
      flushPlain();
      let end = code.indexOf(cfg.blockComment[1], i + cfg.blockComment[0].length);
      end = end === -1 ? code.length : end + cfg.blockComment[1].length;
      out.push(tok('comment', code.slice(i, end)));
      i = end;
    } else if (cfg.strings?.includes(ch)) {
      flushPlain();
      let j = i + 1;
      while (j < code.length && code[j] !== ch && (ch === '`' || code[j] !== '\n')) {
        if (code[j] === '\\') j++;
        j++;
      }
      j = Math.min(j + 1, code.length);
      out.push(tok('string', code.slice(i, j)));
      i = j;
    } else if (/\d/.test(ch) && !/[\w$]/.test(code[i - 1] ?? '')) {
      flushPlain();
      let j = i;
      while (j < code.length && /[\w.]/.test(code[j])) j++;
      out.push(tok('number', code.slice(i, j)));
      i = j;
    } else if (/[A-Za-z_$]/.test(ch)) {
      let j = i;
      while (j < code.length && /[\w$]/.test(code[j])) j++;
      const word = code.slice(i, j);
      if (keywords.has(word)) {
        flushPlain();
        out.push(tok('keyword', word));
      } else {
        plain += word;
      }
      i = j;
    } else {
      plain += ch;
      i++;
    }
  }
  flushPlain();
  return out.join('');
}

// ---------------------------------------------------------------------------
// Tables

const isTableSeparator = (s) => s.includes('|') && /^\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?$/.test(s);

const splitRow = (s) =>
  s.replace(/^\|/, '').replace(/\|$/, '').split('|').map((c) => c.trim());

const parseAligns = (sep) =>
  splitRow(sep).map((c) => {
    const left = c.startsWith(':');
    const right = c.endsWith(':');
    if (left && right) return " class='md-center'";
    if (right) return " class='md-right'";
    return '';
  });

/**
 * Render message text as HTML. The result is safe to assign to `innerHTML`:
 * the text is escaped first, and the only markup in it is what this module
 * writes. '' for no text.
 */
export function renderMarkdown(raw) {
  if (!raw) return '';
  // NUL delimits renderInline's placeholders; text that carries its own could
  // spoof one, so it never gets that far (NUL is not renderable anyway).
  const lines = escapeHtml(raw.replace(/\x00/g, '').replace(/\r\n/g, '\n')).split('\n');
  const html = [];
  let inCode = false;
  let codeLines = [];
  let codeLang = '';
  let codeIndent = 0; // indentation of the opening fence, removed from each code line
  let listStack = []; // [{type: 'ul'|'ol', indent}]
  let paragraph = [];

  const flushParagraph = () => {
    if (paragraph.length) {
      html.push(`<p>${paragraph.map(renderInline).join('<br>')}</p>`);
      paragraph = [];
    }
  };
  const flushList = (toIndent = -1) => {
    while (listStack.length && listStack[listStack.length - 1].indent > toIndent) {
      html.push(`</${listStack.pop().type}>`);
    }
  };
  const emitCodeBlock = () => {
    const code = unescapeEntities(codeLines.join('\n'));
    const lang = normalizeLang(codeLang);
    const body = lang ? highlightCode(code, lang) : escapeHtml(code);
    html.push(
      `<div class='md-code'>` +
        `<div class='md-code-head'><span class='md-code-lang'>${lang}</span>` +
        `<button class='md-code-copy' type='button' aria-label='${attrEscape(t('chat.copyCode'))}'>${t('common.copy')}</button></div>` +
        `<pre><code${lang ? ` class='md-lang-${lang}'` : ''}>${body}</code></pre></div>`
    );
    codeLines = [];
    codeLang = '';
  };

  // Consecutive "> " lines merge into a single blockquote
  let quoteLines = [];
  const flushQuote = () => {
    if (!quoteLines.length) return;
    html.push(`<blockquote>${quoteLines.map(renderInline).join('<br>')}</blockquote>`);
    quoteLines = [];
  };

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (line.trim().startsWith('```')) {
      if (inCode) {
        emitCodeBlock();
        inCode = false;
      } else {
        flushParagraph();
        flushList();
        flushQuote();
        codeLang = line.trim().slice(3).trim();
        // A fence indented under a list item: its code is indented with it
        codeIndent = line.length - line.trimStart().length;
        inCode = true;
      }
      continue;
    }
    if (inCode) {
      let strip = 0;
      while (strip < codeIndent && (line[strip] === ' ' || line[strip] === '\t')) strip++;
      codeLines.push(line.slice(strip));
      continue;
    }

    const trimmed = line.trim();
    const next = (lines[i + 1] ?? '').trim();
    if (!trimmed.startsWith('&gt;')) flushQuote();

    if (!trimmed) {
      flushParagraph();
      flushList();
      continue;
    }

    // GFM pipe table: a header row followed by a |---|---| separator
    if (trimmed.includes('|') && isTableSeparator(next)) {
      flushParagraph();
      flushList();
      const aligns = parseAligns(next);
      const cellsHtml = (cells, tag) =>
        cells.map((c, j) => `<${tag}${aligns[j] ?? ''}>${renderInline(c)}</${tag}>`).join('');
      const cols = splitRow(trimmed).length;
      const rows = [`<tr>${cellsHtml(splitRow(trimmed), 'th')}</tr>`];
      i++; // consume the separator
      // A continuation row starts with `|`, or at least matches the header's
      // column count — prose that merely mentions "a | b" stays a paragraph
      const isRow = (s) => s.startsWith('|') || (s.includes('|') && splitRow(s).length === cols);
      while (i + 1 < lines.length && isRow(lines[i + 1].trim())) {
        i++;
        rows.push(`<tr>${cellsHtml(splitRow(lines[i].trim()), 'td')}</tr>`);
      }
      html.push(`<div class='md-table-wrap'><table class='md-table'>${rows.join('')}</table></div>`);
      continue;
    }

    const heading = trimmed.match(/^(#{1,6})\s+(.*)$/);
    const bullet = line.match(/^(\s*)[-*+]\s+(.*)$/);
    const ordered = line.match(/^(\s*)(\d{1,9})[.)]\s+(.*)$/);

    if (heading) {
      flushParagraph();
      flushList();
      const level = heading[1].length;
      html.push(`<h${level}>${renderInline(heading[2])}</h${level}>`);
    } else if (/^(-{3,}|_{3,}|\*{3,})$/.test(trimmed)) {
      flushParagraph();
      flushList();
      html.push('<hr>');
    } else if (trimmed.startsWith('&gt;')) {
      flushParagraph();
      flushList();
      quoteLines.push(trimmed.replace(/^&gt;\s?/, ''));
    } else if (bullet || ordered) {
      flushParagraph();
      const spaces = (bullet ?? ordered)[1];
      const content = bullet ? bullet[2] : ordered[3];
      const type = bullet ? 'ul' : 'ol';
      const indent = spaces.length;
      flushList(indent);
      const top = listStack[listStack.length - 1];
      // A blank line or a code block ends the list (block state never
      // crosses a blank line: see streamSplit.js), so the items after it
      // open a new one. It carries the number it was written with, or every
      // such list would count from 1 again: "1. 1. 1." for a list whose
      // items are separated by blank lines.
      const open = () => {
        const first = ordered ? Number(ordered[2]) : 1;
        html.push(first === 1 ? `<${type}>` : `<${type} start='${first}'>`);
        listStack.push({ type, indent });
      };
      if (!top || indent > top.indent) {
        open();
      } else if (top.type !== type) {
        html.push(`</${top.type}>`);
        listStack.pop();
        open();
      }
      html.push(`<li>${renderInline(content)}</li>`);
    } else if (
      listStack.length &&
      line.length - line.trimStart().length > listStack[listStack.length - 1].indent &&
      html[html.length - 1].endsWith('</li>')
    ) {
      // Indented text right under a list item is the rest of that item
      const last = html.length - 1;
      html[last] = `${html[last].slice(0, -'</li>'.length)}<br>${renderInline(trimmed)}</li>`;
    } else {
      flushList();
      paragraph.push(line);
    }
  }
  if (inCode && codeLines.length) emitCodeBlock();
  flushParagraph();
  flushList();
  flushQuote();
  return html.join('\n');
}

// ---------------------------------------------------------------------------
// One delegated listener for link opens and code copies (the page's
// Content-Security-Policy forbids inline handlers). Guarded so importing this
// module in Node tests is harmless.

if (typeof document !== 'undefined') {
  document.addEventListener('click', (e) => {
    const link = e.target?.closest?.('a.md-link');
    if (link) {
      e.preventDefault();
      const href = link.getAttribute('href') ?? '';
      if (/^https?:\/\//i.test(href)) window.tavern.misc.openExternal(href);
      return;
    }
    const btn = e.target?.closest?.('button.md-code-copy');
    if (btn) {
      const code = btn.closest('.md-code')?.querySelector('code');
      if (!code) return;
      window.tavern.misc.copyText(code.textContent ?? '');
      btn.textContent = t('common.copied');
      btn.classList.add('copied');
      setTimeout(() => {
        btn.textContent = t('common.copy');
        btn.classList.remove('copied');
      }, 1500);
    }
  });
}
