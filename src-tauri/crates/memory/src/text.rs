//! Text: segmentation, terms, chunking, reading a conversation file (pure functions).
//!
//! Scripts written without spaces (Japanese, Chinese, Thai) are where this
//! differs from src/main/memory.js. That one asks `Intl.Segmenter` for words,
//! which ICU finds with a dictionary. There is no dictionary here: in the
//! index every character of such a script stands alone, and a word of the
//! question is looked up as the phrase of its characters. See `segment_text`,
//! `index_text` and `query_terms`.

use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

/// Target size of one indexed passage, in characters.
pub const CHUNK_CHARS: usize = 1200;
const MAX_QUERY_TERMS: usize = 24;

// ---------------------------------------------------------------------------
// What JavaScript calls white space

pub(crate) use openchat_core::js::{is_space as is_js_space, trim as js_trim, truthy};

/// What `is_js_space` takes, for use inside a character class.
const JS_SPACE: &str = r"\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";

/// `s.replace(/\s+/g, ' ').trim()`: a text on one line.
pub(crate) fn on_one_line(s: &str) -> String {
    static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("[{JS_SPACE}]+")).unwrap());
    js_trim(&SPACES.replace_all(s, " ")).to_owned()
}

// ---------------------------------------------------------------------------
// Segmentation

/// Scripts with no spaces between words.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    Han,
    Hiragana,
    Katakana,
    Thai,
}

/// An ideograph. The iteration marks and the supplementary planes are counted
/// in (the JavaScript ranges stop at U+FAFF): 人々 is one word, and 𠮷 a
/// character like any other.
fn is_han(c: char) -> bool {
    matches!(
        c,
        '\u{3005}'..='\u{3007}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}'
    )
}

fn script_of(c: char) -> Option<Script> {
    match c {
        '\u{0e00}'..='\u{0e7f}' => Some(Script::Thai),
        '\u{3040}'..='\u{309f}' => Some(Script::Hiragana),
        '\u{30a0}'..='\u{30ff}' => Some(Script::Katakana),
        c if is_han(c) => Some(Script::Han),
        _ => None,
    }
}

/// Kana, CJK ideographs, Thai.
fn is_unspaced(c: char) -> bool {
    script_of(c).is_some()
}

/// A segment that is a word (or part of one) and not punctuation or space:
/// what `Intl.Segmenter` reports as `isWordLike`.
fn is_word_like(part: &str) -> bool {
    part.chars().any(char::is_alphanumeric)
}

/// The text with its words set apart: unchanged where words are already
/// separated, with a space after each word in scripts that run them together.
///
/// A word of such a script is, here, a run of one script: 東京都の予算について
/// reads 東京都 の 予算 について. (ICU's dictionary gives 東京 都 の 予算
/// について.) Chinese has no change of script to go by, so a clause comes out
/// as one word; `query_terms` cuts those into pairs. Everywhere else the
/// boundaries are the Unicode ones (UAX #29), as with ICU.
pub fn segment_text(text: &str) -> String {
    if !text.chars().any(is_unspaced) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() + text.len() / 4);
    let mut run: Option<Script> = None; // the unspaced word being written
    for part in text.split_word_bounds() {
        let word = is_word_like(part);
        let mut class = if word { part.chars().next().and_then(script_of) } else { None };
        // The long-vowel mark belongs to the kana before it, whichever kind (らーめん)
        if part == "ー" && run == Some(Script::Hiragana) {
            class = run;
        }
        if run.is_some() && class != run {
            out.push(' ');
            run = None;
        }
        out.push_str(part);
        if word {
            match class {
                Some(_) => run = class,
                None => out.push(' '),
            }
        }
    }
    if run.is_some() {
        out.push(' ');
    }
    out
}

