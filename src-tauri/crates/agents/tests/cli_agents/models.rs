//! The two calls an agent answers the way a provider does besides a reply: the model list and
//! Settings → Test Connection.

use crate::support::{Bench, Script, claude_stream};
use serde_json::{Value, json};

#[test]
fn list_models_names_what_the_table_has_for_the_program_and_nothing_for_anything_else() {
    let bench = Bench::on();
    let models = bench.agents.list_models(&json!({ "provider": "claude-code" }));
    assert_eq!(serde_json::to_value(&models).unwrap(), json!([{ "id": "sonnet" }, { "id": "opus" }, { "id": "haiku" }]));
    assert_eq!(bench.agents.list_models(&json!({ "provider": "codex-cli" })), []);
    assert_eq!(bench.agents.list_models(&json!({ "provider": "openai" })), []);
    assert_eq!(bench.agents.list_models(&Value::Null), []);
}

#[tokio::test]
async fn test_connection_asks_the_program_and_answers_with_ok_the_time_it_took_and_a_sample() {
    let bench = Bench::on();
    bench.fake.script(Script::says(claude_stream("ok")));
    let result = bench.agents.test_connection(&json!({ "provider": "claude-code" })).await.unwrap();
    assert!(result.ok);
    assert_eq!(result.sample, "ok");
    let seen = serde_json::to_value(&result).unwrap();
    assert_eq!(seen["ok"], true);
    assert_eq!(seen["sample"], "ok");
    assert!(seen["latencyMs"].as_u64().is_some());
    assert_eq!(seen.as_object().unwrap().len(), 3);
}
