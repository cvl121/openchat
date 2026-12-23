//! What a program may read of the app's data, and what it is told about it.
//!
//! The data-access switch (`switches`) is off until the user turns it on, after a question of
//! its own. This module holds the list of folders the switch is about ([`readable_dirs`]) and
//! the words a program is told about them ([`data_access_note`]). `send` reads the switch for
//! every reply and hands the folders to `invocation`, which gives each program what it takes.
//!
//! # The folders
//!
//! Three folders of the data folder, each only if it exists: `documents/` (the document
//! library), `chats/Assistant/` (the conversations) and `uploads/` (what was attached to
//! messages). Never `user/`, where the settings and with them the API keys are; never
//! `presets/` or `index/`; never the data folder itself. The list is made here and nowhere
//! else, on the Rust side, from the data folder's own paths: nothing the page sends adds to it.
//!
//! # What each program is given
//!
//! For a reply, a program is always started in `agent-workspace/`, an empty folder of the app's
//! own inside the data folder, whatever the switch says.
//!
//! **Claude Code, switch off** (or on with none of the three folders there yet): no tools at
//! all (`--tools ""`), no `--add-dir`, and not a word about the folders.
//!
//! **Claude Code, switch on:** the three tools that only read (`--tools Read,Glob,Grep`), each
//! folder as a working folder (`--add-dir`), and the note at the end of its system prompt
//! (which `invocation` passes as an option or, where it cannot, at the head of the prompt).
//! `--restricted`, which is passed in both cases, is what confines those tools to the working
//! folders. So that `user/` cannot be read rests on two things: it is not in the list (a test
//! holds that neither it nor the data folder is an argument), and the program keeps its file
//! tools inside the folders it was given.
//!
//! **Codex CLI, switch off:** `--sandbox read-only`, started in `agent-workspace/` (`-C`), and
//! not a word about the folders.
//!
//! **Codex CLI, switch on:** the same options, to the letter. The one difference is the note,
//! which leads its prompt and names the three folders. Codex CLI is handed no list of folders:
//! `codex_cli_args` takes none, and no option this crate passes names a folder it may read or
//! one it may not.
//!
//! So for Codex CLI the switch decides what the program is told, not what it is able to read.
//! `--sandbox read-only` keeps it from changing files; which files it can read is up to that
//! sandbox, in both positions of the switch, and nothing in this crate narrows it to the three
//! folders or keeps it out of `user/`. The rule "never `user/`" is enforced by an option for
//! Claude Code only. Settings tells the user as much, beside the switch
//! (`settings.agentsDataHint`).

use openchat_core::DataFolder;

/// A folder a program may read, and what it will find there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadableDir {
    /// The folder's full path.
    pub path: String,
    /// What is in it, in words for the program (English: a model reads them, not the user).
    pub what: String,
}

/// The folders a program may read when the user has allowed it: the document
/// library, the conversations, and what was attached to them. Never user/
/// (the settings, with the API keys), presets/ or index/.
///
/// Only folders that exist are listed. The module's documentation says what each program is
/// given of this list, and by what the rule is enforced.
pub(crate) fn readable_dirs(data: &DataFolder) -> Vec<ReadableDir> {
    [
        (data.documents_dir(), "documents the user added to the app (plain text)"),
        (
            data.assistant_chats_dir(),
            "earlier conversations, one .jsonl file each: the first line is a JSON header (its \"title\" is the conversation's title), every other line one message (\"is_user\", \"mes\")",
        ),
        (
            data.uploads_dir(),
            "files attached to messages and images made in the app; a message names its attachments as \"[Attached file: uploads/<name>]\", with <name> the file in this folder",
        ),
    ]
    .into_iter()
    .filter(|(path, _)| path.exists())
    .map(|(path, what)| ReadableDir { path: path.to_string_lossy().into_owned(), what: what.to_owned() })
    .collect()
}

/// What the program is told about the folders it may read, when the user has allowed that.
/// Empty where there is no folder to name, and then nothing is said at all.
pub fn data_access_note(dirs: &[ReadableDir]) -> String {
    if dirs.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = dirs.iter().map(|d| format!("- {}: {}", d.path, d.what)).collect();
    format!(
        "You may read (never change) these folders of the chat app the user is writing to you from, when it helps to answer:\n{}",
        lines.join("\n")
    )
}
