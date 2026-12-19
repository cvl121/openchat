//! NovelAI: image-only.

use crate::support::{Heard, PNG, Server, config, start_mock_server, user, with_params};
use base64::Engine;
use openchat_core::http::Response;
use openchat_core::shared::provider;
use openchat_llm::{LlmErrorKind, fallback_model_ids};
use serde_json::json;

fn novelai(model: &str) -> serde_json::Value {
    config(json!({ "provider": "novelai", "model": model }))
}

#[tokio::test]
async fn novelai_newest_user_turn_is_the_prompt_zipped_pngs_arrive_via_on_image() {
    let server = start_mock_server();
    let heard = Heard::default();
    let messages = json!([
        { "role": "system", "content": "You are a helpful assistant." },
        { "role": "user", "content": "draw a cat" },
        { "role": "assistant", "content": "" },
        { "role": "user", "content": "  a red fox on a mossy rock  " },
        { "role": "system", "content": "[Reply in character]" },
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
    let server = start_mock_server();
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
async fn novelai_no_user_text_to_draw_and_provider_errors_surface_as_messages() {
    let server = start_mock_server();
    let err = server.send(json!([{ "role": "system", "content": "sys" }]), novelai("nai-diffusion-4-5-full")).await.unwrap_err();
    assert_eq!(err.kind, LlmErrorKind::Provider);
    assert!(err.message.contains("Nothing to draw"), "{}", err.message);
    assert_eq!(server.requests(), 0);
    let err = server.send(user("x"), novelai("bogus-model")).await.unwrap_err();
    assert_eq!((err.kind, err.status), (LlmErrorKind::Provider, 400));
    assert_eq!(err.message, "NovelAI error (400): Validation error: model bogus-model doesn't exist");
}

#[tokio::test]
async fn novelai_list_models_is_the_static_catalog_every_entry_an_image_model() {
    let server = start_mock_server();
    let models = server.llm.list_models(&config(json!({ "provider": "novelai" }))).await.unwrap();
    assert_eq!(models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), fallback_model_ids("novelai"));
    assert!(models.iter().all(|m| m.image_output));
    assert!(models.iter().any(|m| m.id == provider("novelai").unwrap().default_model));
    assert_eq!(models.iter().find(|m| m.id == "nai-diffusion-4-5-full").unwrap().name, "NAI Diffusion V4.5 Full");
    // Nothing was fetched for it
    assert_eq!(server.requests(), 0);
}

#[tokio::test]
async fn novelai_credits_report_anlas_connection_test_never_generates_bad_keys_are_flagged() {
    let server = start_mock_server();
    let cfg = config(json!({ "provider": "novelai" }));
    let credits = server.llm.get_credits(&cfg).await.unwrap();
    assert_eq!(credits, json!({ "unit": "anlas", "remaining": 13267 }));
    assert_eq!(credits.to_string(), r#"{"unit":"anlas","remaining":13267}"#);
    let result = server.llm.test_connection(&cfg).await.unwrap();
    assert!(result.ok);
    assert_eq!(result.sample, "13267 Anlas");
    assert!(server.last().url().ends_with("/user/subscription"));
    let err = server.llm.get_credits(&config(json!({ "provider": "novelai", "apiKey": "wrong" }))).await.unwrap_err();
    assert_eq!((err.kind, err.status), (LlmErrorKind::Provider, 401));
    assert!(err.message.contains("NovelAI rejected the API key"), "{}", err.message);
}

#[tokio::test]
async fn novelai_empty_key_fails_the_connection_test_as_a_rejected_key() {
    let server = start_mock_server();
    let err = server.llm.test_connection(&json!({ "provider": "novelai", "apiKey": "" })).await.unwrap_err();
    assert_eq!((err.kind, err.status, err.retryable), (LlmErrorKind::Provider, 401, Some(false)));
    assert_eq!(server.requests(), 0);
}

#[tokio::test]
async fn novelai_images_settings_drive_size_steps_guidance_sampler_and_undesired_content() {
    let server = start_mock_server();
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

#[tokio::test(start_paused = true)]
async fn novelai_a_200_that_is_not_a_usable_archive_fails_once_instead_of_re_generating() {
    let server = Server::answering(|_| Response::text(200, "this is not a zip archive at all"));
    let err = server.send(user("a cat"), novelai("nai-diffusion-4-5-full")).await.unwrap_err();
    assert_eq!((err.kind, err.status), (LlmErrorKind::Provider, 200));
    assert!(err.message.contains("malformed image archive"), "{}", err.message);
    assert_eq!(server.requests(), 1); // every retry would have spent Anlas
}

// --- Not in the JavaScript tests --------------------------------------------

#[tokio::test]
async fn novelai_the_whole_request_with_nothing_set_is_novelais_own_defaults() {
    let server = start_mock_server();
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
    // Steps given as text or with a fraction, a setting sent as null
    let image = json!({ "steps": "27.5", "scale": "2.25", "size": null, "negativePrompt": null });
    server.send(user("a cat"), config(json!({ "provider": "novelai", "model": "nai-diffusion-5-full", "image": image }))).await.unwrap();
    let parameters = &server.last().body["parameters"];
    assert_eq!((&parameters["steps"], &parameters["scale"], &parameters["width"]), (&json!(28), &json!(2.25), &json!(832)));
    // Never streamed, whatever the setting says
    assert_eq!(server.last().body.get("stream"), None);
}
