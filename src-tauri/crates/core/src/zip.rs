//! Minimal read-only ZIP parser for provider responses that come back as an
//! archive (NovelAI wraps generated images in one). Walks the central
//! directory, the only place sizes are reliable when entries were written
//! with data descriptors, and inflates each entry.

use crate::error::{Error, Result};
use crate::shared::image_mime;
use base64::Engine;
use std::io::Read;

const SIG_EOCD: u32 = 0x0605_4b50;
const SIG_CENTRAL: u32 = 0x0201_4b50;
const SIG_LOCAL: u32 = 0x0403_4b50;
const METHOD_STORED: u16 = 0;
const METHOD_DEFLATE: u16 = 8;

// A few kilobytes of deflate can expand to gigabytes. Generated images are a
// few MB each, so anything past these bounds is a broken or hostile archive.
pub const MAX_ZIP_ENTRY_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_ZIP_TOTAL_BYTES: usize = 512 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipEntry {
    pub name: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Copy)]
pub struct ZipLimits {
    pub max_entry_bytes: usize,
    pub max_total_bytes: usize,
}

impl Default for ZipLimits {
    fn default() -> Self {
        Self { max_entry_bytes: MAX_ZIP_ENTRY_BYTES, max_total_bytes: MAX_ZIP_TOTAL_BYTES }
    }
}

fn u16_at(buf: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes(buf.get(at..at + 2)?.try_into().ok()?)))
}

fn u32_at(buf: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(buf.get(at..at + 4)?.try_into().ok()?))
}

/// The entries of a zip archive, in archive order. Directories are skipped.
/// Fails on a malformed archive, an unsupported compression method, or an
/// entry (or the archive as a whole) that inflates past the size bounds.
pub fn zip_entries(buf: &[u8], limits: ZipLimits) -> Result<Vec<ZipEntry>> {
    // End-of-central-directory record: fixed 22 bytes plus an optional comment
    // of up to 65535 bytes, so scan backwards from the end.
    let not_zip = || Error::new("not a zip archive");
    let min_eocd = buf.len().checked_sub(22).ok_or_else(not_zip)?;
    let eocd = (min_eocd.saturating_sub(65535)..=min_eocd)
        .rev()
        .find(|&i| u32_at(buf, i) == Some(SIG_EOCD) && u16_at(buf, i + 20) == Some(buf.len() - (i + 22)))
        .ok_or_else(not_zip)?;
    let corrupt = || Error::new("corrupt zip central directory");
    let count = u16_at(buf, eocd + 10).ok_or_else(corrupt)?;
    let mut offset = u32_at(buf, eocd + 16).ok_or_else(corrupt)? as usize;
    let mut entries = Vec::new();
    let mut total = 0usize;
    for _ in 0..count {
        if u32_at(buf, offset) != Some(SIG_CENTRAL) || offset + 46 > buf.len() {
            return Err(corrupt());
        }
        let method = u16_at(buf, offset + 10).ok_or_else(corrupt)? as u16;
        let compressed_size = u32_at(buf, offset + 20).ok_or_else(corrupt)? as usize;
        let name_len = u16_at(buf, offset + 28).ok_or_else(corrupt)?;
        let extra_len = u16_at(buf, offset + 30).ok_or_else(corrupt)?;
        let comment_len = u16_at(buf, offset + 32).ok_or_else(corrupt)?;
        let local_offset = u32_at(buf, offset + 42).ok_or_else(corrupt)? as usize;
        let name_bytes = buf.get(offset + 46..offset + 46 + name_len).ok_or_else(corrupt)?;
        if offset + 46 + name_len + extra_len + comment_len > buf.len() {
            return Err(corrupt());
        }
        let name = String::from_utf8_lossy(name_bytes).into_owned();
        offset += 46 + name_len + extra_len + comment_len;
        if name.ends_with('/') {
            continue;
        }
        let corrupt_entry = || Error::new(format!("corrupt zip entry: {name}"));
        if u32_at(buf, local_offset) != Some(SIG_LOCAL) || local_offset + 30 > buf.len() {
            return Err(corrupt_entry());
        }
        // The local header's own name/extra lengths can differ from the central
        // directory's, so the data offset must come from the local header.
        let data_start = local_offset
            + 30
            + u16_at(buf, local_offset + 26).ok_or_else(corrupt_entry)?
            + u16_at(buf, local_offset + 28).ok_or_else(corrupt_entry)?;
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

/// What follows the last dot of a path's last part, in lower case ("" where there is none).
fn extension(name: &str) -> String {
    let base = name.rsplit('/').next().unwrap_or(name);
    match base.rfind('.') {
        Some(dot) if dot > 0 => base[dot + 1..].to_lowercase(),
        _ => String::new(),
    }
}

/// Image files in a zip archive as data URLs, in archive order.
pub fn zip_image_data_urls(buf: &[u8]) -> Result<Vec<String>> {
    Ok(zip_entries(buf, ZipLimits::default())?
        .into_iter()
        .filter_map(|entry| {
            let mime = image_mime(&extension(&entry.name))?;
            Some(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&entry.data)))
        })
        .collect())
}

/// A tiny zip writer for tests (this crate's and the request builders'):
/// archives the way real producers write them, optionally deflated,
/// optionally with data descriptors (sizes zeroed in the local header, as
/// NovelAI's streaming zipper writes them).
pub mod testing {
    use std::io::Write;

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

    pub fn make_zip(entries: &[(&str, &[u8])], deflate: bool, descriptor: bool) -> Vec<u8> {
        let mut parts: Vec<u8> = Vec::new();
        let mut central: Vec<u8> = Vec::new();
        let flags: u16 = if descriptor { 0x0008 } else { 0 };
        let method: u16 = if deflate { 8 } else { 0 };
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
            parts.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            parts.extend_from_slice(&20u16.to_le_bytes());
            parts.extend_from_slice(&flags.to_le_bytes());
            parts.extend_from_slice(&method.to_le_bytes());
            parts.extend_from_slice(&[0; 4]); // time, date
            parts.extend_from_slice(&crc_here.to_le_bytes());
            parts.extend_from_slice(&stored_here.to_le_bytes());
            parts.extend_from_slice(&raw_here.to_le_bytes());
            parts.extend_from_slice(&(name.len() as u16).to_le_bytes());
            parts.extend_from_slice(&0u16.to_le_bytes());
            parts.extend_from_slice(name.as_bytes());
            parts.extend_from_slice(&stored);
            if descriptor {
                parts.extend_from_slice(&0x0807_4b50u32.to_le_bytes());
                parts.extend_from_slice(&crc.to_le_bytes());
                parts.extend_from_slice(&(stored.len() as u32).to_le_bytes());
                parts.extend_from_slice(&(raw.len() as u32).to_le_bytes());
            }
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&flags.to_le_bytes());
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&[0; 4]);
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
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&central_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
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
        assert_eq!(u32_at(&zip, 18), Some(0));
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
        let at = bzip.len() - 22 - 46 - 1 + 10; // central directory method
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
        let at = zip.len() - 2;
        with_comment[at..].copy_from_slice(&(fake.len() as u16).to_le_bytes());
        with_comment.extend_from_slice(&fake);
        assert_eq!(all(&with_comment).unwrap().len(), 3);
    }
}
