// The chat view: putting the conversation on screen (`renderChat`: the
// toolbar, the message list, the composer, and where the list is scrolled
// to), jumping to a message, and wiring the view's parts together at
// startup (`initChat`). app.js imports the chat view only from here; what it
// needs of the modules below is re-exported.
//
// The rest of the view is in views/chat/, in layers that import only
// downwards; none of them imports this file. They ask for a repaint through
// session.js's `hooks`, which initChat fills in. From the bottom layer up:
//   session.js        which conversation is on screen; what is kept per conversation besides its
//                     messages (draft, notice, staged attachments, image toggle); the `hooks`
//   store.js          writing a conversation to disk, and what is saved when
//   messageCache.js   rendered markdown, token counts and heights, remembered per message
//   oneShot.js        requests answered in one piece (a title, a summary), cancellable per conversation
//   attachments.js    staging files, and showing the attachments of a message
//   conversations.js  the list; opening, creating, deleting, renaming and exporting a conversation
//   prompt.js         what is sent for a reply: recall, attachments read back, the context size
//   background.js     the automatic title and chat compression
//   dialogs/          search.js, history.js (and export), modelSwitcher.js, notes.js (the
//                     instructions and the summary)
//   streaming.js      painting a reply while it arrives: the thinking block, the unfinished tail
//   generation.js     asking for a reply, receiving it (the llm:* stream events), finishing and saving it
//   editing.js        edit, delete, undo, branch
//   messageView.js    the element of one message, with its actions and its alternatives
//   chat.js           this file
// What is done to a message itself (its text, its alternatives) is in
// ../messages.js, which knows nothing of the view.
//
// The shapes used throughout (Message, Conversation, Run, Notice) and the
// words for them are in ../model.js. Start with renderChat's comment for how
// the view is painted, and with generateResponse's (chat/generation.js) for
// how a reply comes about.

/** @typedef {import('../model.js').Message} Message */
/** @typedef {import('../model.js').Conversation} Conversation */

import { el, clear, uiZoom, MOD } from '../util.js';
import { formatUSD } from '../format.js';
import { estimateTokens } from '../tokens.js';
import { state, scheduleSettingsSave } from '../state.js';
import { apiConfig, missingKey, missingModel, PROVIDERS, isCliAgent, imageApiConfig, imageProviderId, imageGenAvailable } from '../config.js';
import { isCurrentChatGenerating } from '../runs.js';
import { clearUnread, isUnread } from '../unread.js';
import { iconBtn } from '../components.js';
import { icon } from '../icons.js';
import { lastAssistantIndex } from '../messages.js';
import { t } from '../../../shared/i18n.js';
import { ASSISTANT_NAME } from '../../../shared/assistant.js';
import {
  hooks,
  draftFor,
  stashDraft,
  toggleImageMode,
  clearImageModes,
  attachmentsFor,
  removeAttachment,
  trackUpload,
  rerender,
  patchNotice,
  currentNotice,
  currentConvKey,
  isDeleted,
  isImageMode,
} from './chat/session.js';
import { cacheFor, messageTokens, updateHeightModel } from './chat/messageCache.js';
import { attachFiles, stageFileObject } from './chat/attachments.js';
import { newChat } from './chat/conversations.js';
import { exportCurrentChat, openHistory } from './chat/dialogs/history.js';
import { openConversationInstructions, openSummaryEditor } from './chat/dialogs/notes.js';
import { openModelSwitcher } from './chat/dialogs/modelSwitcher.js';
import { openSearch } from './chat/dialogs/search.js';
import { forgetStreamingEl } from './chat/streaming.js';
import { LENGTH_REASONS, listenToStream, sendMessage, stopGeneration, retryLast, continueLast } from './chat/generation.js';
import { editMessage } from './chat/editing.js';
import { messageEl, messageOfNode } from './chat/messageView.js';

// What app.js uses of the chat view, whichever module holds it
export { clearRenderCache } from './chat/messageCache.js';
export {
  refreshConversations,
  openLatestConversation,
  openConversation,
  newChat,
  deleteConversation,
  renameConversation,
  exportConversation,
  cycleConversation,
} from './chat/conversations.js';
export { openHistory } from './chat/dialogs/history.js';
export { openSearch } from './chat/dialogs/search.js';
export { regenerateLast, stopGeneration } from './chat/generation.js';
export { chatUndo } from './chat/editing.js';

