// Two dialogs that edit text kept in a conversation's metadata: its
// instructions (sent with every message of this conversation), and the
// summary that long conversations are compressed into.

import { el } from '../../../util.js';
import { confirmDiscard, modal } from '../../../dialogs.js';
import { toast } from '../../../toast.js';
import { persistChatMetadata } from '../store.js';
import { rerender } from '../session.js';
import { state } from '../../../state.js';
import { t } from '../../../../../shared/i18n.js';

/**
 * The Conversation Instructions dialog: text the model is given with every
 * message of this conversation, as a system message near the end of the
 * prompt. Stored as `metadata.authorsNote`, the key the conversation file's
 * format has for such text (see the glossary in model.js).
 */
export function openConversationInstructions() {
  const chat = state.currentChat;
  if (!chat) return;
  const current = chat.metadata.authorsNote ?? { text: '', depth: 4 };
  const initial = (current.text ?? '').trim();
  const textarea = el('textarea', {
    rows: 5,
    placeholder: t('chat.instructionsPlaceholder'),
  }, current.text ?? '');
  let saved = false;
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
          // The depth (how many messages from the end the text is placed)
          // has no control here: a conversation that has one keeps it
          if (text) chat.metadata.authorsNote = { text, depth: current.depth ?? 4 };
          else delete chat.metadata.authorsNote;
          saved = true;
          await persistChatMetadata(chat); // leaves out a reply that is still streaming (see store.js)
          overlay.close();
          rerender(chat);
          toast(text ? t('chat.authorsNoteSaved') : t('chat.authorsNoteCleared'), 'ok');
        },
      }, t('common.save'))
    )
  );
  const overlay = modal(content, {
    width: 540,
    confirmClose: confirmDiscard(() => !saved && textarea.value.trim() !== initial),
  });
  textarea.focus();
}

/**
 * The Compressed History dialog: view, edit or clear the summary that stands in for the
 * conversation's older messages.
 */
export function openSummaryEditor() {
  const chat = state.currentChat;
  const summary = chat?.metadata?.summary;
  if (!chat || !summary) return;
  const initial = (summary.text ?? '').trim();
  const textarea = el('textarea', { rows: 12 }, summary.text ?? '');
  let saved = false;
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
          saved = true;
          await persistChatMetadata(chat);
          overlay.close();
          rerender(chat);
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
            saved = true;
            await persistChatMetadata(chat);
            overlay.close();
            rerender(chat);
            toast(t('chat.summaryUpdated'), 'ok');
          },
        }, t('common.save')))
    )
  );
  const overlay = modal(content, {
    width: 620,
    confirmClose: confirmDiscard(() => !saved && textarea.value.trim() !== initial),
  });
  textarea.focus();
}
