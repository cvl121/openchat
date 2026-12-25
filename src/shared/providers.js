// Provider registry shared by the Rust side (request building in src-tauri/crates/llm)
// and the page (labels, defaults, key links, through config.js). One table so
// the two sides can't drift apart: the Rust build reads this file
// (src-tauri/crates/core/build.rs).
//
// Fields: label (UI name), baseURL (Rust-side default endpoint),
// requiresKey (what the UI must collect before sending), defaultModel,
// keyURL (where to get a key), authURL (the provider's browser sign-in page,
// for providers that can hand this app a key without the user pasting one),
// imageGen (selectable as the dedicated image
// provider for the image button), imageOnly (generates images but cannot chat —
// hidden from the chat-provider pickers, keyed from the Image Generation
// settings group instead), pdfInput (attached PDFs are sent to the model as
// files; elsewhere the model only learns the file's name).

/** The providers reached over an API, by id, in the order the pickers list them. */
export const PROVIDERS = {
  openrouter: {
    label: 'OpenRouter',
    baseURL: 'https://openrouter.ai/api/v1',
    requiresKey: true,
    defaultModel: 'google/gemini-3.1-pro-preview',
    keyURL: 'https://openrouter.ai/keys',
    authURL: 'https://openrouter.ai/auth',
    imageGen: true,
    pdfInput: true,
  },
  nanogpt: {
    label: 'NanoGPT',
    baseURL: 'https://nano-gpt.com/api/v1',
    requiresKey: true,
    defaultModel: 'google/gemini-3.1-pro-preview',
    keyURL: 'https://nano-gpt.com/api',
  },
  openai: {
    label: 'OpenAI',
    baseURL: 'https://api.openai.com/v1',
    requiresKey: true,
    defaultModel: 'gpt-4o-mini',
    keyURL: 'https://platform.openai.com/api-keys',
    pdfInput: true,
  },
  claude: {
    label: 'Anthropic Claude',
    baseURL: 'https://api.anthropic.com/v1',
    requiresKey: true,
    defaultModel: 'claude-sonnet-5-5',
    keyURL: 'https://console.anthropic.com/',
    pdfInput: true,
  },
  gemini: {
    label: 'Google Gemini',
    baseURL: 'https://generativelanguage.googleapis.com/v1beta',
    requiresKey: true,
    defaultModel: 'gemini-3.1-pro-preview',
    keyURL: 'https://aistudio.google.com/apikey',
    imageGen: true,
    pdfInput: true,
  },
  local: {
    label: 'Local / Self-Hosted',
    baseURL: 'http://localhost:11434/v1',
    requiresKey: false,
    defaultModel: '',
  },
  novelai: {
    label: 'NovelAI',
    baseURL: 'https://image.novelai.net',
    requiresKey: true,
    defaultModel: 'nai-diffusion-4-5-full',
    keyURL: 'https://novelai.net/',
    imageGen: true,
    imageOnly: true,
  },
};

/** Provider ids usable as the chat model (everything that isn't image-only). */
export function chatProviderIds() {
  return Object.keys(PROVIDERS).filter((id) => !PROVIDERS[id].imageOnly);
}

/** Provider ids selectable as the dedicated image-generation provider. */
export function imageProviderIds() {
  return Object.keys(PROVIDERS).filter((id) => PROVIDERS[id].imageGen);
}

/**
 * Quick-fill OpenAI-compatible server addresses for the `local` provider, in
 * the order Settings and Onboarding offer them.
 */
export const LOCAL_SERVER_PRESETS = [
  { id: 'ollama', label: 'Ollama', baseURL: 'http://localhost:11434/v1' },
  { id: 'lmstudio', label: 'LM Studio', baseURL: 'http://localhost:1234/v1' },
  { id: 'llamacpp', label: 'llama.cpp', baseURL: 'http://localhost:8080/v1' },
  { id: 'vllm', label: 'vLLM', baseURL: 'http://localhost:8000/v1' },
];

// --- NovelAI image options (shared by Settings → Images and src-tauri/crates/llm) --

/**
 * Canvas presets, id → pixels (all multiples of 64, as the API requires).
 * The first three are NovelAI's "normal" sizes: free at ≤28 steps on the
 * Opus tier; everything else spends Anlas.
 */
export const NOVELAI_SIZES = {
  portrait: { width: 832, height: 1216 },
  landscape: { width: 1216, height: 832 },
  square: { width: 1024, height: 1024 },
  'large-portrait': { width: 1024, height: 1536 },
  'large-landscape': { width: 1536, height: 1024 },
  'large-square': { width: 1472, height: 1472 },
  'wallpaper-portrait': { width: 1088, height: 1920 },
  'wallpaper-landscape': { width: 1920, height: 1088 },
};

/** Samplers the V3–V5 diffusion models accept, id → display name. */
export const NOVELAI_SAMPLERS = {
  k_euler_ancestral: 'Euler Ancestral',
  k_euler: 'Euler',
  k_dpmpp_2s_ancestral: 'DPM++ 2S Ancestral',
  k_dpmpp_2m_sde: 'DPM++ 2M SDE',
  k_dpmpp_2m: 'DPM++ 2M',
  k_dpmpp_sde: 'DPM++ SDE',
};

/** The range of the steps setting. */
export const NOVELAI_STEPS = { min: 1, max: 50 };
/** The range of the prompt guidance (scale) setting. */
export const NOVELAI_SCALE = { min: 0, max: 10 };

/** Settings defaults — the NovelAI web app's own. */
export const NOVELAI_DEFAULTS = {
  size: 'portrait',
  steps: 28,
  scale: 5,
  sampler: 'k_euler_ancestral',
  ucPreset: true, // prepend NovelAI's "Heavy" undesired-content preset
  negativePrompt: '', // the user's own undesired content, appended
};