// --- What the view remembers between two repaints ---------------------------------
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
// that hold a restored scroll position stop as soon as it changes (a
// sequence token: see session.js)
let settleSeq = 0;
let renderWindowConv = null; // window resets when the conversation changes
let messagesResizeObserver = null; // re-anchors on message growth while following

/**
 * Called once at startup. `lent` is what app.js lends the chat view:
 * renderSidebar() and openSettings(section). They become session.js's
 * `hooks`, together with this file's renderChat, jumpToMessage and
 * scrollToBottom, which is how every module of views/chat/ reaches the five.
 * Then the handlers of a reply's stream events start listening
 * (chat/generation.js), and the window becoming visible starts counting as
 * reading the conversation on screen.
 */
export function initChat(lent) {
  Object.assign(hooks, lent, { renderChat, jumpToMessage, scrollToBottom });
  listenToStream();
  document.addEventListener('visibilitychange', markReadWhenVisible);
}

/**
 * A reply that finished while the window was hidden marked even the
 * on-screen conversation unread; the window becoming visible is the read.
 */
function markReadWhenVisible() {
  if (document.hidden || state.view !== 'chat' || !state.currentChat) return;
  if (isUnread(state.currentChat.file)) {
    clearUnread(state.currentChat.file);
    hooks.renderSidebar();
  }
}

// ---------------------------------------------------------------------------
// Rendering

/**
 * Paint the chat view into #main: the toolbar, the messages, the banners and
 * the composer of `state.currentChat`. The steps are the functions that
 * follow, in the order they are called.
 *
 * Nothing in the view is updated in place. Every call throws away what #main
 * holds and builds it again from `state` and from what session.js keeps per
 * conversation. Whoever changes something the view shows changes the data and
 * then calls this (the modules of views/chat/ through `hooks.renderChat` or
 * session.js's `rerender`). The exceptions, painted without a rebuild: the
 * reply that is streaming (chat/streaming.js), earlier messages added above
 * when the user scrolls up (`expandUp`), and the title while an edit is open.
 *
 * What follows from rebuilding everything:
 *   - What the user would lose is taken out before the rebuild and put back
 *     after it: the input's text and cursor (session.js `stashDraft`), the
 *     scroll position (anchored to the first visible message), keyboard
 *     focus (`inputMayTakeFocus`).
 *   - An inline message edit exists in the DOM only and does not survive.
 *     Work that finishes in the background asks `inlineEditOpen()` first and
 *     leaves its repaint out.
 *   - What is costly to compute is kept per message object, not in the DOM:
 *     rendered markdown, token counts and measured heights
 *     (chat/messageCache.js), and the thinking text (chat/streaming.js).
 *   - References to elements go stale: the streaming reply's element is
 *     forgotten here and named again by messageEl, the resize observer is
 *     replaced, and the loops that hold a scroll position over several
 *     frames stop once `settleSeq` has moved on.
 *   - A long conversation stays affordable because only its newest
 *     RENDER_WINDOW messages get elements (`renderWindowStart`).
 *
 * `scrollBottom: true` says the user asked for this view (opened or switched
 * conversation, sent a message): the list goes to the newest message, and the
 * input may take the focus even from a field elsewhere. Without it the list
 * keeps its place, unless it was following the newest message.
 *
 * After an await the conversation on screen may be another one, or Settings:
 * repaint with `if (isOnScreen(chat)) renderChat()`, never unconditionally.
 *
 * @param {{scrollBottom?: boolean}} [options]
 */
export function renderChat({ scrollBottom = false } = {}) {
  const main = document.getElementById('main');
  // Decided before the rebuild (which detaches whatever was focused inside
  // #main): may this render put the cursor in the chat input?
  const mayFocusInput = inputMayTakeFocus(main, { navigating: scrollBottom });
  // Reset before the rebuild: a stale element from a previously viewed
  // streaming chat must never receive another conversation's chunks.
  // messageEl names the new one when the current chat has a streaming message.
  forgetStreamingEl();

  // Carry the user's draft, cursor, and scroll position across the rebuild —
  // a render must never eat text typed while a response was streaming, nor
  // yank the view to the bottom while reading older messages.
  const prevScroll = scrollAnchor();
  const { draftKey, draft } = carryDraft();

  const config = apiConfig(state.currentChat?.metadata?.model);
  const notice = currentNotice();
  const root = el('div', { id: 'chat-root' });
  addToolbar(root, config, notice);
  addKeyBanner(root, config);
  const { messagesEl, messages, lastAssistant } = addMessageList(root, main, config, notice, draftKey);
  followNewest(root, messagesEl, messages, lastAssistant);
  const { input, autoGrow, updateDraftTokens } = addComposer(root, draftKey);

  // Clear #main only after `root` built without throwing, so a corrupt chat
  // message never blanks the screen.
  clear(main);
  main.append(root);
  const settleToken = ++settleSeq;
  if (draft?.value) input.value = draft.value;
  autoGrow();
  updateDraftTokens();
  restoreScroll(messagesEl, prevScroll, scrollBottom, settleToken);
  // Also while a reply streams: the next message can be typed meanwhile
  // (sending waits for the reply to finish)
  if (mayFocusInput) input.focus();
  if (draft?.value) {
    input.setSelectionRange(draft.selStart ?? input.value.length, draft.selEnd ?? input.value.length);
  }
}