/// The text as the index sees it: unchanged where words are already
/// separated; otherwise with a space after each word, and after every single
/// character of the scripts that run words together. The full-text tokenizer
/// (unicode61) takes a run of letters for a word whatever the script, so
/// without the spaces a whole Japanese sentence would be one word. With them
/// each character is a word of its own, and a search for 予算 is a search for
/// 予 followed by 算 (see `match_phrase`): it finds the word wherever it is
/// written, inside a longer one too, and needs no dictionary to do it.
pub fn index_text(text: &str) -> String {
    if !text.chars().any(is_unspaced) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() * 2);
    for part in text.split_word_bounds() {
        if !is_word_like(part) {
            out.push_str(part);
            continue;
        }
        // By grapheme cluster: a combining mark stays with its letter
        for cluster in part.graphemes(true) {
            out.push_str(cluster);
            if cluster.chars().next().is_some_and(is_unspaced) {
                out.push(' ');
            }
        }
        if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out
}

/// A term of `query_terms` as a MATCH string: one quoted phrase, which the
/// index's own tokenizer splits, so what counts as "the same word" is decided
/// in one place. A term in a script without spaces becomes the phrase of its
/// characters, the form `index_text` stored.
pub(crate) fn match_phrase(term: &str) -> String {
    format!("\"{}\"", index_text(term).replace('"', "\"\""))
}

/// Lower-cased words of a text, Latin accents removed ("José" → "jose"). Marks
/// of other scripts stay: a kana voicing mark is part of the letter. The FTS
/// tokenizer does its own folding on top; this one is for telling a question's
/// words apart and dropping the empty ones.
pub fn tokens(text: &str) -> Vec<String> {
    static NOT_A_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}\p{M}]+").unwrap());
    let folded = segment_text(text).nfd().filter(|c| !matches!(c, '\u{0300}'..='\u{036f}')).nfc().collect::<String>().to_lowercase();
    NOT_A_WORD.split(&folded).filter(|word| !word.is_empty()).map(str::to_owned).collect()
}

// Words that say nothing about the subject: function words, and the small
// talk a message is wrapped in ("thanks", "please", "ok"). A question made
// only of these searches for nothing. Without the small talk on the list,
// "thanks, and how about that?" would recall every passage with a "thanks".
static STOPWORDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    concat!(
        "a an and are as at be been but by can could did do does for from had has have how i if in into is it its me my no not ",
        "of on or our so than that the their them then there these they this to was we were what when where which who why will ",
        "with would you your about also any just more most some such very ",
        "thanks thank please ok okay yes yeah yep nope hi hello hey sure great good nice cool right well now here again ",
        "tell give show explain help need want know think like make let get got going one thing things ",
        "el la los las un una unos unas y o de del al en que es son por para con se su sus lo le les como mas pero si ya me mi te tu ",
        "gracias favor hola vale bueno bien eso esto esta este hay muy ",
        "ありがとう お願い ください です ます こと それ これ あれ ある いる する ",
        "谢谢 请 什么 怎么 这个 那个 可以 一下"
    )
    .split(' ')
    .collect()
});

/// What a word of the question is searched as. A run of ideographs longer
/// than two stands for its overlapping pairs (数据库 → 数据, 据库), a run of
/// Thai longer than three letters for its overlapping threes: with no
/// dictionary to say where the words in such a run end, every short stretch of
/// it is tried, and a passage that shares a word with the question shares the
/// stretches that word is made of. Anything else is searched as it is.
fn grams(word: &str) -> Vec<String> {
    let all = |script: Script| word.chars().all(|c| script_of(c) == Some(script));
    let size = if all(Script::Han) {
        2
    } else if all(Script::Thai) {
        3
    } else {
        return vec![word.to_owned()];
    };
    let letters: Vec<&str> = word.graphemes(true).collect();
    if letters.len() <= size {
        return vec![word.to_owned()];
    }
    letters.windows(size).map(<[&str]>::concat).collect()
}

