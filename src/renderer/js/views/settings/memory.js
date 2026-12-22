// Settings → Memory: recall, which looks up passages of earlier conversations
// and of the document library for a question and sends them along with it.
// The section has its three switches (recall itself, conversations,
// documents), the document library (add, list, remove), and the index: how
// much it holds, and "Rebuild Index".
//
// Recall is off until the user turns it on here, because what it finds is
// sent to the provider. The index and the library belong to the Rust side
// (`window.tavern.memory`); the page only shows what it answers. The section
// repaints nothing but itself: the document list and the status line are
// brought up to date in place.

import { el, clear } from '../../util.js';
import { toast } from '../../toast.js';
import { confirmDialog } from '../../dialogs.js';
import { state, scheduleSettingsSave } from '../../state.js';
import { checkboxRow, iconBtn } from '../../components.js';
import { icon } from '../../icons.js';
import { t } from '../../../../shared/i18n.js';

/**
 * Build the Memory section. The document list and the status line start
 * empty and are filled in once the Rust side has answered.
 */
export function memorySection() {
  const s = state.settings;
  s.memory ??= { enabled: false, conversations: true, documents: true };
  const memory = s.memory;
  const root = el(
    'section',
    {},
    el('h2', {}, t('settings.memory')),
    el('p', { class: 'hint', style: { marginBottom: '16px' } }, t('settings.memoryIntro'))
  );

  const { statusLine, refreshStatus, catchUp } = indexStatus();
  root.append(...recallSwitches(memory, catchUp));

  const { list, renderDocuments } = documentList(refreshStatus);
  root.append(
    el('h3', {}, t('settings.documents')),
    el('p', { class: 'hint', style: { marginBottom: '10px' } }, t('settings.documentsHint')),
    addDocumentsButton(renderDocuments, refreshStatus),
    list,
    el('h3', {}, t('settings.memoryIndex')),
    statusLine,
    el('p', { class: 'hint', style: { marginBottom: '10px' } }, t('settings.memoryRebuildHint')),
    rebuildIndexButton(catchUp, renderDocuments)
  );

  renderDocuments();
  refreshStatus();
  return root;
}

/**
 * The line that says how much the index holds, or that it is being brought
 * up to date. Returns `{ statusLine, refreshStatus, catchUp }`:
 * `refreshStatus()` asks the Rust side for the numbers and shows them (a
 * failure leaves the line as it is); `catchUp(work)` shows "indexing", runs
 * `work` (a call that brings the index up to date and resolves to its
 * status), and shows the new numbers.
 */
function indexStatus() {
  const statusLine = el('p', { class: 'hint', style: { marginBottom: '10px' } }, '');
  const showStatus = (status) => {
    statusLine.textContent = status.indexing
      ? t('settings.memoryIndexing')
      : t('settings.memoryStatus', {
          conversations: status.conversations.toLocaleString(),
          documents: status.documents.toLocaleString(),
          passages: status.passages.toLocaleString(),
        });
  };
  const refreshStatus = () => window.tavern.memory.status().then(showStatus).catch(() => {});
  // Bring the index up to date, showing progress and then the new numbers.
  // Resolves to true on success, false on error.
  const catchUp = (work) => {
    statusLine.textContent = t('settings.memoryIndexing');
    return work()
      .then((status) => {
        showStatus(status);
        return true;
      })
      .catch((err) => {
        toast(err.message, 'error');
        refreshStatus();
        return false;
      });
  };
  return { statusLine, refreshStatus, catchUp };
}

/**
 * The three switches: recall itself, and whether it looks in the conversations and in the
 * documents. Turning recall on starts bringing the index up to date (`catchUp`, from
 * `indexStatus`).
 */