/**
 * Before the rebuild: where the message list is scrolled to, as the message
 * at the top of the view and how far it is from the top. null when there is
 * no list yet. `restoreScroll` puts the new list back there.
 */
function scrollAnchor() {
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
    // replaces the estimate.
    for (const child of prevMessages.children) {
      if (child.dataset?.index != null && child.offsetTop >= top) {
        prevScroll.anchorIndex = child.dataset.index;
        prevScroll.anchorOffset = child.offsetTop - top;
        break;
      }
    }
  }
  return prevScroll;
}

/**
 * Before the rebuild: put what is typed in the input away as the draft of
 * the conversation it belongs to, and say which conversation's draft the new
 * input shows. Returns that conversation's key and its draft (or nulls).
 */
function carryDraft() {
  // Drafts live in session.js (updated on every keystroke), not in the DOM:
  // another view (Settings) clears #main, so by the time the user comes back
  // there is no previous textarea to read the text from.
  // Snapshot the live textarea here anyway so the cursor position is fresh.
  const prevInput = document.getElementById('chat-input');
  if (prevInput && renderedDraftKey != null) stashDraft(renderedDraftKey, prevInput);
  const draftKey = currentConvKey();
  renderedDraftKey = draftKey;
  const draft = draftKey ? draftFor(draftKey) : null;
  return { draftKey, draft };
}

/**
 * The toolbar: the title with the counts beside it (messages, tokens,
 * compressed messages, messages left out of the last prompt, cost), the
 * model chip, and the buttons for instructions, search, history, export and
 * a new conversation.
 */
function addToolbar(root, config, notice) {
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
          title: t('chat.modelChipTitle', {
            provider: PROVIDERS[config.provider].label,
            model: config.model || (isCliAgent(config.provider) ? t('settings.agentDefaultModel') : t('chat.chooseModel')),
          }),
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
}

/** The banner that says the provider has no API key or model chosen yet, with the way to fix it. */
function addKeyBanner(root, config) {
  // Nothing configured yet: point straight at Settings instead of failing on send
  if (missingKey(config)) {
    root.append(
      el(
        'div',
        { class: 'notice-banner' },
        el('span', {}, t('chat.addKeyBanner', { label: PROVIDERS[config.provider].label })),
        el('button', { class: 'btn btn-primary btn-small', onclick: () => hooks.openSettings('api') }, t('chat.openSettings'))
      )
    );
  } else if (missingModel(config)) {
    root.append(
      el(
        'div',
        { class: 'notice-banner' },
        el('span', {}, t('chat.chooseModelBanner', { label: PROVIDERS[config.provider].label })),
        el('button', { class: 'btn btn-primary btn-small', onclick: () => openModelSwitcher() }, t('chat.chooseModel')),
        el('button', { class: 'btn btn-small', onclick: () => hooks.openSettings('api') }, t('chat.openSettings'))
      )
    );
  }
}

/**
 * The message list: an element for each message of the rendered window, the
 * hint of an empty conversation, and under the messages the banners of the
 * last request (an error with Retry; a reply cut off at the token limit with
 * Continue). Returns the list element with what the scroll handling needs to
 * add earlier messages later.
 */
