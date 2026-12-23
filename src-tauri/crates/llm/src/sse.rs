//! Server-sent events: the "data: ..." payloads of a streamed response.
//!
//! Every provider that streams a reply streams it in this format: lines of text, an event's
//! payload on its `data:` lines, a blank line after each event. [`sse_events`] turns the bytes
//! of a response body into the payloads, one at a time, whatever pieces the network cut the
//! body into. It knows nothing of what a payload holds: `send.rs` parses each as JSON and
//! `extract.rs` reads it.
//!
//! A body is never buffered whole. What is kept is one line, and that is bounded
//! ([`SseOptions::max_line_chars`]): a server that never ends a line cannot fill the memory.

use crate::error::LlmError;
use futures_util::StreamExt;
use openchat_core::http::BodyStream;
use openchat_core::js_compat::js_trim;

/// Longest single SSE line accepted before the stream is treated as broken, in characters.
pub(crate) const MAX_SSE_LINE_CHARS: usize = 4 * 1024 * 1024;
/// Image models stream a whole base64 picture as one `data:` line, several MB for a 2K PNG, so
/// image requests get a far higher ceiling.
pub(crate) const MAX_SSE_IMAGE_LINE_CHARS: usize = 64 * 1024 * 1024;

/// How `sse_events` reads a body.
pub struct SseOptions {
    /// Called for every piece read off the socket, whether or not it completes an event:
    /// keep-alive comments and the middle of a long line are proof the connection is alive,
    /// which is what a stall guard needs to know.
    pub on_activity: Option<Box<dyn FnMut() + Send>>,
    /// The most characters one line, and the `data:` lines of one event together, may have
    /// before the stream is given up on with an error that is never retried. The default is
    /// 4 MB of characters; a request for images gets 64 MB.
    pub max_line_chars: usize,
}

impl Default for SseOptions {
    fn default() -> Self {
        Self { on_activity: None, max_line_chars: MAX_SSE_LINE_CHARS }
    }
}

/// UTF-8 that arrives in pieces: a character cut in two by the network waits for its other
/// half. Bytes that are not UTF-8 become U+FFFD, and a byte order mark at the very start is
/// dropped.
#[derive(Default)]
struct Utf8Stream {
    carry: Vec<u8>,
    started: bool,
}

impl Utf8Stream {
    fn decode(&mut self, chunk: &[u8]) -> String {
        let joined;
        let mut bytes = if self.carry.is_empty() {
            chunk
        } else {
            self.carry.extend_from_slice(chunk);
            joined = std::mem::take(&mut self.carry);
            &joined[..]
        };
        let mut out = String::with_capacity(bytes.len());
        loop {
            match std::str::from_utf8(bytes) {
                Ok(text) => {
                    out.push_str(text);
                    break;
                }
                Err(err) => {
                    let (valid, rest) = bytes.split_at(err.valid_up_to());
                    out.push_str(&String::from_utf8_lossy(valid));
                    match err.error_len() {
                        Some(broken) => {
                            out.push('\u{fffd}');
                            bytes = &rest[broken..];
                        }
                        // The start of a character whose end has not arrived
                        None => {
                            self.carry = rest.to_vec();
                            break;
                        }
                    }
                }
            }
        }
        if !self.started && !out.is_empty() {
            self.started = true;
            if out.starts_with('\u{feff}') {
                out.drain(..'\u{feff}'.len_utf8());
            }
        }
        out
    }

    /// What is left when the body ends inside a character.
    fn finish(&mut self) -> &'static str {
        if std::mem::take(&mut self.carry).is_empty() { "" } else { "\u{fffd}" }
    }
}

/// The `data:` lines of the event that is being read.
struct EventData {
    lines: Vec<String>,
    chars: usize,
    max_line_chars: usize,
}

impl EventData {
    /// The payload of the event the lines so far make up, if there is one.
    fn flush(&mut self) -> Option<String> {
        if self.lines.is_empty() {
            return None;
        }
        let data = js_trim(&self.lines.join("\n")).to_owned();
        self.lines.clear();
        self.chars = 0;
        (!data.is_empty()).then_some(data)
    }

    /// Takes one line in. A blank line ends the event and gives its payload.
    fn handle_line(&mut self, raw: &str) -> Result<Option<String>, LlmError> {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.is_empty() {
            return Ok(self.flush()); // blank line = end of event
        }
        if let Some(payload) = line.strip_prefix("data:") {
            let payload = payload.strip_prefix(' ').unwrap_or(payload);
            self.chars += payload.chars().count() + 1;
            if self.chars > self.max_line_chars {
                return Err(too_long(format!("Stream event exceeded {} MB without ending", self.max_line_chars >> 20)));
            }
            self.lines.push(payload.to_owned());
        }
        Ok(None)
    }
}

