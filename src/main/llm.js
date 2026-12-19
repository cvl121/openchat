// LLM provider integrations. All requests run in the main process (no CORS
// constraints) and stream chunks back to the renderer via callbacks.
//
// Providers: OpenRouter (primary), NanoGPT, OpenAI, Anthropic Claude, and
// Google Gemini. All but Claude/Gemini share the OpenAI-compatible
// chat/completions wire format. NovelAI is image-only: one POST per picture,
// answered with a zip of PNGs instead of a token stream.

import { PROVIDERS, NOVELAI_SIZES, NOVELAI_SAMPLERS, NOVELAI_DEFAULTS, NOVELAI_STEPS, NOVELAI_SCALE } from '../shared/providers.js';
import { t } from '../shared/i18n.js';
import { parseDataURL } from '../shared/dataurl.js';
import { APP_NAME } from '../shared/appInfo.js';
import { zipImageDataURLs } from './zip.js';

export { PROVIDERS };

// The HTTP transport. Under Electron the main process swaps in net.fetch
// (setFetch), which goes through Chromium's network stack and so follows the
// system proxy settings; Node's own fetch ignores them, and behind a
// corporate proxy every request would fail. Under plain Node (tests) it is
// the global fetch, looked up per call so a test can stub it.
const nodeFetch = (...args) => fetch(...args);
let fetchImpl = nodeFetch;

export function setFetch(fn) {
  fetchImpl = fn ?? nodeFetch;
}

// Reference list prices in USD per million tokens {inPerM, outPerM}, used for
// providers whose model-list API doesn't report pricing (only OpenRouter does).
// Matched by exact model id first, then longest key prefix — so dated ids like
// "claude-sonnet-4-6-20251114" or preview suffixes still resolve. Approximate
// list prices as of early 2026; cost estimates are heuristics, not billing.
export const STATIC_MODEL_PRICING = {
  claude: {
    'claude-fable-5': { inPerM: 10, outPerM: 50 },
    'claude-mythos-5': { inPerM: 10, outPerM: 50 },
    'claude-opus-5': { inPerM: 5, outPerM: 25 },
    'claude-opus-4-8': { inPerM: 5, outPerM: 25 },
    'claude-opus-4-7': { inPerM: 5, outPerM: 25 },
    'claude-opus-4-6': { inPerM: 5, outPerM: 25 },
    'claude-opus-4-5': { inPerM: 5, outPerM: 25 },
    'claude-opus-4-1': { inPerM: 15, outPerM: 75 },
    'claude-opus-4-2025': { inPerM: 15, outPerM: 75 },
    'claude-sonnet-5': { inPerM: 3, outPerM: 15 },
    'claude-sonnet-4': { inPerM: 3, outPerM: 15 },
    // Haiku 5.5 is tiered: this is the rate for prompts up to 100,000 tokens
    // (longer prompts cost five times as much)
    'claude-haiku-5-5': { inPerM: 0.1, outPerM: 0.5 },
    'claude-haiku-4-5': { inPerM: 1, outPerM: 5 },
    'claude-3-5-haiku': { inPerM: 0.8, outPerM: 4 },
    'claude-3-haiku': { inPerM: 0.25, outPerM: 1.25 },
  },
  openai: {
    'gpt-5.1': { inPerM: 1.25, outPerM: 10 },
    'gpt-5-mini': { inPerM: 0.25, outPerM: 2 },
    'gpt-5-nano': { inPerM: 0.05, outPerM: 0.4 },
    'gpt-5': { inPerM: 1.25, outPerM: 10 },
    'gpt-4o-mini': { inPerM: 0.15, outPerM: 0.6 },
    'gpt-4o': { inPerM: 2.5, outPerM: 10 },
    'chatgpt-4o-latest': { inPerM: 5, outPerM: 15 },
    'gpt-4.1-mini': { inPerM: 0.4, outPerM: 1.6 },
    'gpt-4.1-nano': { inPerM: 0.1, outPerM: 0.4 },
    'gpt-4.1': { inPerM: 2, outPerM: 8 },
    'gpt-4-turbo': { inPerM: 10, outPerM: 30 },
    'o3-mini': { inPerM: 1.1, outPerM: 4.4 },
    o3: { inPerM: 2, outPerM: 8 },
    'o4-mini': { inPerM: 1.1, outPerM: 4.4 },
  },
  gemini: {
    'gemini-3.1-pro': { inPerM: 2, outPerM: 12 },
    'gemini-3-pro': { inPerM: 2, outPerM: 12 },
    'gemini-2.5-pro': { inPerM: 1.25, outPerM: 10 },
    'gemini-2.5-flash-lite': { inPerM: 0.1, outPerM: 0.4 },
    'gemini-2.5-flash': { inPerM: 0.3, outPerM: 2.5 },
    'gemini-2.0-flash': { inPerM: 0.1, outPerM: 0.4 },
  },
};

// --- Live reference pricing from the public OpenRouter catalog --------------
// OpenRouter's /models endpoint is public (no key) and lists most major
// models with pass-through prices that track the providers' own list prices.
// Its "vendor/slug" ids are mapped onto the native providers so direct API
// users get current prices; the static table above is the offline fallback.
// Refreshed lazily when a model list is fetched — never on a timer.

const OPENROUTER_VENDOR_TO_PROVIDER = {
  openai: 'openai',
  anthropic: 'claude',
  google: 'gemini',
};

/** "claude-opus-4.8", "claude-opus-4-8", and dated snapshots share one key. */
function normalizeModelId(id) {
  return id.toLowerCase().replace(/\./g, '-').replace(/-\d{8}$/, '');
}

/**
 * Build a {"provider|normalizedId" -> {inPerM, outPerM, context}} index from
 * an OpenRouter model list. The context window rides along: OpenAI's own
 * model list reports none, and without one the app falls back to its small
 * manual context size for models that take hundreds of thousands of tokens.
 */
export function buildLivePricingIndex(orModels) {
  const index = new Map();
  for (const m of orModels ?? []) {
    if (!m.pricing) continue;
    const [vendor, ...rest] = (m.id ?? '').split('/');
    const provider = OPENROUTER_VENDOR_TO_PROVIDER[vendor];
    const slug = rest.join('/');
    if (!provider || !slug) continue;
    // Variants (":free", ":extended") only fill gaps; the base listing wins
    const isVariant = slug.includes(':');
    const key = `${provider}|${normalizeModelId(slug.split(':')[0])}`;
    const existing = index.get(key);
    if (!existing || (existing.variant && !isVariant)) {
      index.set(key, { inPerM: m.pricing.inPerM, outPerM: m.pricing.outPerM, context: m.context ?? null, variant: isVariant });
    }
  }
  return index;
}

/** Pricing for a native provider/model from a live index, or null. */
export function lookupLivePricing(index, provider, modelId) {
  if (!index || !modelId) return null;
  const hit = index.get(`${provider}|${normalizeModelId(modelId)}`);
  return hit ? { inPerM: hit.inPerM, outPerM: hit.outPerM } : null;
}

/** Context window for a native provider/model from a live index, or null. */
export function lookupLiveContext(index, provider, modelId) {
  if (!index || !modelId) return null;
  return index.get(`${provider}|${normalizeModelId(modelId)}`)?.context ?? null;
}

let livePricingIndex = null;
let livePricingFetchedAt = 0;
let livePricingFailedAt = 0;
const LIVE_PRICING_TTL_MS = 6 * 60 * 60 * 1000;
const LIVE_PRICING_RETRY_MS = 10 * 60 * 1000;

let livePricingFetch = null;

function ensureLivePricing() {
  // A caller that arrives while the catalog is still downloading waits for
  // that same download; returning at once would price its list from the
  // static table and leave those prices cached in the page.
  if (livePricingFetch) return livePricingFetch;
  const now = Date.now();
  if (livePricingIndex && now - livePricingFetchedAt < LIVE_PRICING_TTL_MS) return Promise.resolve();
  if (now - livePricingFailedAt < LIVE_PRICING_RETRY_MS) return Promise.resolve();
  livePricingFetch = (async () => {
    try {
      const models = await fetchModelList({ provider: 'openrouter', apiKey: '', baseURL: '' });
      const index = buildLivePricingIndex(models);
      if (index.size) {
        livePricingIndex = index;
        livePricingFetchedAt = Date.now();
      } else {
        livePricingFailedAt = Date.now();
      }
    } catch {
      // Offline — static table covers it; retry after the short backoff
      livePricingFailedAt = Date.now();
    }
    livePricingFetch = null;
  })();
  return livePricingFetch;
}

