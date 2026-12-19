//! JavaScript's own rules, where a request or a result depends on them. The
//! page hands over `messages` and `config` as JSON and the providers are
//! strict about what they are sent, so "is this set", "is this more than
//! zero" and "how is this number written" are answered here the way
//! `src/main/llm.js` answers them.

use serde_json::Value;
use std::cmp::Ordering;

/// `value ?? …`, `if (value)`, `text.trim()`, `JSON.parse`: the app's one reading of each.
pub(crate) use openchat_core::js::{is_space as is_js_space, parse_json, present, trim, truthy};

/// `value?.length` being more than zero: a list or a string with something in it.
pub(crate) fn has_length(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::String(s)) => !s.is_empty(),
        _ => false,
    }
}

/// What a comparison (`value > 0`) or `Number(value)` makes of a value: a
/// missing one is NaN (every comparison false), null is 0.
pub(crate) fn to_number(value: Option<&Value>) -> f64 {
    match value {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => number_from_str(s),
        // A list or an object: nothing the page sends where a number belongs
        Some(_) => f64::NAN,
    }
}

/// `Number(text)`: the whole text must be a number (an empty one is 0).
pub(crate) fn number_from_str(text: &str) -> f64 {
    let text = trim(text);
    if text.is_empty() {
        return 0.0;
    }
    match text {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    for (prefix, radix) in [("0x", 16), ("0X", 16), ("0o", 8), ("0O", 8), ("0b", 2), ("0B", 2)] {
        if let Some(digits) = text.strip_prefix(prefix) {
            return u64::from_str_radix(digits, radix).map_or(f64::NAN, |n| n as f64);
        }
    }
    // Rust also reads "inf" and "nan", which JavaScript does not
    if !text.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-')) {
        return f64::NAN;
    }
    text.parse().unwrap_or(f64::NAN)
}

/// `parseFloat(value)`: the number a text begins with, NaN where it begins with none.
pub(crate) fn parse_float(value: &Value) -> f64 {
    match value {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => parse_float_prefix(s),
        _ => f64::NAN,
    }
}

fn parse_float_prefix(text: &str) -> f64 {
    let text = text.trim_start_matches(is_js_space);
    let bytes = text.as_bytes();
    let digits = |from: usize| bytes.get(from..).unwrap_or_default().iter().take_while(|b| b.is_ascii_digit()).count();
    let mut end = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    if text[end..].starts_with("Infinity") {
        return if bytes[0] == b'-' { f64::NEG_INFINITY } else { f64::INFINITY };
    }
    let whole = digits(end);
    end += whole;
    let mut fraction = 0;
    if bytes.get(end) == Some(&b'.') {
        fraction = digits(end + 1);
        if whole + fraction > 0 {
            end += 1 + fraction;
        }
    }
    if whole + fraction == 0 {
        return f64::NAN;
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        let exponent = digits(end + 1 + sign);
        if exponent > 0 {
            end += 1 + sign + exponent;
        }
    }
    text[..end].parse().unwrap_or(f64::NAN)
}

/// A computed number as JSON, written the way `JSON.stringify` writes it: a
/// whole number has no ".0" (serde_json would print the f64 `5.0` as `5.0`),
/// and NaN or an infinity is null.
pub(crate) fn number_value(n: f64) -> Value {
    if !n.is_finite() {
        Value::Null
    } else if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 {
        Value::from(n as i64)
    } else {
        serde_json::Number::from_f64(n).map_or(Value::Null, Value::Number)
    }
}

/// `${value}`: a value written into a URL, a header or a message.
pub(crate) fn display(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_owned(),
        Some(Value::Null) => "null".to_owned(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.as_f64().map_or_else(|| n.to_string(), |n| number_value(n).to_string()),
        Some(other) => other.to_string(),
    }
}

/// `value ?? ''` as text: what joins into a reply.
pub(crate) fn text_or_empty(value: Option<&Value>) -> String {
    match present(value) {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        other => display(other),
    }
}

/// The string a value is, or "" where it is no string.
pub(crate) fn str_of(value: Option<&Value>) -> &str {
    value.and_then(Value::as_str).unwrap_or("")
}

/// A response body as text, the way `response.text()` decodes it: UTF-8,
/// broken bytes replaced, a leading byte order mark dropped.
pub(crate) fn decode_body(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned()
}

// The order `localeCompare` puts ASCII in (the root collation of ICU, which
// the locales the app ships in share): white space, then punctuation in this
// order, then digits, then letters with each lower-case letter just ahead of
// its capital.
const COLLATION_ORDER: &str = "\t\n\u{b}\u{c}\r _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$0123456789";

fn collation_weight(c: char) -> Option<u32> {
    if c.is_ascii_alphabetic() {
        return Some(1000 + u32::from(c.to_ascii_lowercase()));
    }
    if c.is_ascii() {
        // The control characters that are not white space do not count at all
        return COLLATION_ORDER.find(c).map(|at| at as u32);
    }
    Some(10_000 + u32::from(c))
}

