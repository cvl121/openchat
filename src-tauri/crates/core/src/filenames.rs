//! Names that are safe to give a file, on every system the app runs on, and a name's extension.

use crate::js_compat::is_js_space;
use regex::Regex;
use std::sync::LazyLock;

// Device names Windows refuses as file names, with or without an extension
static WINDOWS_RESERVED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(con|prn|aux|nul|com[1-9]|lpt[1-9])(\s*(\.|$))").unwrap());

/// `name` made safe to use as a file or directory name on Windows, macOS and Linux alike, so
/// that a data folder can be moved between them. Path separators, the punctuation Windows
/// forbids and control characters become `_`; white space at both ends and trailing dots go
/// (Windows drops them when it creates a file); a Windows device name (`CON`, `COM1.txt`) gets a
/// `_` in front; what is left empty becomes `Unnamed`. The result of a second pass is the same.
///
/// The result is one name, but it is not proof that a path stays in its folder: a path built
/// from it still goes through [`crate::data_folder::safe_child`].
pub fn sanitize_filename(name: &str) -> String {
    let replaced: String = name.chars().map(|c| if c <= '\u{1f}' || r#"/\:*?"<>|"#.contains(c) { '_' } else { c }).collect();
    // The white space is JavaScript's: a name has to come out as it did when the versions before
    // 0.10 named the files that data folders hold now. Taking the trailing dots and spaces off
    // together also folds "." and ".." down to nothing and keeps a second pass identical even
    // when non-ASCII whitespace stood ahead of a trailing dot.
    let cleaned = replaced.trim_start_matches(is_js_space).trim_end_matches(|c: char| c == '.' || is_js_space(c));
    if cleaned.is_empty() {
        return "Unnamed".to_owned();
    }
    if WINDOWS_RESERVED.is_match(cleaned) {
        return format!("_{cleaned}");
    }
    cleaned.to_owned()
}

/// The extension of a file name, in lower case and without its dot: what follows the last dot.
/// Empty where the name has no dot, and where its only dot is the first character (`.gitignore`
/// is a name, not an extension). `name` is a file's name, not a path: a separator in it is a
/// character like any other.
pub fn extension(name: &str) -> String {
    match name.rfind('.') {
        Some(dot) if dot > 0 => name[dot + 1..].to_lowercase(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::{extension, sanitize_filename};

    #[test]
    fn replaces_path_separators_and_reserved_punctuation() {
        assert_eq!(sanitize_filename("a/b\\c:d*e?f\"g<h>i|j"), "a_b_c_d_e_f_g_h_i_j");
        assert_eq!(sanitize_filename("../x"), ".._x");
        assert_eq!(sanitize_filename("  Alice  "), "Alice");
        assert_eq!(sanitize_filename("José (v2)"), "José (v2)");
    }

    #[test]
    fn empty_blank_and_directory_references_become_unnamed() {
        for bad in ["", "  ", ".", "..", "...", " . "] {
            assert_eq!(sanitize_filename(bad), "Unnamed", "{bad:?}");
        }
    }

    #[test]
    fn strips_trailing_dots_and_spaces() {
        assert_eq!(sanitize_filename("Alice."), "Alice");
        assert_eq!(sanitize_filename("Alice..."), "Alice");
        assert_eq!(sanitize_filename("Alice. . "), "Alice");
        assert_eq!(sanitize_filename("Dr. Who"), "Dr. Who");
        assert_eq!(sanitize_filename(".hidden"), ".hidden");
    }

    #[test]
    fn prefixes_windows_reserved_device_names() {
        for name in ["CON", "con", "PRN", "AUX", "NUL", "COM1", "com9", "LPT1", "lpt9"] {
            assert_eq!(sanitize_filename(name), format!("_{name}"));
            assert_eq!(sanitize_filename(&format!("{name}.txt")), format!("_{name}.txt"));
            assert_eq!(sanitize_filename(&format!("{name} .txt")), format!("_{name} .txt"));
        }
        for ordinary in ["console", "COM0", "COM10", "nullable", "my con"] {
            assert_eq!(sanitize_filename(ordinary), ordinary);
        }
    }

    #[test]
    fn strips_ascii_control_characters() {
        assert_eq!(sanitize_filename("a\x00b\tc\nd\x1fe"), "a_b_c_d_e");
    }

    #[test]
    fn extension_is_what_follows_the_last_dot_in_lower_case() {
        assert_eq!(extension("notes.md"), "md");
        assert_eq!(extension("NOTES.TXT"), "txt");
        assert_eq!(extension("archive.tar.gz"), "gz");
        assert_eq!(extension("Makefile"), "");
        assert_eq!(extension(".gitignore"), "");
        assert_eq!(extension(".config.json"), "json");
        assert_eq!(extension("trailing."), "");
        assert_eq!(extension(""), "");
        // A name, not a path: nothing is split off first
        assert_eq!(extension("dir.d/file"), "d/file");
    }

    #[test]
    fn is_idempotent() {
        for name in ["CON", "Alice.", "Alice\u{00a0}.", "CON\u{00a0}.", "Foo\u{3000}...", "a/b", "..", "com1.png", "plain"] {
            let once = sanitize_filename(name);
            assert_eq!(sanitize_filename(&once), once, "{name}");
        }
    }
}