function referenceContext(provider, modelId) {
  return lookupLiveContext(livePricingIndex, provider, modelId);
}

function referencePricing(provider, modelId) {
  return lookupLivePricing(livePricingIndex, provider, modelId) ?? lookupModelPricing(provider, modelId);
}

/** Reference pricing for a model, or null when unknown. Exact id, then longest prefix. */
export function lookupModelPricing(provider, modelId) {
  const table = STATIC_MODEL_PRICING[provider];
  if (!table || !modelId) return null;
  if (table[modelId]) return table[modelId];
  let best = null;
  for (const key of Object.keys(table)) {
    if (modelId.startsWith(key) && (best === null || key.length > best.length)) best = key;
  }
  return best !== null ? table[best] : null;
}

export const FALLBACK_MODELS = {
  openrouter: [
    'google/gemini-3.1-pro-preview', 'google/gemini-3.5-flash', 'google/gemini-3.1-flash-image',
    'anthropic/claude-opus-4.8', 'anthropic/claude-sonnet-4-6', 'anthropic/claude-haiku-4-5',
    'openai/gpt-4o', 'openai/gpt-4o-mini', 'openai/o4-mini',
    'meta-llama/llama-3.3-70b-instruct', 'meta-llama/llama-3.1-405b-instruct',
    'mistralai/mistral-large', 'deepseek/deepseek-r1', 'qwen/qwen-2.5-72b-instruct',
    'cohere/command-r-plus', 'nousresearch/hermes-3-llama-3.1-405b',
  ],
  openai: [
    'gpt-4o', 'gpt-4o-mini', 'gpt-4.1', 'gpt-4.1-mini', 'o3', 'o3-mini', 'o4-mini',
    'gpt-4-turbo', 'chatgpt-4o-latest',
  ],
  claude: [
    'claude-opus-5-5', 'claude-sonnet-5-5', 'claude-haiku-5-5',
    'claude-opus-4-8', 'claude-sonnet-4-6', 'claude-haiku-4-5-20251001',
  ],
  gemini: [
    'gemini-3.1-pro-preview', 'gemini-2.5-pro', 'gemini-2.5-flash', 'gemini-2.0-flash',
    'gemini-2.0-flash-lite', 'gemini-1.5-pro', 'gemini-1.5-flash',
  ],
  nanogpt: [
    'google/gemini-3.1-pro-preview', 'anthropic/claude-sonnet-5', 'anthropic/claude-sonnet-latest',
    'openai/gpt-5.6-sol', 'openai/gpt-5.6-luna', 'x-ai/grok-4.6',
    'deepseek/deepseek-v3.2', 'meta-llama/llama-4-maverick', 'meta-llama/llama-3.3-70b-instruct',
  ],
  // NovelAI has no model-list endpoint; this IS the catalog (ids verified
  // against the API's model validation, newest first)
  novelai: [
    'nai-diffusion-5-full', 'nai-diffusion-5-curated',
    'nai-diffusion-4-5-full', 'nai-diffusion-4-5-curated',
    'nai-diffusion-4-full', 'nai-diffusion-4-curated-preview',
    'nai-diffusion-3', 'nai-diffusion-furry-3',
  ],
};

// Human-readable names for providers whose ids are the only thing we have
const MODEL_DISPLAY_NAMES = {
  novelai: {
    'nai-diffusion-5-full': 'NAI Diffusion V5 Full',
    'nai-diffusion-5-curated': 'NAI Diffusion V5 Curated',
    'nai-diffusion-4-5-full': 'NAI Diffusion V4.5 Full',
    'nai-diffusion-4-5-curated': 'NAI Diffusion V4.5 Curated',
    'nai-diffusion-4-full': 'NAI Diffusion V4 Full',
    'nai-diffusion-4-curated-preview': 'NAI Diffusion V4 Curated',
    'nai-diffusion-3': 'NAI Diffusion Anime V3',
    'nai-diffusion-furry-3': 'NAI Diffusion Furry V3',
  },
};

/** The static model list in listModels' output shape. */
function fallbackModels(provider) {
  return (FALLBACK_MODELS[provider] ?? []).map((id) => ({
    id,
    name: MODEL_DISPLAY_NAMES[provider]?.[id] ?? id,
    context: referenceContext(provider, id),
    // An image-only provider's every model is an image model
    imageOutput: !!PROVIDERS[provider]?.imageOnly,
    pricing: referencePricing(provider, id),
  }));
}

export class LLMError extends Error {
  // retryable: false marks a failure that sending the same request again
  // cannot fix (see isRetryable); null leaves the decision to the status.
  constructor(message, { status = 0, body = '', retryAfterMs = null, retryable = null } = {}) {
    super(message);
    this.status = status;
    this.body = body;
    this.retryAfterMs = retryAfterMs;
    this.retryable = retryable;
  }
}

function effectiveBaseURL(config) {
  return (config.baseURL || PROVIDERS[config.provider]?.baseURL || '').replace(/\/+$/, '');
}

/**
 * GET a JSON document with a hard timeout — catalog and balance lookups
 * have no streaming to reset an idle clock, so a hung socket would
 * otherwise pin the model picker forever. A non-2xx status throws an
 * LLMError carrying the status; `errorFor(status)` customizes its message.
 */
async function fetchJSON(url, { headers = {}, timeoutMs = 15_000, errorFor = null } = {}) {
  const res = await fetchImpl(url, { headers, signal: AbortSignal.timeout(timeoutMs) });
  if (!res.ok) {
    // The body says why (Gemini reports a bad key as a plain 400)
    const body = await readErrorBody(res);
    throw new LLMError(errorFor?.(res.status) ?? `HTTP ${res.status}`, { status: res.status, body });
  }
  return res.json();
}

// ---------------------------------------------------------------------------
// Request body builders
//
// Messages may carry attached images as `images: [dataURL, ...]` alongside
// the plain-text `content`; each builder maps them to its provider's
// multimodal content-part format.

/**
 * Split off the leading run of system messages (joined as one system prompt)
 * from the rest. Claude and Gemini take one top-level system field; later
 * system-role entries (summary, triggered lore, author's note, reminder,
 * post-history) are positional — hoisting them would defeat their placement —
 * so they stay in `rest` for the adapter to send inline as user turns.
 */
function splitLeadingSystem(messages) {
  let leading = 0;
  // Stop at volatile system blocks (e.g. turn-1 recalled passages): hoisting
  // them into the top-level system prompt busts prompt caching and elevates
  // retrieved reference excerpts into system instructions.
  while (leading < messages.length && messages[leading].role === 'system' && !messages[leading].volatile) leading++;
  return {
    system: messages.slice(0, leading).map((m) => m.content).join('\n\n'),
    rest: messages.slice(leading),
  };
}

/** Attached PDFs of a message ({name, dataURL}), for providers that read them. */
function pdfFiles(m, config) {
  return PROVIDERS[config.provider]?.pdfInput ? (m.files ?? []).filter((f) => parseDataURL(f?.dataURL)) : [];
}

function openAIContent(m, config) {
  const files = pdfFiles(m, config);
  if (!m.images?.length && !files.length) return m.content;
  return [
    ...(m.content ? [{ type: 'text', text: m.content }] : []),
    // The Chat Completions file part (OpenAI and OpenRouter): PDFs only
    ...files.map((f) => ({ type: 'file', file: { filename: f.name || 'document.pdf', file_data: f.dataURL } })),
    ...(m.images ?? []).map((url) => ({ type: 'image_url', image_url: { url } })),
  ];
}

// What a model that cannot be prefilled is asked instead (see acceptsPrefill)
const CONTINUE_INSTRUCTION =
  'Continue your previous message from exactly where it stops. Write only what comes next: start with the very next ' +
  'characters (with a leading space or line break if one is needed), repeat nothing, and add no introduction.';

/**
 * Whether the model continues a trailing assistant message in place (a
 * prefill), which is how "Continue" resumes a reply cut off at the token
 * limit. Claude 4.6 and later answer a prefill with a 400, and OpenAI's chat
 * models start a fresh reply instead of continuing; both get the partial
 * reply followed by a user turn asking for the rest.
 */
