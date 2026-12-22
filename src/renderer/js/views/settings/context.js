// What every section of the Settings page is lent: a repaint of the page, and
// the functions through which a setting takes effect outside the page.
//
// This is the bottom layer of views/settings/: it imports none of the others.
// The page itself is painted by ../settings.js, which imports every section;
// a section that imported it back would close a cycle. So settings.js puts its
// repaint here at startup, next to what app.js lends the view, and a section
// asks for either through `hooks`. That also keeps the Settings view free of
// any import from the chat view or from app.js.

import { state } from '../../state.js';

/**
 * Lent by the layers above. From settings.js:
 *   renderSettings()          repaint the Settings page (see `renderSettings` there): for a change
 *                             that alters what the page shows
 * From app.js:
 *   applyAppearance()         put the appearance settings into effect
 *   applyLocale()             put the language setting into effect
 *   renderSidebar()           repaint the sidebar (its labels, after a change of language or of the
 *                             text buttons)
 *   reloadPresets()           load the preset list again; resolves when `state.presets` is new
 *   reloadAll()               load settings, presets and conversations again (after a data-folder
 *                             import); resolves when they are loaded
 *   showUpdateBanner(update)  offer the release that "Check now" found
 *
 * Until `initSettings` (settings.js) has run, at startup, each of them does
 * nothing: there is no page yet to repaint. `initSettings` puts the real
 * functions in place, once, before the page is first painted.
 */
export const hooks = {
  renderSettings: () => {},
  applyAppearance: () => {},
  applyLocale: () => {},
  renderSidebar: () => {},
  reloadPresets: async () => {},
  reloadAll: async () => {},
  showUpdateBanner: () => {},
};

/**
 * Repaint the Settings page after an asynchronous step (an import, a preset
 * saved, the stored keys discarded), unless the user has left Settings
 * meanwhile: a long import must not paint this page over whatever view they
 * moved on to.
 */
export function refreshIfVisible() {
  if (state.view === 'settings') hooks.renderSettings();
}
