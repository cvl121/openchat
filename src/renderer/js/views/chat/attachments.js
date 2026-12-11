// Attachments: staging files in the input bar, and showing the attachments a
// message carries (images inline, with a viewer; other files as a chip).

import { el, toast, modal } from '../../util.js';
import { state, apiConfig, PROVIDERS } from '../../state.js';
import { iconBtn } from '../../components.js';
import { icon } from '../../icons.js';
import { t } from '../../../../shared/i18n.js';
import { hooks } from './session.js';

/** Files staged in the input bar, sent with the next message. An object, so that every module sees a reassignment. */
export const pending = { list: [] };

export const attachFilters = () => [
  { name: t('chat.filterImagesText'), extensions: ['png', 'jpg', 'jpeg', 'webp', 'gif', 'txt', 'md', 'csv', 'log', 'json', 'xml', 'yaml', 'yml', 'html', 'css', 'js', 'ts', 'py', 'pdf'] },
  { name: t('chat.filterAll'), extensions: ['*'] },
];

/**
 * Attachments the model can't read are sent as a filename mention only — say
 * so. A PDF is readable when the conversation's provider takes PDF input.
 */
export function warnUnreadableAttachment(attachment) {
  if (attachment?.kind !== 'file') return;
  const provider = apiConfig(state.currentChat?.metadata?.model).provider;
  if (attachment.mime === 'application/pdf' && PROVIDERS[provider]?.pdfInput) return;
  toast(t('chat.unreadableAttachment', { name: attachment.name }));
}

export async function attachFiles() {
  const files = await window.tavern.dialog.openFile({ multi: true, filters: attachFilters() });
  let staged = 0;
  for (const path of files) {
    try {
      const attachment = await window.tavern.files.importUpload(path);
      pending.list.push(attachment);
      warnUnreadableAttachment(attachment);
      staged++;
    } catch (err) {
      toast(t('chat.couldNotAttachFile', { msg: err.message }), 'error');
    }
  }
  if (staged) hooks.renderChat();
}

/** Stage a File object (paste / browser-style drop) by reading it as a data URL. */
export async function stageFileObject(file) {
  const dataURL = await new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result);
    reader.onerror = () => reject(new Error(t('chat.couldNotReadFile')));
    reader.readAsDataURL(file);
  });
  try {
    pending.list.push(await window.tavern.files.saveUpload(file.name || 'pasted.png', dataURL));
  } catch (err) {
    toast(t('chat.couldNotAttach', { name: file.name || 'file', msg: err.message }), 'error');
  }
}

export function uploadURL(file) {
  return `tavern://data/uploads/${encodeURIComponent(file)}`;
}

/** Save an upload to disk; the dialog defaults to the Downloads folder. */
export async function saveAttachmentToDisk(a) {
  try {
    const dest = await window.tavern.files.exportUpload(a.file);
    if (dest) toast(t('chat.savedTo', { dest }), 'ok');
  } catch (err) {
    toast(t('chat.saveFailed', { msg: err.message }), 'error');
  }
}

export function openImageViewer(a) {
  modal(
    el(
      'div',
      { class: 'image-viewer-box' },
      el('img', { class: 'image-viewer', src: uploadURL(a.file), alt: a.name }),
      el(
        'div',
        { class: 'modal-actions', style: { alignItems: 'center', justifyContent: 'space-between' } },
        el('span', { class: 'hint' }, a.name),
        el('button', { class: 'btn btn-primary', onclick: () => saveAttachmentToDisk(a) }, t('chat.saveImage'))
      )
    ),
    { width: 900 }
  );
}

export function attachmentStrip(msg) {
  const attachments = msg.extra?.attachments ?? [];
  if (!attachments.length) return null;
  return el(
    'div',
    { class: 'msg-attachments' },
    attachments.map((a) =>
      a.kind === 'image'
        ? el(
            'div',
            { class: 'msg-attachment-frame' },
            el('img', {
              class: 'msg-attachment-img',
              src: uploadURL(a.file),
              alt: a.name,
              title: t('chat.attachmentView', { name: a.name }),
              onclick: () => openImageViewer(a),
              // Lazy: a chat with hundreds of generated images must not fetch
              // and decode them all on open. Images load after the scroll
              // position is set and grow the message under the viewport — the
              // resize observer re-anchors unless the user scrolled away.
              loading: 'lazy',
              decoding: 'async',
            }),
            iconBtn({
              class: 'btn-icon img-save-btn',
              title: t('chat.saveImageTitle'),
              'aria-label': t('chat.saveImage'),
          label: t('label.save'),
              onclick: (e) => {
                e.stopPropagation();
                saveAttachmentToDisk(a);
              },
            }, icon('download', 14))
          )
        : el('span', { class: 'attachment-chip' }, icon('file', 13), el('span', { class: 'chip-name' }, a.name))
    )
  );
}
