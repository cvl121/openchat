//! The files the index is made from: listing them, decoding plain-text documents,
//! and telling whether a source has changed since it was indexed.
//!
//! The last is a safety rule of recall. What a search finds is sent to the provider, so it
//! must be what the files say now: a message the user has edited or deleted must not be sent
//! on the strength of an index that has not caught up. [`source_is_current`] is the check a
//! search makes before it uses anything of a source, and the same comparison of size,
//! modification time and SHA-256 prefix digest is what lets a pass over the files skip the
//! ones that did not change.
//!
//! A conversation mostly changes by growing: a line is appended for each message. A file that
//! has only grown is told from one that was rewritten by the SHA-256 digest of the entire
//! indexed prefix `[0 .. size]` ([`verify_grown_prefix`]), stored in `sources.tail`. What was
//! indexed of such a file is guaranteed byte-for-byte identical, and only the new lines need
//! reading.

use crate::database::Source;
use crate::kind::Kind;
use openchat_core::DataFolder;
use sha2::{Digest, Sha256};
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Window (in milliseconds) within which a matching `(size, mtime)` still verifies the file's
/// SHA-256 digest, guarding against same-size rewrites within coarse filesystem timestamp ticks
/// (Linux coarse jiffies, Windows ticks, or 2-second FAT/exFAT resolution).
const RECENT_MTIME_WINDOW_MS: f64 = 3_000.0;

/// How many leading bytes (or UTF-16 code units) of a document are checked for NULs to refuse
/// binary files masquerading under a text extension.
const BINARY_CHECK_BYTES: usize = 8_192;
const BINARY_CHECK_UNITS: usize = 4_096;

/// What is compared to tell whether a file has changed since it was indexed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Stat {
    /// The file's size in bytes.
    pub size: i64,
    /// When the file was last modified: milliseconds since 1970, with the fraction the file
    /// system keeps. Always computed the same way (seconds × 1000 + nanoseconds ÷ 1 000 000),
    /// so the same file gives the same number every time and equality is a fair test.
    pub mtime: f64,
}

fn millis_since_epoch(time: SystemTime) -> f64 {
    let millis = |d: std::time::Duration| d.as_secs() as f64 * 1e3 + f64::from(d.subsec_nanos()) / 1e6;
    match time.duration_since(UNIX_EPOCH) {
        Ok(since) => millis(since),
        Err(before) => -millis(before.duration()),
    }
}

impl Stat {
    /// Build a [`Stat`] from already-queried [`Metadata`] (such as an open [`File`] handle).
    pub fn from_metadata(meta: &Metadata) -> io::Result<Self> {
        Ok(Self { size: meta.len() as i64, mtime: millis_since_epoch(meta.modified()?) })
    }

    /// The size and modification time of the file at `path`, as it is now.
    pub fn of(path: &Path) -> io::Result<Self> {
        Self::from_metadata(&fs::metadata(path)?)
    }

    /// Whether `mtime` is close enough to the current wall clock (or unset) that a second write
    /// of the exact same byte length could have landed in the same filesystem timestamp tick.
    pub fn is_recent(self) -> bool {
        if self.mtime <= 0.0 {
            return true;
        }
        let now = millis_since_epoch(SystemTime::now());
        (now - self.mtime).abs() < RECENT_MTIME_WINDOW_MS
    }
}

/// A file found in a folder, as it was when the folder was listed.
#[derive(Debug, Clone)]
pub(crate) struct Listed {
    /// The file's name in its folder.
    pub file: String,
    /// Its size and modification time at that moment.
    pub stat: Stat,
}

/// Regular files of a folder that `accept` lets through, with their stats. Files whose name
/// starts with a dot are left out, and so is everything in a folder that cannot be read.
pub(crate) fn list_files(dir: &Path, accept: impl Fn(&str) -> bool) -> Vec<Listed> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        // A name that is not Unicode is no name the index could keep
        let Ok(file) = entry.file_name().into_string() else { continue };
        // The entry's own type: a link to a file is not a file of this folder
        if file.starts_with('.') || !entry.file_type().is_ok_and(|kind| kind.is_file()) || !accept(&file) {
            continue;
        }
        if let Ok(stat) = Stat::of(&dir.join(&file)) {
            out.push(Listed { file, stat });
        }
    }
    // By name, whatever order the system hands the entries out in: the files
    // are indexed in this order, and of two passages that rank the same the
    // one indexed first is found first. A conversation's name starts with its
    // date, so that is the older one, on every system.
    out.sort_by(|a, b| a.file.cmp(&b.file));
    out
}