/// The distinct words of a question worth searching for, in order of appearance.
pub fn query_terms(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for word in tokens(text) {
        for term in grams(&word) {
            if seen.contains(&term) || STOPWORDS.contains(term.as_str()) {
                continue;
            }
            // A single letter or kana is a particle or noise; a single ideograph can be a word
            let mut chars = term.chars();
            if let (Some(only), None) = (chars.next(), chars.next())
                && !is_han(only)
                && !only.is_numeric()
            {
                continue;
            }
            seen.insert(term.clone());
            out.push(term);
            if out.len() >= MAX_QUERY_TERMS {
                return out;
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Chunking

/// The passages being filled. Lengths are counted in characters, where the
/// JavaScript counts UTF-16 units: a passage is never cut inside a character,
/// and text outside the basic plane (emoji, rare ideographs) fills a passage
/// with up to twice as many units as it would there.
struct Passages {
    chunks: Vec<String>,
    current: String,
    current_chars: usize,
    max: usize,
}

impl Passages {
    fn flush(&mut self) {
        let trimmed = js_trim(&self.current);
        if !trimmed.is_empty() {
            self.chunks.push(trimmed.to_owned());
        }
        self.current.clear();
        self.current_chars = 0;
    }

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
pub fn chunk_text(text: &str, max: usize) -> Vec<String> {
    static PARAGRAPH_BREAK: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!(r"\n[{JS_SPACE}]*\n")).unwrap());
    let max = max.max(1);
    let mut passages = Passages { chunks: Vec::new(), current: String::new(), current_chars: 0, max };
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

// ---------------------------------------------------------------------------
// Conversation files

/// Who wrote a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
}

/// A message worth indexing. `seq` is its index in the chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChatMessage {
    pub seq: i64,
    pub role: Role,
    pub date: String,
    pub text: String,
}

/// What `parse_chat_lines` read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedChat {
    pub title: String,
    pub messages: Vec<ChatMessage>,
    /// The index the next message of the conversation will have.
    pub next_seq: i64,
}

/// Read a conversation file the way the store does (a header line, then one
/// message per line; a line that is no message object is skipped and takes no
/// index), and keep what is worth indexing. `start_seq` is the index of the
/// first message among `lines`; `has_header` is false for lines from the
/// middle of a file.
pub fn parse_chat_lines<S: AsRef<str>>(lines: &[S], start_seq: i64, has_header: bool) -> ParsedChat {
    let mut title = String::new();
    let mut seq = start_seq;
    let mut messages = Vec::new();
    let mut take = |value: &Value| {
        let Value::Object(message) = value else { return };
        if let Some(Value::String(text)) = message.get("mes")
            && !js_trim(text).is_empty()
            && !truthy(message.get("is_system"))
        {
            messages.push(ChatMessage {
                seq,
                role: if truthy(message.get("is_user")) { Role::User } else { Role::Assistant },
                date: message.get("send_date").and_then(Value::as_str).unwrap_or_default().to_owned(),
                text: text.clone(),
            });
        }
        seq += 1;
    };
    for (i, line) in lines.iter().enumerate() {
        let Ok(parsed) = openchat_core::js::parse_json(line.as_ref()) else { continue };
        if i == 0 && has_header {
            if let Value::Object(header) = &parsed {
                match (header.get("mes"), header.get("title")) {
                    (Some(Value::String(_)), _) => take(&parsed), // no header: the file starts with a message
                    (_, Some(Value::String(found))) => title = found.clone(),
                    _ => {}
                }
            }
            continue;
        }
        take(&parsed);
    }
    ParsedChat { title, messages, next_seq: seq }
}

/// The lines of a file that hold anything.
pub(crate) fn split_lines(text: &str) -> Vec<&str> {
    text.split('\n').filter(|line| !js_trim(line).is_empty()).collect()
}

/// Give each reply the question before it. `earlier(seq)` supplies a question
/// that is not among `messages` (it was indexed on an earlier pass).
pub(crate) fn questions_for<E>(
    messages: &[ChatMessage],
    mut earlier: impl FnMut(i64) -> Result<String, E>,
) -> Result<HashMap<i64, String>, E> {
    let by_seq: HashMap<i64, &ChatMessage> = messages.iter().map(|m| (m.seq, m)).collect();
    let mut questions = HashMap::new();
    for message in messages.iter().filter(|m| m.role == Role::Assistant) {
        let question = match by_seq.get(&(message.seq - 1)) {
            Some(asked) if asked.role == Role::User => asked.text.clone(),
            Some(_) => String::new(),
            None => earlier(message.seq - 1)?,
        };
        if !question.is_empty() {
            questions.insert(message.seq, question);
        }
    }
    Ok(questions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_index_form_sets_every_unspaced_character_apart() {
        assert_eq!(index_text("The quarterly budget report"), "The quarterly budget report");
        assert_eq!(index_text("東京都の予算"), "東 京 都 の 予 算 ");
        // Katakana too, which the Unicode rules alone would keep in one piece
        assert_eq!(index_text("データ"), "デ ー タ ");
        // A Latin word next to it is one word still, and is set apart from it
        assert_eq!(index_text("Flywayを使う"), "Flyway を 使 う ");
        assert_eq!(index_text("v2.1は snake_case です。"), "v2.1 は  snake_case  で す 。");
        // A combining mark stays with its letter
        assert_eq!(index_text("か\u{3099}き"), "か\u{3099} き ");
        assert_eq!(index_text("ที่นี่"), "ที่ นี่ ");
    }

    #[test]
    fn a_term_is_matched_as_the_phrase_of_its_characters() {
        assert_eq!(match_phrase("flyway"), "\"flyway\"");
        assert_eq!(match_phrase("予算"), "\"予 算 \"");
        assert_eq!(match_phrase("say\"so"), "\"say\"\"so\"");
    }

    #[test]
    fn words_of_unspaced_scripts_are_runs_of_one_script() {
        assert_eq!(segment_text("東京都の予算について質問しました"), "東京都 の 予算 について 質問 しました ");
        assert_eq!(segment_text("データベースの移行ツールはFlywayを使います"), "データベース の 移行 ツール は Flyway を 使 います ");
        // Particles are kana like the words around them: with no dictionary they stay attached
        assert_eq!(segment_text("人々がらーめんを食べる。"), "人々 がらーめんを 食 べる 。");
        assert_eq!(segment_text("Tokyo 東京 v2.1 snake_case don't"), "Tokyo  東京  v2.1  snake_case  don't ");
        assert_eq!(segment_text("数据库迁移工具是Flyway,版本化的SQL文件。"), "数据库迁移工具是 Flyway ,版本化的 SQL 文件 。");
        assert_eq!(segment_text("ภาษาไทย ไม่มีช่องว่าง"), "ภาษาไทย  ไม่มีช่องว่าง ");
    }

    #[test]
    fn long_runs_are_searched_by_their_overlapping_stretches() {
        assert_eq!(query_terms("予算 一般会計"), ["予算", "一般", "般会", "会計"]);
        // 什么 is on the stop list, and found there as a pair
        assert_eq!(query_terms("用什么数据库?"), ["用什", "么数", "数据", "据库"]);
        assert_eq!(query_terms("データベースの移行"), ["データベース", "移行"]);
        assert_eq!(query_terms("ภาษาไทย"), ["ภาษ", "าษา", "ษาไ", "าไท", "ไทย"]);
        assert_eq!(query_terms("𠮷野家"), ["𠮷野", "野家"]);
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
    fn javascript_white_space_is_what_separates() {
        // A no-break space between the line ends is still a paragraph break
        assert_eq!(chunk_text("one\n\u{a0}\ntwo", 3), ["one", "two"]);
        assert_eq!(on_one_line("  a\n\n b\u{3000}c\t"), "a b c");
        assert_eq!(split_lines("a\n\n \u{feff}\nb\r\n"), ["a", "b\r"]);
    }

    #[test]
    fn truthiness_is_javascripts() {
        let lines = [
            r#"{"mes":"a","is_user":1}"#,
            r#"{"mes":"b","is_user":0}"#,
            r#"{"mes":"c","is_user":"yes","is_system":""}"#,
            r#"{"mes":"d","is_system":"x"}"#,
            r#"{"mes":7}"#,
            r#"[1]"#,
            r#"{"mes":"  "}"#,
        ];
        let parsed = parse_chat_lines(&lines, 5, false);
        let seen: Vec<_> = parsed.messages.iter().map(|m| (m.seq, m.role, m.text.as_str())).collect();
        assert_eq!(seen, [(5, Role::User, "a"), (6, Role::Assistant, "b"), (7, Role::User, "c")]);
        // Every object takes an index, read as a message or not; the array takes none
        assert_eq!(parsed.next_seq, 11);
    }
}
