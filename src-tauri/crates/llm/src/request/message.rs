//! Reading one of the page's messages: its role, its attachments, and where the system prompt
//! ends. What the builders of the three chat formats share.

use crate::config::Config;
use crate::js_compat::{str_of, text_or_empty};
use openchat_core::data_url::parse_data_url;
use openchat_core::js_compat::truthy;
use serde_json::Value;

/// Whether `message` has the role `role` ("system", "user" or "assistant").
pub(super) fn has_role(message: &Value, role: &str) -> bool {
    message.get("role").and_then(Value::as_str) == Some(role)
}

/// Split off the leading run of system messages (joined as one system prompt) from the rest.
/// Claude and Gemini take one top-level system field; a later system-role entry (the
/// conversation's instructions, the retrieved passages) is positional (hoisting it would defeat
/// its placement), so it stays in `rest` for the builder to send inline as a user turn.
pub(super) fn split_leading_system(messages: &[Value]) -> (String, &[Value]) {
    // Stop at volatile system blocks (e.g. turn-1 recalled passages): hoisting
    // them into the top-level system prompt busts prompt caching and elevates
    // retrieved reference excerpts into system instructions.
    let leading = messages.iter().take_while(|m| has_role(m, "system") && !truthy(m.get("volatile"))).count();
    let system = messages[..leading].iter().map(|m| text_or_empty(m.get("content"))).collect::<Vec<_>>().join("\n\n");
    (system, &messages[leading..])
}

/// Attached PDFs of a message (`{name, dataURL}`), for providers that read them. A provider
/// whose row in the table has no `pdfInput` gets none, and neither does a file that is no
/// base64 data URL.
pub(super) fn pdf_files<'m>(message: &'m Value, config: &Config) -> Vec<&'m Value> {
    if !config.provider_row().is_some_and(|row| row.pdf_input) {
        return Vec::new();
    }
    let files = message.get("files").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
    files.iter().filter(|file| parse_data_url(str_of(file.get("dataURL"))).is_some()).collect()
}

/// The attached images of a message, as the page sent them (data URLs).
pub(super) fn images(message: &Value) -> &[Value] {
    message.get("images").and_then(Value::as_array).map_or(&[][..], Vec::as_slice)
}

/// The images of a message that are base64 data URLs, as (MIME type, base64).
pub(super) fn image_data(message: &Value) -> impl Iterator<Item = (&str, &str)> {
    images(message).iter().filter_map(|url| parse_data_url(str_of(Some(url))))
}

/// The base64 of an attached PDF.
pub(super) fn pdf_data(file: &Value) -> &str {
    parse_data_url(str_of(file.get("dataURL"))).map_or("", |(_, data)| data)
}
