// Settings → Images: the image button of the chat. Whether it is there at
// all, which provider draws for it (the chat provider, or another one), the
// key of a provider that only makes images, the image model, and for NovelAI
// its balance and its options for each image. In Advanced mode, with a chat
// provider whose models can answer with images, also the switch that asks the
// chat model itself for images on every turn.
//
// Relies on config.js for the provider table and the model lists, on
// src/shared/providers.js for NovelAI's sizes, samplers, ranges and defaults,
// on ./providerControls.js for the key row (the API section shows it too),
// and on ./context.js for the repaint.

import { el, debounce } from '../../util.js';
import { state, isAdvanced, scheduleSettingsSave } from '../../state.js';
import { PROVIDERS, imageProviderIds, fetchModels } from '../../config.js';
import { sliderRow, checkboxRow, textareaRow, selectRow, combobox, fieldId } from '../../components.js';
import { t } from '../../../../shared/i18n.js';
import { NOVELAI_SIZES, NOVELAI_SAMPLERS, NOVELAI_DEFAULTS, NOVELAI_STEPS, NOVELAI_SCALE } from '../../../../shared/providers.js';
import { hooks } from './context.js';
import { apiKeyRow, comboItems } from './providerControls.js';

/**
 * Build the Images section: the switch, and with it on, everything that sets the image button up
 * (`appendImageSetup`).
 */
export function imagesSection() {
  const s = state.settings;
  const root = el('section', {}, el('h2', {}, t('settings.imageGeneration')));
  root.append(
    checkboxRow(t('settings.enableImageGen'), {
      get: () => !!s.imageGen?.enabled,
      set: (v) => {
        s.imageGen.enabled = v;
        scheduleSettingsSave();
        hooks.renderSettings();
      },
      hint: t('settings.enableImageGenHint'),
    })
  );
  if (s.imageGen?.enabled) appendImageSetup(root, s);

  // Advanced: ask the chat model itself for images on every normal turn
  if (isAdvanced() && (s.activeAPI === 'openrouter' || s.activeAPI === 'gemini')) {
    root.append(
      el('h3', {}, t('settings.chatModelImagesTitle')),
      checkboxRow(t('settings.chatModelImages'), {
        get: () => !!s.requestImageOutput,
        set: (v) => {
          s.requestImageOutput = v;
          scheduleSettingsSave();
        },
        hint: t('settings.chatModelImagesHint'),
      })
    );
  }
  return root;
}

/**
 * Append to `root` what sets the image button up: provider, key (image-only
 * providers), model, balance, and provider options. It appends instead of
 * returning the rows because it stops after the warning when the chat
 * provider cannot draw, and because the key row needs the rows after it: a
 * key typed there reloads the model list and the balance in place.
 */
function appendImageSetup(root, s) {
  const imageProvider = s.imageGen.provider || s.activeAPI;
  const info = PROVIDERS[imageProvider];
  root.append(imageProviderRow(s, imageProvider, info));
  // "Same as chat" only works when the chat provider can draw. With one
  // that can't, the image button would send the prompt to a text model and
  // get prose back — and nothing below (its model list) would apply.
  if (!s.imageGen.provider && !info.imageGen) {
    root.append(
      el('div', { class: 'form-row' },
        el('div', { class: 'hint', role: 'alert', style: { color: 'var(--danger)' } },
          t('settings.chatProviderNoImages', { label: info.label })))
    );
    return;
  }
  let keySettled = () => {}; // assigned once the model picker exists below
  if (info.imageOnly) root.append(apiKeyRow(s, imageProvider, () => keySettled()));

  const imageConfig = () => ({
    provider: imageProvider,
    apiKey: s.apiKeys[imageProvider] ?? '',
    baseURL: s.baseURLs?.[imageProvider] ?? '',
  });
  const picker = imageModelRow(s, imageProvider, info, imageConfig, root);
  root.append(picker.row);

  // NovelAI bills images in Anlas; showing the balance here also proves the key works
  let refreshBalance = () => {};
  if (imageProvider === 'novelai') {
    const balance = anlasBalanceRow(s, imageConfig, root);
    refreshBalance = balance.refresh;
    root.append(balance.row);
    root.append(novelaiOptions(s));
  }
  keySettled = debounce(() => {
    if (!root.isConnected) return;
    picker.reload();
    refreshBalance();
  }, 600);
}

