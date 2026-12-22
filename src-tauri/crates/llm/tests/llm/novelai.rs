//! NovelAI's image generation (`src/request/novelai.rs`, and `read_archive` in `src/send.rs`):
//! what a picture is asked for with, and how the archive that comes back is read. Its balance
//! is in `credits.rs`, its connection test in `connection_test.rs`, its model list in
//! `fallback_models.rs`.

use crate::support::{Heard, PNG, Server, config, every_provider, user, with_params};
use base64::Engine;
use openchat_core::http::Response;
use openchat_llm::LlmErrorKind;
use serde_json::json;

fn novelai(model: &str) -> serde_json::Value {
    config(json!({ "provider": "novelai", "model": model }))
}

#[tokio::test]
async fn novelai_newest_user_turn_is_the_prompt_zipped_pngs_arrive_via_on_image() {
    let server = every_provider();
    let heard = Heard::default();
    let messages = json!([
        { "role": "system", "content": "You are a helpful assistant." },
        { "role": "user", "content": "draw a cat" },
        { "role": "assistant", "content": "" },
        { "role": "user", "content": "  a red fox on a mossy rock  " },
        { "role": "system", "content": "[Answer briefly]" },
    ]);
    let text = server.send_to(messages, novelai("nai-diffusion-4-5-full"), &heard.callbacks()).await.unwrap();
    assert_eq!(text, "");
    assert_eq!(heard.finish().as_deref(), Some("stop"));
    assert_eq!(heard.images(), [format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(PNG))]);
    let seen = server.last();
    assert!(seen.url().ends_with("/ai/generate-image"));
    assert_eq!(seen.header("authorization"), Some("Bearer test-key"));
    let body = seen.body;
    assert_eq!(body["input"], "a red fox on a mossy rock");
    assert_eq!(body["model"], "nai-diffusion-4-5-full");
    assert_eq!(body["action"], "generate");
    let parameters = &body["parameters"];
    assert_eq!(parameters["v4_prompt"]["caption"]["base_caption"], "a red fox on a mossy rock");
    assert!(parameters["negative_prompt"].as_str().unwrap().contains("lowres"));
    assert_eq!(parameters["v4_negative_prompt"]["caption"]["base_caption"], parameters["negative_prompt"]);
    assert_eq!(parameters["n_samples"], 1);
    // A whole number that is not negative, below 2^32
    assert!(parameters["seed"].as_u64().unwrap() < 0xffff_ffff);
}

#[tokio::test]
async fn novelai_v3_models_get_flat_prompts_only_a_fixed_seed_passes_through() {
    let server = every_provider();
    let cfg = with_params(novelai("nai-diffusion-3"), json!({ "seed": 42 }));
    server.send(user("a cat"), cfg).await.unwrap();
    let body = server.last().body;
    assert_eq!(body["input"], "a cat");
    assert_eq!(body["parameters"]["seed"], 42);
    assert_eq!(body["parameters"].get("v4_prompt"), None);
    assert_eq!(body["parameters"].get("v4_negative_prompt"), None);
    assert!(body["parameters"]["negative_prompt"].as_str().unwrap().starts_with("nsfw, lowres, {bad}"));
}

#[tokio::test]
async fn novelai_without_user_text_there_is_nothing_to_draw_and_no_request_is_made() {
    let server = every_provider();
    let err = server.send(json!([{ "role": "system", "content": "sys" }]), novelai("nai-diffusion-4-5-full")).await.unwrap_err();
    assert_eq!(err.kind, LlmErrorKind::Provider);
    assert!(err.message.contains("Nothing to draw"), "{}", err.message);
    assert_eq!(server.requests(), 0);
}

#[tokio::test]
async fn novelai_errors_surface_the_providers_own_message() {
    let server = every_provider();
    let err = server.send(user("x"), novelai("bogus-model")).await.unwrap_err();
    assert_eq!((err.kind, err.status), (LlmErrorKind::Provider, 400));
    assert_eq!(err.message, "NovelAI error (400): Validation error: model bogus-model doesn't exist");
}

