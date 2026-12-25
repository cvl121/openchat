// The History dialog (every conversation: open, export, delete; import a
// chat file) and the dialog that asks which format to export a conversation
// in. The export itself is conversations.js's `exportConversation`.

import { isCurrentConversation } from '../session.js';
import { activateOnEnter, el } from '../../../util.js';
import { confirmDialog, modal } from '../../../dialogs.js';
import { conversationTitle, messagesAsText } from '../../../format.js';
import { toast } from '../../../toast.js';
import { currentLocale, t } from '../../../../../shared/i18n.js';
import { deleteConversation, exportConversation, openConversation, refreshConversations } from '../conversations.js';
import { icon } from '../../../icons.js';
import { iconBtn } from '../../../components.js';
import { state } from '../../../state.js';

/** The History dialog: every conversation, to open, export or delete, and the import of a chat file. */
export async function openHistory() {
  const convos = await window.tavern.chats.list();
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
          if (await importChatFile()) overlay.close();
        },
      }, t('chat.importChat'))
    )
  );
  const list = el('div', { class: 'search-results' });
  if (!convos.length) list.append(el('p', { style: { color: 'var(--text-dim)' } }, t('chat.noPreviousChats')));
  for (const convo of convos) {
    const isCurrent = isCurrentConversation(convo.file);
    const open = async () => {
      overlay.close();
      try {
        await openConversation(convo.file);
      } catch (err) {
        toast(t('chat.openFailed', { name: conversationTitle(convo), msg: err.message }), 'error');
      }
    };
    const created = convo.metadata?.create_date ? new Date(convo.metadata.create_date) : null;
    const displayDate = created && !isNaN(created) ? created : new Date(convo.mtime);
    list.append(
      el(
        'div',
        { class: 'list-row', role: 'button', tabindex: 0, onkeydown: activateOnEnter(open) },
        el(
          'div',
          { class: 'list-main', onclick: open },
          // The conversation's name, as the sidebar shows it; the date it
          // was started is the detail
          el('div', { class: 'list-title' }, `${conversationTitle(convo)}${isCurrent ? t('chat.currentMarker') : ''}`),
          el('div', { class: 'list-sub' }, `${displayDate.toLocaleString(currentLocale())} · ${t('common.nMessages', { count: convo.messageCount })}`)
        ),
        iconBtn({ class: 'btn-icon', title: t('chat.exportChat'), 'aria-label': t('chat.exportChat'), label: t('label.export'), onclick: () => openExportDialog(convo.file) }, icon('export')),
        iconBtn({
          class: 'btn-icon',
          title: t('chat.deleteChat'),
          'aria-label': t('chat.deleteChat'),
          label: t('label.delete'),
          onclick: async () => {
            if (!(await confirmDialog(t('chat.deleteChatConfirm')))) return;
            if (!(await deleteConversation(convo.file))) return;
            overlay.close();
            toast(t('chat.chatDeleted'));
          },
        }, icon('trash'))
      )
    );
  }
  content.append(list);
  const overlay = modal(content, { width: 580 });
}

/**
 * The toolbar's Export button: export the conversation on screen (the History dialog exports any
 * other).
 */
export function exportCurrentChat() {
  const chat = state.currentChat;
  if (!chat) return;
  openExportDialog(chat.file, chat);
}

/**
 * Pick an export format for a conversation. `chat` is its loaded copy when
 * there is one (the conversation on screen): only then can it also be copied
 * to the clipboard as text.
 */
function openExportDialog(file, chat = null) {
  const content = el(
    'div',
    {},
    el('h2', {}, t('chat.exportChat')),
    el(
      'div',
      { class: 'modal-actions', style: { justifyContent: 'flex-start' } },
      el('button', { class: 'btn btn-primary', onclick: () => { overlay.close(); exportConversation(file, 'markdown', 'chat.chatExported'); } }, t('chat.exportMarkdown')),
      el('button', { class: 'btn btn-primary', onclick: () => { overlay.close(); exportConversation(file, 'jsonl', 'chat.chatExported'); } }, t('chat.exportJSONL')),
      chat
        ? el('button', {
            class: 'btn',
            onclick: () => {
              window.tavern.misc.copyText(messagesAsText(chat.messages));
              overlay.close();
              toast(t('chat.copiedToClipboard'), 'ok');
            },
          }, t('chat.copyAsText'))
        : null
    )
  );
  const overlay = modal(content, { width: 420 });
}

/**
 * Import a chat file (.jsonl, this app's export or SillyTavern's) as a new
 * conversation and open it. Resolves to whether one was imported.
 */
async function importChatFile() {
  const files = await window.tavern.dialog.openFile({
    filters: [{ name: t('chat.filterChatJSONL'), extensions: ['jsonl'] }],
  });
  if (!files?.[0]) return false;
  try {
    const { file, badLines } = await window.tavern.chats.import(files[0]);
    toast(badLines ? t('chat.chatImportedSkipped', { count: badLines }) : t('chat.chatImported'), badLines ? 'info' : 'ok');
    await refreshConversations();
    await openConversation(file);
    return true;
  } catch (err) {
    toast(t('common.importFailed', { msg: err.message }), 'error');
    return false;
  }
}