/**
 * The provider picker of the image button: "same as chat" or one of the providers that can draw.
 * `imageProvider` is the provider in effect and `info` its table entry. Choosing another one
 * empties the model and repaints the page.
 */
function imageProviderRow(s, imageProvider, info) {
  return selectRow(t('settings.imageProvider'), {
    options: [
      ['', t('settings.sameAsChat', { label: PROVIDERS[s.activeAPI].label })],
      ...imageProviderIds().map((id) => [id, PROVIDERS[id].label]),
    ],
    get: () => s.imageGen.provider ?? '',
    set: (v) => {
      s.imageGen.provider = v;
      // Model ids don't carry across providers; an empty box means the
      // new provider's default and the list below fills with its models
      s.imageGen.model = '';
      scheduleSettingsSave();
      hooks.renderSettings();
    },
    // Image-only providers get their own key row right below instead
    hint: info.requiresKey && !info.imageOnly && !s.apiKeys[imageProvider]
      ? t('settings.noKeyForProvider', { label: info.label })
      : undefined,
  });
}

/**
 * The image model picker: a combobox filled with the provider's models that
 * can draw (all of them, when the provider does not say which can), and under
 * it a hint that turns into a warning when the id typed is none of those.
 *
 * Returns `{ row, reload }`; `reload()` loads the list again, for a key that
 * has changed. `imageConfig()` gives the request config of the image
 * provider. `root` is the section the row goes into: an answer that arrives
 * after the section has left the page is dropped.
 */
function imageModelRow(s, imageProvider, info, imageConfig, root) {
  const hint = el('div', { class: 'hint' }, t('settings.imageModelHint'));
  // A typo here (e.g. "gemini-3.1-image" instead of "google/gemini-3.1-flash-image")
  // only surfaces as a provider error mid-chat — warn right where it can be fixed.
  let imageModelIds = null; // known image-capable IDs once the provider list loads
  let baseHint = hint.textContent;
  const refreshHint = () => {
    const value = (s.imageGen.model ?? '').trim();
    const unknown = !!imageModelIds?.length && !!value && !imageModelIds.includes(value);
    hint.textContent = unknown ? t('settings.imageModelWarn', { value, label: info.label, example: imageModelIds[0] }) : baseHint;
    // A warning is told apart by its colour, as every other warning here is
    hint.style.color = unknown ? 'var(--danger)' : '';
  };
  const modelCombo = combobox({
    value: s.imageGen.model ?? '',
    // An image-only provider's default model is the one an empty box means
    placeholder: t('settings.modelExample', { model: info.imageOnly ? info.defaultModel : 'google/gemini-3.1-flash-image' }),
    emptyText: t('chat.noMatchingModels'),
    onChange: (v) => {
      s.imageGen.model = v.trim();
      scheduleSettingsSave();
      refreshHint();
    },
  });
  let imageLoadSeq = 0; // a sequence token (see views/chat/session.js): only the newest load fills the list
  const loadImageModels = () => {
    const seq = ++imageLoadSeq;
    if (info.requiresKey && !s.apiKeys[imageProvider]) {
      modelCombo.setItems([]);
      return;
    }
    fetchModels(imageConfig())
      .then((models) => {
        if (seq !== imageLoadSeq || !root.isConnected) return;
        const imageModels = models.filter((m) => m.imageOutput);
        modelCombo.setItems(comboItems(imageModels.length ? imageModels : models));
        imageModelIds = imageModels.map((m) => m.id);
        baseHint = imageModels.length
          ? t('settings.imageModelsAvailable', { count: imageModels.length })
          : t('settings.imageModelsUnflagged');
        refreshHint();
      })
      .catch(() => {});
  };
  loadImageModels();
  modelCombo.input.id = fieldId();
  const row = el('div', { class: 'form-row' }, el('label', { for: modelCombo.input.id }, t('settings.imageModel')), modelCombo.root, hint);
  return { row, reload: loadImageModels };
}

