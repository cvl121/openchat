//! What the JavaScript store did by being JavaScript, spelled out: the files
//! on disk were written by `JSON.stringify` and read by `JSON.parse`, and the
//! documents in them (settings, messages, presets) were handled with the
//! language's own rules for truth, text and merging. A data folder must read
//! the same here, and a file written here must look as it did there.

use serde::Serialize;
use serde_json::ser::{Formatter, PrettyFormatter};
use serde_json::{Map, Number, Value};
use std::io;

/// A JSON object, in the order its keys were written.
pub(crate) type Object = Map<String, Value>;

/// The object inside `value`, or an empty one.
pub(crate) fn object(value: Value) -> Object {
    match value {
        Value::Object(map) => map,
        _ => Object::new(),
    }
}

// --- Writing ----------------------------------------------------------------

/// A number as JavaScript writes it: no ".0" on a whole one (`1`, not `1.0`),
/// plain digits up to 1e21, `1e+21` and `1e-7` beyond.
pub(crate) fn number(x: f64) -> String {
    if !x.is_finite() {
        return "null".to_owned(); // what JSON.stringify writes for NaN and the infinities
    }
    if x == 0.0 {
        return "0".to_owned();
    }
    // The shortest digits that read back as the same number, as in JavaScript
    let scientific = format!("{:e}", x.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let count = digits.len() as i32;
    // The decimal point sits after this many digits
    let point = exponent.parse::<i32>().unwrap_or(0) + 1;
    let zeros = |n: i32| "0".repeat(n.max(0) as usize);
    let mut out = String::new();
    if x < 0.0 {
        out.push('-');
    }
    if (count..=21).contains(&point) {
        out.push_str(&digits);
        out.push_str(&zeros(point - count));
    } else if (1..=21).contains(&point) {
        let (whole, fraction) = digits.split_at(point as usize);
        out.push_str(whole);
        out.push('.');
        out.push_str(fraction);
    } else if (-5..=0).contains(&point) {
        out.push_str("0.");
        out.push_str(&zeros(-point));
        out.push_str(&digits);
    } else {
        let (lead, rest) = digits.split_at(1);
        out.push_str(lead);
        if !rest.is_empty() {
            out.push('.');
            out.push_str(rest);
        }
        out.push('e');
        out.push(if point > 0 { '+' } else { '-' });
        out.push_str(&(point - 1).abs().to_string());
    }
    out
}

/// One-line JSON with JavaScript's numbers.
struct Compact;

impl Formatter for Compact {
    fn write_f64<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: f64) -> io::Result<()> {
        writer.write_all(number(value).as_bytes())
    }
}

/// Indented JSON (two spaces, as `JSON.stringify(value, null, 2)`) with JavaScript's numbers.
struct Pretty(PrettyFormatter<'static>);

impl Formatter for Pretty {
    fn write_f64<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: f64) -> io::Result<()> {
        writer.write_all(number(value).as_bytes())
    }
    fn begin_array<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.begin_array(writer)
    }
    fn end_array<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.end_array(writer)
    }
    fn begin_array_value<W: ?Sized + io::Write>(&mut self, writer: &mut W, first: bool) -> io::Result<()> {
        self.0.begin_array_value(writer, first)
    }
    fn end_array_value<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.end_array_value(writer)
    }
    fn begin_object<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.begin_object(writer)
    }
    fn end_object<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.end_object(writer)
    }
    fn begin_object_key<W: ?Sized + io::Write>(&mut self, writer: &mut W, first: bool) -> io::Result<()> {
        self.0.begin_object_key(writer, first)
    }
    fn begin_object_value<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.begin_object_value(writer)
    }
    fn end_object_value<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.0.end_object_value(writer)
    }
}

fn written(out: Vec<u8>, outcome: serde_json::Result<()>) -> String {
    // Writing into memory cannot fail, and every key of a JSON value is a string
    outcome.expect("a JSON value always serializes");
    String::from_utf8(out).expect("serde_json writes UTF-8")
}

/// `JSON.stringify(value)`: one line, the way every line of a conversation is written.
pub(crate) fn stringify<T: Serialize + ?Sized>(value: &T) -> String {
    let mut out = Vec::new();
    let outcome = value.serialize(&mut serde_json::Serializer::with_formatter(&mut out, Compact));
    written(out, outcome)
}

/// `JSON.stringify(value, null, 2)`: the way settings and presets are written.
pub(crate) fn stringify_pretty<T: Serialize + ?Sized>(value: &T) -> String {
    let mut out = Vec::new();
    let outcome = value.serialize(&mut serde_json::Serializer::with_formatter(&mut out, Pretty(PrettyFormatter::new())));
    written(out, outcome)
}

// --- Reading ----------------------------------------------------------------

/// `JSON.parse(text)`, `!!value`, `text.trim()`: the app's one reading of each.
pub(crate) use openchat_core::js::{parse_json as parse, trim, truthy};

// --- Values -----------------------------------------------------------------

