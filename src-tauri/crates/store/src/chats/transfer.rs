//! Conversations going out of the data folder and coming into it: export as Markdown or as the
//! file itself, and import of a `.jsonl` file the user picked.
//!
//! An exported `.jsonl` is a copy of the conversation file, so importing it gives the
//! conversation back, with the header fields this app owns ([`own_metadata`]). An import also
//! takes files that SillyTavern or another program wrote in the same format, and those are
//! read with more suspicion than a file of the data folder: see [`read_foreign_chat`].
//!
//! Every destination and every source path here is one the user picked in a native dialog; the
//! app's commands see to that before they call.

use super::format::{chat_file_text, chat_timestamp, iso_now};
use super::tombstone_key;
use crate::Store;
use crate::file_names::short_id;
use crate::js_compat;
use crate::json_format::{Object, object};
use openchat_core::data_folder::{listed_child, write_file_atomic};
use openchat_core::filenames::sanitize_filename;
use openchat_core::js_compat::{parse_json, truthy};
use openchat_core::shared::{chat_provider_ids, is_cli_agent};
use openchat_core::sync::lock;
use openchat_core::{Result, t};
use serde::Serialize;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

/// What an import made: the new conversation's file name, and how many lines
/// could not be read as messages and were left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedChat {
    /// The name of the new conversation's file.
    pub file: String,
    /// How many lines of the source were not JSON, or JSON without a message's text, and were
    /// left out. Zero for a file that was read whole.
    pub bad_lines: u64,
}

/// What this app itself keeps in a conversation's header (title,
/// instructions, model, compression summary), taken from an imported one: an
/// exported conversation comes back as it was. Anything of another shape is
/// left out. The summary stands in for messages by their index, so it is only
/// good when every message of the file was read (`complete`).
///
/// Field by field:
/// - `title`: a string that is not blank.
/// - `authorsNote` (the conversation's instructions): its `text` a string that is not blank;
///   its `depth` a whole number from 0 up, else 4.
/// - `model`: `provider` and `model` both strings, and the provider one this app can chat
///   with (a provider of the table, or a command-line agent).
/// - `summary`: only when `complete`; its `text` a string that is not blank and its
///   `upToIndex` a whole number from 1 to `message_count`.
fn own_metadata(header: &Object, message_count: usize, complete: bool) -> Object {
    let mut own = Object::new();
    let filled = |value: Option<&Value>| value.and_then(Value::as_str).filter(|text| !js_compat::is_blank(text)).map(str::to_owned);
    if let Some(title) = filled(header.get("title")) {
        own.insert("title".to_owned(), Value::String(title));
    }
    let note = header.get("authorsNote");
    if let Some(text) = filled(note.and_then(|note| note.get("text"))) {
        let depth =
            note.and_then(|note| note.get("depth")).filter(|depth| js_compat::whole_number(Some(depth)).is_some_and(|depth| depth >= 0.0));
        own.insert("authorsNote".to_owned(), json!({ "text": text, "depth": depth.cloned().unwrap_or(json!(4)) }));
    }
    let chosen = header.get("model");
    let provider = chosen.and_then(|chosen| chosen.get("provider")).and_then(Value::as_str);
    let model = chosen.and_then(|chosen| chosen.get("model")).and_then(Value::as_str);
    if let (Some(provider), Some(model)) = (provider, model)
        && (is_cli_agent(provider) || chat_provider_ids().contains(&provider))
    {
        own.insert("model".to_owned(), json!({ "provider": provider, "model": model }));
    }
    let summary = header.get("summary");
    let up_to = summary.and_then(|summary| summary.get("upToIndex"));
    if complete
        && let Some(text) = filled(summary.and_then(|summary| summary.get("text")))
        && let Some(up_to) =
            up_to.filter(|up_to| js_compat::whole_number(Some(up_to)).is_some_and(|index| index > 0.0 && index <= message_count as f64))
    {
        own.insert("summary".to_owned(), json!({ "text": text, "upToIndex": up_to }));
    }
    own
}

