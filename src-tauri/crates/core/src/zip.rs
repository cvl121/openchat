//! A minimal reader of ZIP archives, for a provider's response that comes back as one (NovelAI
//! wraps the images it generated in an archive). The one thing the rest of the app asks of it is
//! [`zip_image_data_urls`].
//!
//! It reads the central directory, the list of entries at the archive's end, and not the entries'
//! own headers one after the other: an archive that was written as a stream has zero for the
//! sizes in each entry's header (they follow the data, in a "data descriptor"), and only the
//! central directory has them right. Only what such a response needs is here: entries that are
//! stored or deflated. Another compression method is refused by name; encryption and ZIP64 are
//! not known to this reader, and an archive that uses them does not come out as images.
//!
//! The archive is input from the network, so every offset in it is checked against the buffer
//! and what an entry inflates to is bounded (`MAX_ENTRY_BYTES`, `MAX_TOTAL_BYTES`).

use crate::error::{Error, Result};
use crate::filenames::extension;
use crate::image_types::image_mime;
use base64::Engine;
use std::io::Read;

// The signature each kind of record starts with ("PK" and two more bytes, little-endian)
const SIG_EOCD: u32 = 0x0605_4b50;
const SIG_CENTRAL: u32 = 0x0201_4b50;
const SIG_LOCAL: u32 = 0x0403_4b50;

// Compression methods
const METHOD_STORED: u16 = 0;
const METHOD_DEFLATE: u16 = 8;

/// The end-of-central-directory record, the last thing in an archive: where its fields are,
/// counted in bytes from the record's signature. Every number in an archive is little-endian.
mod end_record {
    /// The record's length without the comment that may follow it.
    pub const LEN: usize = 22;
    /// u16: how many entries the central directory has.
    pub const ENTRY_COUNT: usize = 10;
    /// u32: where the central directory starts, from the start of the archive.
    pub const DIRECTORY_OFFSET: usize = 16;
    /// u16: the length of the comment that follows the record.
    pub const COMMENT_LEN: usize = 20;
    /// The longest comment there can be (its length is a u16).
    pub const MAX_COMMENT_LEN: usize = 65535;
}

/// One entry's header in the central directory: where its fields are, from its signature.
mod central_header {
    /// The header's length without the name, extra field and comment that follow it.
    pub const LEN: usize = 46;
    /// u16: the compression method.
    pub const METHOD: usize = 10;
    /// u32: how many bytes the entry's data takes in the archive.
    pub const COMPRESSED_SIZE: usize = 20;
    /// u16: the length of the name.
    pub const NAME_LEN: usize = 28;
    /// u16: the length of the extra field.
    pub const EXTRA_LEN: usize = 30;
    /// u16: the length of the comment.
    pub const COMMENT_LEN: usize = 32;
    /// u32: where the entry's local header starts, from the start of the archive.
    pub const LOCAL_OFFSET: usize = 42;
}

/// The local header that stands before an entry's data: where its fields are, from its signature.
mod local_header {
    /// The header's length without the name and extra field that follow it.
    pub const LEN: usize = 30;
    /// u32: the size of the data, which is zero when a data descriptor follows the data.
    #[cfg(test)]
    pub const COMPRESSED_SIZE: usize = 18;
    /// u16: the length of the name.
    pub const NAME_LEN: usize = 26;
    /// u16: the length of the extra field.
    pub const EXTRA_LEN: usize = 28;
}

/// The most one entry may inflate to. A few kilobytes of deflate can expand to gigabytes, and a
/// generated image is a few megabytes: anything past this is a broken or hostile archive.
const MAX_ENTRY_BYTES: usize = 128 * 1024 * 1024;

/// The most all entries of one archive may inflate to together, for the same reason.
const MAX_TOTAL_BYTES: usize = 512 * 1024 * 1024;

/// One file of an archive, inflated.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ZipEntry {
    /// The entry's name: a path with `/` between its parts.
    name: String,
    /// The file's contents.
    data: Vec<u8>,
}

/// How much an archive may inflate to. The default is what the app reads with; a test sets
/// small ones.
#[derive(Debug, Clone, Copy)]
struct ZipLimits {
    max_entry_bytes: usize,
    max_total_bytes: usize,
}

impl Default for ZipLimits {
    fn default() -> Self {
        Self { max_entry_bytes: MAX_ENTRY_BYTES, max_total_bytes: MAX_TOTAL_BYTES }
    }
}

/// The little-endian u16 at `at`, or `None` past the end of the buffer.
fn u16_at(buf: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes(buf.get(at..at + 2)?.try_into().ok()?)))
}