/// The error for a line or an event past the limit. Asking again would only stream the same
/// line, so this is never retried.
fn too_long(message: String) -> LlmError {
    LlmError::new(message).with_retryable(Some(false))
}

/// How far the reading of a body is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Pieces of the body are still coming.
    Reading,
    /// The body has ended; what is left of it is in `text`.
    Ending,
    /// `[DONE]`, the end of the body, or an error: nothing more comes out.
    Done,
}

/// Turns the pieces of a body into events, one at a time: an event further
/// on in a piece is not looked at (and cannot fail) before the ones ahead of
/// it were handed out.
struct SseParser {
    decoder: Utf8Stream,
    /// The piece being read, and how far into it the reading is.
    text: String,
    at: usize,
    /// The unterminated tail of the current line.
    pending: String,
    pending_chars: usize,
    data: EventData,
    phase: Phase,
}

impl SseParser {
    fn new(max_line_chars: usize) -> Self {
        Self {
            decoder: Utf8Stream::default(),
            text: String::new(),
            at: 0,
            pending: String::new(),
            pending_chars: 0,
            data: EventData { lines: Vec::new(), chars: 0, max_line_chars },
            phase: Phase::Reading,
        }
    }

    /// Takes in the next piece of the body. The events of the piece before
    /// it have all been asked for by then (`next_event` said `None`).
    fn feed(&mut self, chunk: &[u8]) {
        if self.phase == Phase::Reading {
            self.text = self.decoder.decode(chunk);
            self.at = 0;
        }
    }

    /// The body has ended. A final event without a trailing blank line would
    /// otherwise be dropped, silently truncating the response by one chunk.
    fn finish(&mut self) {
        if self.phase == Phase::Reading {
            let mut tail = std::mem::take(&mut self.pending);
            tail.push_str(self.decoder.finish());
            self.text = tail;
            self.at = 0;
            self.phase = Phase::Ending;
        }
    }

    /// One line's worth of work: what `handle_line` made of it, with the
    /// `[DONE]` sentinel and an error both ending the stream.
    fn settle(&mut self, handled: Result<Option<String>, LlmError>) -> Result<Option<String>, LlmError> {
        match handled {
            Ok(Some(data)) if data == "[DONE]" => {
                self.phase = Phase::Done;
                Ok(None)
            }
            Err(err) => {
                self.phase = Phase::Done;
                Err(err)
            }
            other => other,
        }
    }

    /// The next event in what was fed, or `None` when more of the body is needed (or, once
    /// `is_done`, when there is nothing more).
    fn next_event(&mut self) -> Result<Option<String>, LlmError> {
        while self.phase == Phase::Reading {
            let Some(newline) = self.text[self.at..].find('\n') else { break };
            let end = self.at + newline;
            let handled = if self.pending.is_empty() {
                self.data.handle_line(&self.text[self.at..end])
            } else {
                self.pending.push_str(&self.text[self.at..end]);
                let line = std::mem::take(&mut self.pending);
                self.data.handle_line(&line)
            };
            self.pending_chars = 0;
            self.at = end + 1;
            if let Some(data) = self.settle(handled)? {
                return Ok(Some(data));
            }
        }
        if self.phase == Phase::Reading {
            if self.at < self.text.len() {
                let rest = &self.text[self.at..];
                self.pending_chars += rest.chars().count();
                self.pending.push_str(rest);
                self.at = self.text.len();
            }
            // A server that never sends a newline (a misconfigured proxy, a non-SSE
            // body) would otherwise grow the buffer without bound.
            if self.pending_chars > self.data.max_line_chars {
                self.phase = Phase::Done;
                return Err(too_long(format!("Stream line exceeded {} MB without a newline", self.data.max_line_chars >> 20)));
            }
            return Ok(None);
        }
        // The tail, line by line; what follows its last newline is a line too
        while self.phase == Phase::Ending && self.at <= self.text.len() {
            let rest = &self.text[self.at..];
            let (line, next) = match rest.find('\n') {
                Some(newline) => (&rest[..newline], self.at + newline + 1),
                None => (rest, self.text.len() + 1),
            };
            let handled = self.data.handle_line(line);
            self.at = next;
            if let Some(data) = self.settle(handled)? {
                return Ok(Some(data));
            }
        }
        if self.phase == Phase::Ending {
            self.phase = Phase::Done;
            return Ok(self.data.flush().filter(|last| last != "[DONE]"));
        }
        Ok(None)
    }

    fn is_done(&self) -> bool {
        self.phase == Phase::Done
    }
}

/// The events of a response body, as `sse_events` hands them out.
pub struct SseEvents {
    body: Option<BodyStream>,
    parser: SseParser,
    on_activity: Option<Box<dyn FnMut() + Send>>,
}