/// A conversation as [`read_foreign_chat`] reads it out of a file that is to be imported,
/// before anything is written.
#[derive(Debug, PartialEq)]
struct ForeignChat {
    /// The file's header line, as it is there; empty when the file has none.
    header: Object,
    /// The header's `user_name`, or `"User"` when it has none: the name of a user's message
    /// that carries no name of its own, and the new header's `user_name`.
    user_name: Value,
    /// The messages, each reduced to the fields an import keeps.
    messages: Vec<Object>,
    /// How many lines were not JSON, or JSON without a message's text, and were left out.
    bad_lines: u64,
}

/// Read the text of a `.jsonl` file that is to be imported into `folder`. Nothing is written
/// and no file is touched: this is the whole of an import's parsing.
///
/// The file comes from elsewhere, so it is read differently from a conversation of the data
/// folder (`parse_chat`):
/// - Blank lines are no lines, and a line that is not JSON is counted as bad and left out.
///   Truncated or interrupted files are common in large exports, and one bad line must not
///   cost the other thousand messages.
/// - The first line that is JSON is the header when it is an object with no `mes` key at all,
///   and also when it is a list (which has nothing a header would have, and is dropped).
///   Otherwise the file has no header and that line is read as a message. `parse_chat`
///   instead takes a first line for a message only when its `mes` is a string.
/// - A message is a line whose `mes` is a string. Any other line is counted as bad and left
///   out, where `parse_chat` would give it an empty text: an import must not invent messages.
/// - Of a message only the format's own fields are kept: `name` (when missing: the user's name
///   for a user's message, else `folder`, which is the assistant's name), `is_user` (as a
///   boolean), `mes`, `send_date` (empty when missing), `swipes` with `swipe_id` (each
///   alternative as text; a `swipe_id` that is no index into them becomes 0), and `extra` when
///   it is an object or a list.
///
/// Fails when the file holds no line at all, no line that is JSON, or no message. The two
/// messages for the latter name a line ("line 1 is not valid JSON", "line 2 has no message
/// text"); the number is fixed, not counted: it is where a reader of the file should look
/// first, the first line when nothing is JSON and the line after the header when nothing has a
/// text.
fn read_foreign_chat(text: &str, folder: &str) -> Result<ForeignChat> {
    let raw_lines: Vec<&str> = text.split('\n').filter(|line| !js_compat::is_blank(line)).collect();
    if raw_lines.is_empty() {
        return Err(t!("errors.chatFileEmpty").into());
    }
    // Tolerate malformed lines instead of discarding the whole chat: truncated
    // or interrupted files are common in large SillyTavern exports, and one bad
    // line shouldn't cost the other thousand messages.
    let mut parsed: Vec<Value> = raw_lines.iter().filter_map(|line| parse_json(line).ok()).collect();
    let mut bad_lines = (raw_lines.len() - parsed.len()) as u64;
    if parsed.is_empty() {
        return Err(t!("errors.notJSONLLine", line = 1).into());
    }
    // The first line is the header, unless it is a message itself (it has
    // a text) or no object at all
    let leads = match &parsed[0] {
        Value::Object(head) => !head.contains_key("mes"),
        // A list has no text either, and nothing a header would have
        Value::Array(_) => true,
        _ => false,
    };
    let header = if leads { object(parsed.remove(0)) } else { Object::new() };
    let user_name = match header.get("user_name") {
        None | Some(Value::Null) => json!("User"),
        Some(name) => name.clone(),
    };
    let mut messages = Vec::new();
    for line in &parsed {
        let Some(mes) = line.get("mes").and_then(Value::as_str) else {
            bad_lines += 1;
            continue;
        };
        let is_user = truthy(line.get("is_user"));
        let name = match line.get("name") {
            None | Some(Value::Null) if is_user => user_name.clone(),
            None | Some(Value::Null) => json!(folder),
            Some(name) => name.clone(),
        };
        let send_date = match line.get("send_date") {
            None | Some(Value::Null) => json!(""),
            Some(date) => date.clone(),
        };
        let mut out = object(json!({ "name": name, "is_user": is_user, "mes": mes, "send_date": send_date }));
        if truthy(line.get("is_system")) {
            out.insert("is_system".to_owned(), Value::Bool(true));
        }
        if let Some(swipes) = line.get("swipes").and_then(Value::as_array).filter(|swipes| !swipes.is_empty()) {
            out.insert("swipes".to_owned(), swipes.iter().map(js_compat::string).collect());
            let chosen =
                line.get("swipe_id").filter(|id| js_compat::whole_number(Some(id)).is_some_and(|id| id >= 0.0 && id < swipes.len() as f64));
            out.insert("swipe_id".to_owned(), chosen.cloned().unwrap_or(json!(0)));
        }
        if let Some(extra) = line.get("extra").filter(|extra| extra.is_object() || extra.is_array()) {
            out.insert("extra".to_owned(), extra.clone());
        }
        messages.push(out);
    }
    if messages.is_empty() {
        return Err(t!("errors.notJSONLNoText", line = 2).into());
    }
    Ok(ForeignChat { header, user_name, messages, bad_lines })
}

