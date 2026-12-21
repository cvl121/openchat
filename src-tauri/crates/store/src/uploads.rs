//! Uploads: chat attachments and model-generated images, in uploads/.

use crate::js;
use crate::{Store, short_id};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use openchat_core::data_folder::{safe_child, write_file_atomic};
use openchat_core::dataurl::{image_mime, parse_data_url};
use openchat_core::filenames::sanitize_filename;
use openchat_core::text::truncate_chars;
use openchat_core::{Result, t};
use serde::Serialize;
use std::fs;
use std::path::Path;

/// A stored upload, as messages carry it in `extra.attachments`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UploadInfo {
    /// The name of the file in uploads/.
    pub file: String,
    /// The name it was given by the user (or the model).
    pub name: String,
    pub mime: String,
    /// "image", "text" or "file".
    pub kind: &'static str,
    pub size: u64,
}

/// An upload read back for prompt building: an image or a PDF as a data URL,
/// a text as its text, anything else as its kind alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UploadData {
    /// "image", "text", "pdf" or "file".
    pub kind: &'static str,
    #[serde(rename = "dataURL", skip_serializing_if = "Option::is_none")]
    pub data_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// The image formats the app stores and sends, in the order of the shared
/// table (`IMAGE_MIME` in src/shared/dataurl.js; openchat-core looks an
/// extension up in it but does not list it).
const IMAGE_EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "webp", "gif"];

/// Extension → MIME type for everything else an upload may be.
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

// SVG is markup: a model reads its source, and no provider takes it as an image
const TEXT_KINDS: [&str; 14] = ["txt", "md", "csv", "log", "json", "xml", "yaml", "yml", "html", "css", "js", "ts", "py", "svg"];

const MAX_UPLOAD_BYTES: u64 = 25 * 1024 * 1024;

fn upload_mime(ext: &str) -> Option<&'static str> {
    image_mime(ext).or_else(|| OTHER_MIMES.iter().find(|(known, _)| *known == ext).map(|(_, mime)| *mime))
}

/// The extension files of a MIME type are stored under (the first one the tables have for it).
fn extension_for(mime: &str) -> Option<&'static str> {
    let image = IMAGE_EXTENSIONS.into_iter().find(|ext| image_mime(ext) == Some(mime));
    image.or_else(|| OTHER_MIMES.iter().find(|(_, known)| *known == mime).map(|(ext, _)| *ext))
}

fn upload_kind(ext: &str) -> &'static str {
    // Only the formats providers accept as image input. An SVG or BMP sent as
    // an image is refused with a 400, and because attachments are resent with
    // the history, so is every later turn of that chat.
    if image_mime(ext).is_some() {
        "image"
    } else if TEXT_KINDS.contains(&ext) {
        "text"
    } else {
        "file"
    }
}

/// The bytes of base64 text, read as leniently as the JavaScript app read it
/// (a data URL comes from the page or from a provider): both alphabets, the
/// usual one and the URL-safe one; anything that is in neither (line breaks,
/// spaces) is passed over; the first `=` ends the data; padding is not needed.
fn decode_base64(text: &str) -> Vec<u8> {
    let mut sextets = Vec::with_capacity(text.len());
    for byte in text.bytes() {
        sextets.push(match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        });
    }
    let mut out = Vec::with_capacity(sextets.len() / 4 * 3 + 2);
    for group in sextets.chunks(4) {
        let bits = group.iter().fold(0u32, |bits, sextet| (bits << 6) | u32::from(*sextet)) << (6 * (4 - group.len()));
        // Four characters are three bytes, three are two, two are one; a single one left over is none
        let bytes = [(bits >> 16) as u8, (bits >> 8) as u8, bits as u8];
        out.extend_from_slice(&bytes[..group.len().saturating_sub(1)]);
    }
    out
}

impl Store {
    fn store_upload(&self, name: &str, bytes: &[u8]) -> Result<UploadInfo> {
        if bytes.len() as u64 > MAX_UPLOAD_BYTES {
            return Err(t!("errors.fileTooLarge").into());
        }
        let shown = js::basename(name);
        let raw_ext = js::extname(shown);
        // Letters and digits only, so that the stored name reads back the same
        let mut ext: String = raw_ext.to_lowercase().chars().filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit()).take(16).collect();
        if ext.is_empty() {
            ext = "bin".to_owned();
        }
        // The first 60 characters of the name. (The JavaScript app counted
        // UTF-16 units, 30 emoji; a character is never cut in half here.)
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

