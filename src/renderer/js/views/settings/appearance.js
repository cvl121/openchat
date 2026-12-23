// Settings → Appearance: the theme, the UI scale, the font and the font
// sizes of the interface and of the conversation, and text in place of icons
// on the buttons.
//
// Every control changes `state.settings` and has the change shown at once by
// `hooks.applyAppearance` (app.js), which reads the settings and sets the
// page's CSS variables. Relies on ./context.js for it and for the repaint.

import { el } from '../../util.js';
import { state, scheduleSettingsSave, saveSettingsNow } from '../../state.js';
import { sliderRow, checkboxRow, selectRow } from '../../components.js';
import { t } from '../../../../shared/i18n.js';
import { hooks } from './context.js';

/** Build the Appearance section. */
export function appearanceSection() {
  const s = state.settings;
  const style = s.chatStyle;
  const root = el('section', {}, el('h2', {}, t('settings.sectionAppearance')));

  root.append(
    selectRow(t('settings.theme'), {
      options: [
        ['system', t('settings.themeSystem')],
        ['dark', t('settings.themeDark')],
        ['light', t('settings.themeLight')],
      ],
      get: () => s.theme,
      set: (v) => {
        s.theme = v;
        // Saved at once, not after the usual delay: the Rust side sets the
        // window's colour scheme when it saves, and until then matchMedia
        // still reports the previous one (a visible flash on switching back
        // to 'system').
        saveSettingsNow().then(() => hooks.applyAppearance());
        hooks.applyAppearance();
      },
    }),
    sliderRow(t('settings.uiScale'), {
      min: 0.8,
      max: 1.4,
      step: 0.05,
      get: () => s.uiScale ?? 1.0,
      set: (v) => {
        s.uiScale = v;
        scheduleSettingsSave();
        hooks.applyAppearance();
      },
    }),
    sliderRow(t('settings.appFontSize'), {
      min: 11,
      max: 17,
      step: 1,
      get: () => s.appFontSize ?? 13,
      set: (v) => {
        s.appFontSize = v;
        scheduleSettingsSave();
        hooks.applyAppearance();
      },
      hint: t('settings.appFontSizeHint'),
    }),
    sliderRow(t('settings.chatFontSize'), {
      min: 11,
      max: 20,
      step: 1,
      get: () => style.fontSize,
      set: (v) => {
        style.fontSize = v;
        scheduleSettingsSave();
        hooks.applyAppearance();
      },
    }),
    selectRow(t('settings.appFont'), {
      options: [
        ['system', t('settings.fontSystem')],
        ['serif', t('settings.fontSerif')],
        ['rounded', t('settings.fontRounded')],
        ['mono', t('settings.fontMono')],
      ],
      get: () => s.appFontFamily ?? 'system',
      set: (v) => {
        s.appFontFamily = v;
        scheduleSettingsSave();
        hooks.applyAppearance();
      },
    }),
    checkboxRow(t('settings.textButtons'), {
      get: () => !!s.textButtons,
      set: (v) => {
        s.textButtons = v;
        scheduleSettingsSave();
        hooks.applyAppearance();
        hooks.renderSidebar();
        hooks.renderSettings();
      },
      hint: t('settings.textButtonsHint'),
    })
  );

  return root;
}