#[tokio::test]
async fn novelai_images_settings_drive_size_steps_guidance_sampler_and_undesired_content() {
    let server = every_provider();
    let image = json!({ "size": "landscape", "steps": 40, "scale": 7.5, "sampler": "k_dpmpp_2m", "ucPreset": false, "negativePrompt": "text, watermark" });
    server.send(user("a cat"), config(json!({ "provider": "novelai", "model": "nai-diffusion-4-5-full", "image": image }))).await.unwrap();
    let p1 = &server.last().body["parameters"];
    assert_eq!(p1["width"], 1216);
    assert_eq!(p1["height"], 832);
    assert_eq!(p1["steps"], 40);
    assert_eq!(p1["scale"], 7.5);
    assert_eq!(p1["sampler"], "k_dpmpp_2m");
    assert_eq!(p1["negative_prompt"], "text, watermark"); // preset off: only the user's list
    assert_eq!(p1["ucPreset"], 3);
    assert_eq!(p1["v4_negative_prompt"]["caption"]["base_caption"], "text, watermark");
}

#[tokio::test]
async fn novelai_images_settings_out_of_range_are_clamped_and_unknown_ones_fall_back() {
    let server = every_provider();
    // Out-of-range or unknown values fall back / clamp instead of a 400 mid-chat
    let bad = json!({ "size": "huge", "steps": 999, "scale": -1, "sampler": "nope", "ucPreset": true, "negativePrompt": " extra " });
    server.send(user("a cat"), config(json!({ "provider": "novelai", "model": "nai-diffusion-4-5-full", "image": bad }))).await.unwrap();
    let p2 = &server.last().body["parameters"];
    assert_eq!(p2["width"], 832);
    assert_eq!(p2["steps"], 50);
    assert_eq!(p2["scale"], 0);
    assert_eq!(p2["sampler"], "k_euler_ancestral");
    assert!(p2["negative_prompt"].as_str().unwrap().starts_with("blurry, lowres"));
    assert!(p2["negative_prompt"].as_str().unwrap().ends_with(", extra"));
    assert_eq!(p2["ucPreset"], 0);
}

#[tokio::test]
async fn novelai_the_whole_request_with_nothing_set_is_novelais_own_defaults() {
    let server = every_provider();
    let cfg = with_params(novelai("nai-diffusion-3"), json!({ "seed": 7 }));
    server.send(user("a cat"), cfg).await.unwrap();
    // Whole numbers as whole numbers (the default guidance is 5, not 5.0), in the order the web app sends them
    assert_eq!(
        server.last().request.body_text(),
        format!(
            concat!(
                r#"{{"input":"a cat","model":"nai-diffusion-3","action":"generate","parameters":{{"params_version":3,"width":832,"height":1216,"#,
                r#""scale":5,"sampler":"k_euler_ancestral","steps":28,"n_samples":1,"ucPreset":0,"qualityToggle":true,"seed":7,"#,
                r#""negative_prompt":"{}"}}}}"#
            ),
            "nsfw, lowres, {bad}, error, fewer, extra, missing, worst quality, jpeg artifacts, bad quality, watermark, unfinished, \
             displeasing, chromatic aberration, signature, extra digits, artistic error, username, scan, [abstract]"
        )
    );
}

#[tokio::test]
async fn novelai_settings_given_as_text_or_null_are_read_as_numbers_or_defaults_and_nothing_is_streamed() {
    let server = every_provider();
    // Steps given as text or with a fraction, a setting sent as null
    let image = json!({ "steps": "27.5", "scale": "2.25", "size": null, "negativePrompt": null });
    server.send(user("a cat"), config(json!({ "provider": "novelai", "model": "nai-diffusion-5-full", "image": image }))).await.unwrap();
    let parameters = &server.last().body["parameters"];
    assert_eq!((&parameters["steps"], &parameters["scale"], &parameters["width"]), (&json!(28), &json!(2.25), &json!(832)));
    // Never streamed, whatever the setting says
    assert_eq!(server.last().body.get("stream"), None);
}

#[tokio::test(start_paused = true)]
async fn novelai_a_200_that_is_not_a_usable_archive_fails_once_instead_of_re_generating() {
    let server = Server::answering(|_| Response::text(200, "this is not a zip archive at all"));
    let err = server.send(user("a cat"), novelai("nai-diffusion-4-5-full")).await.unwrap_err();
    assert_eq!((err.kind, err.status), (LlmErrorKind::Provider, 200));
    assert!(err.message.contains("malformed image archive"), "{}", err.message);
    assert_eq!(server.requests(), 1); // every retry would have spent Anlas
}