function recallSwitches(memory, catchUp) {
  const save = () => scheduleSettingsSave();
  return [
    checkboxRow(t('settings.memoryEnable'), {
      get: () => memory.enabled,
      set: (v) => {
        memory.enabled = v;
        save();
        // The first time on, this reads every conversation: start now
        // rather than on the first message
        if (v) catchUp(() => window.tavern.memory.sync());
      },
      hint: t('settings.memoryEnableHint'),
    }),
    checkboxRow(t('settings.memoryConversations'), {
      get: () => memory.conversations,
      set: (v) => {
        memory.conversations = v;
        save();
      },
    }),
    checkboxRow(t('settings.memoryDocuments'), {
      get: () => memory.documents,
      set: (v) => {
        memory.documents = v;
        save();
      },
    }),
  ];
}

/**
 * The document library as a list: file name, size, number of passages, and a button that removes
 * the document after a confirmation. Returns `{ list, renderDocuments }`: `renderDocuments()`
 * asks the Rust side for the documents and repaints the list. `refreshStatus` (from `indexStatus`)
 * is called after a removal, which changes the numbers.
 */
function documentList(refreshStatus) {
  const list = el('div', { class: 'document-list' });
  const renderDocuments = async () => {
    let documents = [];
    try {
      documents = await window.tavern.memory.listDocuments();
    } catch (err) {
      toast(err.message, 'error');
    }
    clear(list);
    if (!documents.length) list.append(el('p', { class: 'hint' }, t('settings.noDocuments')));
    for (const doc of documents) {
      list.append(
        el('div', { class: 'list-row static' },
          icon('file'),
          el('div', { class: 'list-main' },
            el('div', { class: 'list-title' }, doc.file),
            el('div', { class: 'list-sub' },
              `${Math.max(1, Math.round(doc.size / 1024)).toLocaleString()} KB · ${t('settings.documentPassages', { count: doc.passages.toLocaleString() })}`)
          ),
          iconBtn({
            class: 'btn-icon',
            title: t('settings.removeDocument'),
            'aria-label': t('settings.removeDocument'),
            label: t('label.delete'),
            onclick: async () => {
              const ok = await confirmDialog(t('settings.removeDocumentConfirm', { name: doc.file }), { confirmLabel: t('settings.removeDocument') });
              if (!ok) return;
              try {
                await window.tavern.memory.removeDocument(doc.file);
              } catch (err) {
                toast(t('common.deleteFailed', { msg: err.message }), 'error');
              }
              renderDocuments();
              refreshStatus();
            },
          }, icon('trash'))
        )
      );
    }
  };
  return { list, renderDocuments };
}

/**
 * "Add documents": the user picks files of the types the Rust side can read, and the Rust side
 * adds them to the library and to the index. A file it refuses is named in a toast. The list and
 * the status line are brought up to date afterwards.
 */
function addDocumentsButton(renderDocuments, refreshStatus) {
  return el('button', {
    class: 'btn',
    style: { marginBottom: '10px' },
    onclick: async () => {
      try {
        const extensions = await window.tavern.memory.documentExtensions();
        const files = await window.tavern.dialog.openFile({ multi: true, filters: [{ name: t('settings.documents'), extensions }] });
        if (!files.length) return;
        const { added, failed } = await window.tavern.memory.addDocuments(files);
        // A refusal says which file and why; it outranks the count
        if (failed.length) toast(failed.join('\n'), 'error');
        else toast(t('settings.documentsAdded', { count: added.length }), 'ok');
      } catch (err) {
        toast(err.message, 'error');
      }
      renderDocuments();
      refreshStatus();
    },
  }, t('settings.addDocuments'));
}

/**
 * "Rebuild Index": builds the index again from the conversations and the documents, with the
 * button disabled meanwhile, then repaints the document list (its passage counts may have changed).
 */
function rebuildIndexButton(catchUp, renderDocuments) {
  return el('button', {
    class: 'btn',
    onclick: async (e) => {
      const btn = e.currentTarget;
      btn.disabled = true;
      try {
        const ok = await catchUp(() => window.tavern.memory.rebuild());
        if (ok) toast(t('settings.memoryRebuilt'), 'ok');
        renderDocuments();
      } finally {
        btn.disabled = false;
      }
    },
  }, t('settings.memoryRebuild'));
}