export function acceptsPrefill(config) {
  const model = String(config.model ?? '').toLowerCase();
  if (config.provider === 'claude') return !claudeRejectsPrefill(model);
  if (config.provider === 'openai') return false;
  if (config.provider === 'openrouter') {
    const m = /^~?([^/]+)\/(.+)$/.exec(model);
    if (m?.[1] === 'openai') return false;
    if (m?.[1] === 'anthropic') return !(/-latest(?=[:@]|$)/.test(m[2]) || claudeRejectsPrefill(m[2]));
  }
  return true;
}

function withContinuation(messages, config) {
  if (messages.at(-1)?.role !== 'assistant' || acceptsPrefill(config)) return messages;
  return [...messages, { role: 'user', content: CONTINUE_INSTRUCTION }];
}

function openAICompatibleBody(messages, config, stream) {
  const p = config.params;
  // OpenAI reasoning models (o-series, gpt-5) take max_completion_tokens and
  // reject non-default sampling parameters. Aggregators (OpenRouter, NanoGPT)
  // translate the standard body themselves, so this only applies to the
  // direct OpenAI API.
  const reasoning = /^(o\d|gpt-5)/.test(config.model) && config.provider === 'openai';
  // Claude 4.7 and later take no sampling parameters at all, and OpenRouter's
  // model list reports none as supported for them (or for its "-latest"
  // aliases, which point at current models). Leave them out rather than
  // count on the aggregator to drop them on the way through.
  const samplerless = config.provider === 'openrouter' && openRouterClaudeRejectsSampling(config.model);
  const body = {
    model: config.model,
    messages: messages.map((m) => ({ role: m.role, content: openAIContent(m, config) })),
    ...(reasoning
      ? { max_completion_tokens: p.max_tokens }
      : samplerless
        ? { max_tokens: p.max_tokens }
        : {
          max_tokens: p.max_tokens,
          temperature: p.temperature,
          top_p: p.top_p,
          frequency_penalty: p.frequency_penalty,
          presence_penalty: p.presence_penalty,
        }),
    stream,
  };
  // The aggregators pass provider-specific sampler params straight through
  if ((config.provider === 'openrouter' || config.provider === 'nanogpt') && !samplerless) {
    if (p.min_p > 0) body.min_p = p.min_p;
    if (p.top_k > 0) body.top_k = p.top_k;
    if (p.top_a > 0) body.top_a = p.top_a;
    if (p.repetition_penalty !== 1.0) body.repetition_penalty = p.repetition_penalty;
  }
  if (p.stop_sequences?.length) body.stop = p.stop_sequences;
  if (p.seed >= 0) body.seed = p.seed;
  // Ask image-capable models for image output (OpenRouter modalities passthrough)
  if (config.requestImages && config.provider === 'openrouter') {
    body.modalities = ['image', 'text'];
  }
  if (config.provider === 'openrouter') {
    // Exact token accounting rides on the final chunk (free; replaces the
    // chars/4 estimate in cost display)
    body.usage = { include: true };
    // Anthropic models only cache the prompt prefix at an explicit breakpoint,
    // which OpenRouter passes through; other vendors cache prefixes implicitly.
    // The leading system message is the stable block by construction (see
    // promptBuilder.js), so mark its end.
    if (/^~?anthropic\//.test(config.model)) {
      const first = body.messages[0];
      if (first?.role === 'system' && typeof first.content === 'string') {
        first.content = [{ type: 'text', text: first.content, cache_control: { type: 'ephemeral' } }];
      }
      // A second breakpoint at the end of an ongoing conversation: the next
      // turn then reads everything up to here at the cached rate instead of
      // paying for the whole history again. Not on a first turn or a
      // one-shot request (title, summary), where a cache write is a
      // surcharge nothing will ever read back. A block marked volatile
      // (passages looked up for this turn only, see promptBuilder.js) will
      // not be there next turn: the breakpoint goes on the message ahead of
      // it, the last one the next request repeats.
      const volatileAt = messages.findIndex((m) => m.volatile);
      const last = volatileAt === -1 ? body.messages.at(-1) : body.messages[volatileAt - 1];
      if (last && last !== first && body.messages.some((m) => m.role === 'assistant')) {
        if (typeof last.content === 'string' && last.content) {
          last.content = [{ type: 'text', text: last.content, cache_control: { type: 'ephemeral' } }];
        } else if (Array.isArray(last.content)) {
          const text = last.content.findLast((part) => part.type === 'text');
          if (text) text.cache_control = { type: 'ephemeral' };
        }
      }
    }
    // PDFs go through OpenRouter's free text extractor. Left to its default,
    // a model without native file input is routed to a paid OCR engine.
    if (messages.some((m) => pdfFiles(m, config).length)) {
      body.plugins = [{ id: 'file-parser', pdf: { engine: 'cloudflare-ai' } }];
    }
  }
  // OpenAI streams omit usage unless asked (non-streaming always reports it)
  if (config.provider === 'openai' && stream) {
    body.stream_options = { include_usage: true };
  }
  // Reasoning-model thinking control (OpenRouter normalizes `effort` per
  // vendor; 'none' disables thinking where the model allows it). 'auto'
  // sends nothing and leaves the model at its own default.
  if (config.provider === 'openrouter' && p.reasoning_effort && p.reasoning_effort !== 'auto') {
    body.reasoning = { effort: p.reasoning_effort };
  }
  // The direct OpenAI API takes the three levels every reasoning model
  // accepts. 'none' is left out: the o-series rejects it.
  if (reasoning && !/chat/.test(config.model) && ['low', 'medium', 'high'].includes(p.reasoning_effort)) {
    body.reasoning_effort = p.reasoning_effort;
  }
  return body;
}

// NovelAI's "Heavy" undesired-content presets. The web client prepends them
// to the negative prompt itself (ucPreset only records the choice), so a bare
// API request without them draws noticeably worse images.
const NOVELAI_NEGATIVE_V4 =
  'blurry, lowres, error, film grain, scan artifacts, worst quality, bad quality, jpeg artifacts, ' +
  'very displeasing, chromatic aberration, multiple views, logo, too many watermarks, white blank page, blank page';
const NOVELAI_NEGATIVE_V3 =
  'nsfw, lowres, {bad}, error, fewer, extra, missing, worst quality, jpeg artifacts, bad quality, ' +
  'watermark, unfinished, displeasing, chromatic aberration, signature, extra digits, artistic error, username, scan, [abstract]';

const clamp = (value, { min, max }, fallback) =>
  Number.isFinite(value) ? Math.min(max, Math.max(min, value)) : fallback;

/**
 * NovelAI image request. The prompt is the newest user turn on its own —
 * diffusion models take tags/captions, not a chat transcript. Size, steps,
 * guidance, sampler, and undesired content come from config.image (the
 * Images settings page), with NovelAI's own defaults filling any gap and
 * out-of-range values clamped rather than bounced as a 400. V4+ models read
 * the structured caption fields; V3 only the flat strings (the extra fields
 * are ignored there).
 */
function novelAIBody(messages, config) {
  const last = [...messages].reverse().find((m) => m.role === 'user' && m.content?.trim());
  if (!last) throw new LLMError(t('errors.noImagePrompt'));
  const prompt = last.content.trim();
  const p = config.params;
  const o = { ...NOVELAI_DEFAULTS, ...(config.image ?? {}) };
  const { width, height } = NOVELAI_SIZES[o.size] ?? NOVELAI_SIZES[NOVELAI_DEFAULTS.size];
  const v4 = /^nai-diffusion-(?:[4-9]|\d{2,})/.test(config.model);
  const preset = !o.ucPreset ? '' : v4 ? NOVELAI_NEGATIVE_V4 : NOVELAI_NEGATIVE_V3;
  const negative = [preset, (o.negativePrompt ?? '').trim()].filter(Boolean).join(', ');
  return {
    input: prompt,
    model: config.model,
    action: 'generate',
    parameters: {
      params_version: 3,
      width,
      height,
      scale: clamp(Number(o.scale), NOVELAI_SCALE, NOVELAI_DEFAULTS.scale),
      sampler: NOVELAI_SAMPLERS[o.sampler] ? o.sampler : NOVELAI_DEFAULTS.sampler,
      steps: Math.round(clamp(Number(o.steps), NOVELAI_STEPS, NOVELAI_DEFAULTS.steps)),
      n_samples: 1,
      ucPreset: o.ucPreset ? 0 : 3, // 0 = Heavy, 3 = None (mirrors the web app's choice)
      qualityToggle: true,
      seed: p.seed >= 0 ? p.seed : Math.floor(Math.random() * 0xffffffff),
      negative_prompt: negative,
      ...(v4
        ? {
            v4_prompt: { caption: { base_caption: prompt, char_captions: [] }, use_coords: false, use_order: true },
            v4_negative_prompt: { caption: { base_caption: negative, char_captions: [] } },
          }
        : {}),
    },
  };
}

