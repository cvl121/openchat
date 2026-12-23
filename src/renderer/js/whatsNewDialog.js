// The What's New dialog: after an update, the release notes of every version
// since the one last seen (the notes themselves are in src/shared/whatsnew.js).
// app.js calls it once at startup.

import { el } from './util.js';
import { modal } from './dialogs.js';
import { t, currentLocale } from '../../shared/i18n.js';
import { compareVersions } from '../../shared/version.js';
import { notesSince } from '../../shared/whatsnew.js';
import { state, scheduleSettingsSave } from './state.js';

/**
 * One-time What's New dialog after an update: shown when the app launches
 * with a version newer than the last one recorded in settings. A new install
 * (no version recorded yet) records the version and shows nothing.
 */
export async function maybeShowWhatsNew() {
  let version = '';
  try {
    version = await window.tavern.misc.appVersion();
  } catch {
    return;
  }
  const s = state.settings;
  if (!version || s.lastSeenVersion === version) return;
  const prev = s.lastSeenVersion;
  s.lastSeenVersion = version;
  scheduleSettingsSave();
  if (!prev || compareVersions(version, prev) <= 0) return;
  const entries = notesSince(prev, version, currentLocale());
  if (!entries.length) return;

  const body = el(
    'div',
    {},
    el('h2', {}, t('whatsnew.title')),
    ...entries.map((entry) =>
      el(
        'div',
        {},
        el(
          'h3',
          { style: { margin: '14px 0 8px', fontSize: '12px', color: 'var(--text-dim)', textTransform: 'uppercase' } },
          t('whatsnew.version', { version: entry.version })
        ),
        el('ul', { style: { margin: '0 0 4px', paddingLeft: '20px', lineHeight: 1.7 } },
          entry.items.map((item) => el('li', {}, item)))
      )
    )
  );
  const overlay = modal(el('div', {}, body), { width: 520 });
  body.append(
    el('div', { class: 'modal-actions' },
      el('button', { class: 'btn btn-primary', onclick: () => overlay.close() }, t('whatsnew.close')))
  );
}
