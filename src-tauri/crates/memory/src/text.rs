//! Text: how a text is split into words for the index, and which words of a question are
//! searched for (pure functions).
//!
//! The full-text index splits a text into words at spaces and punctuation. That is right for
//! scripts that put spaces between words. Japanese, Chinese and Thai do not, and telling their
//! words apart takes a dictionary, which this crate does not have. It does without one:
//!
//! - in the index every character of such a script stands alone ([`index_text`]);
//! - a word of the question is looked up as the phrase of its characters ([`match_phrase`]),
//!   which finds it wherever it is written, inside a longer word too;
//! - a long run of ideographs or Thai letters in a question, which may be several words, is
//!   searched by its overlapping stretches (`grams`, used by [`query_terms`]).
//!
//! [`segment_text`] and [`tokens`] turn a question into words; [`query_terms`] keeps the ones
//! worth searching for.

use openchat_core::js_compat::js_trim;
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

/// The most terms one question is searched by: the first this many, in order of appearance.
const MAX_QUERY_TERMS: usize = 24;

/// The characters JavaScript calls white space (what `openchat_core::js_compat::is_js_space`
/// takes), for use inside a character class of a pattern. The page and the store decide with
/// that set whether a message or a line is empty, and this crate has to agree with them.
pub(crate) const JS_SPACE: &str = r"\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";

/// A text on one line: every run of white space becomes one space, and the ends are trimmed.
pub(crate) fn on_one_line(s: &str) -> String {
    static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!("[{JS_SPACE}]+")).unwrap());
    js_trim(&SPACES.replace_all(s, " ")).to_owned()
}

/// Scripts with no spaces between words.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    Han,
    Hiragana,
    Katakana,
    Thai,
}

/// An ideograph. The iteration marks and the supplementary planes are counted
/// in: 人々 is one word, and 𠮷 a character like any other.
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

/// A segment that is a word (or part of one) and not punctuation or space.
fn is_word_like(part: &str) -> bool {
    part.chars().any(char::is_alphanumeric)
}

/// The text with its words set apart: unchanged where words are already
/// separated, with a space after each word in scripts that run them together.
///
/// A word of such a script is, here, a run of one script: 東京都の予算について
/// reads 東京都 の 予算 について. (A dictionary would also part 東京 from 都.)
/// Chinese has no change of script to go by, so a clause comes out as one
/// word; `query_terms` cuts those into pairs. Everywhere else the boundaries
/// are the Unicode ones (UAX #29).
pub(crate) fn segment_text(text: &str) -> String {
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
pub(crate) fn index_text(text: &str) -> String {
    let composed;
    let text = if unicode_normalization::is_nfc(text) {
        text
    } else {
        composed = text.nfc().collect::<String>();
        &composed
    };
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
pub(crate) fn tokens(text: &str) -> Vec<String> {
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

/// The distinct words of a question worth searching for, in order of appearance:
/// lower-cased, without the words on the stop list, without single letters, and
/// `MAX_QUERY_TERMS` of them at most. Empty when the question is made of nothing else.
pub(crate) fn query_terms(text: &str) -> Vec<String> {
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
        // Decomposed voiced kana is composed to NFC so it matches `tokens` / `match_phrase`
        assert_eq!(index_text("か\u{3099}き"), "が き ");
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
    fn spaced_scripts_pass_through_and_unspaced_ones_get_word_breaks() {
        assert_eq!(segment_text("The quarterly budget report"), "The quarterly budget report");
        let japanese = segment_text("東京都の予算について質問しました");
        assert!(japanese.split(' ').any(|word| word == "予算"), "{japanese}");
        // Nothing is lost: removing the added spaces gives the text back
        assert_eq!(japanese.replace(' ', ""), "東京都の予算について質問しました");
    }

    #[test]
    fn tokens_fold_case_and_latin_accents_and_keep_kana_voicing_marks() {
        assert_eq!(tokens("José asked: ¿Dónde ESTÁ?"), ["jose", "asked", "donde", "esta"]);
        assert!(tokens("ばら").concat().contains('ば'));
        assert_eq!(tokens("snake_case v2.1"), ["snake", "case", "v2", "1"]);
    }

    #[test]
    fn query_terms_drop_filler_and_repeats_and_keep_what_carries_the_question() {
        assert_eq!(
            query_terms("What was the name of the Postgres migration tool, the tool we chose?"),
            ["name", "postgres", "migration", "tool", "chose"]
        );
        assert_eq!(query_terms("and what about it?"), Vec::<String>::new());
        assert_eq!(query_terms("  "), Vec::<String>::new());
        // A lone ideograph can be a word; a lone kana or letter is not
        assert!(query_terms("犬の名前").iter().any(|term| term == "犬"));
        assert!(!query_terms("犬の名前").iter().any(|term| term == "の"));
        let many = (0..80).map(|i| format!("word{i}")).collect::<Vec<_>>().join(" ");
        assert!(query_terms(&many).len() <= 24);
    }

    #[test]
    fn a_text_on_one_line_has_single_spaces_whatever_the_white_space_was() {
        assert_eq!(on_one_line("  a\n\n b\u{3000}c\t"), "a b c");
    }
}