/** {major, minor} of a "claude-<family>-<major>[-<minor>]" id, or null for older naming. */
function claudeVersion(model) {
  // A dated snapshot's 8 digits are not a minor
  const m = /^claude-[a-z]+-(\d+)(?:[-.](\d{1,2}))?(?=[-.@:]|$)/.exec(String(model ?? '').toLowerCase());
  return m ? { major: Number(m[1]), minor: Number(m[2] ?? 0) } : null;
}

function claudeAtLeast(model, major, minor) {
  const id = String(model ?? '').toLowerCase();
  if (/fable|mythos/.test(id)) return true; // newer than every numbered rule below
  const v = claudeVersion(id);
  return !!v && (v.major > major || (v.major === major && v.minor >= minor));
}

/**
 * Claude 4.7 and later reject a non-default temperature, top_p or top_k with
 * a 400 on the API version this app speaks (2023-06-01), so those models get
 * none of the three. Covers opus/sonnet/haiku 4.7+, every 5.x id, and the
 * Fable and Mythos families; older ids ("claude-sonnet-4-6",
 * "claude-haiku-4-5-20251001", "claude-3-5-haiku-…") keep their samplers.
 */
export function claudeRejectsSampling(model) {
  return claudeAtLeast(model, 4, 7);
}

/** Claude 4.6 and later answer a prefilled (trailing assistant) message with a 400. */
export function claudeRejectsPrefill(model) {
  return claudeAtLeast(model, 4, 6);
}

/** Models that take output_config.effort: Opus 4.5, and everything from 4.6 on. */
export function claudeSupportsEffort(model) {
  return claudeAtLeast(model, 4, 6) || /^claude-opus-4-5(?=[-.@:]|$)/.test(String(model ?? '').toLowerCase());
}

/** The same rule for OpenRouter ids: "anthropic/claude-opus-4.8", "~anthropic/claude-sonnet-latest". */
export function openRouterClaudeRejectsSampling(model) {
  const m = /^~?anthropic\/(.+)$/.exec(String(model ?? '').toLowerCase());
  if (!m) return false;
  return /-latest(?=[:@]|$)/.test(m[1]) || claudeRejectsSampling(m[1]);
}

function buildRequest(messages, config, stream) {
  const base = effectiveBaseURL(config);
  const p = config.params;
  if (!PROVIDERS[config.provider]?.imageOnly) messages = withContinuation(messages, config);

  switch (config.provider) {
    case 'openrouter':
      return {
        url: `${base}/chat/completions`,
        headers: {
          'Content-Type': 'application/json',
          Authorization: `Bearer ${config.apiKey}`,
          'X-Title': APP_NAME,
        },
        body: openAICompatibleBody(messages, config, stream),
      };

    case 'openai':
    case 'nanogpt':
      return {
        url: `${base}/chat/completions`,
        headers: {
          'Content-Type': 'application/json',
          Authorization: `Bearer ${config.apiKey}`,
        },
        body: openAICompatibleBody(messages, config, stream),
      };

    case 'claude': {
      // Anthropic: the leading system run goes in the top-level field; the
      // rest ride inline as user turns (the Messages API allows no system
      // role in messages).
      const { system, rest } = splitLeadingSystem(messages);
      const inline = rest.map((m) => (m.role === 'system' ? { ...m, role: 'user' } : m));
      const blocksOf = (m) => [
        ...pdfFiles(m, config)
          .map((f) => parseDataURL(f.dataURL))
          .map(({ data }) => ({ type: 'document', source: { type: 'base64', media_type: 'application/pdf', data } })),
        ...(m.images ?? [])
          .map(parseDataURL)
          .filter(Boolean)
          .map(({ mime, data }) => ({ type: 'image', source: { type: 'base64', media_type: mime, data } })),
        ...(m.content ? [{ type: 'text', text: m.content }] : []),
      ];
      const turns = [];
      // A volatile message (passages looked up for this turn only, see
      // promptBuilder.js) will not be there next turn. The block ahead of it
      // is the last one the next request repeats, so the cache breakpoint
      // goes there, and the volatile text stays a block of its own.
      let volatile = false;
      let stableEnd = null;
      for (const m of inline) {
        const blocks = blocksOf(m);
        if (!blocks.length) continue;
        const last = turns[turns.length - 1];
        if (m.volatile && !volatile) {
          volatile = true;
          stableEnd = last?.content.at(-1) ?? null;
        }
        if (last && last.role === m.role) {
          // Merge same-role turns; adjacent text blocks collapse into one
          const lastBlock = last.content[last.content.length - 1];
          if (!m.volatile && lastBlock?.type === 'text' && blocks[0].type === 'text') {
            lastBlock.text += '\n\n' + blocks.shift().text;
          }
          last.content.push(...blocks);
        } else {
          turns.push({ role: m.role, content: blocks });
        }
      }
      if (!turns.length || turns[0].role !== 'user') {
        turns.unshift({ role: 'user', content: [{ type: 'text', text: '[Begin the conversation]' }] });
      }
      const body = {
        model: config.model,
        max_tokens: p.max_tokens,
        messages: turns,
        stream,
      };
      if (!claudeRejectsSampling(config.model)) {
        // Anthropic rejects requests that set both temperature and top_p —
        // a preset that lowers top_p is asking for nucleus sampling, so send
        // only that; otherwise send temperature alone.
        if (p.top_p != null && p.top_p < 1.0) body.top_p = p.top_p;
        else body.temperature = Math.min(p.temperature, 1.0);
        if (p.top_k > 0) body.top_k = p.top_k;
      }
      // Thinking depth. Claude has no "off" that every model accepts (Opus
      // 5.5 answers a disabled thinking block with a 400), so 'none' asks
      // for the lowest effort instead.
      if (p.reasoning_effort && p.reasoning_effort !== 'auto' && claudeSupportsEffort(config.model)) {
        body.output_config = { effort: p.reasoning_effort === 'none' ? 'low' : p.reasoning_effort };
      }
      // Cache the stable prefix: below the model's minimum cacheable length
      // the marker is a no-op, above it every following turn reads the
      // system prompt at the cached-token rate.
      if (system) body.system = [{ type: 'text', text: system, cache_control: { type: 'ephemeral' } }];
      // And the conversation so far, once there is one: a breakpoint on the
      // last block lets the next turn read everything before it from the
      // cache. A first turn or a one-shot request (title, summary) gets
      // none: writing a cache nobody reads back only costs the surcharge.
      if (turns.some((turn) => turn.role === 'assistant')) {
        const end = volatile ? stableEnd : turns.at(-1).content.at(-1);
        if (end) end.cache_control = { type: 'ephemeral' };
      }
      if (p.stop_sequences?.length) body.stop_sequences = p.stop_sequences;
      return {
        url: `${base}/messages`,
        headers: {
          'Content-Type': 'application/json',
          'x-api-key': config.apiKey,
          'anthropic-version': '2023-06-01',
        },
        body,
      };
    }

    case 'gemini': {
      // Same leading-run split as Claude: positional system entries stay in
      // place as user turns, and the stable systemInstruction + prefix earns
      // Gemini's implicit prompt caching.
      const { system, rest } = splitLeadingSystem(messages);
      const contents = rest
        .map((m) => ({
          role: m.role === 'assistant' ? 'model' : 'user',
          parts: [
            ...(m.content ? [{ text: m.content }] : []),
            ...(m.images ?? [])
              .map(parseDataURL)
              .filter(Boolean)
              .map(({ mime, data }) => ({ inline_data: { mime_type: mime, data } })),
            ...pdfFiles(m, config)
              .map((f) => parseDataURL(f.dataURL))
              .map(({ data }) => ({ inline_data: { mime_type: 'application/pdf', data } })),
          ],
        }))
        .filter((c) => c.parts.length);
      if (!contents.length) contents.push({ role: 'user', parts: [{ text: '[Begin]' }] });
      const body = {
        contents,
        generationConfig: {
          maxOutputTokens: p.max_tokens,
          temperature: p.temperature,
          topP: p.top_p,
          ...(p.top_k > 0 ? { topK: p.top_k } : {}),
          ...(p.stop_sequences?.length ? { stopSequences: p.stop_sequences.slice(0, 5) } : {}),
          ...(config.requestImages ? { responseModalities: ['TEXT', 'IMAGE'] } : {}),
        },
        ...(system ? { systemInstruction: { parts: [{ text: system }] } } : {}),
      };
      const method = stream ? 'streamGenerateContent?alt=sse' : 'generateContent';
      return {
        url: `${base}/models/${config.model}:${method}`,
        // Key goes in a header, not the query string — URLs leak into logs
        headers: { 'Content-Type': 'application/json', 'x-goog-api-key': config.apiKey },
        body,
      };
    }

    case 'novelai':
      return {
        url: `${base}/ai/generate-image`,
        headers: {
          'Content-Type': 'application/json',
          Authorization: `Bearer ${config.apiKey}`,
        },
        body: novelAIBody(messages, config),
        responseType: 'zip', // a zip of PNGs, never SSE or JSON
      };

    default:
      throw new LLMError(t('errors.unknownProvider', { provider: config.provider }));
  }
}