/// The value when it is a whole number (`Number.isInteger`), as a float.
pub(crate) fn integer(value: Option<&Value>) -> Option<f64> {
    value?.as_f64().filter(|x| x.is_finite() && x.fract() == 0.0)
}

/// `String(value)`.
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

/// The value inside a template literal (`${value}`): a missing field is spelled out.
pub(crate) fn template(value: Option<&Value>) -> String {
    value.map_or_else(|| "undefined".to_owned(), string)
}

/// `{ ...value }`: the fields of an object. An array spreads into its indices
/// and a string into its characters; nothing else has fields of its own.
pub(crate) fn spread(value: Option<&Value>) -> Object {
    match value {
        Some(Value::Object(map)) => map.clone(),
        Some(Value::Array(items)) => items.iter().enumerate().map(|(i, item)| (i.to_string(), item.clone())).collect(),
        Some(Value::String(s)) => s.chars().enumerate().map(|(i, c)| (i.to_string(), Value::String(c.into()))).collect(),
        _ => Object::new(),
    }
}

/// `{ ...into, ...from }`: a key both have takes the later value and keeps its
/// place; new keys go to the end.
pub(crate) fn merge(into: &mut Object, from: Object) {
    for (key, value) in from {
        into.insert(key, value);
    }
}

/// `Object.keys(value ?? {})`.
pub(crate) fn keys(value: Option<&Value>) -> Vec<String> {
    spread(value).keys().cloned().collect()
}

