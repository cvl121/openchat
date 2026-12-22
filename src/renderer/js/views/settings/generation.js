// Settings → Generation: the parameters a reply is generated with
// (`state.settings.generationParams`, whose keys are the names the request
// uses), whether thinking and cost estimates are shown, and chat compression.
// Regular mode has temperature, reply length, streaming and reasoning effort;
// Advanced mode adds the preset picker, the compression prompt, sampling, the
// penalties, the context size, stop sequences and the seed.
//
// Relies on config.js for the request config and for what is known of the
// model's context size, on prompts.js for the default compression prompt, and
// on ./context.js for the repaint. Presets are saved and managed in
// ./presets.js; here one is only picked.

import { el } from '../../util.js';
import { state, isAdvanced, scheduleSettingsSave } from '../../state.js';
import { apiConfig, knownModelContext } from '../../config.js';
import { DEFAULT_COMPRESSION_PROMPT } from '../../prompts.js';
import { sliderRow, checkboxRow, textRow, textareaRow, selectRow } from '../../components.js';
import { t } from '../../../../shared/i18n.js';
import { hooks } from './context.js';

/**
 * Build the Generation section. Its rows read and write the `generationParams` object that is in
 * the settings when the section is built; picking a preset puts another object there, which is why
 * that repaints the page.
 */
export function generationSection() {
  const s = state.settings;
  const p = s.generationParams;
  const root = el('section', {}, el('h2', {}, t('settings.sectionGeneration')));

  if (isAdvanced() && state.presets.length) root.append(activePresetRow(s));

  root.append(...basicRows(s, p), ...compressionRows(s));

  if (!isAdvanced()) {
    root.append(el('p', { class: 'hint' }, t('settings.advancedTeaser')));
    return root;
  }

  root.append(...advancedRows(p));
  return root;
}

/**
 * Makes the `set` of a row for one generation parameter: `setterFor(p)('top_p')` is a function
 * that stores its argument as `p.top_p` and asks for a save.
 */
const setterFor = (p) => (key) => (v) => {
  p[key] = v;
  scheduleSettingsSave();
};

/**
 * Advanced: the preset in use. Picking one copies its parameters into the settings and repaints
 * the page.
 */
function activePresetRow(s) {
  return selectRow(t('settings.activePreset'), {
    options: state.presets.map((preset) => [preset.name, preset.name]),
    get: () => s.activePresetName ?? 'Default',
    set: (v) => {
      const preset = state.presets.find((x) => x.name === v);
      if (preset) {
        s.activePresetName = v;
        s.generationParams = { ...preset.generationParams };
        scheduleSettingsSave();
        hooks.renderSettings();
      }
    },
    hint: t('settings.activePresetHint'),
  });
}

/**
 * The rows of both modes: temperature, reply length, streaming, reasoning effort, and whether
 * thinking and cost estimates are shown.
 */
function basicRows(s, p) {
  const set = setterFor(p);
  return [
    sliderRow(t('settings.temperature'), { min: 0, max: 2, step: 0.05, get: () => p.temperature, set: set('temperature'),
      hint: t('settings.temperatureHint') }),
    // softMax: models with larger output limits take a typed value above the slider
    sliderRow(t('settings.maxTokens'), { min: 64, max: 32768, step: 64, softMax: true, get: () => p.max_tokens, set: set('max_tokens'),
      hint: t('settings.maxTokensHint') }),
    checkboxRow(t('settings.streamResponses'), { get: () => p.stream_response, set: set('stream_response') }),
    selectRow(t('settings.reasoningEffort'), {
      options: [
        ['auto', t('settings.reasoningAuto')],
        ['none', t('settings.reasoningNone')],
        ['low', t('settings.reasoningLow')],
        ['medium', t('settings.reasoningMedium')],
        ['high', t('settings.reasoningHigh')],
      ],
      get: () => p.reasoning_effort ?? 'auto',
      set: set('reasoning_effort'),
      hint: t('settings.reasoningEffortHint'),
    }),
    checkboxRow(t('settings.showThinking'), {
      get: () => s.showThinking ?? true,
      set: (v) => {
        s.showThinking = v;
        scheduleSettingsSave();
      },
      hint: t('settings.showThinkingHint'),
    }),
    checkboxRow(t('settings.costEstimates'), {
      get: () => s.showCostEstimates ?? true,
      set: (v) => {
        s.showCostEstimates = v;
        scheduleSettingsSave();
      },
      hint: t('settings.costEstimatesHint'),
    }),
  ];
}