// ---------------------------------------------------------------------------
// Streaming chunk extractors (per wire format)

function extractChunk(provider, json) {
  switch (provider) {
    case 'claude':
      return json.type === 'content_block_delta' ? (json.delta?.text ?? null) : null;
    case 'gemini':
      // Multi-part chunks happen in image-output mode (text after an image
      // part). Thought summaries (p.thought) are reasoning, not content.
      return (
        json.candidates?.[0]?.content?.parts
          ?.filter((p) => !p.thought)
          .map((p) => p.text ?? '')
          .join('') || null
      );
    default:
      return json.choices?.[0]?.delta?.content ?? null;
  }
}

/**
 * Reasoning/thinking text in a streamed payload. Reasoning models (GLM,
 * DeepSeek R1, o-series via some providers) stream their thinking BEFORE any
 * content — dropping it makes the app look hung for minutes while tokens are
 * billed invisibly, and keeps the idle stall-guard from ever firing.
 */
function extractReasoningChunk(provider, json) {
  switch (provider) {
    case 'claude':
      // Extended-thinking blocks stream as thinking_delta events
      return json.type === 'content_block_delta' && json.delta?.type === 'thinking_delta'
        ? (json.delta.thinking ?? null)
        : null;
    case 'gemini':
      return (
        json.candidates?.[0]?.content?.parts
          ?.filter((p) => p.thought)
          .map((p) => p.text ?? '')
          .join('') || null
      );
    default: {
      // OpenRouter: legacy `delta.reasoning` string, or structured
      // `delta.reasoning_details` entries carrying text/summary
      const delta = json.choices?.[0]?.delta;
      if (!delta) return null;
      if (typeof delta.reasoning === 'string' && delta.reasoning) return delta.reasoning;
      const details = delta.reasoning_details;
      if (Array.isArray(details)) {
        const text = details.map((d) => d.text ?? d.summary ?? '').join('');
        if (text) return text;
      }
      return null;
    }
  }
}

function extractComplete(provider, json) {
  switch (provider) {
    case 'claude':
      return (json.content ?? []).map((b) => b.text ?? '').join('');
    case 'gemini':
      return (
        json.candidates?.[0]?.content?.parts
          ?.filter((p) => !p.thought)
          .map((p) => p.text ?? '')
          .join('') ?? ''
      );
    default:
      return json.choices?.[0]?.message?.content ?? '';
  }
}

/** Reasoning text in a complete (non-streaming) payload, or null. */
function extractReasoningComplete(provider, json) {
  switch (provider) {
    case 'claude':
      return (json.content ?? []).filter((b) => b.type === 'thinking').map((b) => b.thinking ?? '').join('') || null;
    case 'gemini':
      return (
        json.candidates?.[0]?.content?.parts
          ?.filter((p) => p.thought)
          .map((p) => p.text ?? '')
          .join('') || null
      );
    default: {
      const m = json.choices?.[0]?.message;
      if (!m) return null;
      if (typeof m.reasoning === 'string' && m.reasoning) return m.reasoning;
      const details = m.reasoning_details;
      if (Array.isArray(details)) {
        const text = details.map((d) => d.text ?? d.summary ?? '').join('');
        if (text) return text;
      }
      return null;
    }
  }
}

/**
 * Why the model stopped, from a streamed or complete payload.
 * 'length' / 'max_tokens' / 'MAX_TOKENS' mean the response was truncated by
 * the max-tokens limit — callers surface that to the user.
 */
function extractFinishReason(provider, json) {
  switch (provider) {
    case 'claude':
      return json.delta?.stop_reason ?? json.stop_reason ?? null;
    case 'gemini':
      // A blocked prompt gets no candidate at all, only the reason
      return json.candidates?.[0]?.finishReason ?? json.promptFeedback?.blockReason ?? null;
    default:
      return json.choices?.[0]?.finish_reason ?? null;
  }
}

/**
 * Token usage in a streamed or complete payload, normalized to
 * {inTokens?, outTokens?, cachedTokens?, cacheWriteTokens?, costUSD?}.
 * inTokens is the TOTAL prompt size on every provider; cachedTokens (reads)
 * and cacheWriteTokens are subsets billed at discounted/premium rates, and
 * costUSD is the provider's own exact charge when it reports one (OpenRouter).
 * Streamed payloads may report the fields across separate events (Claude) or
 * cumulatively per chunk (Gemini) — callers merge, so every field is spread
 * conditionally to never clobber a merged value with undefined.
 */
function extractUsage(provider, json) {
  switch (provider) {
    case 'claude': {
      // message_start carries input_tokens; message_delta carries output_tokens.
      // Anthropic's input_tokens EXCLUDES cache reads/writes — sum them so
      // inTokens means "total prompt tokens" like everywhere else.
      const u = json.message?.usage ?? json.usage;
      if (!u) return null;
      const cacheRead = u.cache_read_input_tokens;
      const cacheWrite = u.cache_creation_input_tokens;
      return {
        ...(u.input_tokens != null
          ? { inTokens: u.input_tokens + (cacheRead ?? 0) + (cacheWrite ?? 0) }
          : {}),
        ...(u.output_tokens != null ? { outTokens: u.output_tokens } : {}),
        ...(cacheRead != null ? { cachedTokens: cacheRead } : {}),
        ...(cacheWrite != null ? { cacheWriteTokens: cacheWrite } : {}),
      };
    }
    case 'gemini': {
      const u = json.usageMetadata;
      if (!u) return null;
      return {
        inTokens: u.promptTokenCount ?? 0,
        outTokens: (u.candidatesTokenCount ?? 0) + (u.thoughtsTokenCount ?? 0),
        // Implicitly-cached subset of promptTokenCount
        ...(u.cachedContentTokenCount != null ? { cachedTokens: u.cachedContentTokenCount } : {}),
      };
    }
    default: {
      // OpenAI-compatible: a usage object on the final chunk (or the complete
      // response). OpenRouter/OpenAI send it when asked via the request body.
      const u = json.usage;
      if (!u) return null;
      return {
        inTokens: u.prompt_tokens ?? 0,
        outTokens: u.completion_tokens ?? 0,
        ...(u.prompt_tokens_details?.cached_tokens != null
          ? { cachedTokens: u.prompt_tokens_details.cached_tokens }
          : {}),
        // OpenRouter reports the exact charge in USD
        ...(typeof u.cost === 'number' ? { costUSD: u.cost } : {}),
      };
    }
  }
}