impl Store {
    /// Write a conversation as Markdown to a place the user picked: a heading with the
    /// header's `character_name` (the folder's name when it has none), then for each message
    /// its name in bold, its `send_date` in brackets and its text, with a rule between
    /// messages. A message without a name or a text is written with the word `undefined` in
    /// its place (`js_compat::string_or_undefined`).
    ///
    /// The file is written in one step but not atomically: `dest` is outside the data folder
    /// and the user's to overwrite. `Ok(true)` is the only success value; the page's command
    /// resolves to it.
    pub fn export_chat_markdown(&self, folder: &str, file: &str, dest: &Path) -> Result<bool> {
        let chat = self.load_chat(folder, file)?;
        let title = match chat.metadata.get("character_name") {
            None | Some(Value::Null) => folder.to_owned(),
            Some(name) => js_compat::string(name),
        };
        let mut out = format!("# {title}\n\n");
        for message in &chat.messages {
            let date = match message.get("send_date") {
                None | Some(Value::Null) => String::new(),
                Some(date) => js_compat::string(date),
            };
            out.push_str(&format!(
                "**{}** ({date})\n\n{}\n\n---\n\n",
                js_compat::string_or_undefined(message.get("name")),
                js_compat::string_or_undefined(message.get("mes"))
            ));
        }
        fs::write(dest, out)?;
        Ok(true)
    }

    /// Copy a conversation file, as it is, to a place the user picked. `Ok(true)` is the only
    /// success value; the page's command resolves to it.
    pub fn export_chat_jsonl(&self, folder: &str, file: &str, dest: &Path) -> Result<bool> {
        let full = listed_child(&self.chats_dir_for(folder)?, file)?;
        let _op = self.chats.begin();
        // Under the lock: the copy must include any write still under way
        let _io = lock(&self.chats.io);
        fs::copy(full, dest)?;
        Ok(true)
    }