    /// Copy a user-picked file into uploads/.
    pub fn import_upload(&self, source: &Path) -> Result<UploadInfo> {
        // Check the size before reading: a multi-GB pick would otherwise be pulled
        // into memory just to be rejected
        if fs::metadata(source)?.len() > MAX_UPLOAD_BYTES {
            return Err(t!("errors.fileTooLarge").into());
        }
        self.store_upload(&source.to_string_lossy(), &fs::read(source)?)
    }

    /// Save in-memory data (a `data:` URL, pasted or model-generated) into uploads/.
    pub fn save_upload_data(&self, name: &str, data_url: &str) -> Result<UploadInfo> {
        let Some((mime, data)) = parse_data_url(data_url) else {
            return Err(t!("errors.expectedDataURL").into());
        };
        let bytes = decode_base64(data);
        if js::extname(name).is_empty() {
            let named = format!("{name}.{}", extension_for(mime).unwrap_or("bin"));
            return self.store_upload(&named, &bytes);
        }
        self.store_upload(name, &bytes)
    }

    /// Copy an upload (e.g. a generated image) out of the data folder.
    pub fn export_upload(&self, file: &str, dest: &Path) -> Result<bool> {
        fs::copy(safe_child(&self.data.uploads_dir(), &sanitize_filename(file))?, dest)?;
        Ok(true)
    }

    /// Read an upload back for prompt building: images and PDFs as a data URL, text as text.
    pub fn read_upload_data(&self, file: &str) -> Result<UploadData> {
        let full = safe_child(&self.data.uploads_dir(), &sanitize_filename(file))?;
        let ext = match js::extname(file) {
            "" | "." => "bin".to_owned(),
            ext => ext[1..].to_lowercase(),
        };
        let kind = upload_kind(&ext);
        let bytes = fs::read(full)?;
        let data_url = |mime: &str| Some(format!("data:{mime};base64,{}", STANDARD.encode(&bytes)));
        Ok(match kind {
            "image" => UploadData { kind, data_url: data_url(image_mime(&ext).unwrap_or("application/octet-stream")), text: None },
            "text" => UploadData { kind, data_url: None, text: Some(String::from_utf8_lossy(&bytes).into_owned()) },
            // Sent as a file to providers that read PDFs (a provider's `pdf_input`)
            _ if ext == "pdf" => UploadData { kind: "pdf", data_url: data_url("application/pdf"), text: None },
            _ => UploadData { kind, data_url: None, text: None },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_is_read_as_leniently_as_before() {
        assert_eq!(decode_base64("aGk="), b"hi");
        assert_eq!(decode_base64("aGk"), b"hi");
        assert_eq!(decode_base64("aG k\n="), b"hi");
        assert_eq!(decode_base64("a*Gk"), b"hi");
        assert_eq!(decode_base64("aGkx"), b"hi1");
        assert_eq!(decode_base64("aGkxY"), b"hi1");
        assert_eq!(decode_base64("a"), b"");
        assert_eq!(decode_base64(""), b"");
        // The first "=" ends the data
        assert_eq!(decode_base64("aGk=aGk="), b"hi");
        assert_eq!(decode_base64("YW=Jj"), b"a");
        assert_eq!(decode_base64("=aGk"), b"");
        // The URL-safe alphabet too
        assert_eq!(decode_base64("a-_b"), [107, 239, 219]);
        assert_eq!(decode_base64("a+/b"), [107, 239, 219]);
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(decode_base64(&STANDARD.encode(&all)), all);
    }

    #[test]
    fn the_tables_name_kinds_and_types() {
        for ext in IMAGE_EXTENSIONS {
            assert!(image_mime(ext).is_some(), "{ext}");
            assert_eq!(upload_kind(ext), "image");
        }
        assert_eq!(extension_for("image/jpeg"), Some("jpg"));
        assert_eq!(extension_for("text/plain"), Some("txt"));
        assert_eq!(extension_for("text/yaml"), Some("yaml"));
        assert_eq!(extension_for("image/svg+xml"), Some("svg"));
        assert_eq!(extension_for("application/zip"), None);
        assert_eq!(upload_mime("jpeg"), Some("image/jpeg"));
        assert_eq!(upload_mime("log"), Some("text/plain"));
        assert_eq!(upload_mime("exe"), None);
        assert_eq!(upload_kind("svg"), "text");
        assert_eq!(upload_kind("bmp"), "file");
        assert_eq!(upload_kind("pdf"), "file");
        // A name JavaScript objects have of themselves is no type here
        assert_eq!(upload_kind("constructor"), "file");
        for ext in TEXT_KINDS {
            assert!(upload_mime(ext).is_some(), "{ext}");
        }
    }
}
