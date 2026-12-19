//! The few places where this port has to say what JavaScript would have done
//! with a value: what counts as white space, what counts as true, and how a
//! value reads when it is put into a string. They are here, in one place, so
//! that the code that came over from src/shared/cliAgents.js reads like it.

use serde_json::Value;

/// `value ?? …`, `if (value)`, `text.trim()`: the app's one reading of each.
pub(crate) use openchat_core::js::{present, trim, truthy};

/// The last `n` characters of `text`: the JavaScript `text.slice(-n)`, which
/// counts UTF-16 units and can cut a character outside the basic plane in
/// two. This one counts characters and never cuts one.
pub(crate) fn last_chars(text: &str, n: usize) -> &str {
    if n == 0 {
        return "";
    }
    match text.char_indices().rev().nth(n - 1) {
        Some((at, _)) => &text[at..],
        None => text,
    }
}

/// How a value reads in a template string (`${value}`).
pub(crate) fn string(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_owned(),
        Some(Value::Null) => "null".to_owned(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            // In a joined array null reads as nothing
            .map(|item| if item.is_null() { String::new() } else { string(Some(item)) })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_owned(),
    }
}

/// `value?.length ?? 0` for what a message keeps its attachments in: a list
/// has its items, a string its UTF-16 units, anything else has no length.
pub(crate) fn length(value: Option<&Value>) -> usize {
    match value {
        Some(Value::Array(items)) => items.len(),
        Some(Value::String(s)) => s.encode_utf16().count(),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn trims_what_javascript_trims() {
        assert_eq!(trim(" \t\r\n a b \u{a0}\u{feff}\u{2028}"), "a b");
        assert_eq!(trim("\u{85}a\u{85}"), "\u{85}a\u{85}");
        assert_eq!(trim(""), "");
    }

    #[test]
    fn the_last_characters_are_whole_ones() {
        assert_eq!(last_chars("hello", 3), "llo");
        assert_eq!(last_chars("hi", 5), "hi");
        assert_eq!(last_chars("a😀b😀", 2), "b😀");
        assert_eq!(last_chars("abc", 0), "");
    }

    #[test]
    fn truth_and_text_as_javascript_has_them() {
        for falsy in [json!(null), json!(false), json!(0), json!("")] {
            assert!(!truthy(Some(&falsy)), "{falsy}");
        }
        for truthy_value in [json!(true), json!(1), json!("0"), json!([]), json!({})] {
            assert!(truthy(Some(&truthy_value)), "{truthy_value}");
        }
        assert!(!truthy(None));
        assert_eq!(string(None), "undefined");
        assert_eq!(string(Some(&json!(null))), "null");
        assert_eq!(string(Some(&json!(12))), "12");
        assert_eq!(string(Some(&json!(["a", null, 2]))), "a,,2");
        assert_eq!(string(Some(&json!({"a": 1}))), "[object Object]");
        assert_eq!(length(Some(&json!([1, 2]))), 2);
        assert_eq!(length(Some(&json!("😀"))), 2);
        assert_eq!(length(Some(&json!({"length": 3}))), 0);
        assert_eq!(length(None), 0);
    }
}
