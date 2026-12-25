//! What a started program writes, put together: its standard output becomes the reply
//! ([`Reply`]), and the end of its standard error is kept to explain a failure
//! ([`StderrTail`]).
//!
//! `send` feeds both with the bytes as they arrive. A [`Reply`] cuts the bytes into lines, has
//! the program's reader (`claude_code`, `codex_cli`) turn each line into
//! [`AgentEvent`]s, and acts on them: text goes to the caller's callbacks at once and is
//! collected as the whole reply.

use crate::events::{AgentEvent, LineReader};
use crate::text::last_chars;
use openchat_core::js_compat::js_trim;
use openchat_core::{CancellationToken, ReplyCallbacks};

/// How much of what a program wrote to standard error is kept: the end of it.
/// In characters, never cutting one.
const STDERR_KEEP: usize = 4000;
/// Maximum size of a single output line buffered in memory (32 MB): protects against runaway
/// verbose tool-result lines without cutting normal streamed JSONL events.
const MAX_LINE_BYTES: usize = 32 * 1024 * 1024;

/// One reply being read: the text so far and what the program has reported.
pub(crate) struct Reply<'a> {
    read_line: LineReader,
    callbacks: &'a ReplyCallbacks,
    cancel: &'a CancellationToken,
    /// Output that has arrived and is not yet a whole line.
    unread: Vec<u8>,
    /// Offset into `unread` up to which bytes have already been scanned for `\n`.
    scanned: usize,
    /// Set when an oversized line exceeded [`MAX_LINE_BYTES`] and its remainder is being dropped.
    discarding_line: bool,
    /// The reply so far.
    pub(crate) full: String,
    /// The next text begins a new block: it is set apart from what came before.
    need_break: bool,
    /// An error the program reported in its stream.
    pub(crate) reported: Option<String>,
}

impl<'a> Reply<'a> {
    /// An empty reply, to be read with `read_line` and handed on through `callbacks` until
    /// `cancel` says that nobody wants it any more.
    pub(crate) fn new(read_line: LineReader, callbacks: &'a ReplyCallbacks, cancel: &'a CancellationToken) -> Self {
        Self {
            read_line,
            callbacks,
            cancel,
            unread: Vec::new(),
            scanned: 0,
            discarding_line: false,
            full: String::new(),
            need_break: false,
            reported: None,
        }
    }

    /// Whether nobody is watching this reply as it is produced: a one-shot request (a title, a
    /// summary), which `ReplyCallbacks` marks by having no `on_chunk`.
    pub(crate) fn is_one_shot(&self) -> bool {
        self.callbacks.on_chunk.is_none()
    }

    /// Take a piece of the program's standard output, as it was read. False once the request
    /// has been stopped (see [`take`](Self::take)).
    ///
    /// Output arrives in pieces that can end inside a line, or inside a
    /// character: lines are cut out of the bytes, and only a whole line is
    /// read as text (a line feed is never part of a longer character).
    pub(crate) fn take_output(&mut self, mut bytes: &[u8]) -> bool {
        if self.discarding_line {
            let Some(newline) = bytes.iter().position(|b| *b == b'\n') else {
                return !self.cancel.is_cancelled();
            };
            self.discarding_line = false;
            bytes = &bytes[newline + 1..];
        }
        self.unread.extend_from_slice(bytes);
        let mut from = 0;
        let mut search_from = self.scanned;
        while let Some(rel) = self.unread[search_from..].iter().position(|b| *b == b'\n') {
            let end = search_from + rel;
            let slice = &self.unread[from..end];
            from = end + 1;
            search_from = from;
            if slice.len() <= MAX_LINE_BYTES {
                let line = String::from_utf8_lossy(slice).into_owned();
                if !self.take(&line) {
                    return false;
                }
            }
        }
        if from > 0 {
            self.unread.drain(..from);
        }
        if self.unread.len() > MAX_LINE_BYTES {
            self.unread.clear();
            self.scanned = 0;
            self.discarding_line = true;
            return !self.cancel.is_cancelled();
        }
        self.scanned = self.unread.len();
        true
    }

