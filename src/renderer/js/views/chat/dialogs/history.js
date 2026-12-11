// The History dialog (every conversation: open, export, delete; import a
// chat file) and the export of a conversation.

import { activateOnEnter, isCurrentConversation } from '../session.js';
import { confirmDialog, el, modal, stripMarkdown, toast } from '../../../util.js';
import { currentLocale, t } from '../../../../../shared/i18n.js';
import { deleteConversation, openConversation, refreshConversations } from '../conversations.js';
import { icon } from '../../../icons.js';
import { iconBtn } from '../../../components.js';
import { state } from '../../../state.js';
import { truncateChars } from '../../../../../shared/text.js';

/** The History dialog: every conversation, to open, export or delete, and the import of a chat file. */
export async function openHistory() {
  const chats = await window.tavern.chats.list();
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
  if (!chats.length) list.append(el('p', { style: { color: 'var(--text-dim)' } }, t('chat.noPreviousChats')));
  for (const chatInfo of chats) {
    const isCurrent = isCurrentConversation(chatInfo.file);
    const open = async () => { overlay.close(); await openConversation(chatInfo.file); };
    list.append(
      el(
        'div',
        { class: 'list-row', role: 'button', tabindex: 0, onkeydown: activateOnEnter(open) },
        el(
          'div',
          { class: 'list-main', onclick: open },
          // The conversation's name, as the sidebar shows it; the date it
          // was started is the detail
          el('div', { class: 'list-title' }, `${chatInfo.metadata?.title || truncateChars(stripMarkdown(chatInfo.preview ?? ''), 40) || t('sidebar.newConversation')}${isCurrent ? t('chat.currentMarker') : ''}`),
          el('div', { class: 'list-sub' }, `${new Date(chatInfo.metadata?.create_date ?? chatInfo.mtime).toLocaleString(currentLocale())} · ${t('common.nMessages', { count: chatInfo.messageCount })}`)
        ),
        iconBtn({ class: 'btn-icon', title: t('chat.exportChat'), 'aria-label': t('chat.exportChat'), label: t('label.export'), onclick: () => openExportDialog(chatInfo.file) }, icon('export')),
        iconBtn({
          class: 'btn-icon',
          title: t('chat.deleteChat'),
          'aria-label': t('chat.deleteChat'),
          label: t('label.delete'),
          onclick: async () => {
            if (!(await confirmDialog(t('chat.deleteChatConfirm')))) return;
            if (!(await deleteConversation(chatInfo.file))) return;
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

async function exportChat(file, format) {
  try {
    const saved = await window.tavern.chats.export(file, format);
    if (saved) toast(t('chat.chatExported'), 'ok');
  } catch (err) {
    toast(t('common.exportFailed', { msg: err.message }), 'error');
  }
}

/** Export the open chat from the toolbar (history modal covers older chats). */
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
      el('button', { class: 'btn btn-primary', onclick: () => { overlay.close(); exportChat(file, 'markdown'); } }, t('chat.exportMarkdown')),
      el('button', { class: 'btn btn-primary', onclick: () => { overlay.close(); exportChat(file, 'jsonl'); } }, t('chat.exportJSONL')),
      chat
        ? el('button', {
            class: 'btn',
            onclick: () => {
              navigator.clipboard.writeText(
                chat.messages.map((m) => `${m.name}: ${m.mes}`).join('\n\n')
              );
              overlay.close();
              toast(t('chat.copiedToClipboard'), 'ok');
            },
          }, t('chat.copyAsText'))
        : null
    )
  );
  const overlay = modal(content, { width: 420 });
}

/** Import a SillyTavern/OpenChat JSONL chat file as a conversation. */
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
