//! Names that are safe to give a file, on every system the app runs on.

use regex::Regex;
use std::sync::LazyLock;

// Device names Windows refuses as file names, with or without an extension
static WINDOWS_RESERVED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(con|prn|aux|nul|com[1-9]|lpt[1-9])(\s*(\.|$))").unwrap());

/// Make a name safe to use as a file or directory name.
pub fn sanitize_filename(name: &str) -> String {
    let replaced: String = name.chars().map(|c| if c <= '\u{1f}' || r#"/\:*?"<>|"#.contains(c) { '_' } else { c }).collect();
    // Windows drops trailing dots and spaces when it creates a file. This
    // also folds "." and ".." down to nothing.
    let cleaned = replaced.trim_matches(crate::js::is_space).trim_end_matches(['.', ' ']);
    if cleaned.is_empty() {
        return "Unnamed".to_owned();
    }
    if WINDOWS_RESERVED.is_match(cleaned) {
        return format!("_{cleaned}");
    }
    cleaned.to_owned()
}

#[cfg(test)]
mod tests {
    use super::sanitize_filename;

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
    fn is_idempotent() {
        for name in ["CON", "Alice.", "a/b", "..", "com1.png", "plain"] {
            let once = sanitize_filename(name);
            assert_eq!(sanitize_filename(&once), once, "{name}");
        }
    }
}
