// The search dialog: find text in this conversation or in all of them, and
// go to the message. This conversation is searched here, in memory; all of
// them are searched by the Rust side (`window.tavern.chats.search`), which
// resolves to at most 200 hits: [{file, index, title, name, isUser, snippet}].

import { hooks, showChatView } from '../session.js';
import { activateOnEnter, clear, el, escapeHtml } from '../../../util.js';
import { modal } from '../../../dialogs.js';
import { toast } from '../../../toast.js';
import { foldText } from '../../../../../shared/text.js';
import { openConversation } from '../conversations.js';
import { state } from '../../../state.js';
import { t } from '../../../../../shared/i18n.js';

/**
 * Open the search dialog. `initialQuery` is searched for at once when it is
 * not empty (the sidebar's search field passes what was typed there).
 * `initialScope` is 'current' (the conversation on screen) or 'all' (every
 * conversation); the user can change it in the dialog.
 */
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

  // A sequence token (see session.js): a slow search of all conversations
  // that comes back after the user typed more must not paint its rows over
  // the newer query's results.
  let querySeq = 0;
  let timer;
  const overlay = modal(content, {
    width: 620,
    onClose: () => {
      clearTimeout(timer);
      querySeq++;
    },
  });

  async function run() {
    clearTimeout(timer);
    const mine = ++querySeq;
    const q = input.value.trim();
    clear(results);
    if (q.length < 2) return;
    if (scope.value === 'current') {
      if (!state.currentChat) return;
      const matches = [];
      const folded = foldText(q);
      const messages = state.currentChat.messages;
      // The same cap as the search of all conversations: a common word in a
      // huge chat would otherwise build thousands of rows in one synchronous pass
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
            hooks.jumpToMessage(index);
          })
        );
      }
    } else {
      const hits = await window.tavern.chats.search(q);
      if (mine !== querySeq) return; // superseded by a newer query
      if (!hits.length) results.append(el('p', { style: { color: 'var(--text-dim)' } }, t('common.noMatches')));
      for (const hit of hits) {
        results.append(
          // Which conversation (by its title, when it has one), and who said it
          searchRow(hit.title ? `${hit.title} · ${hit.name}` : hit.name, hit.snippet, q, async () => {
            // openConversation brings the chat view up; the jump only happens
            // if the conversation really got on screen
            overlay.close();
            try {
              if (await openConversation(hit.file)) hooks.jumpToMessage(hit.index);
            } catch (err) {
              toast(t('chat.openFailed', { name: hit.title || hit.file, msg: err.message }), 'error');
            }
          })
        );
      }
    }
  }
  input.addEventListener('input', () => {
    clearTimeout(timer);
    timer = setTimeout(run, 250);
  });
  scope.addEventListener('change', run);
  if (initialQuery) run();
  input.focus();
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
