//! Uploads: the files in `uploads/`. A file the user attaches to a message is copied here, and
//! so is every image a model generates; a message then carries a small record of the file
//! ([`UploadInfo`], in its `extra.attachments`), never the file's contents.
//!
//! # Names
//!
//! A stored file is named here and nowhere else: `<stem>-<8 random hex digits>.<extension>`.
//! The stem is the first 60 characters of the original name without its extension, made safe
//! for a path. The extension is the original one in lower case, reduced to its letters and
//! digits (16 at most), or `bin` when there is none. The random part keeps two uploads of the
//! same name apart, so storing a file never replaces one.
//!
//! Because every name in `uploads/` is made this way, a name that comes back from the page is
//! put through the same sanitizer before it is looked up (`safe_child(sanitize_filename(..))`):
//! a stored name passes through it unchanged, and anything else names no file. Conversations
//! are looked up differently (`listed_child`), because their files can come from elsewhere
//! under names of any shape.
//!
//! # Kinds
//!
//! What a file is taken for goes by its extension alone ([`UploadKind`]): an image only when a
//! provider accepts the format as image input, a text when it can be sent inline as text, a
//! plain file otherwise. The list of text formats here is about what can go into a message; the
//! document library has a longer list of its own (`openchat_core::document_types`), and a file
//! the library would index can still be a plain file as an attachment.

use crate::Store;
use crate::file_names::{basename, extname, short_id};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use openchat_core::data_folder::{safe_child, write_file_atomic};
use openchat_core::data_url::parse_data_url;
use openchat_core::filenames::sanitize_filename;
use openchat_core::image_types::{IMAGE_MIME, image_mime};
use openchat_core::text::truncate_chars;
use openchat_core::{Result, t};
use serde::Serialize;
use std::fs;
use std::path::Path;

/// What an upload is taken for, which decides how it is sent to a model. Written in lower case
/// in JSON (`"image"`, `"text"`, `"pdf"`, `"file"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UploadKind {
    /// An image in a format providers accept as image input (the formats of
    /// `openchat_core::image_types`).
    Image,
    /// A text file, sent inline as its text. SVG is one: it is markup.
    Text,
    /// A PDF, when it is read back to be sent ([`UploadData`]). A stored upload is never
    /// recorded as this: in an [`UploadInfo`] a PDF is a [`UploadKind::File`].
    Pdf,
    /// Anything else: kept and shown, but its contents are not sent.
    File,
}

/// A stored upload, as messages carry it in `extra.attachments`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UploadInfo {
    /// The name of the file in uploads/.
    pub file: String,
    /// The name it was given by the user (or the model).
    pub name: String,
    /// Its MIME type, by its extension; `application/octet-stream` for one no table has.
    pub mime: String,
    /// Image, text or file (never PDF: see [`UploadKind::Pdf`]).
    pub kind: UploadKind,
    /// Its length in bytes.
    pub size: u64,
}

/// An upload read back for prompt building: an image or a PDF as a data URL,
/// a text as its text, anything else as its kind alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UploadData {
    /// Image, text, PDF or file.
    pub kind: UploadKind,
    /// The whole file as a base64 `data:` URL, for an image or a PDF. Left out of the JSON
    /// otherwise.
    #[serde(rename = "dataURL", skip_serializing_if = "Option::is_none")]
    pub data_url: Option<String>,
    /// The file's contents, for a text (bytes that are not UTF-8 are replaced). Left out of
    /// the JSON otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// Extension → MIME type for everything an upload may be besides the image formats of
/// `openchat_core::image_types::IMAGE_MIME`.
const OTHER_MIMES: [(&str, &str); 16] = [
    ("bmp", "image/bmp"),
    ("svg", "image/svg+xml"),
    ("txt", "text/plain"),
    ("md", "text/markdown"),
    ("csv", "text/csv"),
    ("log", "text/plain"),
    ("json", "application/json"),
    ("xml", "application/xml"),
    ("yaml", "text/yaml"),
    ("yml", "text/yaml"),
    ("html", "text/html"),
    ("css", "text/css"),
    ("js", "text/javascript"),
    ("ts", "text/typescript"),
    ("py", "text/x-python"),
    ("pdf", "application/pdf"),
];

