//! The body of a request to NovelAI's image generation: one picture per request, and no
//! conversation.
//!
//! The picture settings are the page's `config.image` (the Images page of the settings). The
//! values a setting may have, and NovelAI's own defaults, are the tables of
//! `src/shared/providers.js` (`openchat_core::shared::novelai`).

use crate::config::Config;
use crate::error::LlmError;
use crate::js_compat::{number_value, to_number};
use crate::rules::novelai_is_v4_or_later;
use openchat_core::js_compat::{js_trim, truthy};
use openchat_core::shared::{NumberRange, novelai};
use openchat_core::t;
use serde_json::{Map, Value, json};

// NovelAI's "Heavy" undesired-content presets. The web client prepends them
// to the negative prompt itself (ucPreset only records the choice), so a bare
// API request without them draws noticeably worse images.
const NOVELAI_NEGATIVE_V4: &str = "blurry, lowres, error, film grain, scan artifacts, worst quality, bad quality, jpeg artifacts, \
very displeasing, chromatic aberration, multiple views, logo, too many watermarks, white blank page, blank page";
const NOVELAI_NEGATIVE_V3: &str = "nsfw, lowres, {bad}, error, fewer, extra, missing, worst quality, jpeg artifacts, bad quality, \
watermark, unfinished, displeasing, chromatic aberration, signature, extra digits, artistic error, username, scan, [abstract]";

/// `value` brought into `range`, or `fallback` where it is no number.
fn clamp(value: f64, range: NumberRange, fallback: f64) -> f64 {
    if value.is_finite() { value.max(range.min).min(range.max) } else { fallback }
}

/// A seed for a picture that was given none: a random whole number from 0 up to, and not
/// including, 2^32 - 1 (NovelAI's seed is an unsigned 32-bit number).
fn random_seed() -> u32 {
    (uuid::Uuid::new_v4().as_u128() % 0xffff_ffff) as u32
}

/// NovelAI image request. The prompt is the newest user turn on its own: diffusion models take
/// tags/captions, not a chat transcript. Size, steps, guidance, sampler, and undesired content
/// come from config.image (the Images settings page), with NovelAI's own defaults filling any
/// gap and out-of-range values clamped rather than bounced as a 400. V4+ models read the
/// structured caption fields; V3 only the flat strings (the extra fields are ignored there).
///
/// Fails with `errors.noImagePrompt` when no user message holds any text to draw.
pub(super) fn novelai_body(messages: &[Value], config: &Config) -> Result<Value, LlmError> {
    let prompt = messages
        .iter()
        .rev()
        .filter(|m| m.get("role").and_then(Value::as_str) == Some("user"))
        .find_map(|m| Some(js_trim(m.get("content")?.as_str()?)).filter(|text| !text.is_empty()))
        .ok_or_else(|| LlmError::new(t!("errors.noImagePrompt")))?;

    let tables = novelai();
    let defaults = &tables.defaults;
    // A setting the page sent, null included, stands in for the default; one it left out does
    // not. A null then reads as a value that is not valid, and each setting below says what
    // that becomes.
    let given = |key: &str| config.get("image").and_then(Value::as_object).and_then(|image| image.get(key));

    let size_id = given("size").map_or(defaults.size.as_str(), |size| size.as_str().unwrap_or(""));
    let size = tables.sizes.get(size_id).or_else(|| tables.sizes.get(&defaults.size)).copied();
    let uc_preset = given("ucPreset").map_or(defaults.uc_preset, |on| truthy(Some(on)));
    let own_negative = given("negativePrompt").map_or(defaults.negative_prompt.as_str(), |text| text.as_str().unwrap_or(""));
    let scale = given("scale").map_or(defaults.scale, |scale| to_number(Some(scale)));
    let steps = given("steps").map_or(f64::from(defaults.steps), |steps| to_number(Some(steps)));
    let sampler = given("sampler")
        .map_or(Some(defaults.sampler.as_str()), Value::as_str)
        .filter(|id| tables.samplers.get(*id).is_some_and(|name| !name.is_empty()))
        .unwrap_or(&defaults.sampler);

    let model = config.model();
    let v4 = novelai_is_v4_or_later(&model);
    let preset = match (uc_preset, v4) {
        (false, _) => "",
        (true, true) => NOVELAI_NEGATIVE_V4,
        (true, false) => NOVELAI_NEGATIVE_V3,
    };
    let negative = [preset, js_trim(own_negative)].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", ");

    let seed = config.param("seed");
    let mut parameters = Map::new();
    let mut set = |key: &str, value: Value| {
        parameters.insert(key.to_owned(), value);
    };
    set("params_version", json!(3));
    set("width", json!(size.map(|size| size.width)));
    set("height", json!(size.map(|size| size.height)));
    set("scale", number_value(clamp(scale, tables.scale, defaults.scale)));
    set("sampler", json!(sampler));
    // The nearest whole number of steps, a half going up
    set("steps", number_value((clamp(steps, tables.steps, f64::from(defaults.steps)) + 0.5).floor()));
    set("n_samples", json!(1));
    set("ucPreset", json!(if uc_preset { 0 } else { 3 })); // 0 = Heavy, 3 = None (mirrors the web app's choice)
    set("qualityToggle", json!(true));
    set("seed", if to_number(seed) >= 0.0 { seed.cloned().unwrap_or(Value::Null) } else { json!(random_seed()) });
    set("negative_prompt", json!(negative));
    if v4 {
        set("v4_prompt", json!({ "caption": { "base_caption": prompt, "char_captions": [] }, "use_coords": false, "use_order": true }));
        set("v4_negative_prompt", json!({ "caption": { "base_caption": negative, "char_captions": [] } }));
    }

    let mut body = Map::new();
    body.insert("input".to_owned(), json!(prompt));
    if let Some(model) = config.get("model") {
        body.insert("model".to_owned(), model.clone());
    }
    body.insert("action".to_owned(), json!("generate"));
    body.insert("parameters".to_owned(), Value::Object(parameters));
    Ok(Value::Object(body))
}
