// Settings → Developer, on offer in Advanced mode with developer mode on: the
// developer log (what devLog.js records of requests, replies and errors while
// developer mode is on), and the switches for command-line agents.
//
// Relies on devLog.js's `devlog-updated` event to follow the log, on
// config.js for the agent table, on ./providerControls.js for the line that
// says where an agent's program was found (the API section shows it too), and
// on ./context.js for the repaint.

import { el, clear } from '../../util.js';
import { toast } from '../../toast.js';
import { state, flushSettingsSave } from '../../state.js';
import { PROVIDERS, chatProviderIds, isCliAgent } from '../../config.js';
import { checkboxRow } from '../../components.js';
import { icon } from '../../icons.js';
import { t } from '../../../../shared/i18n.js';
import { hooks } from './context.js';
import { agentStatusLine } from './providerControls.js';

/**
 * Stops the log of the section built last from following the developer log, or null when no
 * section was built yet. Building the section again calls it, so that only one log listens.
 */
let devlogCleanup = null;

/**
 * Build the Developer section: the newest 200 log entries, kept up to date while the section is on
 * the page, and the agent switches.
 */
export function developerSection() {
  const root = el('section', {}, el('h2', {}, t('settings.developerLog')));
  const log = el('div', { class: 'devlog' });
  const renderLog = () => {
    clear(log);
    if (!state.devLog.length) log.append(el('div', { class: 'log-INFO' }, t('settings.noLogEntries')));
    for (const entry of state.devLog.slice(-200)) {
      log.append(el('div', { class: `log-${entry.type}` }, `[${entry.time.slice(11, 19)}] ${entry.type} ${entry.message}`));
    }
    log.scrollTop = log.scrollHeight;
  };
  renderLog();
  // Self-removing: once the log node has left the DOM (the user navigated
  // away), the next event unhooks the listener instead of rendering offscreen
  const onUpdate = () => {
    if (!log.isConnected) return document.removeEventListener('devlog-updated', onUpdate);
    renderLog();
  };
  devlogCleanup?.();
  document.addEventListener('devlog-updated', onUpdate);
  devlogCleanup = () => document.removeEventListener('devlog-updated', onUpdate);
  root.append(
    log,
    el('div', { style: { marginTop: '10px' } },
      el('button', {
        class: 'btn btn-small',
        onclick: () => {
          state.devLog = [];
          renderLog();
        },
      }, t('settings.clearLog'))
    ),
    ...agentSwitches()
  );
  return root;
}

/**
 * Developer → Command-line agents: the two switches and the programs that
 * were found, as the rows to append. The switches belong to the Rust side: the
 * page asks for a change (`agents.configure`), the Rust side asks the user in
 * a native dialog before switching one on, and what it answers is what the
 * page shows.
 */
function agentSwitches() {
  const s = state.settings;
  const current = () => s.cliAgents ?? { enabled: false, dataAccess: false };
  const change = async (next) => {
    try {
      await flushSettingsSave();
      s.cliAgents = await window.tavern.agents.configure({ ...current(), ...next });
    } catch (err) {
      toast(err.message, 'error');
    }
    // With the agents off, the provider cannot stay on one (the Rust side has already saved that)
    if (!current().enabled && isCliAgent(s.activeAPI)) s.activeAPI = chatProviderIds()[0];
    hooks.renderSettings();
  };
  const rows = [
    el('h3', {}, t('settings.agents')),
    el('p', { class: 'hint', style: { marginBottom: '10px' } }, t('settings.agentsIntro')),
    checkboxRow(t('settings.agentsEnable'), {
      get: () => current().enabled,
      set: (v) => change({ enabled: v }),
      hint: t('settings.agentsEnableHint'),
    }),
  ];
  if (!current().enabled) return rows;
  const list = el('div', { class: 'document-list', style: { marginBottom: '14px' } });
  for (const id of chatProviderIds().filter(isCliAgent)) {
    list.append(
      el('div', { class: 'list-row static' },
        icon('terminal', 16),
        el('div', { class: 'list-main' }, el('div', { class: 'list-title' }, PROVIDERS[id].label), agentStatusLine(id))
      )
    );
  }
  rows.push(
    list,
    checkboxRow(t('settings.agentsData'), {
      get: () => current().dataAccess,
      set: (v) => change({ dataAccess: v }),
      hint: t('settings.agentsDataHint'),
    }),
    el('p', { class: 'hint' }, t('settings.agentsTerms'))
  );
  return rows;
}