/** Image outputs (data URLs) in a streamed or complete response payload. */
function extractImages(provider, json) {
  switch (provider) {
    case 'gemini': {
      const parts = json.candidates?.[0]?.content?.parts ?? [];
      return parts
        .filter((p) => !p.thought)
        .map((p) => p.inlineData ?? p.inline_data)
        .filter((d) => d?.data)
        .map((d) => `data:${d.mimeType ?? d.mime_type ?? 'image/png'};base64,${d.data}`);
    }
    case 'claude':
      return [];
    default: {
      // OpenRouter image-capable models attach images to the delta/message
      const choice = json.choices?.[0] ?? {};
      const images = choice.delta?.images ?? choice.message?.images ?? [];
      return images.map((img) => img.image_url?.url ?? img.url).filter(Boolean);
    }
  }
}

// ---------------------------------------------------------------------------
// SSE parsing

// Longest single SSE line accepted before the stream is treated as broken
const MAX_SSE_LINE_CHARS = 4 * 1024 * 1024;
// Image models stream a whole base64 picture as one `data:` line — several
// MB for a 2K PNG — so image requests get a far higher ceiling.
const MAX_SSE_IMAGE_LINE_CHARS = 64 * 1024 * 1024;

/**
 * Async-iterate "data: ..." payloads from a fetch response body. Per the SSE
 * spec an event's data may span several `data:` lines, joined with '\n' and
 * dispatched at the blank line — parsing each line on its own would split a
 * multi-line JSON payload into unparseable fragments.
 *
 * onActivity fires for every chunk read off the socket, whether or not it
 * completes an event: keep-alive comments and the middle of a long line are
 * proof the connection is alive, which is what a stall guard needs to know.
 */
export async function* sseEvents(response, { onActivity = null, maxLineChars = MAX_SSE_LINE_CHARS } = {}) {
  if (!response?.body) return;
  const decoder = new TextDecoder();
  // The unterminated tail of the current line, kept as pieces: re-joining and
  // re-scanning one growing string on every chunk is quadratic on a multi-MB
  // line (a streamed image)
  let pending = [];
  let pendingChars = 0;
  let dataLines = [];
  let dataChars = 0;
  // Returns the event payload to yield, '[DONE]' sentinel, or null (nothing)
  const flush = () => {
    if (!dataLines.length) return null;
    const data = dataLines.join('\n').trim();
    dataLines = [];
    dataChars = 0;
    return data || null;
  };
  const handleLine = (raw) => {
    const line = raw.replace(/\r$/, '');
    if (line === '') return flush(); // blank line = end of event
    if (line.startsWith('data:')) {
      const payload = line.slice(5).replace(/^ /, '');
      dataChars += payload.length + 1;
      if (dataChars > maxLineChars) {
        throw new LLMError(`Stream event exceeded ${maxLineChars >> 20} MB without ending`, { status: 0, retryable: false });
      }
      dataLines.push(payload);
    }
    return null;
  };
  for await (const chunk of response.body) {
    onActivity?.();
    const text = decoder.decode(chunk, { stream: true });
    let start = 0;
    let nl;
    while ((nl = text.indexOf('\n', start)) !== -1) {
      const piece = text.slice(start, nl);
      const line = pending.length ? pending.join('') + piece : piece;
      pending = [];
      pendingChars = 0;
      start = nl + 1;
      const data = handleLine(line);
      if (data === '[DONE]') return;
      if (data) yield data;
    }
    if (start < text.length) {
      pending.push(text.slice(start));
      pendingChars += text.length - start;
    }
    // A server that never sends a newline (a misconfigured proxy, a non-SSE
    // body) would otherwise grow the buffer without bound. Asking again
    // would only stream the same line, so this is never retried.
    if (pendingChars > maxLineChars) {
      throw new LLMError(`Stream line exceeded ${maxLineChars >> 20} MB without a newline`, { status: 0, retryable: false });
    }
  }
  // A final event without a trailing blank line would otherwise be dropped,
  // silently truncating the response by one chunk.
  const tail = pending.join('') + decoder.decode();
  for (const raw of tail.split('\n')) {
    const data = handleLine(raw);
    if (data === '[DONE]') return;
    if (data) yield data;
  }
  const last = flush();
  if (last && last !== '[DONE]') yield last;
}

// Error bodies end up in a toast: bound them, whatever the provider sent
const MAX_ERROR_MESSAGE_CHARS = 2000;
const MAX_RAW_ERROR_CHARS = 500;

async function readErrorBody(response) {
  try {
    const text = await response.text();
    try {
      // Gemini wraps some errors in a one-element array
      const parsed = JSON.parse(text);
      const json = Array.isArray(parsed) ? parsed[0] : parsed;
      const message = json?.error?.message ?? json?.message ?? (typeof json?.error === 'string' ? json.error : null);
      if (message == null) return text.slice(0, MAX_RAW_ERROR_CHARS);
      return (typeof message === 'string' ? message : JSON.stringify(message)).slice(0, MAX_ERROR_MESSAGE_CHARS);
    } catch {
      return text.slice(0, MAX_RAW_ERROR_CHARS);
    }
  } catch {
    return '';
  }
}

// NovelAI answers with a zip of PNGs; a few images are a few tens of MB
const MAX_ARCHIVE_BYTES = 256 * 1024 * 1024;

/** Read a response body into one Buffer, refusing to buffer more than maxBytes. */
async function readBodyCapped(response, maxBytes) {
  if (!response.body) return Buffer.alloc(0);
  const chunks = [];
  let total = 0;
  for await (const chunk of response.body) {
    total += chunk.length;
    if (total > maxBytes) {
      throw new LLMError(`Response exceeded ${maxBytes >> 20} MB`, { status: response.status, retryable: false });
    }
    chunks.push(chunk);
  }
  return Buffer.concat(chunks);
}

// ---------------------------------------------------------------------------
// Public API

const MAX_SEND_RETRIES = 2;
// Streaming: abort when no bytes arrive for this long (a stalled socket).
const STREAM_IDLE_TIMEOUT_MS = 120_000;
// Non-streaming: the whole reply arrives at once, so a long generation looks
// exactly like a stall — bound the request end-to-end far more generously.
const COMPLETE_TIMEOUT_MS = 10 * 60_000;

/**
 * Transient failures worth retrying: rate limits, server errors, network
 * drops. An LLMError with status 0 never got an HTTP status — a stalled
 * stream or an in-stream error event — and counts like a raw socket error.
 * Errors marked retryable: false are the exception: the response arrived and
 * was unusable (an oversized stream line, a malformed image archive), or a
 * non-streaming request used up its whole time budget. Sending the same
 * request again would bill another generation for the same outcome.
 */
function isRetryable(err) {
  if (err?.name === 'AbortError') return false;
  if (err instanceof LLMError) {
    if (err.retryable === false) return false;
    return err.status === 0 || err.status === 429 || err.status >= 500;
  }
  if (err instanceof SyntaxError) return false; // malformed body — retrying won't fix it
  return true; // fetch-level network failure
}

function reasoningCannotBeDisabled(req, err) {
  return (
    req.body?.reasoning?.effort === 'none' &&
    err instanceof LLMError &&
    err.status === 400 &&
    /reasoning[^.]*(mandatory|cannot be disabled|can't be disabled)/i.test(err.body ?? '')
  );
}

function retryDelayMs(err, attempt) {
  if (err?.retryAfterMs != null) return Math.min(err.retryAfterMs, 30_000);
  return 1000 * 2 ** attempt; // 1s, 2s
}

function abortableDelay(ms, signal) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(resolve, ms);
    signal?.addEventListener(
      'abort',
      () => {
        clearTimeout(timer);
        reject(new DOMException('Aborted', 'AbortError'));
      },
      { once: true }
    );
  });
}

/**
 * Stream a chat completion. Calls onChunk(text) as tokens arrive,
 * onImage(dataURL) for image outputs (image-capable models),
 * onFinishReason(reason) with the provider's stop reason (e.g. 'length'
 * when the response was truncated by the max-tokens limit), and
 * onUsage({inTokens, outTokens}) with the provider-reported token counts
 * when available. Returns the full response text. Abortable via opts.signal.
 *
 * Transient failures (429/5xx/network) are retried with backoff — but never
 * once any content has reached the callbacks, and never on abort.
 */