/// Whole numbers held as floats (5.0) become integers (5), all the way down:
/// a value built here then equals the one read back from a file, where
/// JavaScript wrote `5`.
pub(crate) fn whole_numbers(value: &mut Value) {
    match value {
        Value::Number(n) if n.is_f64() => {
            if let Some(x) = n.as_f64().filter(|x| x.fract() == 0.0 && x.abs() < 9_007_199_254_740_992.0) {
                *n = Number::from(x as i64);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(whole_numbers),
        Value::Object(map) => map.values_mut().for_each(whole_numbers),
        _ => {}
    }
}

// --- Text -------------------------------------------------------------------

/// `!text.trim()`.
pub(crate) fn is_blank(text: &str) -> bool {
    trim(text).is_empty()
}

// --- Paths, as Node's `path` module takes them apart ---------------------------

/// `path.basename(name)` for the platform given: the last part of a path,
/// without the separators that follow it. On Windows both slashes separate,
/// and a drive letter is not part of the name.
fn basename_on(name: &str, windows: bool) -> &str {
    let mut rest = name;
    if windows {
        let bytes = rest.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            rest = &rest[2..];
        }
    }
    let separator = |c: char| c == '/' || (windows && c == '\\');
    let rest = rest.trim_end_matches(separator);
    match rest.rfind(separator) {
        Some(at) => &rest[at + 1..],
        None => rest,
    }
}

/// `path.basename(name)`.
pub(crate) fn basename(name: &str) -> &str {
    basename_on(name, cfg!(windows))
}

/// `path.extname(name)`: from the last dot of the last part of a path, the dot
/// included. A name that starts with its only dot (".hidden") has none.
pub(crate) fn extname(name: &str) -> &str {
    let base = basename(name);
    match base.rfind('.') {
        Some(dot) if dot > 0 && base != ".." => &base[dot..],
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_are_written_as_javascript_writes_them() {
        for (x, expected) in [
            (0.0, "0"),
            (-0.0, "0"),
            (1.0, "1"),
            (5.0, "5"),
            (2.5, "2.5"),
            (-0.5, "-0.5"),
            (0.1, "0.1"),
            (0.7, "0.7"),
            (0.000123, "0.000123"),
            (1e-6, "0.000001"),
            (1e-7, "1e-7"),
            (1.5e-7, "1.5e-7"),
            (-1e-10, "-1e-10"),
            (9_007_199_254_740_992.0, "9007199254740992"),
            (123_456_789_012_345_680_000.0, "123456789012345680000"),
            (1e21, "1e+21"),
            (1.25e22, "1.25e+22"),
            (1e300, "1e+300"),
            (1_734_567_890_123.457, "1734567890123.457"),
        ] {
            assert_eq!(number(x), expected);
        }
    }

    #[test]
    fn json_is_written_as_json_stringify_writes_it() {
        let value = json!({ "a": 1.0, "b": [1, 2.5, "x"], "c": {}, "d": [], "e": { "f": null, "g": true }, "h": "é\n\u{1}\u{2028}😀" });
        assert_eq!(
            stringify(&value),
            r#"{"a":1,"b":[1,2.5,"x"],"c":{},"d":[],"e":{"f":null,"g":true},"h":"é\n\u0001 😀"}"#.replace(' ', "\u{2028}")
        );
        assert_eq!(
            stringify_pretty(&value),
            "{\n  \"a\": 1,\n  \"b\": [\n    1,\n    2.5,\n    \"x\"\n  ],\n  \"c\": {},\n  \"d\": [],\n  \"e\": {\n    \"f\": null,\n    \"g\": true\n  },\n  \"h\": \"é\\n\\u0001\u{2028}😀\"\n}"
        );
        // Keys stay in the order they were written
        assert_eq!(stringify(&parse(r#"{"z":1,"a":2,"m":3}"#).unwrap()), r#"{"z":1,"a":2,"m":3}"#);
    }

    #[test]
    fn half_a_surrogate_pair_does_not_cost_the_line() {
        assert_eq!(parse(r#"{"mes":"cut \ud83d"}"#).unwrap(), json!({ "mes": "cut \u{fffd}" }));
        assert_eq!(parse(r#"{"mes":"\ude00 then \ud83d\ude00"}"#).unwrap(), json!({ "mes": "\u{fffd} then 😀" }));
        assert_eq!(parse(r#"{"mes":"\ud83d\ud83d\ude00"}"#).unwrap(), json!({ "mes": "\u{fffd}😀" }));
        // A backslash that is written out is not the start of an escape
        assert_eq!(parse(r#"{"mes":"\\ud83d"}"#).unwrap(), json!({ "mes": "\\ud83d" }));
        assert_eq!(parse(r#"{"mes":"\\\ud83d"}"#).unwrap(), json!({ "mes": "\\\u{fffd}" }));
        // What is broken otherwise stays broken
        assert!(parse(r#"{"mes":"\ud83d"#).is_err());
        assert!(parse("truncated {\"name\": \"T\", \"is_us").is_err());
    }

    #[test]
    fn truth_text_and_whole_numbers() {
        for falsy in [json!(null), json!(false), json!(0), json!(0.0), json!("")] {
            assert!(!truthy(Some(&falsy)), "{falsy}");
        }
        for truthful in [json!(true), json!(1), json!(-0.5), json!("0"), json!([]), json!({})] {
            assert!(truthy(Some(&truthful)), "{truthful}");
        }
        assert!(!truthy(None));

        assert_eq!(string(&json!([1, null, [2, "x"], {}])), "1,,2,x,[object Object]");
        assert_eq!(string(&json!(42)), "42");
        assert_eq!(string(&json!(2.0)), "2");
        assert_eq!(string(&json!(true)), "true");
        assert_eq!(template(None), "undefined");
        assert_eq!(template(Some(&json!(null))), "null");

        assert_eq!(integer(Some(&json!(2))), Some(2.0));
        assert_eq!(integer(Some(&json!(2.0))), Some(2.0));
        assert_eq!(integer(Some(&json!(-1))), Some(-1.0));
        assert_eq!(integer(Some(&json!(2.5))), None);
        assert_eq!(integer(Some(&json!("2"))), None);
        assert_eq!(integer(None), None);

        let mut value = json!({ "a": 5.0, "b": [1.5, 2.0], "c": 7 });
        whole_numbers(&mut value);
        assert_eq!(value, json!({ "a": 5, "b": [1.5, 2], "c": 7 }));
    }

    #[test]
    fn spread_and_merge_keep_the_first_place_of_a_key() {
        let mut into = object(json!({ "a": 1, "b": 2, "c": 3 }));
        merge(&mut into, object(json!({ "b": "two", "d": 4 })));
        assert_eq!(stringify(&into), r#"{"a":1,"b":"two","c":3,"d":4}"#);
        assert_eq!(stringify(&spread(Some(&json!(["x", "y"])))), r#"{"0":"x","1":"y"}"#);
        assert_eq!(stringify(&spread(Some(&json!("ab")))), r#"{"0":"a","1":"b"}"#);
        assert!(spread(Some(&json!(5))).is_empty());
        assert!(spread(None).is_empty());
        assert_eq!(keys(Some(&json!({ "openai": "k", "gemini": "k" }))), ["openai", "gemini"]);
    }

    #[test]
    fn trims_what_javascript_trims() {
        assert_eq!(trim(" \t\u{a0}\u{feff}x y\u{3000}\r\n"), "x y");
        assert!(is_blank(" \r"));
        assert!(!is_blank(" . "));
    }

    #[test]
    fn takes_a_path_apart_like_node() {
        assert_eq!(basename_on("/a/b/notes.md", false), "notes.md");
        assert_eq!(basename_on("a.txt/", false), "a.txt");
        assert_eq!(basename_on("/", false), "");
        assert_eq!(basename_on("a\\b.txt", false), "a\\b.txt");
        assert_eq!(basename_on("C:\\a\\b.txt\\", true), "b.txt");
        assert_eq!(basename_on("C:foo.txt", true), "foo.txt");
        assert_eq!(basename_on("C:", true), "");
        assert_eq!(basename_on("ab:c.txt", true), "ab:c.txt");
        assert_eq!(basename_on("\\\\srv\\share\\f.txt", true), "f.txt");

        assert_eq!(extname("note.txt "), ".txt ");
        assert_eq!(extname("archive.tar.gz"), ".gz");
        assert_eq!(extname("generated"), "");
        assert_eq!(extname(".hidden"), "");
        assert_eq!(extname("a/.b"), "");
        assert_eq!(extname("x/a.b/"), ".b");
        assert_eq!(extname(".."), "");
        assert_eq!(extname("a."), ".");
        assert_eq!(extname("..a.b"), ".b");
    }
}