/**
 * The NovelAI account's balance in Anlas, empty while there is no key.
 * Returns `{ row, refresh }`; `refresh()` asks again, for a key that has
 * changed. `imageConfig` and `root` are as for `imageModelRow`.
 */
function anlasBalanceRow(s, imageConfig, root) {
  const balance = el('span', { class: 'hint' });
  let balanceSeq = 0; // a sequence token (see views/chat/session.js): only the newest answer is shown
  const refresh = () => {
    const seq = ++balanceSeq;
    balance.style.color = '';
    if (!s.apiKeys.novelai) {
      balance.textContent = '';
      return;
    }
    balance.textContent = t('settings.checkingBalance');
    window.tavern.llm
      .credits(imageConfig())
      .then((c) => {
        if (seq !== balanceSeq || !root.isConnected) return;
        if (!c) return;
        balance.textContent = t('settings.anlasBalance', { anlas: c.remaining.toLocaleString() });
        if (c.remaining < 20) balance.style.color = 'var(--danger)';
      })
      .catch((err) => {
        if (seq !== balanceSeq || !root.isConnected) return;
        balance.textContent = t('settings.balanceFailed', { msg: err.message });
        balance.style.color = 'var(--danger)';
      });
  };
  refresh();
  const row = el('div', { class: 'form-row' }, el('label', {}, t('settings.accountBalance')), balance);
  return { row, refresh };
}

/**
 * NovelAI's per-image knobs: canvas size, steps, guidance, sampler, undesired content, and a reset
 * to the defaults. They are kept in `s.imageGen.novelai`, created here with the defaults when it
 * is not there yet.
 */
function novelaiOptions(s) {
  const o = (s.imageGen.novelai ??= { ...NOVELAI_DEFAULTS });
  const set = (key) => (v) => {
    o[key] = v;
    scheduleSettingsSave();
  };
  return el(
    'div',
    {},
    el('h3', {}, t('settings.novelaiOptions')),
    selectRow(t('settings.imageSize'), {
      options: Object.entries(NOVELAI_SIZES).map(([id, { width, height }]) => [id, `${t(`settings.size.${id}`)} · ${width}×${height}`]),
      get: () => o.size ?? NOVELAI_DEFAULTS.size,
      set: set('size'),
      hint: t('settings.imageSizeHint'),
    }),
    sliderRow(t('settings.imageSteps'), {
      min: NOVELAI_STEPS.min,
      max: NOVELAI_STEPS.max,
      step: 1,
      get: () => o.steps ?? NOVELAI_DEFAULTS.steps,
      set: set('steps'),
      hint: t('settings.imageStepsHint'),
    }),
    sliderRow(t('settings.imageGuidance'), {
      min: NOVELAI_SCALE.min,
      max: NOVELAI_SCALE.max,
      step: 0.1,
      get: () => o.scale ?? NOVELAI_DEFAULTS.scale,
      set: set('scale'),
      hint: t('settings.imageGuidanceHint'),
    }),
    selectRow(t('settings.imageSampler'), {
      options: Object.entries(NOVELAI_SAMPLERS),
      get: () => o.sampler ?? NOVELAI_DEFAULTS.sampler,
      set: set('sampler'),
    }),
    checkboxRow(t('settings.imageUcPreset'), {
      get: () => o.ucPreset !== false,
      set: set('ucPreset'),
      hint: t('settings.imageUcPresetHint'),
    }),
    textareaRow(t('settings.imageNegativePrompt'), {
      get: () => o.negativePrompt ?? '',
      set: set('negativePrompt'),
      rows: 2,
      placeholder: t('settings.imageNegativePlaceholder'),
      hint: t('settings.imageNegativeHint'),
    }),
    el('button', {
      class: 'btn',
      onclick: () => {
        Object.assign(o, NOVELAI_DEFAULTS);
        scheduleSettingsSave();
        hooks.renderSettings();
      },
    }, t('settings.resetDefaults'))
  );
}