/// The little-endian u32 at `at`, or `None` past the end of the buffer.
fn u32_at(buf: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(buf.get(at..at + 4)?.try_into().ok()?))
}

/// The entries of a zip archive, in archive order. Directories are skipped.
/// Fails on a malformed archive, an unsupported compression method, or an
/// entry (or the archive as a whole) that inflates past the size bounds.
fn zip_entries(buf: &[u8], limits: ZipLimits) -> Result<Vec<ZipEntry>> {
    // The end record is the last thing in the archive, but a comment of unknown length may
    // follow it: look for its signature from the end backwards, and take the first one whose
    // comment length reaches exactly to the end of the buffer.
    let not_zip = || Error::new("not a zip archive");
    let last_start = buf.len().checked_sub(end_record::LEN).ok_or_else(not_zip)?;
    let end = (last_start.saturating_sub(end_record::MAX_COMMENT_LEN)..=last_start)
        .rev()
        .find(|&i| u32_at(buf, i) == Some(SIG_EOCD) && u16_at(buf, i + end_record::COMMENT_LEN) == Some(buf.len() - (i + end_record::LEN)))
        .ok_or_else(not_zip)?;
    let corrupt = || Error::new("corrupt zip central directory");
    let count = u16_at(buf, end + end_record::ENTRY_COUNT).ok_or_else(corrupt)?;
    let mut offset = u32_at(buf, end + end_record::DIRECTORY_OFFSET).ok_or_else(corrupt)? as usize;
    let mut entries = Vec::new();
    let mut total = 0usize;
    for _ in 0..count {
        if u32_at(buf, offset) != Some(SIG_CENTRAL) || offset + central_header::LEN > buf.len() {
            return Err(corrupt());
        }
        let method = u16_at(buf, offset + central_header::METHOD).ok_or_else(corrupt)? as u16;
        let compressed_size = u32_at(buf, offset + central_header::COMPRESSED_SIZE).ok_or_else(corrupt)? as usize;
        let name_len = u16_at(buf, offset + central_header::NAME_LEN).ok_or_else(corrupt)?;
        let extra_len = u16_at(buf, offset + central_header::EXTRA_LEN).ok_or_else(corrupt)?;
        let comment_len = u16_at(buf, offset + central_header::COMMENT_LEN).ok_or_else(corrupt)?;
        let local_offset = u32_at(buf, offset + central_header::LOCAL_OFFSET).ok_or_else(corrupt)? as usize;
        let name_start = offset + central_header::LEN;
        let name_bytes = buf.get(name_start..name_start + name_len).ok_or_else(corrupt)?;
        let next_header = name_start + name_len + extra_len + comment_len;
        if next_header > buf.len() {
            return Err(corrupt());
        }
        let name = String::from_utf8_lossy(name_bytes).into_owned();
        offset = next_header;
        if name.ends_with('/') {
            continue;
        }
        let corrupt_entry = || Error::new(format!("corrupt zip entry: {name}"));
        if u32_at(buf, local_offset) != Some(SIG_LOCAL) || local_offset + local_header::LEN > buf.len() {
            return Err(corrupt_entry());
        }
        // The local header's own name/extra lengths can differ from the central
        // directory's, so the data offset must come from the local header.
        let data_start = local_offset
            + local_header::LEN
            + u16_at(buf, local_offset + local_header::NAME_LEN).ok_or_else(corrupt_entry)?
            + u16_at(buf, local_offset + local_header::EXTRA_LEN).ok_or_else(corrupt_entry)?;
        let raw = buf.get(data_start..data_start + compressed_size).ok_or_else(|| Error::new(format!("truncated zip entry: {name}")))?;
        let too_large = || Error::new(format!("zip entry too large: {name}"));
        let budget = limits.max_entry_bytes.min(limits.max_total_bytes.saturating_sub(total));
        let data = match method {
            METHOD_STORED => raw.to_vec(),
            METHOD_DEFLATE => {
                // One byte past the budget is enough to know it was exceeded,
                // and nothing more is ever inflated
                let mut data = Vec::new();
                flate2::read::DeflateDecoder::new(raw)
                    .take(budget as u64 + 1)
                    .read_to_end(&mut data)
                    .map_err(|err| Error::new(format!("corrupt zip entry: {name}: {err}")))?;
                if data.len() > budget {
                    return Err(too_large());
                }
                data
            }
            other => return Err(Error::new(format!("unsupported zip compression method {other} for {name}"))),
        };
        total += data.len();
        if data.len() > limits.max_entry_bytes || total > limits.max_total_bytes {
            return Err(too_large());
        }
        entries.push(ZipEntry { name, data });
    }
    Ok(entries)
}