export async function sendMessage(messages, config, onChunk, { signal, onImage, onFinishReason, onUsage, onReasoning } = {}) {
  // Image-only providers answer with one archive per request — nothing to
  // stream, and the generous non-streaming timeout suits a diffusion run
  const stream = config.params.stream_response !== false && !PROVIDERS[config.provider]?.imageOnly;
  const req = buildRequest(messages, config, stream);
  let delivered = false;
  const callbacks = {
    onChunk: (text) => {
      delivered = true;
      onChunk?.(text);
    },
    onImage: (url) => {
      delivered = true;
      onImage?.(url);
    },
    // Reasoning is user-visible too — once any arrived, a retry would replay it
    onReasoning: (text) => {
      delivered = true;
      onReasoning?.(text);
    },
    onFinishReason,
    onUsage,
  };
  for (let attempt = 0; ; attempt++) {
    try {
      return await attemptSend(req, config, stream, callbacks, signal);
    } catch (err) {
      // Reasoning set to off on a model that cannot turn it off (OpenRouter:
      // "Reasoning is mandatory for this endpoint and cannot be disabled").
      // Off means off where the model allows it: send the request again at
      // the model's own default instead of failing every message.
      if (reasoningCannotBeDisabled(req, err) && !delivered && !signal?.aborted) {
        delete req.body.reasoning;
        attempt--;
        continue;
      }
      if (delivered || attempt >= MAX_SEND_RETRIES || !isRetryable(err) || signal?.aborted) throw err;
      await abortableDelay(retryDelayMs(err, attempt), signal);
    }
  }
}

async function attemptSend(req, config, stream, { onChunk, onImage, onFinishReason, onUsage, onReasoning }, signal) {
  // A stalled connection would otherwise hang until manual stop. Streaming:
  // abort if no bytes arrive for STREAM_IDLE_TIMEOUT_MS (reset on headers
  // and on every event). Non-streaming: one overall COMPLETE_TIMEOUT_MS
  // budget, since nothing arrives until the model has finished.
  const idle = new AbortController();
  let idleTimer = null;
  let idledOut = false;
  const resetIdle = () => {
    clearTimeout(idleTimer);
    idleTimer = setTimeout(() => {
      idledOut = true;
      idle.abort();
    }, stream ? STREAM_IDLE_TIMEOUT_MS : COMPLETE_TIMEOUT_MS);
  };
  resetIdle();
  try {
    const response = await fetchImpl(req.url, {
      method: 'POST',
      headers: req.headers,
      body: JSON.stringify(req.body),
      signal: signal ? AbortSignal.any([signal, idle.signal]) : idle.signal,
    });
    if (stream) resetIdle(); // headers arrived — the idle clock starts over
    if (!response.ok) {
      const body = await readErrorBody(response);
      // No header must mean "use the default backoff", not zero delay —
      // Number(null) is 0, which would fire every retry back to back
      const retryAfterHeader = response.headers.get('retry-after');
      const retryAfter = retryAfterHeader?.trim() ? Number(retryAfterHeader) : NaN;
      throw new LLMError(
        t('errors.providerError', { label: PROVIDERS[config.provider]?.label ?? config.provider, status: response.status, body }),
        {
          status: response.status,
          body,
          retryAfterMs: Number.isFinite(retryAfter) && retryAfter >= 0 ? retryAfter * 1000 : null,
        }
      );
    }

    if (req.responseType === 'zip') {
      // Generated images only: one data URL per archived file, no text
      const archive = await readBodyCapped(response, MAX_ARCHIVE_BYTES);
      let images;
      try {
        images = zipImageDataURLs(archive);
      } catch (err) {
        // A 200 whose body is not a usable archive is a provider-side fault.
        // Retrying would pay for another generation to get the same answer.
        throw new LLMError(
          t('errors.providerError', {
            label: PROVIDERS[config.provider]?.label ?? config.provider,
            status: response.status,
            body: `malformed image archive: ${err?.message ?? err}`,
          }),
          { status: response.status, body: '', retryable: false }
        );
      }
      for (const image of images) onImage?.(image);
      onFinishReason?.('stop');
      return '';
    }

    if (!stream) {
      let json;
      try {
        json = await response.json();
      } catch (err) {
        if (!(err instanceof SyntaxError)) throw err;
        // A 200 with an unparseable body is a provider bug, not a transient
        // failure — surface it once instead of retrying the whole request.
        throw new LLMError(
          t('errors.providerError', {
            label: PROVIDERS[config.provider]?.label ?? config.provider,
            status: response.status,
            body: `malformed JSON response: ${err?.message ?? err}`,
          }),
          { status: response.status, body: '' }
        );
      }
      const think = extractReasoningComplete(config.provider, json);
      if (think) onReasoning?.(think);
      const text = extractComplete(config.provider, json);
      if (text) onChunk?.(text);
      for (const image of extractImages(config.provider, json)) onImage?.(image);
      const reason = extractFinishReason(config.provider, json);
      if (reason) onFinishReason?.(reason);
      const usage = extractUsage(config.provider, json);
      if (usage) onUsage?.(usage);
      return text;
    }

    let full = '';
    let finishReason = null;
    let usage = null;
    // The idle clock restarts on every chunk read, not per parsed event: a
    // provider sending keep-alive comments while a model thinks, or a multi-MB
    // image line still arriving, is a live connection.
    const sse = sseEvents(response, {
      onActivity: resetIdle,
      maxLineChars: config.requestImages ? MAX_SSE_IMAGE_LINE_CHARS : MAX_SSE_LINE_CHARS,
    });
    for await (const data of sse) {
      let json;
      try {
        json = JSON.parse(data);
      } catch {
        continue;
      }
      if (json.error) {
        const message = json.error.message ?? (typeof json.error === 'string' ? json.error : 'Stream error');
        const status = Number.isInteger(json.error?.code) ? json.error.code : 0;
        const nonRetryableTypes = new Set([
          'invalid_request_error',
          'authentication_error',
          'permission_error',
          'not_found_error',
        ]);
        const retryable = nonRetryableTypes.has(json.error?.type) ? false : null;
        throw new LLMError(message, { status, body: data, retryable });
      }
      const think = extractReasoningChunk(config.provider, json);
      if (think) onReasoning?.(think);
      const text = extractChunk(config.provider, json);
      if (text) {
        full += text;
        onChunk?.(text);
      }
      for (const image of extractImages(config.provider, json)) onImage?.(image);
      finishReason = extractFinishReason(config.provider, json) ?? finishReason;
      const u = extractUsage(config.provider, json);
      if (u) usage = { ...usage, ...u };
    }
    if (finishReason) onFinishReason?.(finishReason);
    if (usage) onUsage?.(usage);
    return full;
  } catch (err) {
    if (idledOut) {
      // A stalled stream is retried like a dropped socket. A non-streaming
      // request that ran out its whole budget is not: the model was working
      // the entire time, and a retry would start that wait (and bill) again.
      const message = stream
        ? t('errors.connectionStalled')
        : t('errors.requestTimedOut', { minutes: COMPLETE_TIMEOUT_MS / 60_000 });
      throw new LLMError(message, { status: 0, retryable: stream ? null : false });
    }
    throw err;
  } finally {
    clearTimeout(idleTimer);
  }
}

/**
 * Fetch the live model list for a provider, authenticated with the user's
 * API key where the provider requires it. Network failures fall back to a
 * static list; auth failures (401/403) throw so the UI can flag a bad key
 * at the model picker instead of at first send.
 * Each model: { id, name, context, imageOutput }.
 */
const LIVE_PRICED_PROVIDERS = new Set(Object.values(OPENROUTER_VENDOR_TO_PROVIDER));

export async function listModels(config) {
  // Refresh live catalog prices for direct-API providers (lazy, TTL'd; the
  // openrouter case is already live by itself). It runs alongside the
  // provider's own list fetch and never rejects — a slow catalog only delays
  // the pricing columns, bounded by fetchJSON's timeout, and a failed one
  // leaves the static table in charge.
  const pricingReady = LIVE_PRICED_PROVIDERS.has(config.provider) ? ensureLivePricing() : Promise.resolve();
  const [, listed] = await Promise.allSettled([pricingReady, fetchModelList(config, pricingReady)]);
  if (listed.status === 'fulfilled') return listed.value;
  const err = listed.reason;
  const label = PROVIDERS[config.provider]?.label ?? config.provider;
  if (isKeyRejection(config.provider, err)) {
    throw new LLMError(t('errors.keyRejected', { label, status: err.status }), {
      status: err.status,
    });
  }
  console.warn(
    `[llm] WARN model list for ${label} (${effectiveBaseURL(config)}) failed: ${err?.message ?? err}; using the static fallback list`
  );
  return fallbackModels(config.provider);
}

