// Attachments: staging files for the message being written (the file dialog,
// paste, drop), and showing the attachments a message carries (images inline,
// with a viewer; other files as a chip). A file is copied into uploads/ the
// moment it is staged; what is kept of it is the record that comes back (the
// `Attachment` typedef in model.js), first in session.js's staged list and,
// once sent, on the message.

/** @typedef {import('../../model.js').Attachment} Attachment */
/** @typedef {import('../../model.js').Message} Message */

import { el } from '../../util.js';
import { toast } from '../../toast.js';
import { modal } from '../../dialogs.js';
import { state } from '../../state.js';
import { apiConfig, PROVIDERS } from '../../config.js';
import { iconBtn } from '../../components.js';
import { icon } from '../../icons.js';
import { t } from '../../../../shared/i18n.js';
import { addAttachment, isDeleted, rerender } from './session.js';

/** The file dialog's filters: what a model can be shown first, then every file. */
const attachFilters = () => [
  { name: t('chat.filterImagesText'), extensions: ['png', 'jpg', 'jpeg', 'webp', 'gif', 'txt', 'md', 'csv', 'log', 'json', 'xml', 'yaml', 'yml', 'html', 'css', 'js', 'ts', 'py', 'pdf'] },
  { name: t('chat.filterAll'), extensions: ['*'] },
];

/**
 * Attachments the model can't read are sent as a filename mention only — say
 * so. A PDF is readable when the conversation's provider takes PDF input.
 */
function warnUnreadableAttachment(attachment, chat = state.currentChat) {
  if (attachment?.kind !== 'file') return;
  const provider = apiConfig(chat?.metadata?.model).provider;
  if (attachment.mime === 'application/pdf' && PROVIDERS[provider]?.pdfInput) return;
  toast(t('chat.unreadableAttachment', { name: attachment.name }));
}

/**
 * The attach button: let the user pick files and stage each for the
 * conversation on screen. A file that cannot be taken is reported and the
 * rest go on. Repaints the conversation if it is still the one on screen.
 */
export async function attachFiles() {
  const chat = state.currentChat;
  if (!chat) return;
  const files = await window.tavern.dialog.openFile({ multi: true, filters: attachFilters() });
  let staged = 0;
  for (const path of files) {
    if (isDeleted(chat.file)) break;
    try {
      const attachment = await window.tavern.files.importUpload(path);
      if (isDeleted(chat.file)) break;
      addAttachment(chat.file, attachment);
      warnUnreadableAttachment(attachment, chat);
      staged++;
    } catch (err) {
      toast(t('chat.couldNotAttachFile', { msg: err.message }), 'error');
    }
  }
  if (staged) rerender(chat);
}

/**
 * Stage a File object (a pasted image, a dropped file) for `chat`. The page
 * gets such a file's contents, never its path, so it is read here and sent to
 * the Rust side as a data URL. Reports a failure itself; resolves to whether
 * the file was staged. The caller repaints.
 */
export async function stageFileObject(file, chat = state.currentChat) {
  if (!chat || isDeleted(chat.file)) return false;
  let dataURL;
  try {
    dataURL = await new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(reader.result);
      reader.onerror = () => reject(new Error(t('chat.couldNotReadFile')));
      reader.readAsDataURL(file);
    });
  } catch (err) {
    toast(t('chat.couldNotAttach', { name: file.name || 'file', msg: err.message }), 'error');
    return false;
  }
  if (isDeleted(chat.file)) return false;
  try {
    const attachment = await window.tavern.files.saveUpload(file.name || 'pasted.png', dataURL);
    if (isDeleted(chat.file)) return false;
    addAttachment(chat.file, attachment);
    warnUnreadableAttachment(attachment, chat);
    return true;
  } catch (err) {
    toast(t('chat.couldNotAttach', { name: file.name || 'file', msg: err.message }), 'error');
    return false;
  }
}

/** The address an upload is shown from. */
function uploadURL(file) {
  return window.tavern.files.uploadURL(file);
}

/** Save a copy of an upload where the user chooses; the dialog starts in the Downloads folder. */
async function saveAttachmentToDisk(a) {
  try {
    const dest = await window.tavern.files.exportUpload(a.file);
    if (dest) toast(t('chat.savedTo', { dest }), 'ok');
  } catch (err) {
    toast(t('chat.saveFailed', { msg: err.message }), 'error');
  }
}

/** Show an attached image at full size, with a button to save it. */
function openImageViewer(a) {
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

/**
 * The attachments of a message as they are shown above its text: each image
 * as a thumbnail that opens the viewer, with a save button; any other file as
 * a chip with its name. null for a message with none.
 * @param {Message} msg
 * @returns {HTMLElement|null}
 */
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
              // position is set and grow the message under the viewport; the
              // resize observer in renderChat re-anchors unless the user
              // scrolled away.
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
