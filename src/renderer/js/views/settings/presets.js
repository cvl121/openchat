// Settings → Presets, on offer in Advanced mode: saved sets of generation
// parameters. The parameters in use (`state.settings.generationParams`) are
// saved under a name, a preset file is imported, and each preset in the list
// (`state.presets`) is loaded into the settings, exported, or deleted. The
// preset named 'Default' is built in (the Rust side lists it first; it is not
// a file) and cannot be deleted.
//
// The presets are files the Rust side keeps (`window.tavern.presets`). After
// one is saved, imported or deleted the list is loaded again through
// `hooks.reloadPresets` (app.js). Relies on ./context.js for that and for the
// repaint. The Generation section (./generation.js) has the picker for the
// preset in use.

import { el } from '../../util.js';
import { toast } from '../../toast.js';
import { confirmDialog } from '../../dialogs.js';
import { state, scheduleSettingsSave } from '../../state.js';
import { iconBtn } from '../../components.js';
import { icon } from '../../icons.js';
import { t } from '../../../../shared/i18n.js';
import { hooks, refreshIfVisible } from './context.js';

/** Build the Presets section: the controls that add a preset, then one row for every preset. */
export function presetsSection() {
  const s = state.settings;
  const root = el('section', {}, el('h2', {}, t('settings.generationPresets')));
  root.append(el('p', { class: 'hint', style: { marginBottom: '14px' } }, t('settings.presetsHint')));

  root.append(addPresetControls(s));

  for (const preset of state.presets) root.append(presetRow(s, preset));
  return root;
}

/**
 * A name field with "Save preset", which saves the parameters in use under that name and makes it
 * the preset in use, and "Import", which adds a preset from a JSON file the user picks.
 */
function addPresetControls(s) {
  const nameInput = el('input', { type: 'text', placeholder: t('settings.presetName'), 'aria-label': t('settings.presetName'), style: { maxWidth: '240px' } });
  return el('div', { class: 'form-inline', style: { marginBottom: '16px' } },
    nameInput,
    el('button', {
      class: 'btn btn-primary',
      onclick: async () => {
        const name = nameInput.value.trim();
        if (!name) return toast(t('settings.enterPresetName'), 'error');
        try {
          await window.tavern.presets.save({ name, generationParams: { ...s.generationParams } });
          s.activePresetName = name;
          scheduleSettingsSave();
          await hooks.reloadPresets();
          refreshIfVisible();
          toast(t('settings.presetSaved', { name }), 'ok');
        } catch (err) {
          toast(err.message, 'error');
        }
      },
    }, t('settings.savePreset')),
    el('button', {
      class: 'btn',
      onclick: async () => {
        const files = await window.tavern.dialog.openFile({ filters: [{ name: t('settings.filterPresetJSON'), extensions: ['json'] }] });
        if (!files[0]) return;
        try {
          const preset = await window.tavern.presets.import(files[0]);
          await hooks.reloadPresets();
          refreshIfVisible();
          toast(t('settings.presetImported', { name: preset.name }), 'ok');
        } catch (err) {
          toast(err.message, 'error');
        }
      },
    }, t('common.import'))
  );
}

/**
 * One preset in the list: its name (marked when it is the one in use), three of its parameters,
 * and its buttons: "Load" copies its parameters into the settings, then export and, except for
 * 'Default', delete.
 */
function presetRow(s, preset) {
  const isActive = s.activePresetName === preset.name;
  return el('div', { class: 'list-row' },
    el('div', { class: 'list-main' },
      el('div', { class: 'list-title' }, preset.name, isActive ? el('span', { class: 'mode-badge', style: { marginLeft: '8px' } }, t('settings.presetActive')) : null),
      el('div', { class: 'list-sub' },
        t('settings.presetSub', {
          temp: preset.generationParams.temperature,
          topP: preset.generationParams.top_p,
          tokens: preset.generationParams.max_tokens,
        }))
    ),
    el('button', {
      class: 'btn btn-small',
      onclick: () => {
        s.activePresetName = preset.name;
        s.generationParams = { ...preset.generationParams };
        scheduleSettingsSave();
        hooks.renderSettings();
        toast(t('settings.presetLoaded', { name: preset.name }), 'ok');
      },
    }, t('settings.load')),
    iconBtn({
      class: 'btn-icon',
      title: t('common.export'),
      'aria-label': t('settings.exportPresetAria', { name: preset.name }),
      label: t('label.export'),
      onclick: async () => {
        try {
          const saved = await window.tavern.presets.export(preset.name);
          if (saved) toast(t('settings.presetExported'), 'ok');
        } catch (err) {
          toast(t('common.exportFailed', { msg: err.message }), 'error');
        }
      },
    }, icon('export')),
    preset.name !== 'Default'
      ? iconBtn({
          class: 'btn-icon',
          title: t('common.delete'),
          'aria-label': t('settings.deletePresetAria', { name: preset.name }),
          label: t('label.delete'),
          onclick: async () => {
            const ok = await confirmDialog(t('settings.deletePresetConfirm', { name: preset.name }));
            if (!ok) return;
            try {
              await window.tavern.presets.delete(preset.name);
              await hooks.reloadPresets();
            } catch (err) {
              toast(t('common.deleteFailed', { msg: err.message }), 'error');
              return;
            }
            // A preset that no longer exists can't stay the active one
            // (the Generation picker would have no option to show for
            // it). The parameters in use are left as they are.
            if (state.settings.activePresetName === preset.name) {
              state.settings.activePresetName = 'Default';
              scheduleSettingsSave();
            }
            refreshIfVisible();
          },
        }, icon('trash'))
      : null
  );
}
