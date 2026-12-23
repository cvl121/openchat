//! The files the index is made from: listing them, and telling whether one has changed since
//! it was indexed.
//!
//! The second is a safety rule of recall. What a search finds is sent to the provider, so it
//! must be what the files say now: a message the user has edited or deleted must not be sent
//! on the strength of an index that has not caught up. [`source_is_current`] is the check a
//! search makes before it uses anything of a source, and the same comparison of size and
//! modification time is what lets a pass over the files skip the ones that did not change.
//!
//! A conversation mostly changes by growing: a line is appended for each message. A file that
//! has only grown is told from one that was rewritten by its `tail`, the last bytes of the
//! part that was indexed ([`indexed_end`]). What was indexed of such a file is still what it
//! says, and only the new lines need reading.

use crate::database::Source;
use crate::kind::Kind;
use openchat_core::DataFolder;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::UNIX_EPOCH;

/// How much of the end of a conversation file is remembered, to tell a file
/// that has only grown from one that was rewritten.
const TAIL_BYTES: u64 = 64;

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

impl Stat {
    /// The size and modification time of the file at `path`, as it is now.
    pub fn of(path: &Path) -> io::Result<Self> {
        let meta = fs::metadata(path)?;
        let millis = |d: std::time::Duration| d.as_secs() as f64 * 1e3 + f64::from(d.subsec_nanos()) / 1e6;
        let mtime = match meta.modified()?.duration_since(UNIX_EPOCH) {
            Ok(since) => millis(since),
            Err(before) => -millis(before.duration()),
        };
        Ok(Self { size: meta.len() as i64, mtime })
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

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

/// The last `TAIL_BYTES` bytes of what was indexed of a conversation (all of it when it is
/// shorter), in hex: what `sources.tail` holds.
pub(crate) fn tail_of(bytes: &[u8]) -> String {
    hex(&bytes[bytes.len().saturating_sub(TAIL_BYTES as usize)..])
}

/// Bytes [from, to) of a file (fewer when the file ends before `to`).
pub(crate) fn read_range(full: &Path, from: u64, to: u64) -> io::Result<Vec<u8>> {
    let mut file = File::open(full)?;
    file.seek(SeekFrom::Start(from))?;
    let mut buffer = Vec::new();
    file.take(to.saturating_sub(from)).read_to_end(&mut buffer)?;
    Ok(buffer)
}

/// The end of the indexed part of a conversation that has only grown since: the
/// part that was indexed (`size` bytes ending in `tail`) is still there byte
/// for byte. None when it is not, or when the file has not grown.
///
/// Only the last `TAIL_BYTES` bytes of that part are compared, and it has to end a line: an
/// indexed part that stops in the middle of a line is never taken for one that only grew.
pub(crate) fn indexed_end(full: &Path, size: i64, tail: &str, stat: Stat) -> io::Result<Option<Vec<u8>>> {
    if !(size > 0 && stat.size > size) {
        return Ok(None);
    }
    let size = size as u64;
    let end = read_range(full, size - TAIL_BYTES.min(size), size)?;
    Ok((hex(&end) == tail && end.last() == Some(&b'\n')).then_some(end))
}

/// Whether the passages of a source can be used: Some(true) when its file is
/// as it was indexed (or has only grown), Some(false) when it has changed
/// since (what was indexed may be text the user has edited or deleted), None
/// when it is gone.
pub(crate) fn source_is_current(data: &DataFolder, kind: Kind, name: &str, known: &Source) -> Option<bool> {
    let full = kind.dir(data).join(name);
    let stat = Stat::of(&full).ok()?;
    if known.size == stat.size && known.mtime == stat.mtime {
        return Some(true);
    }
    if kind != Kind::Chat {
        return Some(false);
    }
    Some(indexed_end(&full, known.size, &known.tail, stat).ok()?.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_only_grew_is_told_from_one_that_was_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("chat.jsonl");
        let first = b"{}\n{\"mes\":\"one\"}\n";
        fs::write(&file, first).unwrap();
        let tail = tail_of(first);
        let size = first.len() as i64;
        let stat = || Stat::of(&file).unwrap();

        // Not grown: nothing to say
        assert_eq!(indexed_end(&file, size, &tail, stat()).unwrap(), None);
        // Grown, the indexed part untouched
        fs::write(&file, [first.as_slice(), b"{\"mes\":\"two\"}\n"].concat()).unwrap();
        assert_eq!(indexed_end(&file, size, &tail, stat()).unwrap().as_deref(), Some(first.as_slice()));
        // Longer, but what was indexed is no longer what is there
        fs::write(&file, b"{}\n{\"mes\":\"ONE\"}\n{\"mes\":\"two\"}\n").unwrap();
        assert_eq!(indexed_end(&file, size, &tail, stat()).unwrap(), None);
        // An indexed part that did not end a line is never extended
        let partial = b"{}\n{\"mes\":\"on";
        fs::write(&file, [partial.as_slice(), b"e\"}\n"].concat()).unwrap();
        assert_eq!(indexed_end(&file, partial.len() as i64, &tail_of(partial), stat()).unwrap(), None);
    }

    #[test]
    fn the_tail_is_the_last_bytes_in_hex() {
        assert_eq!(tail_of(b"\x00\xffA\n"), "00ff410a");
        assert_eq!(tail_of(&[b'x'; 100]).len(), 128);
        assert_eq!(tail_of(b""), "");
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        fs::write(&file, b"0123456789").unwrap();
        assert_eq!(read_range(&file, 2, 5).unwrap(), b"234");
        assert_eq!(read_range(&file, 8, 50).unwrap(), b"89");
        assert_eq!(read_range(&file, 5, 5).unwrap(), b"");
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
        // Milliseconds, of a time that is not long ago
        let now = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64() * 1e3;
        assert!((now - first.mtime).abs() < 60_000.0, "{} vs {now}", first.mtime);
    }
}