    /// Take what is left once the output has ended: a last line that no line feed followed.
    /// False once the request has been stopped.
    pub(crate) fn take_rest(&mut self) -> bool {
        self.scanned = 0;
        if self.discarding_line {
            self.discarding_line = false;
            self.unread.clear();
            return !self.cancel.is_cancelled();
        }
        let rest = std::mem::take(&mut self.unread);
        let rest = String::from_utf8_lossy(&rest);
        js_trim(&rest).is_empty() || self.take(&rest)
    }

    /// Take one line of the program's output. False once the request has been
    /// stopped (a callback may be what stopped it): what still arrives
    /// belongs to nobody.
    fn take(&mut self, line: &str) -> bool {
        for event in (self.read_line)(line) {
            if self.cancel.is_cancelled() {
                return false;
            }
            match event {
                AgentEvent::TextBreak => {
                    if !self.full.is_empty() {
                        self.need_break = true;
                    }
                }
                AgentEvent::Text { text, whole } => {
                    // A program that delivers whole messages or resumes after a tool call
                    // may send several text blocks: keep them separated
                    let mut piece = String::new();
                    if !self.full.is_empty() && (whole || self.need_break) && !self.full.ends_with("\n\n") {
                        piece.push_str(if self.full.ends_with('\n') { "\n" } else { "\n\n" });
                    }
                    self.need_break = false;
                    piece.push_str(&text);
                    self.full.push_str(&piece);
                    self.callbacks.chunk(&piece);
                }
                AgentEvent::Reasoning(text) => self.callbacks.reasoning(&text),
                AgentEvent::Usage(usage) => self.callbacks.usage(&usage),
                AgentEvent::FinishReason(reason) => self.callbacks.finish_reason(&reason),
                AgentEvent::Error(message) => self.reported = Some(message),
                AgentEvent::Completed => {
                    // The turn ended well: an error on the way was one it recovered from
                    if !self.full.is_empty() {
                        self.reported = None;
                    }
                }
                AgentEvent::Final(text) => {
                    // Nothing was streamed (a program version without partial messages)
                    if !text.is_empty() && self.full.is_empty() {
                        self.full = text;
                        self.callbacks.chunk(&self.full);
                    }
                }
            }
        }
        !self.cancel.is_cancelled()
    }
}

/// The end of what a program wrote to standard error, kept while the rest is thrown away: a
/// program may write a great deal there, and only the end, where the cause is, is ever shown.
#[derive(Default)]
pub(crate) struct StderrTail {
    bytes: Vec<u8>,
}

impl StderrTail {
    /// Only the end is kept. A character is at most four
    /// bytes, so this many bytes hold the characters wanted.
    const KEEP_BYTES: usize = STDERR_KEEP * 4 + 4;

    /// Take a piece of the program's standard error, as it was read.
    pub(crate) fn push(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
        let keep = Self::KEEP_BYTES;
        if self.bytes.len() > keep * 2 {
            self.bytes.drain(..self.bytes.len() - keep);
        }
    }

    /// The last [`STDERR_KEEP`] characters of what was written, as text.
    pub(crate) fn text(&self) -> String {
        let keep = Self::KEEP_BYTES;
        stderr_text(&self.bytes[self.bytes.len().saturating_sub(keep)..])
    }
}

/// The end of what a program wrote to standard error, as text. `bytes` may
/// begin inside a character (it is the tail of a longer stream).
fn stderr_text(bytes: &[u8]) -> String {
    let start = bytes.iter().take(3).take_while(|b| (**b & 0xC0) == 0x80).count();
    let text = String::from_utf8_lossy(&bytes[start..]);
    last_chars(&text, STDERR_KEEP).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_of_standard_error_is_text_even_when_it_begins_inside_a_character() {
        assert_eq!(stderr_text("plain".as_bytes()), "plain");
        let bytes = "語the cause".as_bytes();
        assert_eq!(stderr_text(&bytes[1..]), "the cause");
        assert_eq!(stderr_text(&bytes[2..]), "the cause");
        let long = "é".repeat(STDERR_KEEP + 10);
        assert_eq!(stderr_text(long.as_bytes()), "é".repeat(STDERR_KEEP));
        // Bytes that are no text at all do not stop it
        assert_eq!(stderr_text(&[b'a', 0xff, b'b']), "a\u{fffd}b");
    }
}
