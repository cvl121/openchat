//! What the tests share: a data folder with a `Memory` over it, the ways the app changes a
//! conversation file, and conversations to search in.

use openchat_core::DataFolder;
use openchat_memory::{Hit, Memory, SearchOptions, Status};
use serde_json::{Value, json};
use std::cell::Cell;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A data folder of its own, the index over it, and what `openchat-store` does to
/// conversation files, done by hand.
pub struct Env {
    // Before `dir`: Windows cannot remove a folder with an open database in it
    pub memory: Arc<Memory>,
    dir: tempfile::TempDir,
    /// How many conversations have been made: each gets a file name of its own.
    made: Cell<u32>,
}

/// A line of a conversation file: a message of the user.
pub fn user(mes: &str) -> Value {
    json!({ "name": "User", "is_user": true, "send_date": "2026-11-03T10:00:00.000Z", "mes": mes })
}

/// A line of a conversation file: a reply of the assistant, five seconds later.
pub fn reply(mes: &str) -> Value {
    json!({ "name": "Assistant", "is_user": false, "send_date": "2026-11-03T10:00:05.000Z", "mes": mes })
}

/// The texts of the hits, for a failure message.
pub fn texts(hits: &[Hit]) -> Vec<&str> {
    hits.iter().map(|hit| hit.text.as_str()).collect()
}

/// Wait for something another thread does, without waiting forever for it.
pub fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl Env {
    /// An empty data folder: no conversations, no documents, no index.
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let memory = Arc::new(Memory::new(DataFolder::new(dir.path())));
        Self { memory, dir, made: Cell::new(0) }
    }

    /// The data folder.
    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    /// Where the conversation `file` is: `chats/Assistant/<file>`.
    pub fn chat_path(&self, file: &str) -> PathBuf {
        self.root().join("chats").join("Assistant").join(file)
    }

    /// The document library's folder.
    pub fn documents(&self) -> PathBuf {
        self.root().join("documents")
    }

    // --- What the app does to a conversation file ---

    /// An empty conversation: a header line and nothing else. Returns its file name; the
    /// names sort in the order the conversations were made.
    pub fn empty_chat(&self) -> String {
        let n = self.made.get() + 1;
        self.made.set(n);
        let file = format!("Assistant - 2026-11-03@10h00m00s-{n:08x}.jsonl");
        fs::create_dir_all(self.chat_path("")).unwrap();
        let metadata =
            json!({ "user_name": "User", "character_name": "Assistant", "create_date": "2026-11-03T10:00:00.000Z", "chat_metadata": {} });
        fs::write(self.chat_path(&file), format!("{metadata}\n")).unwrap();
        file
    }

    /// The header line of a conversation file.
    pub fn metadata(&self, file: &str) -> Value {
        let text = fs::read_to_string(self.chat_path(file)).unwrap();
        serde_json::from_str(text.lines().next().unwrap()).unwrap()
    }

    /// One more line at the end of the file.
    pub fn append(&self, file: &str, message: &Value) {
        let mut handle = fs::OpenOptions::new().append(true).open(self.chat_path(file)).unwrap();
        handle.write_all(format!("{message}\n").as_bytes()).unwrap();
    }

    /// The file written anew and moved into place, as an edit does it.
    pub fn rewrite(&self, file: &str, metadata: &Value, messages: &[Value]) {
        let mut lines = vec![metadata.to_string()];
        lines.extend(messages.iter().map(Value::to_string));
        let tmp = self.chat_path(&format!("{file}.tmp"));
        fs::write(&tmp, lines.join("\n") + "\n").unwrap();
        fs::rename(&tmp, self.chat_path(file)).unwrap();
    }

    /// The file removed, and nothing told to the index.
    pub fn delete_chat(&self, file: &str) {
        fs::remove_file(self.chat_path(file)).unwrap();
    }

    /// A conversation of these messages, with this title in its header unless it is empty.
    /// Returns its file name.
    pub fn conversation(&self, messages: &[Value], title: &str) -> String {
        let file = self.empty_chat();
        if !title.is_empty() {
            let mut metadata = self.metadata(&file);
            metadata["title"] = json!(title);
            self.rewrite(&file, &metadata, &[]);
        }
        for message in messages {
            self.append(&file, message);
        }
        file
    }

    // --- What the tests ask of the index ---

    /// A sync, waited for: how many files it indexed.
    pub fn sync(&self) -> usize {
        self.memory.sync_index().unwrap()
    }

    /// What the index holds.
    pub fn status(&self) -> Status {
        self.memory.status().unwrap()
    }

    /// A search for `query` in the index as it is, with the default options.
    pub fn search(&self, query: &str) -> Vec<Hit> {
        self.memory.search(&SearchOptions::new(query)).unwrap()
    }

    /// A search in the index as it is, with the options as the page sends them.
    pub fn search_with(&self, options: Value) -> Vec<Hit> {
        self.memory.search(&SearchOptions::from_json(&options)).unwrap()
    }

    /// A search for `query` after a sync, as the app does it.
    pub fn recall(&self, query: &str) -> Vec<Hit> {
        self.memory.recall(&SearchOptions::new(query)).unwrap()
    }

    // --- Conversations to search in ---

    /// One conversation titled "Database tooling", of two exchanges: which migration tool to
    /// use (the reply names Flyway), then a name for the staging cluster. Returns its file
    /// name.
    pub fn database_tooling_chat(&self) -> String {
        self.conversation(
            &[
                user("Which migration tool should we use for the Postgres schema?"),
                reply("Use Flyway: versioned SQL files, and it runs the same way in CI and on a laptop."),
                user("Thanks. And what is a good name for the staging cluster?"),
                reply("Call it heron-staging, to match the heron-prod naming."),
            ],
            "Database tooling",
        )
    }

    /// Two untitled conversations of one exchange each: one about making a report shorter,
    /// one about a kettle descaler. They give an index a common word ("report") and words
    /// that only one passage has ("descaler", "aluminium").
    pub fn report_chat_and_descaler_chat(&self) {
        self.conversation(&[user("Please make the report shorter."), reply("Here is a shorter report.")], "");
        self.conversation(
            &[user("Is the kettle descaler safe for aluminium?"), reply("Citric acid descaler is safe for aluminium kettles.")],
            "",
        );
    }

    /// Sixty conversations that all mention the same two words ("review", "planning"): 120
    /// passages, enough to make an index a large one, in which those two words tell nothing.
    pub fn sixty_sprint_review_chats(&self) {
        for i in 0..60 {
            self.conversation(
                &[
                    user(&format!("Sprint review number {i}: planning notes for the team.")),
                    reply(&format!("Review {i} noted, planning continues.")),
                ],
                "",
            );
        }
    }
}
