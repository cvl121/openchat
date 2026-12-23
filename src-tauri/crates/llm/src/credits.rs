//! What is left to spend at a provider: the prepaid balance of the account a key belongs to.
//!
//! Two providers have an endpoint for it: OpenRouter (a balance in USD) and NovelAI (Anlas, the
//! currency of its image generation). The page shows the balance beside the provider's key; the
//! connection test uses NovelAI's as its proof that a key works (`connection_test.rs`).

use crate::Llm;
use crate::config::Config;
use crate::error::LlmError;
use crate::js_compat::{number_or_zero, number_value, or_zero};
use openchat_core::js_compat::{present, truthy};
use openchat_core::t;
use serde_json::{Map, Value, json};

impl Llm {
    /// Remaining prepaid balance for providers that expose one.
    /// OpenRouter: `{ total, used, remaining }` in USD.
    /// NovelAI: `{ unit: 'anlas', remaining }`, the image-generation currency
    /// (subscription allowance plus purchased), which has no USD total.
    /// Null if unsupported, and null without a key: nothing is asked then.
    ///
    /// Fails when the provider does not answer with the balance: with `errors.keyRejected` for
    /// NovelAI's 401 and 403, with `errors.creditsFailed` for any other status, and as
    /// `Llm::fetch_json` fails otherwise.
    pub async fn get_credits(&self, config: &Value) -> Result<Value, LlmError> {
        let config = Config::new(config);
        if !truthy(config.get("apiKey")) {
            return Ok(Value::Null);
        }
        let base = config.base_url();
        let bearer = vec![("Authorization", format!("Bearer {}", config.api_key()))];
        // `a + sign * b`, a missing amount counting as 0
        let plus = |a: Option<&Value>, b: Option<&Value>, sign: f64| number_value(number_or_zero(a) + sign * number_or_zero(b));
        match config.provider() {
            "novelai" => {
                let label = config.label();
                let error_for = move |status: u16| match status {
                    401 | 403 => t!("errors.keyRejected", label = label, status = status),
                    _ => t!("errors.creditsFailed", status = status),
                };
                let json = self.fetch_json(format!("{base}/user/subscription"), bearer, Some(&error_for)).await?;
                let steps = json.get("trainingStepsLeft");
                let left = |key: &str| steps.and_then(|steps| steps.get(key));
                let mut credits = Map::new();
                credits.insert("unit".to_owned(), json!("anlas"));
                credits.insert("remaining".to_owned(), plus(left("fixedTrainingStepsLeft"), left("purchasedTrainingSteps"), 1.0));
                Ok(Value::Object(credits))
            }
            "openrouter" => {
                let error_for = |status: u16| t!("errors.creditsFailed", status = status);
                let json = self.fetch_json(format!("{base}/credits"), bearer, Some(&error_for)).await?;
                let data = json.get("data");
                let total = present(data.and_then(|data| data.get("total_credits")));
                let used = present(data.and_then(|data| data.get("total_usage")));
                let mut credits = Map::new();
                credits.insert("total".to_owned(), or_zero(total));
                credits.insert("used".to_owned(), or_zero(used));
                credits.insert("remaining".to_owned(), plus(total, used, -1.0));
                Ok(Value::Object(credits))
            }
            _ => Ok(Value::Null),
        }
    }
}
