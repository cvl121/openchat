//! The conversation file as text: taking one apart, summing one up for the list, writing one,
//! and the two time formats its name and its header carry. Everything here works on text or on
//! one path it is given; which conversation is meant, and in which order operations run, is
//! the business of the module above.
//!
//! The fields of the header and of a message are described there too (`chats/mod.rs`). This
//! module reads only one of them, `mes`: a line is a message when it is a JSON object, and an
//! object whose `mes` is a string is a message even on the first line.

use crate::file_names::has_extension;
use crate::js_compat;
use crate::json_format::{Object, stringify};
use openchat_core::js_compat::parse_json;
use openchat_core::text::truncate_chars;
use serde::Serialize;
use serde_json::Value;
use std::fs::{self, Metadata, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

/// How much of a conversation's last message the list shows, in characters.
const PREVIEW_CHARS: usize = 120;

/// A conversation file, whatever the case of its extension (a file copied from elsewhere may say .JSONL).
pub(crate) fn is_chat_file(name: &str) -> bool {
    has_extension(name, ".jsonl")
}

/// The local time as conversation file names carry it: 2026-08-11@10h30m00s.
pub(super) fn chat_timestamp() -> String {
    chrono::Local::now().format("%Y-%m-%d@%Hh%Mm%Ss").to_string()
}

/// The time as a header's `create_date` has it: 2026-08-11T08:30:00.000Z.
pub(super) fn iso_now() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// The start of a message's text for the list. By characters, never half of
/// one (a plane-2 Han character, an emoji).
pub(super) fn preview_of(mes: Option<&Value>) -> String {
    match mes {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => truncate_chars(text, PREVIEW_CHARS).to_owned(),
        Some(other) => truncate_chars(&js_compat::string(other), PREVIEW_CHARS).to_owned(),
    }
}

/// Whether a line carries a message's text: its `mes` is a string. On the first line of a file
/// this is what tells a message from the header.
fn has_text(line: &Object) -> bool {
    line.get("mes").is_some_and(Value::is_string)
}

/// The whole text of a conversation file: the header on the first line, then one line for each
/// message, every line ended by a newline.
pub(super) fn chat_file_text<M: Serialize>(header: &Object, messages: &[M]) -> String {
    let mut text = stringify(header);
    for message in messages {
        text.push('\n');
        text.push_str(&stringify(message));
    }
    text.push('\n');
    text
}

/// A conversation file taken apart: its header, its messages, and how many
/// lines were neither.
///
/// Blank lines (by JavaScript's white space) are no lines. The first line that is left is the
/// header, unless it is itself a message ([`has_text`]): then the file has no header and the
/// header returned is empty. Every later line is a message when it is a JSON object; one whose
/// `mes` is missing or no string is given a string (empty for a missing or null one, its JSON
/// text otherwise), so that everything after this point can take `mes` to be text. A line that
/// is not JSON, or JSON but no object, is counted and left out.
pub(super) fn parse_chat(text: &str) -> (Object, Vec<Value>, u64) {
    let mut lines = text.split('\n').filter(|line| !js_compat::is_blank(line));
    // The first line is the header. A damaged one must not take the
    // conversation with it (the file would then fail to open and drop out of
    // the list for good), and a file with no header at all starts straight
    // with a message.
    let mut metadata = Object::new();
    let mut messages = Vec::new();
    let mut bad_lines = 0;
    if let Some(first) = lines.next() {
        match parse_json(first) {
            Ok(Value::Object(head)) => {
                if has_text(&head) {
                    messages.push(Value::Object(head));
                } else {
                    metadata = head;
                }
            }
            _ => bad_lines += 1,
        }
    }
    for line in lines {
        // Everything after this point takes a message to be an object with a
        // text. A line that is valid JSON but no object (null, a number) is as
        // unreadable as a broken one; a message without a text gets an empty
        // one. openchat-memory counts messages by the same rule.
        match parse_json(line) {
            Ok(Value::Object(mut message)) => {
                if !has_text(&message) {
                    let text = match message.get("mes") {
                        None | Some(Value::Null) => String::new(),
                        Some(other) => stringify(other),
                    };
                    message.insert("mes".to_owned(), Value::String(text));
                }
                messages.push(Value::Object(message));
            }
            _ => bad_lines += 1,
        }
    }
    (metadata, messages, bad_lines)
}

/// List-row data without parsing every message: the header, the number of
/// messages, the start of the last one.
///
/// The number is a count of lines, not of messages that [`parse_chat`] would return: every
/// line that is not blank counts, less the header. A line `parse_chat` reports as bad is
/// counted here, and "blank" is narrower here (spaces, tabs and carriage returns only, where
/// `parse_chat` goes by JavaScript's white space). For a file this app wrote the two agree.
pub(super) fn summarize(buf: &[u8]) -> (Object, u64, String) {
    // Lines are counted on the raw bytes and only the first and the last are
    // decoded: every conversation is summarized at launch, and decoding and
    // splitting each file whole is most of that cost.
    let blank = |line: &[u8]| line.iter().all(|byte| matches!(byte, b' ' | b'\t' | b'\r'));
    let mut count: u64 = 0;
    let mut first = None;
    let mut last = None;
    for line in buf.split(|byte| *byte == b'\n') {
        if !blank(line) {
            last = Some(line);
            first.get_or_insert(line);
            count += 1;
        }
    }
    let parsed = |line: &[u8]| parse_json(&String::from_utf8_lossy(line)).ok();
    // The header is read with parse_chat's tolerance: an unreadable one is an empty one
    let mut metadata = Object::new();
    if let Some(Value::Object(head)) = first.and_then(parsed) {
        if has_text(&head) {
            count += 1; // no header: the first line is a message too
        } else {
            metadata = head;
        }
    }
    let mut preview = String::new();
    if count > 1
        && let Some(Value::Object(message)) = last.and_then(parsed)
    {
        preview = preview_of(message.get("mes"));
    }
    (metadata, count.saturating_sub(1), preview)
}

/// Add one line to the end of a conversation file, and return the file's metadata as it is
/// after the write. A file that is missing or empty is given an empty header line first.
pub(super) fn append_line(path: &Path, line: &str) -> io::Result<Metadata> {
    // Every write lands at the end, and the tail can be inspected first
    let mut file = OpenOptions::new().read(true).append(true).create(true).open(path)?;
    let size = file.metadata()?.len();
    let lead = if size == 0 {
        // A missing or empty file has no header line; without one the first
        // message would be read back as the chat's metadata
        "{}\n"
    } else {
        // A crash mid-append leaves a partial last line; start a fresh one so
        // this message is not fused onto it and lost with it
        let mut last = [0u8; 1];
        file.seek(SeekFrom::Start(size - 1))?;
        file.read_exact(&mut last)?;
        if last[0] == b'\n' { "" } else { "\n" }
    };
    // In one piece: all of it or an error
    file.write_all(format!("{lead}{line}\n").as_bytes())?;
    drop(file);
    fs::metadata(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json_format::object;
    use serde_json::json;

    #[test]
    fn a_summary_counts_the_lines_after_the_header_and_previews_the_last_one() {
        let summary = |text: &str| summarize(text.as_bytes());
        assert_eq!(summary(""), (Object::new(), 0, String::new()));
        assert_eq!(summary("{\"title\":\"T\"}\n"), (object(json!({ "title": "T" })), 0, String::new()));
        // Blank lines (spaces, tabs, a carriage return) are no lines
        let (metadata, count, preview) = summary("{\"title\":\"T\"}\r\n\r\n \t\n{\"mes\":\"one\"}\r\n{\"mes\":\"two\"}\r\n");
        assert_eq!((metadata["title"].as_str(), count, preview.as_str()), (Some("T"), 2, "two"));
        // No header: the first line is a message, and the only one is the last
        assert_eq!(summary("{\"mes\":\"solo\"}\n"), (Object::new(), 1, "solo".to_owned()));
        // A damaged header is an empty one; a damaged last line has no preview
        assert_eq!(summary("{\"user_name\":\"U\",\"chat_met\n{\"mes\":\"here\"}\n"), (Object::new(), 1, "here".to_owned()));
        assert_eq!(summary("{}\n{\"mes\":\"a\"}\n{\"mes\":\"cut o"), (Object::new(), 2, String::new()));
        // The preview of a text that is no string is the value as it reads in a text, by characters
        assert_eq!(summary("{}\n{\"mes\":42}\n").2, "42");
        assert_eq!(summary("{}\n{\"mes\":null}\n").2, "");
        assert_eq!(summary("{}\nnull\n").2, "");
        assert_eq!(summary(&format!("{{}}\n{{\"mes\":\"{}\"}}\n", "😀".repeat(200))).2, "😀".repeat(120));
    }

    #[test]
    fn a_file_name_carries_the_local_time_and_a_header_the_utc_time_with_milliseconds() {
        let stamp = chat_timestamp();
        let shape: String = stamp.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
        assert_eq!(shape, "0000-00-00@00h00m00s");
        let iso: String = iso_now().chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
        assert_eq!(iso, "0000-00-00T00:00:00.000Z");
    }

    #[test]
    fn half_a_surrogate_pair_in_a_message_does_not_cost_the_line() {
        // A text cut in the middle of an emoji is written as an escape that is half a pair. The
        // line is still a message; the half reads as U+FFFD
        let (_, messages, bad_lines) = parse_chat("{}\n{\"mes\":\"cut \\ud83d\"}\n{\"mes\":\"\\\\\\ud83d\"}\n");
        assert_eq!(messages, [json!({ "mes": "cut \u{fffd}" }), json!({ "mes": "\\\u{fffd}" })]);
        assert_eq!(bad_lines, 0);
        // A line that is cut off itself stays unreadable
        assert_eq!(parse_chat("{}\ntruncated {\"name\": \"T\", \"is_us\n").2, 1);
    }

    #[test]
    fn a_file_is_its_header_and_one_line_for_each_message_each_ended_by_a_newline() {
        let header = object(json!({ "title": "T", "n": 1.0 }));
        assert_eq!(chat_file_text::<Value>(&header, &[]), "{\"title\":\"T\",\"n\":1}\n");
        assert_eq!(
            chat_file_text(&header, &[json!({ "mes": "a" }), json!({ "mes": "b" })]),
            "{\"title\":\"T\",\"n\":1}\n{\"mes\":\"a\"}\n{\"mes\":\"b\"}\n"
        );
    }
}