function addMessageList(root, main, config, notice, draftKey) {
  const messagesEl = el('div', { id: 'messages' });
  const messages = state.currentChat?.messages ?? [];
  // Computed once: lastAssistantIndex scans the tail — O(n²) over a long
  // chat otherwise
  const lastAssistant = lastAssistantIndex(state.currentChat);
  updateHeightModel(main);
  // Windowed rendering: only the newest RENDER_WINDOW messages get DOM nodes;
  // scrolling near the top prepends earlier batches seamlessly (see the
  // scroll listener below). Data — search, token estimates, prompts — always
  // uses the full array; only DOM construction is windowed. The window floor
  // persists per conversation so re-renders keep whatever the user expanded.
  const conv = draftKey;
  // Back at the newest message, the window shrinks to the newest batch again:
  // without this, one trip to the top of a long chat (or a search hit there)
  // would make every later rebuild construct the whole conversation.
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
  if (!isCurrentChatGenerating() && LENGTH_REASONS.has(notice.finishReason) && lastAssistantIndex(state.currentChat) === messages.length - 1 && messages.length) {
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
  return { messagesEl, messages, lastAssistant };
}

/**
 * Everything that keeps the list where the user wants it: the button that
 * jumps to the newest message, following the newest message while a reply
 * grows (and not following once the user has scrolled up), remembering the
 * height each message is measured at, and adding earlier messages when the
 * user nears the top of the rendered window.
 */
function followNewest(root, messagesEl, messages, lastAssistant) {
  // Floating scroll-to-bottom button for long chats
  const scrollBtn = el(
    'button',
    { id: 'scroll-bottom-btn', title: t('chat.jumpToLatest'), 'aria-label': t('chat.jumpToLatest'), onclick: () => scrollToBottom(true) },
    icon('arrowDown')
  );
  root.append(scrollBtn);
  // Intent tracking, not proximity: our own scrolls only ever move DOWN to
  // the bottom, so any upward movement is the user — unfollow immediately,
  // with no distance threshold: one slow wheel notch is enough. (With a
  // "near the bottom" zone, every streamed chunk pulls a slow scroller back
  // down until they scroll fast enough to leave the zone.) Re-follow only
  // when the user themselves reaches the bottom.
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
        const msg = messageOfNode(node);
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
}

/**
 * The composer: the input with its resizer, the send (or stop), attach and
 * image buttons, the chips of the staged attachments, paste and drop, and
 * the token count of the draft. Returns the input and the two functions that
 * size it and count its tokens, for renderChat to call once the draft is in.
 */
function addComposer(root, draftKey) {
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
  // (The sidebar's resizer in views/sidebar.js follows the same steps but
  // also ends its drag when the window loses focus; this one does not.)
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
      window.removeEventListener('blur', up);
      scheduleSettingsSave();
    };
    document.addEventListener('mousemove', move);
    document.addEventListener('mouseup', up);
    window.addEventListener('blur', up);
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
      if (await trackUpload(chat.file, stageFileObject(file, chat))) staged++;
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
    // The page gets a dropped file's contents, never its path
    for (const file of e.dataTransfer.files) {
      if (isDeleted(chat.file)) break;
      if (await trackUpload(chat.file, stageFileObject(file, chat))) staged++;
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
  if (!imageGen.enabled) clearImageModes();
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
              toggleImageMode(draftKey);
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
  return { input, autoGrow, updateDraftTokens };
}

/**
 * After the rebuild: scroll the new list to the newest message (the user
 * asked for this view, there was no list before, or the view was following
 * the newest message), or back to the message `prevScroll` names. Either
 * position is held for a few frames while the layout settles.
 */
function restoreScroll(messagesEl, prevScroll, scrollBottom, settleToken) {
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
}

/**
 * Whether a render may move keyboard focus into the chat input. Renders are
 * also triggered from the background (a reply finishing, auto-title,
 * compression, a late image), seconds after the user moved on: focus must not
 * be pulled out of an open dialog or a text field elsewhere — the rest of
 * what they were typing would land in the chat input, and Enter would send
 * it. A button or list row outside #main (the sidebar entry that opened this
 * conversation) does hand focus over, and so does any field when the render
 * is the user opening a conversation (`navigating`).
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
 * Scroll the message list to its end. Without `force`, only while the view is following the newest
 * message.
 */
function scrollToBottom(force) {
  const messagesEl = document.getElementById('messages');
  if (!messagesEl) return;
  // Non-forced calls (streaming chunks) follow the user's intent, never
  // their proximity — a user who scrolled up stays where they are
  if (force || followingBottom) {
    messagesEl.scrollTop = messagesEl.scrollHeight;
    followingBottom = true;
  }
}

// ---------------------------------------------------------------------------
// Jumping to a message

// The message a jump last landed on, and the timer that takes its ring off
let jumpTarget = null;
let jumpTimer = null;

/**
 * Scroll the message at `index` of the conversation on screen to the middle
 * of the list and put a ring around it for a moment: where a search hit or a
 * recalled source leads. A message above the rendered window is brought in
 * first. Does nothing when there is no such message. The modules of
 * views/chat/ reach this as `hooks.jumpToMessage`.
 */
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