/// The extensions of the files that are sent inline as text.
// SVG is markup: a model reads its source, and no provider takes it as an image
const TEXT_KINDS: [&str; 14] = ["txt", "md", "csv", "log", "json", "xml", "yaml", "yml", "html", "css", "js", "ts", "py", "svg"];

/// The largest file that is stored: 25 MB. The same number is in the message the user is shown
/// (`errors.fileTooLarge`).
const MAX_UPLOAD_BYTES: u64 = 25 * 1024 * 1024;

/// The MIME type of a file with this extension (lower case, no dot), when a table has it: the
/// image formats first, then [`OTHER_MIMES`].
fn upload_mime(ext: &str) -> Option<&'static str> {
    image_mime(ext).or_else(|| OTHER_MIMES.iter().find(|(known, _)| *known == ext).map(|(_, mime)| *mime))
}

/// The extension files of a MIME type are stored under (the first one the tables have for it).
fn extension_for(mime: &str) -> Option<&'static str> {
    let image = IMAGE_MIME.iter().find(|(_, known)| *known == mime).map(|(ext, _)| *ext);
    image.or_else(|| OTHER_MIMES.iter().find(|(_, known)| *known == mime).map(|(ext, _)| *ext))
}

/// What a file with this extension (lower case, no dot) is taken for: an image, a text or a
/// plain file. Never [`UploadKind::Pdf`], which only reading a file back gives.
fn upload_kind(ext: &str) -> UploadKind {
    // Only the formats providers accept as image input. An SVG or BMP sent as
    // an image is refused with a 400, and because attachments are resent with
    // the history, so is every later turn of that chat.
    if image_mime(ext).is_some() {
        UploadKind::Image
    } else if TEXT_KINDS.contains(&ext) {
        UploadKind::Text
    } else {
        UploadKind::File
    }
}

/// The bytes of base64 text, read leniently up to `max_bytes` of decoded output, because the
/// text of a data URL comes from the page or from a provider and neither is held to one
/// spelling: both alphabets, the usual one and the URL-safe one; anything that is in neither
/// (line breaks, spaces) is passed over; the first `=` ends the data; padding is not needed.
/// Stops decoding once `max_bytes` have been produced so an oversized payload from the page
/// cannot allocate unbounded memory before the upload size check runs.
fn decode_base64(text: &str, max_bytes: usize) -> Vec<u8> {
    let max_sextets = max_bytes.saturating_div(3).saturating_add(2).saturating_mul(4);
    let mut sextets = Vec::with_capacity(text.len().min(max_sextets));
    for byte in text.bytes() {
        let sextet = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        sextets.push(sextet);
        if sextets.len() >= max_sextets {
            break;
        }
    }
    let mut out = Vec::with_capacity((sextets.len() / 4 * 3 + 2).min(max_bytes));
    for group in sextets.chunks(4) {
        let bits = group.iter().fold(0u32, |bits, sextet| (bits << 6) | u32::from(*sextet)) << (6 * (4 - group.len()));
        // Four characters are three bytes, three are two, two are one; a single one left over is none
        let bytes = [(bits >> 16) as u8, (bits >> 8) as u8, bits as u8];
        let take = group.len().saturating_sub(1).min(max_bytes.saturating_sub(out.len()));
        out.extend_from_slice(&bytes[..take]);
        if out.len() >= max_bytes {
            break;
        }
    }
    out
}

