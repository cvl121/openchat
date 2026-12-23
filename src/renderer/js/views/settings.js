// The Settings page: a list of sections on the left, the chosen one on the
// right. This file is the shell: which sections are on offer, which one is
// shown, and `renderSettings`, which paints the page. What a section shows is
// built by its module in views/settings/, one per section, in the order of the
// list:
//
//   settings/api.js          API: the provider, its key or sign-in, the model, a connection test
//   settings/images.js       Images: the image button's provider, key, model and options
//   settings/general.js      General: language, update check, system prompt, interface mode,
//                            Enter to send
//   settings/appearance.js   Appearance: theme, UI scale, fonts and sizes, text buttons
//   settings/generation.js   Generation: temperature, reply length, reasoning, cost estimates,
//                            chat compression
//   settings/memory.js       Memory: recall's switches, the document library, the index
//   settings/presets.js      Presets: saved sets of generation parameters (Advanced)
//   settings/data.js         Data: where the data folder is; import of another data folder
//   settings/developer.js    Developer: the request log and the command-line agent switches
//                            (Advanced, with developer mode on)
//
// and two modules the sections share:
//
//   settings/context.js           `hooks`: the repaint and what app.js lends, for every section
//   settings/providerControls.js  the key row, the model list items and the agent status line,
//                                 each shown by two sections
//
// Each section module exports one function, `<name>Section()`, which builds
// the section from `state.settings` as it is now and returns it as one
// `<section>` element. Building may start requests to the Rust side (a model
// list, a balance, the index status) whose answers are filled in later, in
// place. `render…` is kept for what repaints: `renderSettings` here, and the
// small in-place repaints inside a section.
//
// The sections import nothing from this file: what they need of it they get
// through `hooks` (settings/context.js), which `initSettings` fills in.
//
// The interface mode (state.js `isAdvanced`) decides how much is shown.
// Regular mode has what most people set. Advanced mode adds the base URL
// override, images from the chat model itself, the developer mode switch,
// presets, the compression prompt, and the rest of the generation parameters
// (sampling, penalties, context size, stop sequences, seed).
//
// A control changes `state.settings` in place and asks for a save (state.js
// says how settings are saved). A change that alters what the page shows
// repaints it with `hooks.renderSettings()`; one that reaches beyond the page
// uses a function app.js lends, also in `hooks`.

import { el, clear } from '../util.js';
import { state, isAdvanced } from '../state.js';
import { t } from '../../../shared/i18n.js';
import { hooks } from './settings/context.js';
import { apiSection } from './settings/api.js';
import { imagesSection } from './settings/images.js';
import { generalSection } from './settings/general.js';
import { appearanceSection } from './settings/appearance.js';
import { generationSection } from './settings/generation.js';
import { memorySection } from './settings/memory.js';
import { presetsSection } from './settings/presets.js';
import { dataSection } from './settings/data.js';
import { developerSection } from './settings/developer.js';

/** The id of the section shown (see SECTIONS). */
let section = 'api';
/**
 * The id of the section the page showed when it was last painted, or null before the first paint.
 * A repaint of the same section keeps its scroll position.
 */
let renderedSection = null;

/**
 * Called once at startup: takes what app.js lends this view (the members of `hooks` that
 * settings/context.js lists as app.js's) and adds the repaint to it. Paints nothing.
 */
export function initSettings(lent) {
  Object.assign(hooks, lent, { renderSettings });
}

/**
 * Choose the section Settings opens on, before navigating to it (the chat's "Open Settings" banner
 * asks for 'api'). `id` is a section id of SECTIONS; one that is not on offer shows 'api'.
 */
export function showSettingsSection(id) {
  section = id;
}

/**
 * The sections on offer right now, in the order of the list: [id, label]. Presets and Developer
 * depend on the mode. Every id has its builder in SECTION_BUILDERS.
 */
const SECTIONS = () => [
  ['api', t('settings.sectionAPI')],
  ['images', t('settings.sectionImages')],
  ['general', t('settings.sectionGeneral')],
  ['appearance', t('settings.sectionAppearance')],
  ['generation', t('settings.sectionGeneration')],
  ['memory', t('settings.sectionMemory')],
  ...(isAdvanced() ? [['presets', t('settings.sectionPresets')]] : []),
  ['data', t('settings.sectionData')],
  ...(isAdvanced() && state.settings.developerMode ? [['developer', t('settings.sectionDeveloper')]] : []),
];

/** Section id → the function that builds the section's content (one `<section>` element). */
const SECTION_BUILDERS = {
  api: apiSection,
  images: imagesSection,
  general: generalSection,
  appearance: appearanceSection,
  generation: generationSection,
  memory: memorySection,
  presets: presetsSection,
  data: dataSection,
  developer: developerSection,
};

/**
 * Paint the Settings page into #main, replacing what is there: the section
 * list and the content of the current section, built from `state.settings` as
 * it is now. Called by app.js to show the view, by the section list, and by
 * the sections' controls (through `hooks.renderSettings`) after a change that
 * alters what the page shows. Everything inside #main is rebuilt, so a
 * control's state that is not in `state` (focus, a half-typed value) is lost;
 * the scroll position within a section is kept.
 */
export function renderSettings() {
  const main = document.getElementById('main');
  // A toggle that re-renders the page (many do) must not throw the reader
  // back to the top of the section they were in
  const prevScroll = renderedSection === section ? (main.querySelector('.settings-content')?.scrollTop ?? 0) : 0;
  clear(main);

  const nav = el('div', { class: 'settings-nav' });
  const sections = SECTIONS();
  if (!sections.some(([id]) => id === section)) section = 'api';
  for (const [id, label] of sections) {
    nav.append(
      el(
        'button',
        {
          class: `nav-btn${section === id ? ' active' : ''}`,
          onclick: () => {
            section = id;
            renderSettings();
          },
        },
        label
      )
    );
  }

  const content = el('div', { class: 'settings-content' });
  content.append(SECTION_BUILDERS[section]());

  main.append(el('div', { class: 'settings-layout' }, nav, content));
  renderedSection = section;
  content.scrollTop = prevScroll;
}
