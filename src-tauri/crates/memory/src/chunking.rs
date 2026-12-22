//! Chunking: cutting a text into pieces small enough to be one passage each (pure functions).
//!
//! A message or a document is indexed in chunks of about [`CHUNK_CHARS`] characters, so that a
//! hit is a paragraph or two that can be put into a prompt, not a whole file. A cut falls where
//! a reader would make it: between paragraphs, else between lines, else after a sentence, else
//! at a space, and inside a word only when there is nothing else.

use crate::text::JS_SPACE;
use openchat_core::js_compat::{is_js_space, js_trim};
use regex::Regex;
use std::sync::LazyLock;

/// Target size of one indexed passage, in characters.
pub(crate) const CHUNK_CHARS: usize = 1200;

/// The chunks being filled: the finished ones, and the one that pieces are still added to.
/// Lengths are counted in characters, not in bytes or UTF-16 units, so a chunk is never cut
/// inside a character.
struct ChunkBuilder {
    chunks: Vec<String>,
    current: String,
    current_chars: usize,
    max: usize,
}

impl ChunkBuilder {
    /// Finish the chunk being filled (trimmed; nothing is kept of an empty one) and start
    /// the next.
    fn flush(&mut self) {
        let trimmed = js_trim(&self.current);
        if !trimmed.is_empty() {
            self.chunks.push(trimmed.to_owned());
        }
        self.current.clear();
        self.current_chars = 0;
    }

    /// Add `piece` to the chunk being filled, after `joiner` when that chunk already holds
    /// something. When the two would not fit, the chunk is finished first and `piece` starts
    /// the next one.
    fn add(&mut self, piece: &str, joiner: &str) {
        let piece_chars = piece.chars().count();
        let joiner_chars = joiner.chars().count();
        if !self.current.is_empty() && self.current_chars + joiner_chars + piece_chars > self.max {
            self.flush();
        }
        if !self.current.is_empty() {
            self.current.push_str(joiner);
            self.current_chars += joiner_chars;
        }
        self.current.push_str(piece);
        self.current_chars += piece_chars;
    }
}

/// Where the first `max` characters of `s` end, if it has more than that.
fn end_of_first(s: &str, max: usize) -> Option<usize> {
    s.char_indices().nth(max).map(|(at, _)| at)
}

