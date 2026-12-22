// Settings → Data: where the data folder is, and the import of another data
// folder (its conversations, presets and documents are copied into this one;
// the Rust side does the copying and says how much it copied).
//
// Relies on ./context.js for `hooks.reloadAll` (app.js), which loads
// everything again after an import, and for the repaint that follows it.

import { el } from '../../util.js';
import { toast } from '../../toast.js';
import { t } from '../../../../shared/i18n.js';
import { hooks, refreshIfVisible } from './context.js';

/** Build the Data section. The folder's path is filled in once the Rust side has answered. */
export function dataSection() {
  const root = el('section', {}, el('h2', {}, t('settings.data')));
  const dirHint = el('p', { class: 'hint', style: { marginBottom: '16px' } }, t('settings.loadingDataDir'));
  window.tavern.misc
    .dataDir()
    .then((dir) => {
      dirHint.textContent = t('settings.dataDirInfo', { dir });
    })
    .catch((err) => toast(err.message, 'error'));

  root.append(
    dirHint,
    el('h3', {}, t('settings.importDataFolder')),
    el('p', { class: 'hint', style: { marginBottom: '10px' } }, t('settings.importDataHint')),
    el('button', {
      class: 'btn',
      onclick: async () => {
        const dir = await window.tavern.dialog.openDirectory();
        if (!dir) return;
        try {
          const copied = await window.tavern.misc.importDataFolder(dir);
          toast(
            t('settings.dataImported', { chats: copied.chats, presets: copied.presets, documents: copied.documents }) +
              (copied.skipped ? t('settings.dataImportedSkipped', { count: copied.skipped }) : ''),
            'ok'
          );
          await hooks.reloadAll();
          refreshIfVisible();
        } catch (err) {
          toast(err.message, 'error');
        }
      },
    }, t('settings.chooseFolder'))
  );
  return root;
}