/**
 * Chat compression, which keeps long conversations from resending everything: the switch, and
 * with it on, after how many messages, and in Advanced mode the prompt that asks for the summary.
 */
function compressionRows(s) {
  const comp = s.chatCompression;
  const rows = [
    el('h3', {}, t('settings.chatCompression')),
    checkboxRow(t('settings.compressChats'), {
      get: () => !!comp.enabled,
      set: (v) => {
        comp.enabled = v;
        scheduleSettingsSave();
        hooks.renderSettings();
      },
      hint: t('settings.compressChatsHint'),
    }),
  ];
  if (comp.enabled) {
    rows.push(
      sliderRow(t('settings.compressAfter'), {
        min: 20, max: 200, step: 10,
        get: () => comp.afterMessages ?? 60,
        set: (v) => {
          comp.afterMessages = v;
          scheduleSettingsSave();
        },
        hint: t('settings.compressAfterHint'),
      })
    );
    if (isAdvanced()) {
      rows.push(
        textareaRow(t('settings.compressionPrompt'), {
          get: () => comp.prompt ?? '',
          set: (v) => {
            comp.prompt = v;
            scheduleSettingsSave();
          },
          rows: 3,
          placeholder: DEFAULT_COMPRESSION_PROMPT,
          hint: t('settings.compressionPromptHint'),
        })
      );
    }
  }
  return rows;
}

/**
 * The rows of Advanced mode: sampling, the penalties against repetition, the context size, stop
 * sequences and the seed.
 */
function advancedRows(p) {
  const set = setterFor(p);
  return [
    el('h3', {}, t('settings.sampling')),
    sliderRow(t('settings.topP'), { min: 0, max: 1, step: 0.01, get: () => p.top_p, set: set('top_p') }),
    sliderRow(t('settings.topK'), { min: 0, max: 200, step: 1, get: () => p.top_k, set: set('top_k') }),
    sliderRow(t('settings.minP'), { min: 0, max: 1, step: 0.01, get: () => p.min_p, set: set('min_p') }),
    sliderRow(t('settings.topA'), { min: 0, max: 1, step: 0.01, get: () => p.top_a, set: set('top_a') }),
    el('h3', {}, t('settings.repetitionControl')),
    sliderRow(t('settings.freqPenalty'), { min: -2, max: 2, step: 0.05, get: () => p.frequency_penalty, set: set('frequency_penalty') }),
    sliderRow(t('settings.presPenalty'), { min: -2, max: 2, step: 0.05, get: () => p.presence_penalty, set: set('presence_penalty') }),
    sliderRow(t('settings.repPenalty'), { min: 0.5, max: 2, step: 0.01, get: () => p.repetition_penalty, set: set('repetition_penalty'),
      hint: t('settings.repPenaltyHint') }),
    el('h3', {}, t('settings.context')),
    checkboxRow(t('settings.autoContext'), {
      get: () => p.context_size_auto ?? true,
      set: (v) => {
        p.context_size_auto = v;
        scheduleSettingsSave();
        hooks.renderSettings();
      },
      hint: contextAutoHint(),
    }),
    sliderRow(t('settings.contextSize'), {
      min: 0, max: 1048576, step: 1024, softMax: true,
      get: () => p.context_size, set: set('context_size'),
      hint: (p.context_size_auto ?? true) ? t('settings.contextSizeHintAuto') : t('settings.contextSizeHint'),
    }),
    textRow(t('settings.stopSequences'), {
      get: () => (p.stop_sequences ?? []).join(', '),
      set: (v) => {
        p.stop_sequences = v.split(',').map((x) => x.trim()).filter(Boolean);
        scheduleSettingsSave();
      },
    }),
    textRow(t('settings.seed'), {
      get: () => String(p.seed ?? -1),
      set: (v) => {
        const n = parseInt(v, 10);
        p.seed = Number.isFinite(n) ? n : -1;
        scheduleSettingsSave();
      },
    }),
  ];
}

/** Live hint for the auto-context toggle: what auto resolves to right now. */
function contextAutoHint() {
  const base = t('settings.autoContextBase');
  const config = apiConfig();
  const known = knownModelContext(config.provider, config.model);
  if (known > 0) return t('settings.autoContextKnown', { base, model: config.model, tokens: known.toLocaleString() });
  if (known === 0) return t('settings.autoContextUnreported', { base, model: config.model });
  return t('settings.autoContextUnresolved', { base });
}