/**
 * Whether a failed catalog request means the provider refused the API key.
 * Gemini answers a bad key with a plain 400 ("API key not valid") rather
 * than 401/403.
 */
export function isKeyRejection(provider, err) {
  if (!(err instanceof LLMError)) return false;
  if (err.status === 401 || err.status === 403) return true;
  return provider === 'gemini' && err.status === 400 && /api[ _-]?key/i.test(err.body ?? '');
}

/** Gemini's model catalog in listModels' shape, priced from the reference tables. */
export function mapGeminiModels(json) {
  return (json?.models ?? [])
    .filter((m) => (m.supportedGenerationMethods ?? []).includes('generateContent'))
    .map((m) => {
      const id = m.name.replace(/^models\//, '');
      return {
        id,
        name: m.displayName ?? m.name,
        context: m.inputTokenLimit ?? null,
        imageOutput: /image/i.test(m.name),
        pricing: referencePricing('gemini', id),
      };
    })
    .sort((a, b) => a.id.localeCompare(b.id));
}

/**
 * Whether an id from OpenAI's model list can be used for chat. The list also
 * holds speech, transcription, realtime, image and embedding models, the
 * completions-only "instruct" ones, and models served only by the Responses
 * API ("-pro", Codex, deep research): each fails on chat/completions.
 */
export function isOpenAIChatModel(id) {
  const name = String(id ?? '').toLowerCase();
  if (!/gpt|^o\d/.test(name)) return false;
  return !/audio|realtime|transcribe|tts|image|embedding|moderation|instruct|codex|deep-research|-pro(?=-|$)/.test(name);
}

function parseCatalogPricing(pricing, scale = 1) {
  if (!pricing) return null;
  const rawIn = pricing.prompt === undefined || pricing.prompt === null || pricing.prompt === '' ? 0 : parseFloat(pricing.prompt);
  const rawOut = pricing.completion === undefined || pricing.completion === null || pricing.completion === '' ? 0 : parseFloat(pricing.completion);
  // Variable-priced router models (e.g. openrouter/auto) send "-1" sentinels
  if (!Number.isFinite(rawIn) || !Number.isFinite(rawOut) || rawIn < 0 || rawOut < 0) return null;
  return { inPerM: rawIn * scale, outPerM: rawOut * scale };
}

/** The provider's live catalog, mapped to listModels' shape. Throws on failure. */
async function fetchModelList(config, pricingReady) {
  switch (config.provider) {
    case 'openrouter': {
      const json = await fetchJSON(`${effectiveBaseURL(config)}/models`, {
        headers: config.apiKey ? { Authorization: `Bearer ${config.apiKey}` } : {},
      });
      return (json.data ?? [])
        .map((m) => ({
          id: m.id,
          name: m.name ?? m.id,
          context: m.context_length ?? null,
          imageOutput: (m.architecture?.output_modalities ?? []).includes('image'),
          // OpenRouter reports USD per single token; normalize to per-million
          pricing: parseCatalogPricing(m.pricing, 1e6),
        }))
        .sort((a, b) => a.id.localeCompare(b.id));
    }
    case 'openai': {
      const json = await fetchJSON(`${effectiveBaseURL(config)}/models`, {
        headers: { Authorization: `Bearer ${config.apiKey}` },
      });
      await pricingReady; // reference prices come from the live index when it landed
      return (json.data ?? [])
        .filter((m) => isOpenAIChatModel(m.id))
        .map((m) => ({ id: m.id, name: m.id, context: referenceContext('openai', m.id), imageOutput: false, pricing: referencePricing('openai', m.id) }))
        .sort((a, b) => a.id.localeCompare(b.id));
    }
    case 'nanogpt': {
      // detailed=true adds name, context_length, per-million pricing, and
      // output modalities to the otherwise-bare OpenAI-style list
      const json = await fetchJSON(`${effectiveBaseURL(config)}/models?detailed=true`, {
        headers: config.apiKey ? { Authorization: `Bearer ${config.apiKey}` } : {},
      });
      return (json.data ?? [])
        .map((m) => ({
          id: m.id,
          name: m.name ?? m.id,
          context: m.context_length ?? null,
          imageOutput: (m.architecture?.output_modalities ?? []).includes('image'),
          pricing: parseCatalogPricing(m.pricing, 1),
        }))
        .sort((a, b) => a.id.localeCompare(b.id));
    }
    case 'claude': {
      const json = await fetchJSON(`${effectiveBaseURL(config)}/models?limit=100`, {
        headers: { 'x-api-key': config.apiKey, 'anthropic-version': '2023-06-01' },
      });
      await pricingReady;
      return (json.data ?? [])
        .map((m) => ({
          id: m.id,
          name: m.display_name ?? m.id,
          // The Models API reports the window itself; the catalog covers a gap
          context: m.max_input_tokens || referenceContext('claude', m.id),
          imageOutput: false,
          pricing: referencePricing('claude', m.id),
        }))
        .sort((a, b) => a.id.localeCompare(b.id));
    }
    case 'gemini': {
      const json = await fetchJSON(`${effectiveBaseURL(config)}/models?pageSize=200`, {
        headers: { 'x-goog-api-key': config.apiKey },
      });
      await pricingReady;
      return mapGeminiModels(json);
    }
    default:
      // NovelAI (no catalog endpoint) and anything unknown: the static list
      return fallbackModels(config.provider);
  }
}

/**
 * Remaining prepaid balance for providers that expose one.
 * OpenRouter: { total, used, remaining } in USD.
 * NovelAI: { remaining, unit: 'anlas' } — the image-generation currency
 * (subscription allowance plus purchased), which has no USD total.
 * null if unsupported.
 */
export async function getCredits(config) {
  if (!config.apiKey) return null;
  if (config.provider === 'novelai') {
    const json = await fetchJSON(`${effectiveBaseURL(config)}/user/subscription`, {
      headers: { Authorization: `Bearer ${config.apiKey}` },
      errorFor: (status) =>
        status === 401 || status === 403
          ? t('errors.keyRejected', { label: PROVIDERS.novelai.label, status })
          : t('errors.creditsFailed', { status }),
    });
    const steps = json.trainingStepsLeft ?? {};
    return { unit: 'anlas', remaining: (steps.fixedTrainingStepsLeft ?? 0) + (steps.purchasedTrainingSteps ?? 0) };
  }
  if (config.provider !== 'openrouter') return null;
  const { data } = await fetchJSON(`${effectiveBaseURL(config)}/credits`, {
    headers: { Authorization: `Bearer ${config.apiKey}` },
    errorFor: (status) => t('errors.creditsFailed', { status }),
  });
  const total = data?.total_credits ?? 0;
  const used = data?.total_usage ?? 0;
  return { total, used, remaining: total - used };
}

/** Send a tiny request to verify the API key / connection. */
export async function testConnection(config) {
  if (config.provider === 'novelai') {
    // A real generation would spend Anlas; the account endpoint proves the key
    const started = Date.now();
    const credits = await getCredits(config);
    if (!credits) {
      throw new LLMError(t('errors.keyRejected', { label: PROVIDERS.novelai.label, status: 401 }), {
        status: 401,
        retryable: false,
      });
    }
    return { ok: true, latencyMs: Date.now() - started, sample: `${credits.remaining} Anlas` };
  }
  const messages = [{ role: 'user', content: 'Say "ok" and nothing else.' }];
  const testConfig = {
    ...config,
    // Room for a reasoning model to think before its two-letter answer: with
    // a tighter cap the whole budget goes to thinking and the sample is empty
    params: { ...config.params, max_tokens: 512, stream_response: false, stop_sequences: [], seed: -1 },
  };
  const started = Date.now();
  const text = await sendMessage(messages, testConfig, null, {
    signal: AbortSignal.timeout(30000),
  });
  return { ok: true, latencyMs: Date.now() - started, sample: text.slice(0, 80) };
}
