//! How the store writes JSON to disk, and the type it holds a JSON object in.
//!
//! The invariant: every file the store writes is JSON exactly as JavaScript's `JSON.stringify`
//! writes it. Keys stay in the order they were set, a whole number has no fraction (`1`, never
//! `1.0`), and a number too large or too small for plain digits is written `1e+21`, `1e-7`.
//!
//! It holds for three reasons, all of them true today:
//! - The documents are the page's (settings, a conversation's header and messages, a preset),
//!   and the page is JavaScript: what it reads back must equal what it sent.
//! - Data folders in the field hold files that versions before 0.10 wrote with
//!   `JSON.stringify`. A file that is read and written back unchanged must come out with the
//!   same bytes, or every such file would be rewritten in a new dialect the first time it is
//!   touched.
//! - A conversation file is SillyTavern's chat format, and other programs read it.
//!
//! Two layouts are in use:
//! - [`stringify()`]: everything on one line. Each line of a conversation file is one.
//! - [`stringify_pretty`]: indented by two spaces, no newline at the end. `settings.json`, a
//!   preset file and an exported preset are written this way.
//!
//! `serde_json` already agrees with `JSON.stringify` on strings (which characters are escaped,
//! and how); it differs on numbers held as floats, which is what [`number`] and the two
//! formatters below put right. Key order is kept because the workspace builds `serde_json` with
//! its `preserve_order` feature: do not turn that off.
//!
//! Reading is not here: every reader uses `openchat_core::js_compat::parse_json`.

use serde::Serialize;
use serde_json::ser::{Formatter, PrettyFormatter};
use serde_json::{Map, Value};
use std::io;

/// A JSON object, in the order its keys were written.
pub(crate) type Object = Map<String, Value>;

/// The object inside `value`, or an empty one when `value` is anything else.
pub(crate) fn object(value: Value) -> Object {
    match value {
        Value::Object(map) => map,
        _ => Object::new(),
    }
}

/// A number as JavaScript writes it: no ".0" on a whole one (`1`, not `1.0`), plain digits up
/// to 1e21, `1e+21` and `1e-7` beyond, and the shortest digits that read back as the same
/// number. `null` for NaN and the infinities, which JSON cannot hold.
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
/// Everything but the numbers is `serde_json`'s own pretty formatter.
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

/// The text a serializer wrote into `out`.
fn written(out: Vec<u8>, outcome: serde_json::Result<()>) -> String {
    // Writing into memory cannot fail, and every key of a JSON value is a string
    outcome.expect("a JSON value always serializes");
    String::from_utf8(out).expect("serde_json writes UTF-8")
}

/// `value` as JSON on one line (`JSON.stringify(value)`): the way every line of a conversation
/// file is written.
pub(crate) fn stringify<T: Serialize + ?Sized>(value: &T) -> String {
    let mut out = Vec::new();
    let outcome = value.serialize(&mut serde_json::Serializer::with_formatter(&mut out, Compact));
    written(out, outcome)
}

/// `value` as JSON indented by two spaces, with no newline at the end
/// (`JSON.stringify(value, null, 2)`): the way settings and presets are written.
pub(crate) fn stringify_pretty<T: Serialize + ?Sized>(value: &T) -> String {
    let mut out = Vec::new();
    let outcome = value.serialize(&mut serde_json::Serializer::with_formatter(&mut out, Pretty(PrettyFormatter::new())));
    written(out, outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use openchat_core::js_compat::parse_json;
    use serde_json::json;

    #[test]
    fn a_number_is_written_without_a_needless_fraction_and_with_an_exponent_only_beyond_21_digits() {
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
        assert_eq!(stringify(&parse_json(r#"{"z":1,"a":2,"m":3}"#).unwrap()), r#"{"z":1,"a":2,"m":3}"#);
    }
}
