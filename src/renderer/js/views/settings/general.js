// Settings → General: the language, the update check and "Check now", the
// assistant's system prompt, the interface mode (Regular or Advanced, see the
// header of ../settings.js), Enter to send, and in Advanced mode the developer
// mode switch, which puts the Developer section on offer.
//
// Relies on ./context.js for the repaint and for what app.js lends: applying
// the language, repainting the sidebar, and the update banner.

import { el } from '../../util.js';
import { toast } from '../../toast.js';
import { state, isAdvanced, scheduleSettingsSave, saveSettingsNow } from '../../state.js';
import { DEFAULT_CHAT_SYSTEM_PROMPT } from '../../prompts.js';
import { checkboxRow, textareaRow, selectRow } from '../../components.js';
import { t, LOCALES, LOCALE_LABELS } from '../../../../shared/i18n.js';
import { hooks } from './context.js';

/** Build the General section. */
export function generalSection() {
  const s = state.settings;
  const root = el('section', {}, el('h2', {}, t('settings.general')));

  root.append(languageRow(s));

  root.append(
    checkboxRow(t('settings.updateCheck'), {
      get: () => s.updateCheck !== false,
      set: (v) => {
        s.updateCheck = v;
        scheduleSettingsSave();
      },
      hint: t('settings.updateCheckHint'),
    })
  );
  root.append(checkNowRow());

  root.append(
    textareaRow(t('settings.assistantPrompt'), {
      get: () => s.chatSystemPrompt,
      set: (v) => {
        s.chatSystemPrompt = v;
        scheduleSettingsSave();
      },
      rows: 3,
      placeholder: DEFAULT_CHAT_SYSTEM_PROMPT,
      hint: t('settings.assistantPromptHint'),
    })
  );

  root.append(
    selectRow(t('settings.userMode'), {
      options: [
        ['regular', t('settings.userModeRegular')],
        ['advanced', t('settings.userModeAdvanced')],
      ],
      get: () => s.uiMode,
      set: (v) => {
        s.uiMode = v;
        scheduleSettingsSave();
        hooks.renderSettings();
        toast(v === 'advanced' ? t('settings.advancedUnlocked') : t('settings.regularMode'), 'ok');
      },
      hint: t('settings.userModeHint'),
    }),
    checkboxRow(t('settings.sendOnEnter'), {
      get: () => s.sendOnEnter,
      set: (v) => {
        s.sendOnEnter = v;
        scheduleSettingsSave();
      },
    })
  );

  if (isAdvanced()) {
    root.append(
      checkboxRow(t('settings.developerMode'), {
        get: () => s.developerMode,
        set: (v) => {
          s.developerMode = v;
          scheduleSettingsSave();
          hooks.renderSettings();
        },
      })
    );
  }
  return root;
}

/**
 * The language picker: the system's language, or one of the app's. A change is saved at once and
 * shown at once: the language is applied, and the sidebar and this page are repainted in it.
 */
function languageRow(s) {
  return selectRow(t('settings.language'), {
    options: [
      ['system', t('settings.languageSystem')],
      ...Object.keys(LOCALES).map((code) => [code, LOCALE_LABELS[code]]),
    ],
    get: () => s.language ?? 'system',
    set: (v) => {
      s.language = v;
      saveSettingsNow();
      hooks.applyLocale();
      hooks.renderSidebar();
      hooks.renderSettings();
    },
  });
}

/**
 * "Check now" and, beside it, the version that is running, then the outcome of the check. A
 * release that is found is also offered in the update banner.
 */
function checkNowRow() {
  const updateBtn = el('button', { class: 'btn' }, t('settings.checkNow'));
  const updateStatus = el('span', { class: 'hint', style: { marginLeft: '10px' } });
  window.tavern.misc
    .appVersion()
    .then((v) => {
      updateStatus.textContent = t('settings.currentVersion', { version: v });
    })
    .catch((err) => toast(err.message, 'error'));
  updateBtn.addEventListener('click', async () => {
    updateBtn.disabled = true;
    updateStatus.textContent = t('settings.checking');
    try {
      const update = await window.tavern.updates.check();
      if (update) {
        updateStatus.textContent = t('settings.versionAvailable', { version: update.version });
        hooks.showUpdateBanner(update);
      } else {
        updateStatus.textContent = t('settings.latestVersion');
      }
    } catch (err) {
      updateStatus.textContent = t('settings.checkFailed', { msg: err.message });
    }
    updateBtn.disabled = false;
  });
  return el('div', { class: 'form-row' },
    el('label', {}, t('settings.updates')),
    el('div', { class: 'form-inline' }, updateBtn, updateStatus)
  );
}
