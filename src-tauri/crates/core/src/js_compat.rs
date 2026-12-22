//! JavaScript's reading of a value, where this side has to read it the same way.
//!
//! Two things on the other side of this code are JavaScript, and stay so:
//!
//! - The page. It sends loosely typed JSON (a field may be missing, null, a number where a
//!   string is expected), and it decides "is this set" and "is this blank" by JavaScript's rules
//!   before it sends. The Rust side has to come to the same answer.
//! - Data folders in the field. Versions before 0.10 were written in JavaScript, and the files
//!   they wrote (conversations as JSON lines, settings, presets) must keep reading the same: a
//!   line that counted as a message then counts as one now.
//!
//! So the contract of this module is: each function gives exactly what the JavaScript expression
//! in its doc comment gives, for every input. Where Rust's own notion differs (what `trim` takes
//! off, a string that holds half a surrogate pair), JavaScript's wins. Every crate uses these
//! and none keeps a variant of its own, so that the same line is read the same way everywhere.
//!
//! A crate built on this one keeps the JavaScript rules that only it needs (how a number is
//! written, `Number(text)`, `JSON.stringify`) in a module of its own, called `js_compat` like
//! this one.

use serde_json::Value;

/// Whether `c` is white space to JavaScript (`/\s/`, and what `String.prototype.trim` takes
/// off). Not quite Rust's `char::is_whitespace`: U+FEFF counts, U+0085 does not.
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
    )
}

/// `text.trim()`: `text` without the white space ([`is_js_space`]) at both ends.
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

/// Whether JavaScript takes the value for true in a condition (`!!value`): everything but
/// `false`, `null`, `0`, `NaN` and the empty string. A field that is not there (`None`) is
/// `undefined`, which is false.
pub fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// The left side of `value ?? fallback`: the value, unless it is missing or null. Unlike
/// [`truthy`], `0`, `false` and the empty string are values and stay.
pub fn present(value: Option<&Value>) -> Option<&Value> {
    value.filter(|v| !v.is_null())
}

/// The code unit of the `\uXXXX` escape that starts at `at`, if one does.
fn escape_unit(bytes: &[u8], at: usize) -> Option<u32> {
    let escape = bytes.get(at..at + 6)?;
    if &escape[..2] != b"\\u" {
        return None;
    }
    u32::from_str_radix(std::str::from_utf8(&escape[2..]).ok()?, 16).ok()
}

/// `text` with every surrogate escape that has no partner replaced by
/// `\ufffd`, or `None` when there is none.
fn without_lone_surrogates(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut copied = 0;
    let mut changed = false;
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != b'\\' {
            at += 1;
            continue;
        }
        let Some(unit) = escape_unit(bytes, at) else {
            at += 2; // another escape ("\\", "\n"): its second character is not the start of one
            continue;
        };
        let pair = (0xd800..0xdc00).contains(&unit) && escape_unit(bytes, at + 6).is_some_and(|low| (0xdc00..0xe000).contains(&low));
        if pair {
            at += 12;
        } else if (0xd800..0xe000).contains(&unit) {
            out.push_str(&text[copied..at]);
            out.push_str("\\ufffd");
            at += 6;
            copied = at;
            changed = true;
        } else {
            at += 6;
        }
    }
    if !changed {
        return None;
    }
    out.push_str(&text[copied..]);
    Some(out)
}

/// `JSON.parse(text)`. One thing JavaScript reads and Rust cannot hold: half of a surrogate pair
/// written as an escape (`"\ud83d"`). JavaScript writes one when a text was cut by UTF-16 unit in
/// the middle of an emoji, and a provider sends one when it cuts a streamed emoji in two. Such a
/// half is read as U+FFFD, so the line it is in is not lost over it. Every reader of a
/// conversation's lines uses this function: a line counts as a message for all of them or for
/// none.
pub fn parse_json(text: &str) -> serde_json::Result<Value> {
    match serde_json::from_str(text) {
        Err(err) if text.contains("\\u") => match without_lone_surrogates(text) {
            Some(repaired) => serde_json::from_str(&repaired),
            None => Err(err),
        },
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn trims_what_javascript_trims() {
        assert_eq!(js_trim(" \t\n\u{feff}a b\u{3000}\u{a0}"), "a b");
        assert_eq!(js_trim("\r\u{2028}a\u{2028}\r"), "a");
        assert_eq!(js_trim("\u{85}a\u{85}"), "\u{85}a\u{85}");
        assert_eq!(js_trim("\u{200b}a"), "\u{200b}a"); // a zero-width space is not white space
        assert_eq!(js_trim(""), "");
    }

    #[test]
    fn truth_is_javascripts() {
        for falsy in [json!(null), json!(false), json!(0), json!(0.0), json!("")] {
            assert!(!truthy(Some(&falsy)), "{falsy}");
        }
        for truthy_value in [json!(true), json!(1), json!(-0.5), json!("0"), json!(" "), json!([]), json!({})] {
            assert!(truthy(Some(&truthy_value)), "{truthy_value}");
        }
        assert!(!truthy(None));
        assert_eq!(present(Some(&json!(null))), None);
        assert_eq!(present(Some(&json!(0))), Some(&json!(0)));
        assert_eq!(present(None), None);
    }

    #[test]
    fn half_a_surrogate_pair_is_read_as_the_replacement_character() {
        assert_eq!(parse_json(r#"{"mes":"cut \ud83d"}"#).unwrap(), json!({ "mes": "cut \u{fffd}" }));
        assert_eq!(parse_json(r#""\ude00 tail""#).unwrap(), json!("\u{fffd} tail"));
        assert_eq!(parse_json(r#""\ud83d\ud83d\ude00""#).unwrap(), json!("\u{fffd}😀"));
        // An escaped backslash in front of the half does not hide it
        assert_eq!(parse_json(r#"{"mes":"\\\ud83d"}"#).unwrap(), json!({ "mes": "\\\u{fffd}" }));
        // A whole pair, and text that only looks like an escape, are left alone
        assert_eq!(parse_json(r#""\ud83d\ude00""#).unwrap(), json!("😀"));
        assert_eq!(parse_json(r#""a\\ud83d""#).unwrap(), json!("a\\ud83d"));
        assert_eq!(parse_json(r#"{"a":1}"#).unwrap(), json!({ "a": 1 }));
        // What is not JSON still is not
        assert!(parse_json(r#"{"mes":"\ud83d"#).is_err());
        assert!(parse_json("not json \\u").is_err());
        assert!(parse_json("").is_err());
    }
}
