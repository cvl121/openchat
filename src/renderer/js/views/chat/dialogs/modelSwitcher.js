// The model switcher on the toolbar's model chip: recently used models, and
// the current provider's list.

import { PROVIDERS, apiConfig, chatProviderIds, fetchModels, rememberModelContext, rememberModelPricing, scheduleSettingsSave, state } from '../../../state.js';
import { activateOnEnter, hooks } from '../session.js';
import { clear, el, formatModelPricing, modal, toast } from '../../../util.js';
import { persistChatMetadata } from '../store.js';
import { t } from '../../../../../shared/i18n.js';

/** Quick model switcher on the toolbar model chip. */
export function openModelSwitcher() {
  const s = state.settings;
  const active = apiConfig(state.currentChat?.metadata?.model);
  const content = el('div', {}, el('h2', {}, t('chat.model')));
  const results = el('div', { class: 'search-results' });
  // An agent with no model named runs the one it is set to
  const modelName = (model) => model || t('settings.agentDefaultModel');
  const pick = (provider, model) => {
    s.activeAPI = provider;
    s.models = s.models ?? {};
    s.models[provider] = model;
    // The fetched list knows the model's max context/pricing — keep both
    const picked = provider === active.provider ? available.find((m) => m.id === model) : null;
    if (picked) {
      rememberModelContext(provider, model, picked.context ?? 0);
      if (picked.pricing) rememberModelPricing(provider, model, picked.pricing);
    }
    // Each conversation remembers its model; new conversations use the global
    if (state.currentChat) {
      state.currentChat.metadata.model = { provider, model };
      void persistChatMetadata(state.currentChat);
    }
    scheduleSettingsSave();
    overlay.close();
    if (state.view === 'chat') hooks.renderChat();
    toast(t('chat.switchedTo', { model: modelName(model) }), 'ok');
  };
  const row = (provider, model, sub) =>
    el(
      'div',
      { class: 'list-row', role: 'option', tabindex: 0, onclick: () => pick(provider, model), onkeydown: activateOnEnter(() => pick(provider, model)) },
      el('div', { class: 'list-main' },
        el('div', { class: 'list-title' }, modelName(model)),
        el('div', { class: 'list-sub' }, sub ?? PROVIDERS[provider].label))
    );

  // Only what can answer now: an agent used earlier is no choice while the agents are off
  const usable = chatProviderIds();
  const recents = (s.recentModels ?? []).filter(
    (r) => usable.includes(r.provider) && !(r.provider === active.provider && r.model === active.model)
  );
  const filter = el('input', { type: 'text', placeholder: t('chat.searchModels') });
  let available = [];
  let loadError = null;
  const renderList = () => {
    clear(results);
    const q = filter.value.trim().toLowerCase();
    if (!q && recents.length) {
      results.append(el('div', { class: 'hint', style: { margin: '6px 0' } }, t('chat.recent')));
      for (const r of recents.slice(0, 5)) results.append(row(r.provider, r.model));
    }
    const matches = available.filter((m) => !q || m.id.toLowerCase().includes(q) || (m.name ?? '').toLowerCase().includes(q));
    if (available.length) {
      results.append(el('div', { class: 'hint', style: { margin: '6px 0' } }, t('chat.providerModels', { label: PROVIDERS[active.provider].label })));
      for (const m of matches.slice(0, 30)) {
        const parts = [];
        if (m.name && m.name !== m.id) parts.push(m.name);
        if (m.context) parts.push(t('chat.ctxTokens', { count: m.context.toLocaleString() }));
        const price = formatModelPricing(m.pricing);
        if (price) parts.push(price);
        results.append(row(active.provider, m.id, parts.join(' · ') || undefined));
      }
      if (!matches.length) results.append(el('p', { class: 'hint' }, t('chat.noMatchingModels')));
    } else if (loadError) {
      results.append(el('p', { class: 'hint', style: { color: 'var(--danger)' } }, t('chat.couldNotLoadModels', { msg: loadError })));
    }
  };
  filter.addEventListener('input', renderList);
  // Session-cached (shared with Settings), so the list is there on reopen
  fetchModels(active)
    .then((models) => {
      available = models;
      loadError = null;
      renderList();
    })
    .catch((err) => {
      loadError = err.message;
      renderList();
    });
  content.append(
    el('div', { class: 'form-inline' }, filter),
    results,
    el('div', { class: 'modal-actions' },
      el('button', { class: 'btn', onclick: () => { overlay.close(); hooks.openSettings('api'); } }, t('chat.openAPISettings')))
  );
  const overlay = modal(content, { width: 520 });
  renderList();
  filter.focus();
}

/** Remember the chat model of each send for the quick switcher. */
export function recordRecentModel(config) {
  const s = state.settings;
  const entry = { provider: config.provider, model: config.model };
  const list = (s.recentModels ?? []).filter((r) => !(r.provider === entry.provider && r.model === entry.model));
  list.unshift(entry);
  s.recentModels = list.slice(0, 8);
  scheduleSettingsSave();
}