/// The image files of a zip archive as data URLs, in the archive's order. An entry is an image
/// by the extension of its name's last part ([`crate::image_types`]); every other entry is left
/// out. Fails when the archive cannot be read or inflates past the size bounds.
pub fn zip_image_data_urls(buf: &[u8]) -> Result<Vec<String>> {
    Ok(zip_entries(buf, ZipLimits::default())?
        .into_iter()
        .filter_map(|entry| {
            let file_name = entry.name.rsplit('/').next().unwrap_or(&entry.name);
            let mime = image_mime(&extension(file_name))?;
            Some(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&entry.data)))
        })
        .collect())
}

/// A small writer of zip archives, for tests: this crate's, and those of the crate that reads a
/// provider's archive (`openchat-llm`), which is why the module is compiled into the crate and
/// not behind `#[cfg(test)]`. Nothing outside a test calls it.
pub mod testing {
    use super::{METHOD_DEFLATE, METHOD_STORED, SIG_CENTRAL, SIG_EOCD, SIG_LOCAL};
    use std::io::Write;

    /// The signature of a data descriptor: the sizes and checksum that follow an entry's data
    /// when its local header could not have them yet.
    const SIG_DESCRIPTOR: u32 = 0x0807_4b50;
    /// The flag bit that says a data descriptor follows the data.
    const FLAG_DESCRIPTOR: u16 = 0x0008;
    /// The ZIP version an archive of this kind needs to be read (2.0).
    const VERSION: u16 = 20;

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for byte in data {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb8_8320 & (!(crc & 1)).wrapping_add(1));
            }
        }
        !crc
    }

    /// An archive of `entries` (name, contents), written the way real producers write one.
    /// `deflate` compresses every entry (they are stored otherwise). `descriptor` writes each
    /// entry as a streaming producer does: zero for the sizes and the checksum in its local
    /// header, and the real ones in a data descriptor after the data, which is how NovelAI's
    /// archives arrive.
    pub fn make_zip(entries: &[(&str, &[u8])], deflate: bool, descriptor: bool) -> Vec<u8> {
        let mut parts: Vec<u8> = Vec::new();
        let mut central: Vec<u8> = Vec::new();
        let flags: u16 = if descriptor { FLAG_DESCRIPTOR } else { 0 };
        let method: u16 = if deflate { METHOD_DEFLATE } else { METHOD_STORED };
        for (name, raw) in entries {
            let stored = if deflate {
                let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                encoder.write_all(raw).unwrap();
                encoder.finish().unwrap()
            } else {
                raw.to_vec()
            };
            let crc = crc32(raw);
            let offset = parts.len() as u32;
            let (crc_here, stored_here, raw_here) = if descriptor { (0, 0, 0) } else { (crc, stored.len() as u32, raw.len() as u32) };
            // The local header, the name, the data
            parts.extend_from_slice(&SIG_LOCAL.to_le_bytes());
            parts.extend_from_slice(&VERSION.to_le_bytes());
            parts.extend_from_slice(&flags.to_le_bytes());
            parts.extend_from_slice(&method.to_le_bytes());
            parts.extend_from_slice(&[0; 4]); // time, date
            parts.extend_from_slice(&crc_here.to_le_bytes());
            parts.extend_from_slice(&stored_here.to_le_bytes());
            parts.extend_from_slice(&raw_here.to_le_bytes());
            parts.extend_from_slice(&(name.len() as u16).to_le_bytes());
            parts.extend_from_slice(&0u16.to_le_bytes()); // no extra field
            parts.extend_from_slice(name.as_bytes());
            parts.extend_from_slice(&stored);
            if descriptor {
                parts.extend_from_slice(&SIG_DESCRIPTOR.to_le_bytes());
                parts.extend_from_slice(&crc.to_le_bytes());
                parts.extend_from_slice(&(stored.len() as u32).to_le_bytes());
                parts.extend_from_slice(&(raw.len() as u32).to_le_bytes());
            }
            // The entry's header in the central directory
            central.extend_from_slice(&SIG_CENTRAL.to_le_bytes());
            central.extend_from_slice(&VERSION.to_le_bytes()); // made by
            central.extend_from_slice(&VERSION.to_le_bytes()); // needed to read
            central.extend_from_slice(&flags.to_le_bytes());
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&[0; 4]); // time, date
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(stored.len() as u32).to_le_bytes());
            central.extend_from_slice(&(raw.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]); // extra, comment, disk, attributes
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let central_offset = parts.len() as u32;
        let mut out = parts;
        out.extend_from_slice(&central);
        // The end record
        out.extend_from_slice(&SIG_EOCD.to_le_bytes());
        out.extend_from_slice(&[0; 4]); // disk numbers
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&central_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // no comment
        out
    }
}

