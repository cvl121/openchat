// In-app updater built on electron-updater, fed by the same GitHub Releases
// the discovery check in updates.js reads. Discovery stays on the lightweight
// API probe (testable, respects the skipped version); this module only takes
// over once the user opts in from the banner: download with progress, then
// quit-and-install.
//
// Not supported when running unpackaged (npm start) or from a package format
// the updater can't replace (the Linux .deb) — the UI falls back to linking
// the release page.
import { app } from 'electron';
import { t } from '../shared/i18n.js';
import { flushChatWrites, QUIT_FLUSH_MS } from './storage.js';

// electron-updater pulls in well over a hundred modules. It is loaded when the
// user first asks for an update, not on every launch before the window opens.
let updaterLoading = null;
function updater() {
  updaterLoading ??= import('electron-updater').then((mod) => {
    const { autoUpdater } = mod.default ?? mod;
    autoUpdater.autoDownload = false;
    // If the user downloads but dismisses the restart prompt, still apply the
    // update on their next normal quit instead of silently dropping it.
    autoUpdater.autoInstallOnAppQuit = true;
    return autoUpdater;
  });
  return updaterLoading;
}

export function isSupported() {
  if (!app.isPackaged) return false;
  // AppImage relaunches itself via this env var; a .deb install has no
  // updater-writable artifact.
  if (process.platform === 'linux') return !!process.env.APPIMAGE;
  return true;
}

/**
 * Download the latest release's installer. Resolves when the update is fully
 * downloaded and verified; installUpdate() then applies it. onProgress
 * receives whole percentages as bytes arrive.
 */
export async function downloadUpdate(onProgress) {
  const autoUpdater = await updater();
  const listener = (p) => onProgress?.(Math.round(p.percent));
  autoUpdater.on('download-progress', listener);
  try {
    // electron-updater needs its own feed check before it can download
    const result = await autoUpdater.checkForUpdates();
    if (!result || result.isUpdateAvailable === false) {
      throw new Error(t('errors.noUpdatePending'));
    }
    await autoUpdater.downloadUpdate(result.cancellationToken);
  } finally {
    autoUpdater.removeListener('download-progress', listener);
  }
}

export async function installUpdate() {
  // quitAndInstall tears the process down; let queued chat writes land
  // first (bounded, so a stuck write can't block the update)
  await flushChatWrites(QUIT_FLUSH_MS);
  (await updater()).quitAndInstall();
}
