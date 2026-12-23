// The element of one message: its attachments, text and sources, the pager
// of a reply's alternatives, and the row of actions under it (`messageEl`).
// ../chat.js builds one for every message it shows; nothing here decides
// which messages those are.
//
// The actions do their work elsewhere: generation.js (regenerate, continue,
// alternatives) and editing.js (edit, delete, branch). A source chip asks
// for its conversation through conversations.js and for the jump through
// `hooks.jumpToMessage`.

import { el, MOD } from '../../util.js';
import { formatTime, formatUSD } from '../../format.js';
import { toast } from '../../toast.js';
import { distinctSources } from '../../recall.js';
import { state } from '../../state.js';
import { currentChatRun, isCurrentChatGenerating } from '../../runs.js';
import { streamingDots, iconBtn } from '../../components.js';
import { icon } from '../../icons.js';
import { lastAssistantIndex } from '../../messages.js';
import { t } from '../../../../shared/i18n.js';
import { hooks, isCurrentConversation } from './session.js';
import { estimateHeight } from './messageCache.js';
import { attachmentStrip } from './attachments.js';
import { openConversation } from './conversations.js';
import { renderedMarkdown, setStreamingEl, thinkingVisible, markThinkingToggled } from './streaming.js';
import { regenerateLast, continueLast, swipeAt } from './generation.js';
import { editMessage, deleteMessage, branchFrom } from './editing.js';

/** @typedef {import('../../model.js').Message} Message */

const msgForNode = new WeakMap(); // .msg element -> message, for height measurement

/**
 * The message an element built by `messageEl` shows, or undefined for any
 * other node. ../chat.js uses it to remember the height a message was
 * measured at.
 */
export function messageOfNode(node) {
  return msgForNode.get(node);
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
                if (here || (await openConversation(source.ref))) hooks.jumpToMessage(source.seq);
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

/**
 * Build the element of one message: its attachments, its text and its
 * sources, and under them the alternatives pager, the actions (copy, edit,
 * regenerate, continue, branch, delete) and the time.
 *
 * `index` is the message's place in `state.currentChat.messages`. It goes
 * into `data-index`, by which the element is found again (jumpToMessage and
 * the scroll anchor in ../chat.js, editMessage in editing.js). `lastAssistant` is
 * `lastAssistantIndex()`, handed in by a caller that builds many messages.
 * The content element of a message that is streaming is handed to
 * streaming.js (`setStreamingEl`), which repaints it as text arrives.
 *
 * @param {Message} msg
 * @param {number} index
 * @param {number} [lastAssistant]
 * @returns {HTMLElement}
 */
export function messageEl(msg, index, lastAssistant = lastAssistantIndex(state.currentChat)) {
  const isUser = !!msg.is_user;

  const content = el('div', { class: 'msg-content' });
  // Dots while waiting for the first token (unless thinking is already
  // streaming in and visible) — also for a message a regenerate or swipe
  // just cleared whose request is still being assembled
  const hasVisibleThinking = thinkingVisible(msg);
  if (!msg.mes && !hasVisibleThinking && (msg.__streaming || currentChatRun()?.msg === msg)) {
    content.append(streamingDots());
  } else {
    content.innerHTML = renderedMarkdown(msg);
  }
  if (msg.__streaming) {
    setStreamingEl(content);
    content.setAttribute('aria-live', 'polite');
    // Delegated (the block is rebuilt every repaint frame): a manual toggle
    // makes the user's open/closed choice stick for the rest of the stream.
    content.addEventListener('click', (e) => {
      if (!e.target.closest('.thinking-block > summary')) return;
      markThinkingToggled(msg);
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
    iconBtn({ class: 'btn-icon', title: t('common.copy'), 'aria-label': t('chat.copyMessage'), label: t('label.copy'), onclick: () => { window.tavern.misc.copyText(msg.mes); toast(t('common.copied')); } }, icon('copy', 14)),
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

  // The side and the bubble say who is speaking; the name is there for
  // screen readers only.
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

  // The alternatives pager (`.swipe-bar`: "swipes" is the stored name of a
  // reply's alternatives). The last assistant message can view and generate
  // alternatives; older messages that have some can still be paged through.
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