/// Whether a file of the conversations folder is a conversation: a `.jsonl` file.
pub(crate) fn is_chat_file(name: &str) -> bool {
    name.to_lowercase().ends_with(".jsonl")
}

/// Lowercase hexadecimal encoding of `bytes`.
pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

/// The lowercase hex SHA-256 digest of `bytes`: what `sources.tail` holds.
pub(crate) fn digest_of(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Hash the first `len` bytes of `file` from offset `0`, leaving the file cursor positioned at
/// `len`. Returns `Ok(None)` if the file ends before `len` bytes (e.g. concurrent truncation),
/// or `Ok(Some((hasher, last_byte)))` on success.
pub(crate) fn hash_prefix(file: &mut File, len: u64) -> io::Result<Option<(Sha256, Option<u8>)>> {
    file.seek(SeekFrom::Start(0))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 16 * 1024];
    let mut remaining = len;
    let mut last_byte = None;
    while remaining > 0 {
        let take = buf.len().min(remaining as usize);
        let read = file.read(&mut buf[..take])?;
        if read == 0 {
            return Ok(None);
        }
        hasher.update(&buf[..read]);
        last_byte = Some(buf[read - 1]);
        remaining -= read as u64;
    }
    Ok(Some((hasher, last_byte)))
}

/// Verify that a grown conversation file still begins with the exact `known_size` bytes whose
/// SHA-256 hex digest is `known_tail`, ending on a newline (`\n`). When it does, returns the
/// in-progress [`Sha256`] state positioned right at `known_size` so appended lines can extend
/// the digest without re-reading the prefix.
pub(crate) fn verify_grown_prefix(file: &mut File, known_size: i64, known_tail: &str, current_size: i64) -> io::Result<Option<Sha256>> {
    if !(known_size > 0 && current_size > known_size && !known_tail.is_empty()) {
        return Ok(None);
    }
    let Some((hasher, last_byte)) = hash_prefix(file, known_size as u64)? else { return Ok(None) };
    if last_byte != Some(b'\n') {
        return Ok(None);
    }
    Ok((hex(&hasher.clone().finalize()) == known_tail).then_some(hasher))
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> Option<String> {
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| if little_endian { u16::from_le_bytes([pair[0], pair[1]]) } else { u16::from_be_bytes([pair[0], pair[1]]) })
        .collect();
    if units.iter().take(BINARY_CHECK_UNITS).any(|&unit| unit == 0) {
        return None;
    }
    String::from_utf16(&units).ok()
}

/// Decode plain-text document bytes (UTF-8 with or without BOM, or UTF-16LE/BE with BOM),
/// returning `None` when the file looks binary (contains NULs or invalid UTF-16).
pub(crate) fn decode_document_bytes(bytes: &[u8]) -> Option<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(rest, true);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(rest, false);
    }
    if bytes[..bytes.len().min(BINARY_CHECK_BYTES)].contains(&0) {
        return None;
    }
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    Some(String::from_utf8_lossy(body).into_owned())
}