impl Store {
    /// Write `bytes` into uploads/ under a new name made from `name` (a file's name or a whole
    /// path; see "Names" in the module's doc), and return the record a message carries for it.
    /// Fails when there are more than [`MAX_UPLOAD_BYTES`].
    fn store_upload(&self, name: &str, bytes: &[u8]) -> Result<UploadInfo> {
        if bytes.len() as u64 > MAX_UPLOAD_BYTES {
            return Err(t!("errors.fileTooLarge").into());
        }
        let shown = basename(name);
        let raw_ext = extname(shown);
        // Letters and digits only, so that the stored name reads back the same
        let mut ext: String = raw_ext.to_lowercase().chars().filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit()).take(16).collect();
        if ext.is_empty() {
            ext = "bin".to_owned();
        }
        // The first 60 characters of the name: characters, so that none (an emoji, say) is
        // ever cut in half
        let stem = sanitize_filename(shown.strip_suffix(raw_ext).unwrap_or(shown));
        let base = match truncate_chars(&stem, 60) {
            "" => "file",
            base => base,
        };
        let file = format!("{base}-{}.{ext}", short_id());
        write_file_atomic(&safe_child(&self.data.uploads_dir(), &file)?, bytes)?;
        Ok(UploadInfo {
            file,
            name: shown.to_owned(),
            mime: upload_mime(&ext).unwrap_or("application/octet-stream").to_owned(),
            kind: upload_kind(&ext),
            size: bytes.len() as u64,
        })
    }

    /// Copy a user-picked file into uploads/. The original is left as it is. Fails for a file
    /// of more than 25 MB.
    pub fn import_upload(&self, source: &Path) -> Result<UploadInfo> {
        // Check the size before reading: a multi-GB pick would otherwise be pulled
        // into memory just to be rejected
        if fs::metadata(source)?.len() > MAX_UPLOAD_BYTES {
            return Err(t!("errors.fileTooLarge").into());
        }
        self.store_upload(&source.to_string_lossy(), &fs::read(source)?)
    }

    /// Save in-memory data (a `data:` URL, pasted or model-generated) into uploads/. A `name`
    /// without an extension is given the one that goes with the URL's MIME type (`bin` for a
    /// type no table has). Fails when `data_url` is not a base64 data URL, and for data of more
    /// than 25 MB.
    pub fn save_upload_data(&self, name: &str, data_url: &str) -> Result<UploadInfo> {
        let Some((mime, data)) = parse_data_url(data_url) else {
            return Err(t!("errors.expectedDataURL").into());
        };
        let bytes = decode_base64(data, MAX_UPLOAD_BYTES as usize + 1);
        if extname(name).is_empty() {
            let named = format!("{name}.{}", extension_for(mime).unwrap_or("bin"));
            return self.store_upload(&named, &bytes);
        }
        self.store_upload(name, &bytes)
    }

    /// Copy an upload (e.g. a generated image) out of the data folder, to a place the user
    /// picked. `file` is the upload's name in uploads/. `Ok(true)` is the only success value;
    /// the page's command resolves to it.
    pub fn export_upload(&self, file: &str, dest: &Path) -> Result<bool> {
        fs::copy(safe_child(&self.data.uploads_dir(), &sanitize_filename(file))?, dest)?;
        Ok(true)
    }

    /// Read an upload back for prompt building: images and PDFs as a data URL, text as text,
    /// anything else as its kind alone. `file` is the upload's name in uploads/; the kind goes
    /// by its extension. Fails when the file is not there.
    pub fn read_upload_data(&self, file: &str) -> Result<UploadData> {
        let full = safe_child(&self.data.uploads_dir(), &sanitize_filename(file))?;
        let ext = match extname(file) {
            "" | "." => "bin".to_owned(),
            ext => ext[1..].to_lowercase(),
        };
        let kind = upload_kind(&ext);
        let bytes = fs::read(full)?;
        let data_url = |mime: &str| Some(format!("data:{mime};base64,{}", STANDARD.encode(&bytes)));
        Ok(match kind {
            UploadKind::Image => {
                UploadData { kind, data_url: data_url(image_mime(&ext).unwrap_or("application/octet-stream")), text: None }
            }
            UploadKind::Text => UploadData { kind, data_url: None, text: Some(String::from_utf8_lossy(&bytes).into_owned()) },
            // Sent as a file to providers that read PDFs (a provider's `pdf_input`)
            _ if ext == "pdf" => UploadData { kind: UploadKind::Pdf, data_url: data_url("application/pdf"), text: None },
            _ => UploadData { kind, data_url: None, text: None },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json_format::stringify;

    #[test]
    fn base64_is_read_in_both_alphabets_past_stray_characters_and_without_padding() {
        let decode = |s: &str| decode_base64(s, 1024);
        assert_eq!(decode("aGk="), b"hi");
        assert_eq!(decode("aGk"), b"hi");
        assert_eq!(decode("aG k\n="), b"hi");
        assert_eq!(decode("a*Gk"), b"hi");
        assert_eq!(decode("aGkx"), b"hi1");
        assert_eq!(decode("aGkxY"), b"hi1");
        assert_eq!(decode("a"), b"");
        assert_eq!(decode(""), b"");
        // The first "=" ends the data
        assert_eq!(decode("aGk=aGk="), b"hi");
        assert_eq!(decode("YW=Jj"), b"a");
        assert_eq!(decode("=aGk"), b"");
        // The URL-safe alphabet too
        assert_eq!(decode("a-_b"), [107, 239, 219]);
        assert_eq!(decode("a+/b"), [107, 239, 219]);
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(decode(&STANDARD.encode(&all)), all);
        // Stops at max_bytes
        assert_eq!(decode_base64(&STANDARD.encode(&all), 5), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn the_tables_name_kinds_and_types() {
        for (ext, _) in IMAGE_MIME {
            assert!(image_mime(ext).is_some(), "{ext}");
            assert_eq!(upload_kind(ext), UploadKind::Image);
        }
        assert_eq!(extension_for("image/jpeg"), Some("jpg"));
        assert_eq!(extension_for("text/plain"), Some("txt"));
        assert_eq!(extension_for("text/yaml"), Some("yaml"));
        assert_eq!(extension_for("image/svg+xml"), Some("svg"));
        assert_eq!(extension_for("application/zip"), None);
        assert_eq!(upload_mime("jpeg"), Some("image/jpeg"));
        assert_eq!(upload_mime("log"), Some("text/plain"));
        assert_eq!(upload_mime("exe"), None);
        assert_eq!(upload_kind("svg"), UploadKind::Text);
        assert_eq!(upload_kind("bmp"), UploadKind::File);
        assert_eq!(upload_kind("pdf"), UploadKind::File);
        // An extension no table has is a plain file
        assert_eq!(upload_kind("exe"), UploadKind::File);
        for ext in TEXT_KINDS {
            assert!(upload_mime(ext).is_some(), "{ext}");
        }
    }

    #[test]
    fn an_image_type_is_stored_under_the_first_extension_the_table_has_for_it() {
        // The order of the table decides: png before the two spellings of jpeg, jpg before jpeg
        let stored: Vec<_> = ["image/png", "image/jpeg", "image/webp", "image/gif"].into_iter().map(extension_for).collect();
        assert_eq!(stored, [Some("png"), Some("jpg"), Some("webp"), Some("gif")]);
    }

    #[test]
    fn a_kind_is_written_in_json_as_its_lower_case_word() {
        // The page and the conversation files hold these words: the bytes must not change
        let kinds = [UploadKind::Image, UploadKind::Text, UploadKind::Pdf, UploadKind::File];
        assert_eq!(stringify(&kinds), r#"["image","text","pdf","file"]"#);
        let info = UploadInfo { file: "a-1.md".into(), name: "a.md".into(), mime: "text/markdown".into(), kind: UploadKind::Text, size: 7 };
        assert_eq!(stringify(&info), r#"{"file":"a-1.md","name":"a.md","mime":"text/markdown","kind":"text","size":7}"#);
        let image = UploadData { kind: UploadKind::Image, data_url: Some("data:image/png;base64,AA==".into()), text: None };
        assert_eq!(stringify(&image), r#"{"kind":"image","dataURL":"data:image/png;base64,AA=="}"#);
        let text = UploadData { kind: UploadKind::Text, data_url: None, text: Some("hi".into()) };
        assert_eq!(stringify(&text), r#"{"kind":"text","text":"hi"}"#);
        let pdf = UploadData { kind: UploadKind::Pdf, data_url: Some("data:application/pdf;base64,AA==".into()), text: None };
        assert_eq!(stringify(&pdf), r#"{"kind":"pdf","dataURL":"data:application/pdf;base64,AA=="}"#);
        assert_eq!(stringify(&UploadData { kind: UploadKind::File, data_url: None, text: None }), r#"{"kind":"file"}"#);
    }
}