/// The "data: ..." payloads of a response body, one per call of [`SseEvents::next`]. Per the
/// SSE spec an event's data may span several `data:` lines, joined with '\n' and dispatched at
/// the blank line: parsing each line on its own would split a multi-line JSON payload into
/// unparseable fragments. The stream ends at `[DONE]` or with the body. A body of `None` has no
/// events.
pub fn sse_events(body: Option<BodyStream>, options: SseOptions) -> SseEvents {
    SseEvents { body, parser: SseParser::new(options.max_line_chars), on_activity: options.on_activity }
}

impl SseEvents {
    /// The next event's payload; `None` once the stream has ended. Fails when the body breaks
    /// off (the transport's error) or a line passes the limit; after an error nothing more
    /// comes.
    pub async fn next(&mut self) -> Option<Result<String, LlmError>> {
        loop {
            match self.parser.next_event() {
                Ok(Some(data)) => return Some(Ok(data)),
                Ok(None) => {}
                Err(err) => {
                    self.body = None;
                    return Some(Err(err));
                }
            }
            if self.parser.is_done() {
                self.body = None;
                return None;
            }
            let body = self.body.as_mut()?;
            match body.next().await {
                Some(Ok(chunk)) => {
                    if let Some(on_activity) = &mut self.on_activity {
                        on_activity();
                    }
                    self.parser.feed(&chunk);
                }
                Some(Err(err)) => {
                    self.body = None;
                    return Some(Err(err.into()));
                }
                None => self.parser.finish(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(parser: &mut SseParser) -> Vec<String> {
        let mut out = Vec::new();
        while let Some(data) = parser.next_event().unwrap() {
            out.push(data);
        }
        out
    }

    #[test]
    fn a_character_split_across_pieces_is_put_back_together() {
        let bytes = "data: {\"t\":\"日本語 😀\"}\n\n".as_bytes();
        // Every possible cut, including the ones inside a character
        for cut in 1..bytes.len() {
            let mut parser = SseParser::new(MAX_SSE_LINE_CHARS);
            let mut events = Vec::new();
            for piece in [&bytes[..cut], &bytes[cut..]] {
                parser.feed(piece);
                events.extend(all(&mut parser));
            }
            parser.finish();
            events.extend(all(&mut parser));
            assert_eq!(events, ["{\"t\":\"日本語 😀\"}"], "cut at {cut}");
        }
    }

    #[test]
    fn broken_bytes_become_the_replacement_character_and_a_leading_byte_order_mark_is_dropped() {
        let mut decoder = Utf8Stream::default();
        assert_eq!(decoder.decode(b"\xef\xbb\xbfda"), "da");
        assert_eq!(decoder.decode(b"ta\xff:\xe6\x97"), "ta\u{fffd}:");
        assert_eq!(decoder.decode(b"\xa5\xef\xbb\xbf"), "日\u{feff}");
        assert_eq!(decoder.decode(b"\xf0\x9f"), "");
        assert_eq!(decoder.finish(), "\u{fffd}");
        assert_eq!(decoder.finish(), "");
    }

    #[test]
    fn comments_and_other_fields_are_skipped_data_lines_are_joined_and_done_ends_the_stream() {
        let mut parser = SseParser::new(MAX_SSE_LINE_CHARS);
        parser.feed(b": keep-alive\r\n\r\nevent: x\r\ndata:one\r\n\r\ndata:  two \ndata: three\n\ndata: [DONE]\n\ndata: never\n\n");
        assert_eq!(all(&mut parser), ["one", "two \nthree"]);
        assert!(parser.is_done());
        parser.finish();
        assert_eq!(all(&mut parser), Vec::<String>::new());
    }

    #[test]
    fn a_body_that_ends_without_a_blank_line_still_gives_its_last_event() {
        // No blank line after the last event, and none before "[DONE]" at the very end
        let mut parser = SseParser::new(MAX_SSE_LINE_CHARS);
        parser.feed(b"data: a\n\ndata: b");
        assert_eq!(all(&mut parser), ["a"]);
        parser.finish();
        assert_eq!(all(&mut parser), ["b"]);
        let mut parser = SseParser::new(MAX_SSE_LINE_CHARS);
        parser.feed(b"data: a\n\ndata: [DONE]");
        assert_eq!(all(&mut parser), ["a"]);
        parser.finish();
        assert_eq!(all(&mut parser), Vec::<String>::new());
    }

    #[test]
    fn an_event_ahead_of_a_line_that_is_too_long_still_comes_out() {
        let mut parser = SseParser::new(8);
        parser.feed(b"data: ok\n\ndata: 0123456789\n\n");
        assert_eq!(parser.next_event().unwrap().as_deref(), Some("ok"));
        let err = parser.next_event().unwrap_err();
        assert_eq!(err.retryable, Some(false));
        assert!(err.message.contains("without ending"), "{}", err.message);
        assert_eq!(parser.next_event().unwrap(), None);
    }
}
