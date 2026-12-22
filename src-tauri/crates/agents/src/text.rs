//! Two readings of text that this crate builds its messages with: the end of a long text, cut
//! between characters, and a JSON value of any type as words.

use serde_json::Value;

/// The last `n` characters of `text`, or all of it where it has no more. It counts characters
/// (Unicode scalar values), not bytes, so it never cuts one in half. The counterpart of
/// `openchat_core::text::truncate_chars`, which keeps the beginning.
pub(crate) fn last_chars(text: &str, n: usize) -> &str {
    if n == 0 {
        return "";
    }
    match text.char_indices().rev().nth(n - 1) {
        Some((at, _)) => &text[at..],
        None => text,
    }
}

/// How a value reads inside a sentence, whatever its type. Text is itself; a number or a boolean
/// reads as it is written. What should have been text and is not still reads as something, so
/// that a message naming it can always be made: a missing value is `undefined`, null is `null`,
/// a list is its items joined by commas (a null among them as nothing), an object is
/// `[object Object]`.
///
/// These are the words JavaScript's string conversion gives (`${value}`), so a message from this
/// side names an odd value the way a message made by the page does.
pub(crate) fn value_as_text(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_owned(),
        Some(Value::Null) => "null".to_owned(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items
            .iter()
            // In a joined array null reads as nothing
            .map(|item| if item.is_null() { String::new() } else { value_as_text(Some(item)) })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_last_characters_are_whole_ones() {
        assert_eq!(last_chars("hello", 3), "llo");
        assert_eq!(last_chars("hi", 5), "hi");
        assert_eq!(last_chars("a😀b😀", 2), "b😀");
        assert_eq!(last_chars("abc", 0), "");
    }

    #[test]
    fn a_value_of_any_type_reads_as_text() {
        assert_eq!(value_as_text(None), "undefined");
        assert_eq!(value_as_text(Some(&json!(null))), "null");
        assert_eq!(value_as_text(Some(&json!(12))), "12");
        assert_eq!(value_as_text(Some(&json!(["a", null, 2]))), "a,,2");
        assert_eq!(value_as_text(Some(&json!({"a": 1}))), "[object Object]");
    }
}
