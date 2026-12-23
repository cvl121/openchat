//! Why a reply did not come, as the text the user is shown.
//!
//! # Which words are translated
//!
//! A [`SendError::Failed`] carries the whole message, and the page shows it as it is. As the
//! code has it:
//!
//! - What the user is expected to meet is translated (`t!`, with the key in every locale): the
//!   agents are switched off (`errors.agentsOff`), the program was not found
//!   (`errors.agentNotFound`), and the frame every failure of a started program is put in,
//!   `errors.agentFailed` ("Claude Code: …"), with the hint on how to sign in
//!   (`errors.agentSignIn`) where [`failure`] adds it.
//! - The detail inside that frame is the program's own words wherever it said something: the
//!   error it reported in its output, or the end of what it wrote to standard error. They are
//!   passed on unchanged, in whatever language the program wrote them.
//! - Where the program said nothing, the detail is this crate's. Two of these are translated
//!   (`errors.agentNoOutput`, `errors.agentTimeout`). The others are short English descriptions
//!   and are not: `exit code 3`, `signal SIGTERM`, `invalid model name: …`,
//!   `Claude Code stopped: …`, `Codex CLI could not finish the turn`,
//!   `Codex CLI reported an error`, and the operating system's own text when the program could
//!   not be started.
//! - Outside the frame and in English are a fault in the app (`Not a command-line agent: …`:
//!   the app asks this crate only for an id of the agent table) and the operating system's text
//!   when the folder a program is started in cannot be made.
//! - [`SendError::Stopped`] has an English message (`The request was stopped`) for a log or a
//!   caller that wants one. The app asks [`SendError::is_stopped`] and treats a stop as the
//!   normal end it is.
//!
//! A new message the user is expected to meet belongs to the first kind.

use crate::text::last_chars;
use openchat_core::js_compat::js_trim;
use openchat_core::shared::CliAgent;
use openchat_core::t;
use regex::Regex;
use std::sync::LazyLock;

/// How much of an error is shown: the end of it, where the cause is. In characters.
const FAILURE_KEEP: usize = 600;

/// Why a reply did not come.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendError {
    /// The user stopped the request: not a failure to show.
    Stopped,
    /// Anything else, as the text the user is shown.
    Failed(String),
}

impl SendError {
    /// Whether the request was stopped by its caller, which is a normal end and not a failure.
    pub fn is_stopped(&self) -> bool {
        matches!(self, SendError::Stopped)
    }

    /// The text of the failure, as the user is shown it. For a stopped request, a fixed English
    /// sentence that is not meant to be shown (see [`is_stopped`](Self::is_stopped)).
    pub fn message(&self) -> &str {
        match self {
            SendError::Stopped => "The request was stopped",
            SendError::Failed(message) => message,
        }
    }
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for SendError {}

impl From<SendError> for openchat_core::Error {
    fn from(err: SendError) -> Self {
        openchat_core::Error::new(err.message())
    }
}

/// What in a program's words suggests that it is not signed in. Matched without regard to case.
static SIGN_IN_HINT: LazyLock<Regex> = LazyLock::new(|| {
    // (?-u): "i" and \b know ASCII only, so a character that merely folds to one of these
    // letters (the Kelvin sign, for "k") does not make a match
    Regex::new(r"(?i-u)log ?in|sign ?in|auth|credential|unauthori[sz]ed|\b401\b|api key").expect("a valid pattern")
});

/// A failure of the program `agent`, as the user is shown it: the end of what
/// the program said, and how to sign in when that looks like the trouble.
pub(crate) fn failure(agent: &CliAgent, message: &str) -> SendError {
    // The last characters, whole: the cut never falls inside one
    let kept = last_chars(js_trim(message), FAILURE_KEEP);
    let text = if kept.is_empty() { t!("errors.agentNoOutput") } else { kept.to_owned() };
    let mut full = t!("errors.agentFailed", label = agent.label, msg = text);
    if SIGN_IN_HINT.is_match(&text) {
        full.push(' ');
        full.push_str(&t!("errors.agentSignIn", label = agent.label, command = agent.sign_in));
    }
    SendError::Failed(full)
}

#[cfg(test)]
mod tests {
    use super::*;
    use openchat_core::shared::cli_agent;

    #[test]
    fn a_failure_keeps_the_end_of_what_was_said_and_hints_at_signing_in_only_where_that_is_the_trouble() {
        let codex = cli_agent("codex-cli").unwrap();
        let text = |message: &str| failure(codex, message).message().to_owned();
        assert_eq!(text("  boom \n"), "Codex CLI: boom");
        assert_eq!(text(" \n"), format!("Codex CLI: {}", t!("errors.agentNoOutput")));
        let hint = t!("errors.agentSignIn", label = codex.label, command = codex.sign_in);
        for trouble in [
            "Please LOGIN first",
            "not Signed-in: sign in again",
            "401",
            "HTTP 401 Unauthorised",
            "missing API key",
            "bad credentials",
            "OAuth",
        ] {
            assert_eq!(text(trouble), format!("Codex CLI: {trouble} {hint}"), "{trouble}");
        }
        // ASCII letters only (the Kelvin sign is no "k"), and 401 as a number of its own
        for other in ["exit code 2", "signal SIGTERM", "error 4010", "\u{212a}ey: api \u{212a}ey", "unexpected argument"] {
            assert_eq!(text(other), format!("Codex CLI: {other}"), "{other}");
        }
        // The last 600 characters, whole
        let long = format!("{}{}", "a".repeat(1000), "😀".repeat(600));
        assert_eq!(text(&long), format!("Codex CLI: {}", "😀".repeat(600)));
    }
}
