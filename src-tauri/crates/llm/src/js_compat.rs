//! How this crate reads loosely typed JSON: the page's `config` and `messages`, and what a
//! provider answers.
//!
//! The page is JavaScript. A number in its `config` may arrive as a number, as text or not at
//! all, and the page has already decided "is this sampler on" and "is there a seed" by
//! JavaScript's rules before it sends. The providers are strict about what they are sent, so
//! this side has to come to the same answers, and has to write a number the way the page wrote
//! it (`5`, never `5.0`). The same holds for the providers' answers, which name a price as text
//! in one list and as a number in the next.
//!
//! Each function here states its rule first and then the JavaScript expression it is equal to,
//! for every input. `openchat_core::js_compat` holds the readings every crate needs (truth,
//! `??`, `trim`, `JSON.parse`); this module holds the ones only a request to a provider needs
//! (numbers, and a value written as text).

use openchat_core::js_compat::{is_js_space, js_trim, present};
use serde_json::Value;

/// Whether a value is a list or a text with something in it. A missing value, a number or an
/// object is not. (`value?.length > 0`, for the values the page sends.)
pub(crate) fn has_length(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::String(s)) => !s.is_empty(),
        _ => false,
    }
}

/// A value as the number a comparison takes it for. A missing value is NaN, so that every
/// comparison with it is false; null is 0; true is 1; text is read by [`number_from_str`].
/// (`Number(value)`, which is also what `value > 0` compares.)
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

/// A text as a number, where the whole text has to be one: white space around it is ignored,
/// an empty text is 0, and anything that is not a number through to its end is NaN.
/// (`Number(text)`.)
pub(crate) fn number_from_str(text: &str) -> f64 {
    let text = js_trim(text);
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
    // Rust's own parser also reads "inf" and "nan", which are no numbers by this rule
    if !text.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-')) {
        return f64::NAN;
    }
    text.parse().unwrap_or(f64::NAN)
}

/// The number a value begins with: a number as it is, a text up to the first character that
/// cannot belong to a number ("2 per token" is 2), and NaN where it begins with none.
/// (`parseFloat(value)`.) A provider's model list names its prices this way.
pub(crate) fn parse_float(value: &Value) -> f64 {
    match value {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => parse_float_prefix(s),
        _ => f64::NAN,
    }
}

/// [`parse_float`] for a text: leading white space, a sign, digits, a fraction, an exponent;
/// whatever follows is ignored.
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

/// A computed number as JSON: a whole number is written without a fraction (serde_json would
/// print the f64 `5.0` as `5.0`), and NaN or an infinity is null. (How `JSON.stringify` writes
/// a number, which is how the page reads and compares what it gets back.)
pub(crate) fn number_value(n: f64) -> Value {
    if !n.is_finite() {
        Value::Null
    } else if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_992.0 {
        Value::from(n as i64)
    } else {
        serde_json::Number::from_f64(n).map_or(Value::Null, Value::Number)
    }
}

/// A value as the text that goes into a URL, a header or a message: a text as it is, a number
/// as [`number_value`] writes it, a missing value as "undefined" and null as "null".
/// (`` `${value}` ``, for everything but lists and objects, which are written as JSON.)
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

/// A value as text that is joined into a reply: nothing for a missing value or null, otherwise
/// as [`display`] writes it. (`value ?? ''`, as text.)
pub(crate) fn text_or_empty(value: Option<&Value>) -> String {
    match present(value) {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        other => display(other),
    }
}

/// The text a value is, or "" where it is missing or no text. Unlike [`display`], a number is
/// not turned into text: this is for fields that are compared with a known word.
pub(crate) fn str_of(value: Option<&Value>) -> &str {
    value.and_then(Value::as_str).unwrap_or("")
}

/// A value as a number in a sum, where a missing value or null counts as 0 and anything else is
/// read by [`to_number`]. (`Number(value ?? 0)`.)
pub(crate) fn number_or_zero(value: Option<&Value>) -> f64 {
    present(value).map_or(0.0, |value| to_number(Some(value)))
}

/// A value as it came, or the number 0 where it is missing or null. (`value ?? 0`.)
pub(crate) fn or_zero(value: Option<&Value>) -> Value {
    present(value).cloned().unwrap_or_else(|| Value::from(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn number_value_writes_a_whole_number_without_a_fraction_and_what_is_no_number_as_null() {
        assert_eq!(number_value(5.0).to_string(), "5");
        assert_eq!(number_value(7.5).to_string(), "7.5");
        assert_eq!(number_value(-0.0).to_string(), "0");
        assert_eq!(number_value(f64::NAN), Value::Null);
    }

    #[test]
    fn number_from_str_takes_the_whole_text_or_nothing() {
        assert_eq!(number_from_str(" 12 "), 12.0);
        assert_eq!(number_from_str(""), 0.0);
        assert_eq!(number_from_str("0x10"), 16.0);
        assert_eq!(number_from_str("1.5e2"), 150.0);
        assert!(number_from_str("nan").is_nan());
        assert!(number_from_str("inf").is_nan());
        assert!(number_from_str("Wed, 21 Oct 2026 07:28:00 GMT").is_nan());
    }

    #[test]
    fn to_number_reads_a_missing_value_as_nan_and_null_as_zero() {
        assert!(to_number(None).is_nan());
        assert_eq!(to_number(Some(&Value::Null)), 0.0);
        assert_eq!(to_number(Some(&json!("7.5"))), 7.5);
    }

    #[test]
    fn parse_float_takes_the_number_a_text_begins_with() {
        assert_eq!(parse_float(&json!("0.0000025")), 0.000_002_5);
        assert_eq!(parse_float(&json!("-1")), -1.0);
        assert_eq!(parse_float(&json!("2 per token")), 2.0);
        assert_eq!(parse_float(&json!("5.")), 5.0);
        assert_eq!(parse_float(&json!(".5e1x")), 5.0);
        assert_eq!(parse_float(&json!("1e")), 1.0);
        assert!(parse_float(&json!("free")).is_nan());
        assert!(parse_float(&json!(".")).is_nan());
        assert_eq!(parse_float(&json!("-Infinity")), f64::NEG_INFINITY);
    }

    #[test]
    fn display_writes_a_whole_number_without_a_fraction_and_a_missing_value_as_undefined() {
        assert_eq!(display(Some(&json!(128))), "128");
        assert_eq!(display(Some(&json!(5.0))), "5");
        assert_eq!(display(None), "undefined");
    }
}