/// `a.localeCompare(b)` for the ids of models, which are ASCII: punctuation
/// sorts ahead of digits and letters, and case decides only between ids that
/// are otherwise the same. Sorting by bytes would put "GPT" ahead of "gemini"
/// and "model2" ahead of "model:free", and the model picker shows this order.
/// Characters outside ASCII sort after it by code point, which is not what
/// ICU does with them; no provider's ids have any.
pub(crate) fn locale_compare(a: &str, b: &str) -> Ordering {
    let weights = |s: &'_ str| s.chars().filter_map(collation_weight).collect::<Vec<_>>();
    let capitals = |s: &'_ str| s.chars().filter(|c| collation_weight(*c).is_some()).map(|c| c.is_ascii_uppercase()).collect::<Vec<_>>();
    weights(a).cmp(&weights(b)).then_with(|| capitals(a).cmp(&capitals(b)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_read_and_written_like_javascript() {
        assert_eq!(number_value(5.0).to_string(), "5");
        assert_eq!(number_value(7.5).to_string(), "7.5");
        assert_eq!(number_value(-0.0).to_string(), "0");
        assert_eq!(number_value(f64::NAN), Value::Null);
        assert_eq!(number_from_str(" 12 "), 12.0);
        assert_eq!(number_from_str(""), 0.0);
        assert_eq!(number_from_str("0x10"), 16.0);
        assert_eq!(number_from_str("1.5e2"), 150.0);
        assert!(number_from_str("nan").is_nan());
        assert!(number_from_str("inf").is_nan());
        assert!(number_from_str("Wed, 21 Oct 2026 07:28:00 GMT").is_nan());
        assert!(to_number(None).is_nan());
        assert_eq!(to_number(Some(&Value::Null)), 0.0);
        assert_eq!(to_number(Some(&json!("7.5"))), 7.5);
        assert_eq!(parse_float(&json!("0.0000025")), 0.000_002_5);
        assert_eq!(parse_float(&json!("-1")), -1.0);
        assert_eq!(parse_float(&json!("2 per token")), 2.0);
        assert_eq!(parse_float(&json!("5.")), 5.0);
        assert_eq!(parse_float(&json!(".5e1x")), 5.0);
        assert_eq!(parse_float(&json!("1e")), 1.0);
        assert!(parse_float(&json!("free")).is_nan());
        assert!(parse_float(&json!(".")).is_nan());
        assert_eq!(parse_float(&json!("-Infinity")), f64::NEG_INFINITY);
        assert_eq!(display(Some(&json!(128))), "128");
        assert_eq!(display(Some(&json!(5.0))), "5");
        assert_eq!(display(None), "undefined");
    }

    #[test]
    fn truthiness_and_trimming() {
        assert!(!truthy(None) && !truthy(Some(&json!(0))) && !truthy(Some(&json!(""))) && !truthy(Some(&Value::Null)));
        assert!(truthy(Some(&json!([]))) && truthy(Some(&json!("0"))) && truthy(Some(&json!(0.5))));
        assert_eq!(trim("\u{feff} a b\u{a0}\r\n"), "a b");
        assert_eq!(trim("\u{85}a"), "\u{85}a");
    }

    #[test]
    fn half_a_surrogate_pair_does_not_lose_the_payload() {
        assert_eq!(parse_json(r#"{"a":"\ud83d\ude00"}"#).unwrap(), json!({ "a": "😀" }));
        assert_eq!(parse_json(r#"{"a":"x\ud83d"}"#).unwrap(), json!({ "a": "x\u{fffd}" }));
        assert_eq!(parse_json(r#"{"a":"\ude00y"}"#).unwrap(), json!({ "a": "\u{fffd}y" }));
        assert_eq!(parse_json(r#"{"a":"\\ud83d"}"#).unwrap(), json!({ "a": "\\ud83d" }));
        assert_eq!(parse_json(r#"{"a":"\ud83d\ud83d\ude00"}"#).unwrap(), json!({ "a": "\u{fffd}😀" }));
        assert!(parse_json(r#"{"a":"\ud83d"#).is_err());
        assert!(parse_json("{oops").is_err());
    }

    #[test]
    fn sorts_like_locale_compare() {
        // This order is what Node prints for
        // list.sort((a, b) => a.localeCompare(b))
        let sorted = [
            "",
            "a b",
            "a_b",
            "a-b",
            "a:b",
            "a.b",
            "a/b",
            "a1",
            "ab",
            "aB",
            "Ab",
            "AB",
            "abc",
            "b",
            "gemini-2.5-flash",
            "GPT-4",
            "gpt-4-turbo",
            "gpt-4.1",
            "gpt-4o",
            "gpt-4o-mini",
            "model:free",
            "model2",
            "o3",
            "openai/gpt-4o",
            "openai/gpt-4o-mini",
            "openai/gpt-4o:extended",
        ];
        let mut shuffled = sorted.to_vec();
        shuffled.reverse();
        shuffled.sort_by(|a, b| locale_compare(a, b));
        assert_eq!(shuffled, sorted);
    }
}