#[cfg(test)]
mod tests {
    use super::testing::make_zip;
    use super::*;

    const PNG: &[u8] = &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d, 0x49, 0x48, 0x44, 0x52];

    fn b64(data: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(data)
    }

    fn all(buf: &[u8]) -> Result<Vec<ZipEntry>> {
        zip_entries(buf, ZipLimits::default())
    }

    #[test]
    fn stored_entries_read_back_verbatim() {
        let zip = make_zip(&[("a.txt", b"hello"), ("image_0.png", PNG)], false, false);
        let entries = all(&zip).unwrap();
        assert_eq!(entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["a.txt", "image_0.png"]);
        assert_eq!(entries[0].data, b"hello");
        assert_eq!(entries[1].data, PNG);
    }

    #[test]
    fn deflated_entries_with_data_descriptors() {
        let big: Vec<u8> = b"abc".iter().copied().cycle().take(50_000).collect();
        let zip = make_zip(&[("image_0.png", &big)], true, true);
        // The local header really does carry zero sizes, as NovelAI's archives do
        assert_eq!(u32_at(&zip, local_header::COMPRESSED_SIZE), Some(0));
        let entries = all(&zip).unwrap();
        assert_eq!(entries[0].name, "image_0.png");
        assert_eq!(entries[0].data, big);
    }

    #[test]
    fn directories_skipped_unsupported_methods_and_garbage_rejected() {
        let zip = make_zip(&[("dir/", b""), ("dir/f.txt", b"x")], false, false);
        assert_eq!(all(&zip).unwrap().iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["dir/f.txt"]);
        assert!(all(b"not a zip at all").unwrap_err().message().contains("not a zip"));
        assert!(all(b"").unwrap_err().message().contains("not a zip"));
        let mut bzip = make_zip(&[("f", b"x")], false, false);
        // One entry with a one-character name: its header is the last thing before the end record
        let at = bzip.len() - end_record::LEN - (central_header::LEN + 1) + central_header::METHOD;
        bzip[at..at + 2].copy_from_slice(&12u16.to_le_bytes());
        assert!(all(&bzip).unwrap_err().message().contains("unsupported zip compression method 12"));
    }

    #[test]
    fn image_data_urls_keep_only_image_files() {
        let zip = make_zip(&[("image_0.png", PNG), ("metadata.json", b"{}"), ("image_1.webp", b"RIFF")], false, false);
        assert_eq!(
            zip_image_data_urls(&zip).unwrap(),
            [format!("data:image/png;base64,{}", b64(PNG)), format!("data:image/webp;base64,{}", b64(b"RIFF"))]
        );
    }

    #[test]
    fn an_entry_that_inflates_past_the_bound_is_rejected() {
        // 1 MB of zeros deflates to about a kilobyte
        let zeros = vec![0u8; 1024 * 1024];
        let bomb = make_zip(&[("image_0.png", &zeros)], true, false);
        assert!(bomb.len() < 16 * 1024);
        let small = ZipLimits { max_entry_bytes: 64 * 1024, ..ZipLimits::default() };
        assert!(zip_entries(&bomb, small).unwrap_err().message().contains("too large"));
        assert_eq!(all(&bomb).unwrap()[0].data.len(), 1024 * 1024);

        // The bound also covers the archive as a whole
        let part = vec![0u8; 40_000];
        let many = make_zip(&[("a.png", &part), ("b.png", &part)], true, false);
        let total = |max_total_bytes| ZipLimits { max_total_bytes, ..ZipLimits::default() };
        assert!(zip_entries(&many, total(60_000)).unwrap_err().message().contains("too large"));
        assert_eq!(zip_entries(&many, total(80_000)).unwrap().len(), 2);
    }

    #[test]
    fn extensionless_names_are_not_images_and_a_signature_in_the_comment_is_ignored() {
        let zip = make_zip(&[("png", PNG), ("dir/webp", b"RIFF"), ("real.png", PNG)], false, false);
        assert_eq!(zip_image_data_urls(&zip).unwrap(), [format!("data:image/png;base64,{}", b64(PNG))]);

        // A comment whose bytes hold the end-of-directory signature, then more text
        let mut fake = vec![0x50, 0x4b, 0x05, 0x06];
        fake.extend_from_slice(&[0; 18]);
        fake.extend_from_slice(b"comment!");
        let mut with_comment = zip.clone();
        let at = zip.len() - end_record::LEN + end_record::COMMENT_LEN;
        with_comment[at..].copy_from_slice(&(fake.len() as u16).to_le_bytes());
        with_comment.extend_from_slice(&fake);
        assert_eq!(all(&with_comment).unwrap().len(), 3);
    }
}
