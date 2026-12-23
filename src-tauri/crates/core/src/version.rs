//! The order of version numbers, for the update check ([`crate::updates`]).
//!
//! This is the Rust twin of `src/shared/version.js`, with which the page decides what is new
//! since the version the user last saw. Both must order two versions the same way, so a change
//! here belongs there too, with the same test cases (`tests/version.test.js`).
//!
//! The module is private to the crate: only the update check compares versions on this side.

use std::cmp::Ordering;

/// A version string taken apart.
struct Parsed {
    /// The numbers between the dots, up to the first `-`.
    nums: Vec<u64>,
    /// Whether anything follows a `-` ("1.0.0-beta.1").
    prerelease: bool,
}

/// The number a segment starts with, 0 where it starts with none ("10" is 10, "2rc" is 2, "x"
/// and "" are 0), so that a version that is not quite well-formed still gets an order. The twin
/// writes this `parseInt(n, 10) || 0`.
fn leading_number(segment: &str) -> u64 {
    let digits: String = segment.trim_start().chars().take_while(char::is_ascii_digit).collect();
    digits.parse().unwrap_or(0)
}

fn parse(version: &str) -> Parsed {
    let trimmed = version.trim();
    let s = trimmed.strip_prefix(['v', 'V']).unwrap_or(trimmed);
    let (core, prerelease) = match s.split_once('-') {
        Some((core, _)) => (core, true),
        None => (s, false),
    };
    Parsed { nums: core.split('.').map(leading_number).collect(), prerelease }
}

/// Compare dotted version strings by number ("1.10.0" is after "1.2.0"). A leading "v" is
/// ignored, and a missing segment counts as 0 ("1.0" equals "1.0.0"). A prerelease
/// ("1.0.0-beta.1") sorts below its release; two prereleases of the same release compare equal.
/// The app publishes no prereleases: the rule only keeps a stray one from counting as an update.
pub(crate) fn compare_versions(a: &str, b: &str) -> Ordering {
    let (pa, pb) = (parse(a), parse(b));
    for i in 0..pa.nums.len().max(pb.nums.len()) {
        let ordering = pa.nums.get(i).unwrap_or(&0).cmp(pb.nums.get(i).unwrap_or(&0));
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    // A prerelease is the lesser of the two
    pb.prerelease.cmp(&pa.prerelease)
}

#[cfg(test)]
mod tests {
    use super::compare_versions;
    use std::cmp::Ordering::{Equal, Greater, Less};

    #[test]
    fn numeric_segment_ordering() {
        assert_eq!(compare_versions("1.2.0", "1.10.0"), Less);
        assert_eq!(compare_versions("1.10.0", "1.2.0"), Greater);
        assert_eq!(compare_versions("2.0.0", "2.0.0"), Equal);
        assert_eq!(compare_versions("1.0", "1.0.0"), Equal);
        assert_eq!(compare_versions("v1.1.0", "1.0.9"), Greater);
        assert_eq!(compare_versions("", "1.0.0"), Less);
    }

    #[test]
    fn a_prerelease_sorts_below_its_release() {
        assert_eq!(compare_versions("1.0.0-beta.1", "1.0.0"), Less);
        assert_eq!(compare_versions("1.0.0", "1.0.0-beta.1"), Greater);
        assert_eq!(compare_versions("v1.0.0-rc.1", "v1.0.0"), Less);
        assert_eq!(compare_versions("1.0.0-beta.1", "0.9.9"), Greater);
        assert_eq!(compare_versions("1.0.0-beta.1", "1.0.1"), Less);
        assert_eq!(compare_versions("1.0.0-beta.1", "1.0.0-beta.2"), Equal);
        assert_eq!(compare_versions("1.0.0-5", "1.0.0"), Less);
    }
}