/// Whether the passages of a source can be used: `Some(true)` when its file is
/// as it was indexed (or, for a conversation, has only grown with the indexed
/// prefix intact), `Some(false)` when it has changed since (what was indexed
/// may be text the user has edited or deleted), `None` when it is gone.
pub(crate) fn source_is_current(data: &DataFolder, kind: Kind, name: &str, known: &Source) -> Option<bool> {
    let full = kind.dir(data).join(name);
    let mut handle = match File::open(&full) {
        Ok(handle) => handle,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
        Err(_) => return Some(false),
    };
    let Ok(meta) = handle.metadata() else { return Some(false) };
    let Ok(stat) = Stat::from_metadata(&meta) else { return Some(false) };
    if known.tail.is_empty() {
        return Some(false);
    }
    if known.size == stat.size && known.mtime == stat.mtime {
        if !stat.is_recent() {
            return Some(true);
        }
        return Some(
            hash_prefix(&mut handle, stat.size as u64).ok().flatten().is_some_and(|(hasher, _)| hex(&hasher.finalize()) == known.tail),
        );
    }
    if kind != Kind::Chat {
        return Some(false);
    }
    Some(verify_grown_prefix(&mut handle, known.size, &known.tail, stat.size).ok().flatten().is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_only_grew_is_told_from_one_that_was_rewritten_anywhere_in_the_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("chat.jsonl");
        let padding = "x".repeat(128);
        let first = format!("{{}}\n{{\"mes\":\"secret 1234\"}}\n{{\"mes\":\"{padding}\"}}\n");
        fs::write(&file, first.as_bytes()).unwrap();
        let digest = digest_of(first.as_bytes());
        let size = first.len() as i64;
        let check = || {
            let mut handle = File::open(&file).unwrap();
            let current = Stat::from_metadata(&handle.metadata().unwrap()).unwrap().size;
            verify_grown_prefix(&mut handle, size, &digest, current).unwrap().is_some()
        };

        // Not grown: nothing to extend
        assert!(!check());
        // Grown with the entire indexed prefix untouched
        fs::write(&file, format!("{first}{{\"mes\":\"two\"}}\n")).unwrap();
        assert!(check());
        // Grown, and the last 128 bytes of the prefix still match, but an earlier byte changed
        let edited = format!("{{}}\n{{\"mes\":\"secret XXXX\"}}\n{{\"mes\":\"{padding}\"}}\n{{\"mes\":\"two\"}}\n");
        fs::write(&file, edited.as_bytes()).unwrap();
        assert!(!check());
        // An indexed part that did not end a line is never extended
        let partial = b"{}\n{\"mes\":\"on";
        fs::write(&file, [partial.as_slice(), b"e\"}\n"].concat()).unwrap();
        let mut handle = File::open(&file).unwrap();
        let current = Stat::from_metadata(&handle.metadata().unwrap()).unwrap().size;
        assert!(verify_grown_prefix(&mut handle, partial.len() as i64, &digest_of(partial), current).unwrap().is_none());
    }

    #[test]
    fn utf8_and_utf16_bom_text_documents_decode_while_binary_files_are_rejected() {
        assert_eq!(decode_document_bytes(b"plain utf-8").as_deref(), Some("plain utf-8"));
        assert_eq!(decode_document_bytes(b"\xEF\xBB\xBFbom utf-8").as_deref(), Some("bom utf-8"));
        assert_eq!(decode_document_bytes(b"binary\0file"), None);

        let mut utf16_le = vec![0xFF, 0xFE];
        let mut utf16_be = vec![0xFE, 0xFF];
        for unit in "Hello, 日本語!".encode_utf16() {
            utf16_le.extend_from_slice(&unit.to_le_bytes());
            utf16_be.extend_from_slice(&unit.to_be_bytes());
        }
        assert_eq!(decode_document_bytes(&utf16_le).as_deref(), Some("Hello, 日本語!"));
        assert_eq!(decode_document_bytes(&utf16_be).as_deref(), Some("Hello, 日本語!"));
        // UTF-32LE BOM starts with FF FE 00 00 (contains a NUL code unit) and is refused
        assert_eq!(decode_document_bytes(&[0xFF, 0xFE, 0x00, 0x00, 0x41, 0x00, 0x00, 0x00]), None);
    }

    #[test]
    fn the_time_of_a_file_reads_the_same_twice() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f.txt");
        fs::write(&file, b"x").unwrap();
        let first = Stat::of(&file).unwrap();
        let second = Stat::of(&file).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.size, 1);
        assert!(first.is_recent());
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64() * 1e3;
        assert!((now - first.mtime).abs() < 60_000.0, "{} vs {now}", first.mtime);
    }
}
