// The update banner: shown when the Rust side has found a newer release (its
// daily check announces one with an `updates:available` event, and Settings →
// General has "Check now"). It offers the download, shows its progress, and
// then the restart that installs it; where the app cannot replace itself it
// links to the release page instead.

import { el, clear } from './util.js';
import { icon } from './icons.js';
import { t } from '../../shared/i18n.js';
import { state, scheduleSettingsSave } from './state.js';

// Download progress lives outside the banner: the daily check and Settings →
// "Check now" both re-announce the same release, and rebuilding the banner
// from scratch would drop the progress line or the Restart button of a
// download that is running or already finished.
const updateDownload = { state: 'idle', percent: 0, error: '', onChange: null }; // idle | downloading | ready | failed

async function startUpdateDownload() {
  if (updateDownload.state === 'downloading' || updateDownload.state === 'ready') return;
  updateDownload.state = 'downloading';
  updateDownload.percent = 0;
  updateDownload.onChange?.();
  const offProgress = window.tavern.on('updates:progress', (percent) => {
    updateDownload.percent = percent;
    updateDownload.onChange?.();
  });
  try {
    await window.tavern.updates.download();
    updateDownload.state = 'ready';
  } catch (err) {
    updateDownload.state = 'failed';
    updateDownload.error = err.message;
  } finally {
    offProgress();
  }
  updateDownload.onChange?.();
}

/**
 * The banner shown when a newer release is found on GitHub: download and
 * install it, skip this version, or dismiss the banner. `url` is the release's
 * page, offered where the app cannot update itself.
 */
export async function showUpdateBanner({ version, url }) {
  const busy = () => updateDownload.state === 'downloading' || updateDownload.state === 'ready';
  if (busy() && document.getElementById('update-banner')) return;
  // A development build and a .deb install cannot replace themselves: those
  // get a link to the release page
  const supported = await window.tavern.updates.supported().catch(() => false);
  if (busy() && document.getElementById('update-banner')) return;
  document.getElementById('update-banner')?.remove();
  // A failed download gets a fresh offer with the new banner
  if (updateDownload.state === 'failed') updateDownload.state = 'idle';
  const status = el('span', { id: 'update-banner-status' });
  const actions = el('span', {});
  const viewBtn = () =>
    el('button', { class: 'btn btn-primary', onclick: () => window.tavern.misc.openExternal(url) }, t('updates.viewRelease'));
  let shown = null;
  const sync = () => {
    const { state: phase, percent, error } = updateDownload;
    if (phase === 'downloading') status.textContent = t('updates.downloading', { percent });
    else if (phase === 'ready') status.textContent = t('updates.readyToInstall');
    // Fall back to the release page so a broken feed never strands the user
    else if (phase === 'failed') status.textContent = t('updates.downloadFailed', { msg: error });
    else status.textContent = t('updates.available', { version });
    if (phase === shown) return; // progress ticks only touch the text
    shown = phase;
    clear(actions);
    if (phase === 'ready') {
      actions.append(
        el('button', { class: 'btn btn-primary', onclick: () => window.tavern.updates.install() }, t('updates.restartNow'))
      );
    } else if (phase === 'failed' || (phase === 'idle' && !supported)) {
      actions.append(viewBtn());
    } else if (phase === 'idle') {
      actions.append(el('button', { class: 'btn btn-primary', onclick: startUpdateDownload }, t('updates.downloadInstall')));
    }
  };
  sync();
  updateDownload.onChange = sync;
  const banner = el(
    'div',
    { id: 'update-banner', class: 'update-banner' },
    status,
    actions,
    el('button', {
      class: 'btn',
      onclick: () => {
        state.settings.skippedUpdateVersion = version;
        scheduleSettingsSave();
        if (updateDownload.onChange === sync) updateDownload.onChange = null;
        banner.remove();
      },
    }, t('updates.skipVersion')),
    el('button', {
      class: 'update-banner-close',
      title: t('common.dismiss'),
      'aria-label': t('common.dismiss'),
      onclick: () => {
        banner.remove();
        // If dismissed while downloading, re-show the banner once ready so the
        // finished download isn't stranded without a "Restart now" prompt.
        if (updateDownload.state === 'downloading') {
          updateDownload.onChange = () => {
            if (updateDownload.state === 'ready' && !document.getElementById('update-banner')) {
              updateDownload.onChange = sync;
              document.body.append(banner);
              sync();
            }
          };
        } else if (updateDownload.onChange === sync) {
          updateDownload.onChange = null;
        }
      },
    }, icon('close', 14))
  );
  document.body.append(banner);
}