    /// Import a conversation from a `.jsonl` file in SillyTavern's chat format into `folder`,
    /// as a new conversation: the source is read and never changed, and no existing
    /// conversation is written to. Line 1 is the metadata header
    /// (headerless files, every line a message, are tolerated).
    ///
    /// The new header takes the source's `user_name` (`"User"` when it has none),
    /// `create_date` and `chat_metadata` (now, and empty, when it has none), `folder` as its
    /// `character_name` whatever the source says, and the fields this app owns where they have
    /// the right shape (title, instructions, model, summary). What a message keeps, and when a
    /// file is refused, is `read_foreign_chat`'s rule in this module.
    pub fn import_chat_jsonl(&self, folder: &str, source: &Path) -> Result<ImportedChat> {
        let bytes = fs::read(source)?;
        let ForeignChat { header, user_name, messages, bad_lines } = read_foreign_chat(&String::from_utf8_lossy(&bytes), folder)?;

        let dir = self.chats_dir_for(folder)?;
        let _op = self.chats.begin();
        fs::create_dir_all(&dir)?;
        let file = format!("{} - imported {}-{}.jsonl", sanitize_filename(folder), chat_timestamp(), short_id());
        let or_else = |key: &str, otherwise: Value| match header.get(key) {
            None | Some(Value::Null) => otherwise,
            Some(value) => value.clone(),
        };
        let mut metadata = object(json!({
            "user_name": user_name,
            "character_name": folder,
            "create_date": or_else("create_date", json!(iso_now())),
            "chat_metadata": or_else("chat_metadata", json!({})),
        }));
        js_compat::merge(&mut metadata, own_metadata(&header, messages.len(), bad_lines == 0));
        let full = dir.join(&file);
        // A new file under a name with a random part: no other operation can be on it yet, so
        // this needs no turn under the lock
        write_file_atomic(&full, chat_file_text(&metadata, &messages).as_bytes())?;
        lock(&self.chats.bookkeeping).tombstones.remove(&tombstone_key(&full));
        Ok(ImportedChat { file, bad_lines })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json_format::stringify;

    /// The messages of a foreign file, each as the line an import writes for it.
    fn imported_lines(text: &str) -> Vec<String> {
        read_foreign_chat(text, "Assistant").unwrap().messages.iter().map(stringify).collect()
    }

    #[test]
    fn the_header_of_an_import_keeps_only_what_has_the_right_shape() {
        let header = object(json!({
            "title": "  ",
            "authorsNote": { "text": "note", "depth": -1 },
            "model": { "provider": "novelai", "model": "m" },
            "summary": { "text": "S", "upToIndex": 2.0 },
        }));
        assert_eq!(
            stringify(&own_metadata(&header, 2, true)),
            r#"{"authorsNote":{"text":"note","depth":4},"summary":{"text":"S","upToIndex":2}}"#
        );
        assert_eq!(stringify(&own_metadata(&header, 1, true)), r#"{"authorsNote":{"text":"note","depth":4}}"#);
        let agent = object(json!({ "model": { "provider": "claude-code", "model": "opus" }, "summary": { "text": "S", "upToIndex": 0 } }));
        assert_eq!(stringify(&own_metadata(&agent, 5, true)), r#"{"model":{"provider":"claude-code","model":"opus"}}"#);
    }

    #[test]
    fn a_first_line_without_a_mes_key_is_the_header_and_any_other_first_line_is_not() {
        let with_header =
            read_foreign_chat("{\"user_name\":\"Traveler\",\"x\":1}\n{\"mes\":\"hi\",\"is_user\":true}\n", "Assistant").unwrap();
        assert_eq!(stringify(&with_header.header), r#"{"user_name":"Traveler","x":1}"#);
        assert_eq!(with_header.user_name, "Traveler");
        assert_eq!(with_header.messages.len(), 1);
        assert_eq!(with_header.bad_lines, 0);

        // A message on the first line: no header, and the user is called "User"
        let headerless = read_foreign_chat("{\"mes\":\"solo\",\"is_user\":1}\n", "Assistant").unwrap();
        assert_eq!(headerless.header, Object::new());
        assert_eq!(headerless.user_name, "User");
        assert_eq!(headerless.messages[0]["name"], "User");

        // A `mes` key that holds no text makes the first line a message line, and a bad one
        let no_text = read_foreign_chat("{\"mes\":null,\"user_name\":\"U\"}\n{\"mes\":\"kept\"}\n", "Assistant").unwrap();
        assert_eq!((no_text.header.len(), no_text.messages.len(), no_text.bad_lines), (0, 1, 1));
        // A list on the first line is dropped as a header that holds nothing; a bare value is a bad line
        let list = read_foreign_chat("[1,2]\n{\"mes\":\"kept\"}\n", "Assistant").unwrap();
        assert_eq!((list.header.len(), list.messages.len(), list.bad_lines), (0, 1, 0));
        let bare = read_foreign_chat("7\n{\"mes\":\"kept\"}\n", "Assistant").unwrap();
        assert_eq!((bare.header.len(), bare.messages.len(), bare.bad_lines), (0, 1, 1));
    }

    #[test]
    fn a_message_keeps_the_fields_of_the_format_and_gets_a_name_and_a_date_when_it_has_none() {
        assert_eq!(
            imported_lines(
                "{\"user_name\":\"Traveler\"}\n\
                 {\"mes\":\"mine\",\"is_user\":true,\"unknown\":1}\n\
                 {\"mes\":\"theirs\",\"is_user\":0,\"name\":null}\n\
                 {\"mes\":\"named\",\"name\":\"Guide\",\"send_date\":\"2025-05-01\",\"extra\":{\"k\":1}}\n\
                 {\"mes\":\"odd extra\",\"extra\":\"text\"}\n"
            ),
            [
                r#"{"name":"Traveler","is_user":true,"mes":"mine","send_date":""}"#,
                r#"{"name":"Assistant","is_user":false,"mes":"theirs","send_date":""}"#,
                r#"{"name":"Guide","is_user":false,"mes":"named","send_date":"2025-05-01","extra":{"k":1}}"#,
                r#"{"name":"Assistant","is_user":false,"mes":"odd extra","send_date":""}"#,
            ]
        );
        assert_eq!(
            imported_lines("{}\n{\"mes\":\"note\",\"is_user\":false,\"is_system\":true}\n"),
            [r#"{"name":"Assistant","is_user":false,"mes":"note","send_date":"","is_system":true}"#]
        );
    }

    #[test]
    fn alternatives_are_kept_as_text_and_the_chosen_one_is_an_index_into_them_or_the_first() {
        assert_eq!(
            imported_lines(
                "{}\n\
                 {\"mes\":\"b\",\"swipes\":[\"a\",\"b\"],\"swipe_id\":1}\n\
                 {\"mes\":\"a\",\"swipes\":[\"a\",7,null],\"swipe_id\":3}\n\
                 {\"mes\":\"a\",\"swipes\":[\"a\"],\"swipe_id\":\"0\"}\n\
                 {\"mes\":\"none\",\"swipes\":[],\"swipe_id\":2}\n"
            ),
            [
                r#"{"name":"Assistant","is_user":false,"mes":"b","send_date":"","swipes":["a","b"],"swipe_id":1}"#,
                r#"{"name":"Assistant","is_user":false,"mes":"a","send_date":"","swipes":["a","7","null"],"swipe_id":0}"#,
                r#"{"name":"Assistant","is_user":false,"mes":"a","send_date":"","swipes":["a"],"swipe_id":0}"#,
                r#"{"name":"Assistant","is_user":false,"mes":"none","send_date":""}"#,
            ]
        );
    }

    #[test]
    fn lines_that_are_not_json_or_carry_no_text_are_counted_and_left_out() {
        let read =
            read_foreign_chat("{}\n\n{\"mes\":\"one\"}\ntruncated {\"mes\n{\"mes\":42}\nnull\n \t\n{\"mes\":\"two\"}\n", "Assistant")
                .unwrap();
        assert_eq!(read.messages.iter().map(|message| message["mes"].as_str().unwrap()).collect::<Vec<_>>(), ["one", "two"]);
        assert_eq!(read.bad_lines, 3);
    }

    #[test]
    fn a_file_with_no_line_no_json_or_no_message_is_refused() {
        let refused = |text: &str| read_foreign_chat(text, "Assistant").unwrap_err().message().to_owned();
        assert_eq!(refused(""), "Chat file is empty");
        assert_eq!(refused(" \n\r\n"), "Chat file is empty");
        assert_eq!(refused("not json at all\n"), "Not a JSONL chat: line 1 is not valid JSON");
        assert_eq!(refused("{\"user_name\":\"U\"}\n"), "Not a JSONL chat: line 2 has no message text");
        assert_eq!(refused("{}\n{\"mes\":5}\nnull\n"), "Not a JSONL chat: line 2 has no message text");
    }
}
