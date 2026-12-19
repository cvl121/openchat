//! The Rust twin of src/shared/text.js.

use unicode_normalization::UnicodeNormalization;

/// The first `n` characters of `s` (never half of one).
pub fn truncate_chars(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((at, _)) => &s[..at],
        None => s,
    }
}

fn fold_char(ch: char) -> char {
    // Lower case, where that is still one character
    let mut lowered = ch.to_lowercase();
    let lower = match (lowered.next(), lowered.next()) {
        (Some(one), None) => one,
        _ => ch,
    };
    if lower.is_ascii() || matches!(lower, '\u{3000}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}') {
        return lower;
    }
    // Without its Latin combining marks, where that too is one character
    let mut base = std::iter::once(lower).nfd().filter(|c| !matches!(c, '\u{0300}'..='\u{036f}'));
    match (base.next(), base.next()) {
        (Some(one), None) => one,
        _ => lower,
    }
}

/// Case- and diacritic-insensitive fold for search ("jose" matches "José").
/// One character in, one character out: the nth character of the result is
/// the fold of the nth character of `s`, so a match found in the folded text
/// maps straight back onto the original by character position. Only Latin
/// combining marks are dropped; kana voicing marks and other scripts stay.
pub fn fold_text(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    s.chars().map(fold_char).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_by_character() {
        assert_eq!(truncate_chars("hello", 3), "hel");
        assert_eq!(truncate_chars("hi", 5), "hi");
        assert_eq!(truncate_chars("😀😀😀", 2), "😀😀");
        assert_eq!(truncate_chars("𠀀𠀁", 1), "𠀀");
        assert_eq!(truncate_chars("", 0), "");
    }

    #[test]
    fn folds_case_and_latin_marks_one_for_one() {
        assert_eq!(fold_text("José"), "jose");
        assert_eq!(fold_text("ÀÉÎõü"), "aeiou");
        assert_eq!(fold_text("Straße"), "straße");
        assert_eq!(fold_text("ば は"), "ば は"); // voicing marks are not Latin marks
        assert_eq!(fold_text("日本語 ABC"), "日本語 abc");
        for s in ["José", "İstanbul", "ﬁn", "한국어", "ΟΔΟΣ", "e\u{301}"] {
            assert_eq!(fold_text(s).chars().count(), s.chars().count(), "{s}");
        }
    }
}
