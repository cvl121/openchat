//! Names of files: the last part of a path and its extension, whether a name ends in an
//! extension, the names in a folder, and the random part that keeps two new files apart.
//!
//! Two notions of "extension" live in the workspace, and they differ on purpose:
//! - [`extname`] here takes a path as the user's system gave it (from a file dialog, or a name
//!   the page sent), splits the last part off first, and returns the extension as it is
//!   written: with its dot, in the case it has, trailing space included. The uploads use it
//!   to cut a name into stem and extension without losing a character.
//! - `openchat_core::filenames::extension` takes a file's name (never a path) and returns the
//!   extension in lower case without the dot: the form a type is looked up by.
//!
//! [`has_extension`] and [`strip_extension`] are a third, simpler thing: "does this name end in
//! `.json`", in any case, for telling the files of a folder apart.

use std::fs;
use std::path::Path;

/// The last part of a path, without the separators that follow it, for the platform given.
/// `/` separates everywhere. On Windows `\` separates too, and a drive letter (`C:`) is not
/// part of the name.
fn basename_on(name: &str, windows: bool) -> &str {
    let mut rest = name;
    if windows {
        let bytes = rest.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            rest = &rest[2..];
        }
    }
    let separator = |c: char| c == '/' || (windows && c == '\\');
    let rest = rest.trim_end_matches(separator);
    match rest.rfind(separator) {
        Some(at) => &rest[at + 1..],
        None => rest,
    }
}

/// The last part of a path, by the rules of the platform the app runs on: `notes.md` for
/// `/a/b/notes.md`, and for `a/notes.md/`. Empty when the path is nothing but separators.
pub(crate) fn basename(name: &str) -> &str {
    basename_on(name, cfg!(windows))
}

/// The extension of the last part of a path, as it is written: from that part's last dot to its
/// end, the dot included (`.gz` for `archive.tar.gz`, `.` for `a.`). Empty when the part has no
/// dot, and when its only dot is its first character (`.hidden` is a name, not an extension).
pub(crate) fn extname(name: &str) -> &str {
    let base = basename(name);
    match base.rfind('.') {
        Some(dot) if dot > 0 && base != ".." => &base[dot..],
        _ => "",
    }
}

/// `name` without `extension` at its end, when it ends in it; `None` when it does not.
/// `extension` is given in lower case and with its dot (`".json"`), and matches in any case
/// (a file copied from elsewhere may say `.JSON`).
pub(crate) fn strip_extension<'a>(name: &'a str, extension: &str) -> Option<&'a str> {
    let cut = name.len().checked_sub(extension.len())?;
    (name.is_char_boundary(cut) && name[cut..].eq_ignore_ascii_case(extension)).then(|| &name[..cut])
}

/// Whether `name` ends in `extension` (given in lower case, with its dot), in any case.
pub(crate) fn has_extension(name: &str, extension: &str) -> bool {
    strip_extension(name, extension).is_some()
}

/// The names in a folder, in the order the system gives them: files, folders and links alike.
/// Fails when the folder cannot be read (it is not there, for one).
pub(crate) fn file_names(dir: &Path) -> std::io::Result<Vec<String>> {
    fs::read_dir(dir)?.map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned())).collect()
}

/// Eight random hexadecimal digits: what tells apart two files made in the same second. New
/// conversations and uploads carry one in their name, so a new file never has the name of an
/// existing one.
pub(crate) fn short_id() -> String {
    let mut id = uuid::Uuid::new_v4().simple().to_string();
    id.truncate(8);
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_part_of_a_path_is_what_follows_its_last_separator() {
        assert_eq!(basename_on("/a/b/notes.md", false), "notes.md");
        assert_eq!(basename_on("a.txt/", false), "a.txt");
        assert_eq!(basename_on("/", false), "");
        assert_eq!(basename_on("a\\b.txt", false), "a\\b.txt");
        assert_eq!(basename_on("C:\\a\\b.txt\\", true), "b.txt");
        assert_eq!(basename_on("C:foo.txt", true), "foo.txt");
        assert_eq!(basename_on("C:", true), "");
        assert_eq!(basename_on("ab:c.txt", true), "ab:c.txt");
        assert_eq!(basename_on("\\\\srv\\share\\f.txt", true), "f.txt");
    }

    #[test]
    fn an_extension_starts_at_the_last_dot_of_the_last_part_and_keeps_what_follows_as_written() {
        assert_eq!(extname("note.txt "), ".txt ");
        assert_eq!(extname("archive.tar.gz"), ".gz");
        assert_eq!(extname("generated"), "");
        assert_eq!(extname(".hidden"), "");
        assert_eq!(extname("a/.b"), "");
        assert_eq!(extname("x/a.b/"), ".b");
        assert_eq!(extname(".."), "");
        assert_eq!(extname("a."), ".");
        assert_eq!(extname("..a.b"), ".b");
    }

    #[test]
    fn extensions_match_in_any_case_and_never_inside_a_character() {
        assert!(has_extension("a.json", ".json"));
        assert!(has_extension("UPPER.JSON", ".json"));
        assert!(has_extension(".json", ".json"));
        assert!(!has_extension("json", ".json"));
        assert!(!has_extension("a.jsonl", ".json"));
        assert!(!has_extension("日本語", ".json"));
        assert!(!has_extension("éjson", ".json"));
    }

    #[test]
    fn stripping_an_extension_leaves_the_rest_of_the_name_as_it_is() {
        assert_eq!(strip_extension("Warm.json", ".json"), Some("Warm"));
        assert_eq!(strip_extension("UPPER.JSON", ".json"), Some("UPPER"));
        assert_eq!(strip_extension("a.b.json", ".json"), Some("a.b"));
        assert_eq!(strip_extension(".json", ".json"), Some(""));
        assert_eq!(strip_extension("a.jsonl", ".json"), None);
        assert_eq!(strip_extension("éjson", ".json"), None);
    }

    #[test]
    fn short_ids_are_eight_hex_digits() {
        let id = short_id();
        assert_eq!(id.len(), 8);
        assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
    }
}