/// Split a text into passages of about `max` characters, on paragraph breaks
/// where there are any, then on line and sentence ends, and only then mid-text.
/// No chunk is longer than `max` characters, none is empty, and each is trimmed.
pub(crate) fn chunk_text(text: &str, max: usize) -> Vec<String> {
    static PARAGRAPH_BREAK: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"\n[{JS_SPACE}]*\n")).unwrap());
    let max = max.max(1);
    let mut passages = ChunkBuilder { chunks: Vec::new(), current: String::new(), current_chars: 0, max };
    for paragraph in PARAGRAPH_BREAK.split(text) {
        if js_trim(paragraph).is_empty() {
            continue;
        }
        if end_of_first(paragraph, max).is_none() {
            passages.add(paragraph, "\n\n");
            continue;
        }
        // A paragraph longer than a passage: fill passages line by line, and
        // break a line that is itself too long at a sentence end or a space
        for line in paragraph.split('\n') {
            let mut rest = line;
            while let Some(end) = end_of_first(rest, max) {
                let window = &rest[..end];
                // Past the middle of the window, counted in characters
                let past_half = |at: usize| 2 * window[..at].chars().count() > max;
                let sentence = [". ", "。", "? ", "! "].iter().filter_map(|mark| window.rfind(mark)).max();
                let space = window.rfind(' ');
                let at = match (sentence, space) {
                    // After the full stop (or question or exclamation mark), not before it
                    (Some(at), _) if past_half(at) => at + window[at..].chars().next().map_or(0, char::len_utf8),
                    (_, Some(at)) if past_half(at) => at,
                    _ => window.len(),
                };
                passages.add(&rest[..at], "\n");
                passages.flush();
                rest = rest[at..].trim_start_matches(is_js_space);
            }
            if !js_trim(rest).is_empty() {
                passages.add(rest, "\n");
            }
        }
    }
    passages.flush();
    passages.chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraphs_stay_together_and_no_chunk_exceeds_the_passage_size() {
        let size = |chunk: &String| chunk.chars().count();
        assert_eq!(chunk_text("one\n\ntwo", CHUNK_CHARS), ["one\n\ntwo"]);
        assert_eq!(chunk_text("", CHUNK_CHARS), Vec::<String>::new());
        let paragraphs: Vec<String> = (0..12).map(|i| format!("Paragraph {i}. {}", "lorem ipsum ".repeat(30)).trim().to_owned()).collect();
        let chunks = chunk_text(&paragraphs.join("\n\n"), CHUNK_CHARS);
        assert!(chunks.len() > 1);
        for chunk in &chunks {
            assert!(size(chunk) <= CHUNK_CHARS, "{}", size(chunk));
        }
        for paragraph in &paragraphs {
            assert!(chunks.iter().any(|chunk| chunk.contains(paragraph.as_str())));
        }
        // One unbroken run longer than a passage is still cut, and nothing is dropped
        let run = "x".repeat(CHUNK_CHARS * 2 + 10);
        let cut = chunk_text(&run, CHUNK_CHARS);
        assert_eq!(cut.concat(), run);
        for chunk in &cut {
            assert!(size(chunk) <= CHUNK_CHARS);
        }
        // An emoji on the cut is not split in half: a `String` cannot hold half
        // of one, so that it comes back whole is the whole of the test
        let emoji = "😀".repeat(CHUNK_CHARS);
        assert_eq!(chunk_text(&emoji, CHUNK_CHARS).concat(), emoji);
        let emoji = "😀".repeat(CHUNK_CHARS * 2 + 1);
        let cut = chunk_text(&emoji, CHUNK_CHARS);
        assert_eq!(cut.concat(), emoji);
        for chunk in &cut {
            assert!(size(chunk) <= CHUNK_CHARS);
        }
    }

    #[test]
    fn chunks_are_measured_in_characters() {
        // 1500 ideographs are three bytes each and one character each
        let text = "漢".repeat(1500);
        let chunks = chunk_text(&text, CHUNK_CHARS);
        assert_eq!(chunks.iter().map(|c| c.chars().count()).collect::<Vec<_>>(), [1200, 300]);
        // A long line breaks after a sentence end past the middle, else at a space
        let line = format!("{}. {}", "a".repeat(700), "b".repeat(700));
        assert_eq!(chunk_text(&line, CHUNK_CHARS), [format!("{}.", "a".repeat(700)), "b".repeat(700)]);
        let line = format!("{} {}", "a".repeat(700), "b".repeat(700));
        assert_eq!(chunk_text(&line, CHUNK_CHARS), ["a".repeat(700), "b".repeat(700)]);
        let line = format!("{}。{}", "あ".repeat(700), "い".repeat(700));
        assert_eq!(chunk_text(&line, CHUNK_CHARS), [format!("{}。", "あ".repeat(700)), "い".repeat(700)]);
        // Lines of a long paragraph fill a passage together
        let paragraph = (0..40).map(|i| format!("line {i} {}", "word ".repeat(12))).collect::<Vec<_>>().join("\n");
        let chunks = chunk_text(&paragraph, CHUNK_CHARS);
        assert!(chunks.len() > 1);
        assert!(chunks.iter().all(|c| c.chars().count() <= CHUNK_CHARS));
        assert!(chunks[0].contains("line 0 ") && chunks[0].contains("\nline 1 "));
    }

    #[test]
    fn a_line_of_nothing_but_white_space_is_a_paragraph_break() {
        // A no-break space between the line ends is still a paragraph break
        assert_eq!(chunk_text("one\n\u{a0}\ntwo", 3), ["one", "two"]);
    }
}
