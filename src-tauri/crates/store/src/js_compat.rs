//! Reading the page's loosely typed values the way the page reads them.
//!
//! The documents the store keeps (settings, a conversation's header and messages, a preset) are
//! the page's, and the page is JavaScript. A field may be missing, null, or of another type
//! than expected, and the page decides what such a value means by JavaScript's rules: a number
//! put into a text reads `42`, a list reads `a,b`, a group of options that is no object has no
//! options. Where the store has to make the same decision (merging a settings file over the
//! defaults, writing a message into an exported Markdown file, taking over a foreign
//! conversation), it must come to the same answer, or the two sides disagree about one file.
//!
//! Each function here is one such rule. Its doc states the rule first, then the JavaScript
//! expression it is the equal of. The rules every crate needs (`truthy`, `js_trim`,
//! `parse_json`) are in `openchat_core::js_compat`; these are the ones only the store needs.
//! How a value is written to disk is a separate matter: see `json_format`.

use crate::json_format::{Object, number};
use openchat_core::js_compat::js_trim;
use serde_json::{Number, Value};

/// The value as a float, when it is a whole number (`2`, `2.0`, `-1`). `None` for a number
/// with a fraction, for anything that is no number (the text `"2"` included) and for a missing
/// value. JavaScript: `Number.isInteger(value)`.
pub(crate) fn whole_number(value: Option<&Value>) -> Option<f64> {
    value?.as_f64().filter(|x| x.is_finite() && x.fract() == 0.0)
}

/// The value as the text it reads as when it is put into a string: a string as it is, `null` as
/// `null`, a boolean as `true` or `false`, a number as `json_format::number` writes it, a list
/// as its items joined by commas (a null item as nothing), an object as `[object Object]`.
/// JavaScript: `String(value)`.
pub(crate) fn string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match n.as_f64() {
            Some(x) if !n.is_i64() && !n.is_u64() => number(x),
            _ => n.to_string(),
        },
        Value::String(s) => s.clone(),
        // Array.prototype.join: null is the empty string there
        Value::Array(items) => {
            items.iter().map(|item| if item.is_null() { String::new() } else { string(item) }).collect::<Vec<_>>().join(",")
        }
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

/// [`string`] of a field that may be missing: a missing one reads `undefined`, spelled out.
/// JavaScript: `${value}` inside a template literal. The Markdown export writes a message's
/// name and text this way, so a message without a name is exported as `**undefined**`: that is
/// what such a file has always held.
pub(crate) fn string_or_undefined(value: Option<&Value>) -> String {
    value.map_or_else(|| "undefined".to_owned(), string)
}

/// The fields of a value, as a new object. An object has its own; a list has its items under
/// their indices (`"0"`, `"1"`, …) and a string its characters likewise; a number, a boolean,
/// null and a missing value have none. So a group of options that is not an object contributes
/// nothing where it is merged. JavaScript: `{ ...value }`.
pub(crate) fn fields_of(value: Option<&Value>) -> Object {
    match value {
        Some(Value::Object(map)) => map.clone(),
        Some(Value::Array(items)) => items.iter().enumerate().map(|(i, item)| (i.to_string(), item.clone())).collect(),
        Some(Value::String(s)) => s.chars().enumerate().map(|(i, c)| (i.to_string(), Value::String(c.into()))).collect(),
        _ => Object::new(),
    }
}

/// Put every field of `from` into `into`. A key both have takes `from`'s value and keeps its
/// place in `into`; a new key goes to the end. JavaScript: `{ ...into, ...from }`.
pub(crate) fn merge(into: &mut Object, from: Object) {
    for (key, value) in from {
        into.insert(key, value);
    }
}

/// The names of a value's fields ([`fields_of`]), in their order. JavaScript:
/// `Object.keys(value ?? {})`.
pub(crate) fn field_names(value: Option<&Value>) -> Vec<String> {
    fields_of(value).keys().cloned().collect()
}

/// Turn every whole number that is held as a float (`5.0`) into an integer (`5`), all the way
/// down through lists and objects. A value built in Rust from a float then equals the same
/// value read back from a file, where it is written `5` and so read as an integer. Numbers
/// beyond 2^53, which a float no longer holds exactly, are left as they are.
pub(crate) fn whole_floats_to_integers(value: &mut Value) {
    match value {
        Value::Number(n) if n.is_f64() => {
            if let Some(x) = n.as_f64().filter(|x| x.fract() == 0.0 && x.abs() < 9_007_199_254_740_992.0) {
                *n = Number::from(x as i64);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(whole_floats_to_integers),
        Value::Object(map) => map.values_mut().for_each(whole_floats_to_integers),
        _ => {}
    }
}

/// Whether a text is empty or nothing but white space, by JavaScript's notion of white space
/// (`openchat_core::js_compat::js_trim`). JavaScript: `!text.trim()`.
pub(crate) fn is_blank(text: &str) -> bool {
    js_trim(text).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json_format::{object, stringify};
    use serde_json::json;

    #[test]
    fn a_value_reads_as_text_the_way_the_page_prints_it() {
        assert_eq!(string(&json!([1, null, [2, "x"], {}])), "1,,2,x,[object Object]");
        assert_eq!(string(&json!(42)), "42");
        assert_eq!(string(&json!(2.0)), "2");
        assert_eq!(string(&json!(true)), "true");
        assert_eq!(string_or_undefined(None), "undefined");
        assert_eq!(string_or_undefined(Some(&json!(null))), "null");
    }

    #[test]
    fn a_whole_number_is_one_whether_it_is_held_as_an_integer_or_a_float() {
        assert_eq!(whole_number(Some(&json!(2))), Some(2.0));
        assert_eq!(whole_number(Some(&json!(2.0))), Some(2.0));
        assert_eq!(whole_number(Some(&json!(-1))), Some(-1.0));
        assert_eq!(whole_number(Some(&json!(2.5))), None);
        assert_eq!(whole_number(Some(&json!("2"))), None);
        assert_eq!(whole_number(None), None);

        let mut value = json!({ "a": 5.0, "b": [1.5, 2.0], "c": 7 });
        whole_floats_to_integers(&mut value);
        assert_eq!(value, json!({ "a": 5, "b": [1.5, 2], "c": 7 }));
    }

    #[test]
    fn a_merged_key_keeps_its_first_place_and_only_objects_lists_and_strings_have_fields() {
        let mut into = object(json!({ "a": 1, "b": 2, "c": 3 }));
        merge(&mut into, object(json!({ "b": "two", "d": 4 })));
        assert_eq!(stringify(&into), r#"{"a":1,"b":"two","c":3,"d":4}"#);
        assert_eq!(stringify(&fields_of(Some(&json!(["x", "y"])))), r#"{"0":"x","1":"y"}"#);
        assert_eq!(stringify(&fields_of(Some(&json!("ab")))), r#"{"0":"a","1":"b"}"#);
        assert!(fields_of(Some(&json!(5))).is_empty());
        assert!(fields_of(None).is_empty());
        assert_eq!(field_names(Some(&json!({ "openai": "k", "gemini": "k" }))), ["openai", "gemini"]);
    }

    #[test]
    fn a_text_of_white_space_only_is_blank() {
        assert!(is_blank(" \r"));
        assert!(!is_blank(" . "));
    }
}
