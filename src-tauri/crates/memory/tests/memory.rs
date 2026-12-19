//! Local recall: text handling, indexing of conversations and documents, and
//! the search the chat view runs before every send. The tests of
//! tests/memory.test.js, one for one, then what only the Rust side has (the
//! syncing thread, closing, an index left by the JavaScript app).
//!
//! The JavaScript tests share one data folder and run in order, so a later one
//! finds what the earlier ones left in the index. Here every test has a data
//! folder of its own (they run side by side), and one that leaned on earlier
//! conversations makes them first (`flyway`, `report_and_descaler`,
//! `sprint_reviews`).

use openchat_core::DataFolder;
use openchat_memory::{
    CHUNK_CHARS, Exclude, Hit, Memory, Role, SearchOptions, Status, chunk_text, document_extensions, parse_chat_lines, query_terms,
    segment_text, tokens,
};
use serde_json::{Value, json};
use std::cell::Cell;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A data folder of its own, the index over it, and what the store does to
/// conversation files (src/main/chatStore.js), done by hand.
struct Env {
    // Before `dir`: Windows cannot remove a folder with an open database in it
    memory: Arc<Memory>,
    dir: tempfile::TempDir,
    made: Cell<u32>,
}

fn user(mes: &str) -> Value {
    json!({ "name": "User", "is_user": true, "send_date": "2026-11-03T10:00:00.000Z", "mes": mes })
}

fn reply(mes: &str) -> Value {
    json!({ "name": "Assistant", "is_user": false, "send_date": "2026-11-03T10:00:05.000Z", "mes": mes })
}

impl Env {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let memory = Arc::new(Memory::new(DataFolder::new(dir.path())));
        Self { memory, dir, made: Cell::new(0) }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn chat_path(&self, file: &str) -> PathBuf {
        self.root().join("chats").join("Assistant").join(file)
    }

    fn documents(&self) -> PathBuf {
        self.root().join("documents")
    }

    /// An empty conversation: a header line and nothing else.
    fn create_chat(&self) -> String {
        let n = self.made.get() + 1;
        self.made.set(n);
        let file = format!("Assistant - 2026-11-03@10h00m00s-{n:08x}.jsonl");
        fs::create_dir_all(self.chat_path("")).unwrap();
        let metadata =
            json!({ "user_name": "User", "character_name": "Assistant", "create_date": "2026-11-03T10:00:00.000Z", "chat_metadata": {} });
        fs::write(self.chat_path(&file), format!("{metadata}\n")).unwrap();
        file
    }

    fn metadata(&self, file: &str) -> Value {
        let text = fs::read_to_string(self.chat_path(file)).unwrap();
        serde_json::from_str(text.lines().next().unwrap()).unwrap()
    }

    /// One more line at the end of the file.
    fn append(&self, file: &str, message: &Value) {
        let mut handle = fs::OpenOptions::new().append(true).open(self.chat_path(file)).unwrap();
        handle.write_all(format!("{message}\n").as_bytes()).unwrap();
    }

    /// The file written anew and moved into place, as an edit does it.
    fn rewrite(&self, file: &str, metadata: &Value, messages: &[Value]) {
        let mut lines = vec![metadata.to_string()];
        lines.extend(messages.iter().map(Value::to_string));
        let tmp = self.chat_path(&format!("{file}.tmp"));
        fs::write(&tmp, lines.join("\n") + "\n").unwrap();
        fs::rename(&tmp, self.chat_path(file)).unwrap();
    }

    fn delete_chat(&self, file: &str) {
        fs::remove_file(self.chat_path(file)).unwrap();
    }

    fn conversation(&self, messages: &[Value], title: &str) -> String {
        let file = self.create_chat();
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

    fn sync(&self) -> usize {
        self.memory.sync_index().unwrap()
    }

    fn status(&self) -> Status {
        self.memory.status().unwrap()
    }

    fn search(&self, query: &str) -> Vec<Hit> {
        self.memory.search(&SearchOptions::new(query)).unwrap()
    }

    fn search_with(&self, options: Value) -> Vec<Hit> {
        self.memory.search(&SearchOptions::from_json(&options)).unwrap()
    }

    fn recall(&self, query: &str) -> Vec<Hit> {
        self.memory.recall(&SearchOptions::new(query)).unwrap()
    }

    // --- What earlier tests of the JavaScript suite left in the index ---

    fn flyway(&self) -> String {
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

    fn report_and_descaler(&self) {
        self.conversation(&[user("Please make the report shorter."), reply("Here is a shorter report.")], "");
        self.conversation(
            &[user("Is the kettle descaler safe for aluminium?"), reply("Citric acid descaler is safe for aluminium kettles.")],
            "",
        );
    }

    /// Sixty conversations that all mention the same two words.
    fn sprint_reviews(&self) {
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

fn texts(hits: &[Hit]) -> Vec<&str> {
    hits.iter().map(|hit| hit.text.as_str()).collect()
}

// --- Text ---------------------------------------------------------------------

#[test]
fn segment_text_spaced_scripts_pass_through_unspaced_ones_get_word_breaks() {
    assert_eq!(segment_text("The quarterly budget report"), "The quarterly budget report");
    let japanese = segment_text("東京都の予算について質問しました");
    assert!(japanese.split(' ').any(|word| word == "予算"), "{japanese}");
    // Nothing is lost: removing the added spaces gives the text back
    assert_eq!(japanese.replace(' ', ""), "東京都の予算について質問しました");
}

#[test]
fn tokens_case_and_latin_accents_fold_kana_voicing_marks_stay() {
    assert_eq!(tokens("José asked: ¿Dónde ESTÁ?"), ["jose", "asked", "donde", "esta"]);
    assert!(tokens("ばら").concat().contains('ば'));
    assert_eq!(tokens("snake_case v2.1"), ["snake", "case", "v2", "1"]);
}

#[test]
fn query_terms_drops_filler_and_repeats_keeps_what_carries_the_question() {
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
fn chunk_text_keeps_paragraphs_together_and_never_exceeds_the_passage_size() {
    // Sizes are in characters here, in UTF-16 units in the JavaScript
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
fn parse_chat_lines_message_indexes_match_the_way_the_chat_is_loaded() {
    let lines = [
        json!({ "user_name": "User", "title": "Planning" }).to_string(),
        user("first").to_string(),
        "{\"broken".to_owned(),
        json!({ "name": "System", "is_system": true, "mes": "note" }).to_string(),
        "null".to_owned(),
        reply("second").to_string(),
    ];
    let parsed = parse_chat_lines(&lines, 0, true);
    assert_eq!(parsed.title, "Planning");
    // The broken line and the null line take no index; the system note does
    let seen: Vec<_> = parsed.messages.iter().map(|m| (m.seq, m.role, m.text.as_str())).collect();
    assert_eq!(seen, [(0, Role::User, "first"), (2, Role::Assistant, "second")]);
    assert_eq!(parsed.next_seq, 3);
    // A file with no header starts with a message
    let headerless = parse_chat_lines(&[user("a").to_string(), reply("b").to_string()], 0, true);
    assert_eq!(headerless.messages.iter().map(|m| m.seq).collect::<Vec<_>>(), [0, 1]);
}

/// The store reads a line that holds half a surrogate pair (a text cut in the
/// middle of an emoji) as a message, with U+FFFD for the half. The index must
/// count it too: its message numbers are the store's.
#[test]
fn parse_chat_lines_a_line_with_half_a_surrogate_pair_is_a_message_here_as_it_is_for_the_store() {
    let lines = [
        json!({ "user_name": "User", "title": "Cut" }).to_string(),
        user("cut HALF").to_string().replace("HALF", r"\ud83d"),
        reply("after").to_string(),
    ];
    assert!(lines[1].contains(r"\ud83d"), "{}", lines[1]);
    let parsed = parse_chat_lines(&lines, 0, true);
    let seen: Vec<_> = parsed.messages.iter().map(|m| (m.seq, m.text.as_str())).collect();
    assert_eq!(seen, [(0, "cut \u{fffd}"), (1, "after")]);
}

// --- Index and search -----------------------------------------------------------

#[test]
fn search_nothing_is_indexed_and_no_index_file_made_until_a_sync_runs() {
    let env = Env::new();
    assert_eq!(env.search("anything at all"), []);
    assert_eq!(env.status(), Status { conversations: 0, documents: 0, passages: 0, indexing: false });
    assert!(!env.root().join("index").join("memory.db").exists());
}

#[test]
fn search_finds_a_passage_of_an_earlier_conversation_with_the_question_it_answered() {
    let env = Env::new();
    let file = env.flyway();
    env.sync();
    assert_eq!(env.status().conversations, 1);
    let hits = env.search("what did we decide about Flyway for migrations?");
    assert!(!hits.is_empty());
    let hit = hits.iter().find(|h| h.text.contains("Flyway")).unwrap();
    assert_eq!(
        (hit.kind.as_str(), hit.file.as_str(), hit.title.as_str(), hit.seq, hit.role.as_str()),
        ("chat", file.as_str(), "Database tooling", 1, "assistant")
    );
    let context = hit.context.as_ref().unwrap();
    assert_eq!(context.role, "user");
    assert!(context.text.contains("migration tool"));
    assert_eq!(hit.date, "2026-11-03T10:00:05.000Z");
}

#[test]
fn search_sharing_a_common_word_with_the_question_is_not_enough() {
    let env = Env::new();
    env.flyway();
    env.report_and_descaler();
    env.sync();
    // "report" is in the index, but the question is about something else
    assert_eq!(env.search("report on xylophone tuning frequencies"), []);
    assert!(!env.search("descaler for aluminium kettle").is_empty());
    assert_eq!(env.search("thanks, and how about that?"), []);
}

#[test]
fn search_accents_and_case_do_not_matter_japanese_is_found_by_word() {
    let env = Env::new();
    env.flyway();
    env.report_and_descaler();
    env.conversation(
        &[user("¿Cuál es la contraseña del módem de José?"), reply("La contraseña del módem está en la etiqueta inferior.")],
        "",
    );
    env.conversation(&[user("東京都の予算について教えてください"), reply("東京都の予算は一般会計と特別会計に分かれています。")], "");
    env.sync();
    assert!(env.search("CONTRASENA MODEM").iter().any(|h| h.text.contains("contraseña")));
    let japanese = env.search("予算 一般会計");
    assert!(japanese.iter().any(|h| h.text == "東京都の予算は一般会計と特別会計に分かれています。"), "{japanese:?}");
}

#[test]
fn search_the_messages_the_prompt_already_carries_are_left_out() {
    let env = Env::new();
    env.report_and_descaler();
    let file = env.conversation(
        &[
            user("The warehouse door code is 4471, remember it."),
            reply("Noted: warehouse door code 4471."),
            user("And the loading bay code is 9920."),
            reply("Noted: loading bay code 9920."),
        ],
        "",
    );
    env.sync();
    let query = "warehouse door code";
    assert!(env.search(query).iter().any(|h| h.file == file));
    // Whole conversation in the prompt: nothing from it
    assert!(!env.search_with(json!({ "query": query, "exclude": { "file": file, "fromSeq": 0 } })).iter().any(|h| h.file == file));
    // Only its tail in the prompt (the rest was compressed): the head is fair game
    let partial: Vec<Hit> = env
        .search_with(json!({ "query": query, "exclude": { "file": file, "fromSeq": 2 } }))
        .into_iter()
        .filter(|h| h.file == file)
        .collect();
    assert!(!partial.is_empty());
    assert!(partial.iter().all(|h| h.seq < 2));
    // Other conversations are untouched by the exclusion
    assert!(!env.search_with(json!({ "query": "descaler aluminium kettle", "exclude": { "file": file, "fromSeq": 0 } })).is_empty());
}

#[test]
fn index_appended_messages_are_picked_up_without_re_reading_the_conversation() {
    let env = Env::new();
    let file = env.conversation(&[user("Remind me what a zeugma is."), reply("A zeugma yokes two phrases to one verb.")], "");
    env.sync();
    let before = env.status().passages;
    env.append(&file, &user("Give me an example with the word umbrella."));
    env.append(&file, &reply("She opened her umbrella and her heart."));
    assert_eq!(env.sync(), 1);
    assert_eq!(env.status().passages, before + 2);
    let hits = env.search("umbrella heart example");
    let hit = hits.iter().find(|h| h.file == file && h.role == "assistant").unwrap();
    assert_eq!(hit.seq, 3); // the index in the chat, counted across both passes
    assert_eq!(env.sync(), 0); // nothing changed: nothing re-read
}

#[test]
fn index_an_edit_replaces_what_was_indexed_a_deleted_conversation_is_gone_at_once() {
    let env = Env::new();
    let file = env.conversation(&[user("The launch codename is Marzipan."), reply("Understood, Marzipan.")], "");
    env.sync();
    assert!(!env.search("launch codename Marzipan").is_empty());
    env.rewrite(&file, &env.metadata(&file), &[user("The launch codename is Nougat."), reply("Understood, Nougat.")]);
    env.sync();
    assert_eq!(env.search("launch codename Marzipan").into_iter().filter(|h| h.text.contains("Marzipan")).count(), 0);
    assert!(env.search("launch codename Nougat").iter().any(|h| h.file == file));

    env.delete_chat(&file);
    env.memory.forget_chat(&file).unwrap(); // what the delete handler does
    assert!(!env.search("launch codename Nougat").iter().any(|h| h.file == file));
}

#[test]
fn index_a_conversation_removed_behind_the_apps_back_is_not_recalled() {
    let env = Env::new();
    let file = env.conversation(&[user("The gate remote frequency is 433 megahertz."), reply("433 megahertz, noted.")], "");
    env.sync();
    assert!(env.search("gate remote frequency megahertz").iter().any(|h| h.file == file));
    fs::remove_file(env.chat_path(&file)).unwrap();
    assert!(!env.search("gate remote frequency megahertz").iter().any(|h| h.file == file));
    env.sync();
    assert_eq!(env.status().conversations, 0);
}

#[test]
fn index_only_this_apps_conversations_are_read() {
    let env = Env::new();
    // Folders an older data directory may hold: never indexed
    let other = env.root().join("chats").join("Somebody");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("old.jsonl"), format!("{{}}\n{}\n", user("The vault passphrase is quetzalcoatl."))).unwrap();
    env.sync();
    assert_eq!(env.search("vault passphrase quetzalcoatl"), []);
    assert_eq!(env.status().conversations, 0);
}

// --- Documents ------------------------------------------------------------------

#[test]
fn documents_a_text_file_is_copied_into_the_library_indexed_searchable_and_removable() {
    let env = Env::new();
    let source = env.root().join("handbook.md");
    fs::write(
        &source,
        "# Handbook\n\nExpense claims are filed through the Ledgerly portal within thirty days.\n\nTravel is booked by the office.\n",
    )
    .unwrap();
    let added = env.memory.add_document(&source).unwrap();
    assert_eq!(added.file, "handbook.md");
    assert!(env.documents().join("handbook.md").exists());
    let listed: Vec<_> = env.memory.list_documents().unwrap().into_iter().map(|d| (d.file, d.passages > 0)).collect();
    assert_eq!(listed, [("handbook.md".to_owned(), true)]);

    let hits = env.search("how do I file expense claims?");
    let hit = hits.iter().find(|h| h.kind == "doc").unwrap();
    assert_eq!(hit.file, "handbook.md");
    assert_eq!(hit.title, "handbook.md");
    assert_eq!(hit.context, None);
    assert!(hit.text.contains("Ledgerly"));
    // Scope switches
    assert!(!env.search_with(json!({ "query": "file expense claims Ledgerly", "documents": false })).iter().any(|h| h.kind == "doc"));
    let only_documents = env.search_with(json!({ "query": "file expense claims Ledgerly", "conversations": false }));
    assert!(!only_documents.is_empty() && only_documents.iter().all(|h| h.kind == "doc"));

    // The same name again is a second document, not an overwrite
    assert_eq!(env.memory.add_document(&source).unwrap().file, "handbook (2).md");
    assert!(env.memory.remove_document("handbook (2).md").unwrap());
    assert!(env.memory.remove_document("handbook.md").unwrap());
    assert_eq!(env.memory.list_documents().unwrap(), []);
    assert!(!env.search("file expense claims Ledgerly").iter().any(|h| h.kind == "doc"));
    assert!(!env.documents().join("handbook.md").exists());
}

#[test]
fn documents_what_is_not_readable_text_is_refused() {
    let env = Env::new();
    let pdf = env.root().join("paper.pdf");
    fs::write(&pdf, "%PDF-1.7").unwrap();
    assert!(env.memory.add_document(&pdf).unwrap_err().message().contains("paper.pdf"));
    let binary = env.root().join("blob.txt");
    fs::write(&binary, [0x50, 0x4b, 0x00, 0x03, 0x04]).unwrap();
    assert!(env.memory.add_document(&binary).unwrap_err().message().contains("blob.txt"));
    let big = env.root().join("big.txt");
    fs::File::create(&big).unwrap().set_len(6 * 1024 * 1024).unwrap();
    let too_large = env.memory.add_document(&big).unwrap_err();
    assert!(too_large.message().contains("big.txt"));
    assert_eq!(too_large.message(), openchat_core::t!("errors.documentTooLarge", name = "big.txt", mb = 5));
    assert_eq!(env.memory.list_documents().unwrap(), []);
}

#[test]
fn documents_a_file_dropped_into_the_folder_by_hand_is_indexed_on_the_next_sync() {
    let env = Env::new();
    fs::create_dir_all(env.documents()).unwrap();
    fs::write(env.documents().join("notes.txt"), "The greenhouse thermostat is set to nineteen degrees.").unwrap();
    fs::write(env.documents().join("ignored.pdf"), "%PDF").unwrap();
    env.sync();
    assert_eq!(env.memory.list_documents().unwrap().into_iter().map(|d| d.file).collect::<Vec<_>>(), ["notes.txt"]);
    assert!(env.search("greenhouse thermostat degrees").iter().any(|h| h.file == "notes.txt"));
    env.memory.remove_document("notes.txt").unwrap();
    assert!(!env.search("greenhouse thermostat degrees").iter().any(|h| h.file == "notes.txt"));
}

// --- Rebuild ---------------------------------------------------------------------

#[test]
fn rebuild_the_index_is_derived_data_and_comes_back_from_the_files() {
    let env = Env::new();
    env.flyway();
    env.report_and_descaler();
    env.sync();
    let before = env.status();
    assert!(before.conversations > 0);
    let after = env.memory.rebuild_index().unwrap();
    assert_eq!(Status { indexing: false, ..after }, Status { indexing: false, ..before });
    // A damaged index file is replaced, not fatal
    env.memory.close();
    let index = env.root().join("index");
    fs::write(index.join("memory.db"), "not a database").unwrap();
    for suffix in ["-wal", "-shm"] {
        let _ = fs::remove_file(index.join(format!("memory.db{suffix}")));
    }
    env.sync();
    assert_eq!(env.status().conversations, before.conversations);
    assert!(!env.search("descaler aluminium kettle").is_empty());
}

#[test]
fn search_a_question_about_two_things_finds_a_passage_on_each() {
    let env = Env::new();
    env.flyway();
    env.report_and_descaler();
    env.sync();
    // Neither passage covers half of the question; each holds two of its distinctive words
    let hits = env.search("What did we decide about Flyway for migrations? And is the descaler safe for an aluminium kettle?");
    assert!(hits.iter().any(|h| h.text.contains("Flyway")), "{:?}", texts(&hits));
    assert!(hits.iter().any(|h| h.text.contains("descaler")));
}

#[test]
fn search_in_a_large_index_a_word_found_everywhere_does_not_make_a_passage_relevant() {
    let env = Env::new();
    env.flyway();
    env.report_and_descaler();
    // Sixty conversations that all mention the same two words, one of them about the question
    env.sprint_reviews();
    env.conversation(
        &[user("Which caterer did we book for the offsite?"), reply("Saffron Table is booked for the offsite, vegetarian menu.")],
        "",
    );
    env.sync();
    assert!(env.status().passages > 100);
    // "review" and "planning" are everywhere: sharing them is not being about the question
    let generic = env.search("In the review of the budget, what did the planning committee say about xenon lamps and krypton filters?");
    assert_eq!(generic, []);
    // Two words few passages hold are enough, even in a long question
    let specific = env.search("Before the sprint review, remind me which caterer we booked for the offsite and what the menu was?");
    assert!(specific.iter().any(|h| h.text.contains("Saffron Table")), "{:?}", texts(&specific));
}

#[test]
fn recall_a_reply_that_has_just_landed_is_found_without_a_sync_in_between() {
    let env = Env::new();
    let file = env.conversation(&[user("Where does the marmalade quokka live?"), reply("The marmalade quokka lives on Rottnest.")], "");
    assert!(env.recall("marmalade quokka home").iter().any(|h| h.file == file));
}

#[test]
fn recall_a_message_that_was_just_edited_or_deleted_is_not_found_caught_up_or_not() {
    let env = Env::new();
    let file = env.conversation(&[user("What is the vault codename?"), reply("The vault codename is Zanzibar heliotrope.")], "");
    let query = "vault codename Zanzibar heliotrope";
    assert!(env.recall(query).iter().any(|h| h.text.contains("Zanzibar")));
    env.rewrite(&file, &env.metadata(&file), &[user("never mind")]);
    // The index still holds the old text: search leaves the conversation out by itself
    assert_eq!(env.search(query).into_iter().filter(|h| h.file == file).count(), 0);
    assert_eq!(env.recall(query).into_iter().filter(|h| h.file == file).count(), 0);
    // One that has only grown can still be used as it was indexed
    let grown = env.conversation(&[user("The pergola paint is ultramarine."), reply("Ultramarine pergola paint, noted.")], "");
    env.sync();
    env.append(&grown, &user("And the fence?"));
    assert!(env.search("pergola paint ultramarine").iter().any(|h| h.file == grown));
}

#[test]
fn recall_the_question_being_in_the_index_already_does_not_raise_the_bar_for_what_answers_it() {
    let env = Env::new();
    let earlier = env.conversation(&[user("Which archive format?"), reply("Cobaltzip is the archive format.")], "");
    let asked = env.conversation(&[user("What did we conclude on Cobaltzip?")], "");
    let options = SearchOptions {
        exclude: Some(Exclude { file: asked.clone(), from_seq: 0 }),
        ..SearchOptions::new("What did we conclude on Cobaltzip?")
    };
    env.sync();
    let hits = env.memory.recall(&options).unwrap();
    assert!(hits.iter().any(|h| h.file == earlier), "{hits:?}");
    assert!(!hits.iter().any(|h| h.file == asked));
}

// No such name can exist on Windows
#[cfg(not(windows))]
#[test]
fn documents_and_conversations_with_a_name_the_sanitizer_would_change_can_be_removed() {
    let env = Env::new();
    env.create_chat();
    fs::create_dir_all(env.documents()).unwrap();
    fs::write(env.documents().join("what: now?.md"), "The turbine inspection is on a Thursday.").unwrap();
    fs::write(env.chat_path("odd: name?.jsonl"), format!("{{}}\n{}\n", user("The gazebo lantern needs paraffin."))).unwrap();
    assert!(env.recall("turbine inspection Thursday").iter().any(|h| h.file == "what: now?.md"));
    env.memory.remove_document("what: now?.md").unwrap();
    assert_eq!(env.memory.list_documents().unwrap(), []);
    let before = env.status().conversations;
    env.delete_chat("odd: name?.jsonl");
    env.memory.forget_chat("odd: name?.jsonl").unwrap();
    assert_eq!(env.status().conversations, before - 1);
}

#[test]
fn add_document_dotfile_documents_are_normalized_so_list_documents_and_sync_index_keep_them() {
    let env = Env::new();
    let src = env.root().join(".eslintrc.json");
    fs::write(&src, r#"{"rules": {"no-alert": "error", "custom": "zephyr-rule"}}"#).unwrap();
    let file = env.memory.add_document(&src).unwrap().file;
    assert!(!file.starts_with('.'), "expected normalized name, got {file}");
    assert!(env.memory.list_documents().unwrap().iter().any(|d| d.file == file));
    env.sync();
    assert!(env.search_with(json!({ "query": "zephyr-rule", "conversations": false, "documents": true })).iter().any(|h| h.file == file));
    env.memory.remove_document(&file).unwrap();
}

#[test]
fn index_chat_incremental_append_fills_the_title_when_the_chat_was_indexed_while_empty() {
    let env = Env::new();
    let file = env.create_chat();
    env.sync(); // indexed with empty messages and no title
    env.append(&file, &user("Where is the astrolabe blueprint stored?"));
    env.append(&file, &reply("The astrolabe blueprint is in locker nine."));
    let hits = env.recall("astrolabe blueprint locker nine");
    let hit = hits.iter().find(|h| h.file == file).expect("should recall the incrementally appended chat");
    assert!(hit.title.contains("astrolabe blueprint"), "expected title from first user message, got \"{}\"", hit.title);
}

#[test]
fn search_multi_chunk_reply_does_not_splice_unrelated_results_when_replacing_its_user_prompt() {
    let env = Env::new();
    let other =
        env.conversation(&[user("Tell me about verdigris patina."), reply("Verdigris patina forms on weathered bronze and copper.")], "");
    // A user prompt + a multi-chunk (>1200 char) reply mentioning the same rare terms
    let long_reply = format!(
        "Verdigris patina notes part one: {}\n\nVerdigris patina notes part two: bronze and copper carbonate layers.",
        "filler ".repeat(210)
    );
    let multi = env.conversation(&[user("Explain verdigris patina on bronze and copper."), reply(&long_reply)], "");
    env.sync();
    let hits = env.search_with(json!({ "query": "verdigris patina bronze copper", "limit": 6 }));
    assert!(hits.iter().any(|h| h.file == multi), "multi-chunk conversation should appear");
    assert!(hits.iter().any(|h| h.file == other), "unrelated conversation must not be spliced out");
}

#[test]
fn search_disabled_source_kind_does_not_distort_idf_or_small_index_threshold_for_the_enabled_kind() {
    let env = Env::new();
    // More than sixty chat conversations mentioning "planning" and "review".
    // Add one document mentioning those words and search documents only: with chats
    // excluded from corpus stats, the document index is small and matches cleanly.
    env.sprint_reviews();
    env.sync();
    let src = env.root().join("doc-only-check.md");
    fs::write(&src, "Quarterly planning review for the chrysalis observatory.").unwrap();
    let file = env.memory.add_document(&src).unwrap().file;
    let hits = env.search_with(json!({ "query": "planning review chrysalis", "conversations": false, "documents": true }));
    assert!(hits.iter().any(|h| h.file == file), "document hit should pass relevance gate when conversations are disabled");
    env.memory.remove_document(&file).unwrap();
}

// --- Only here: scripts without spaces, with no dictionary -------------------------

#[test]
fn chinese_is_found_by_the_stretches_of_a_question() {
    let env = Env::new();
    env.report_and_descaler();
    let file = env.conversation(&[user("我们应该用什么数据库迁移工具?"), reply("用Flyway吧,它用版本化的SQL文件管理数据库迁移。")], "");
    env.conversation(&[user("周末去哪里爬山比较好?"), reply("可以去香山,秋天的红叶很漂亮。")], "");
    env.sync();
    let hits = env.search("数据库迁移用的是哪个工具");
    assert!(hits.iter().any(|h| h.file == file && h.text.contains("Flyway")), "{:?}", texts(&hits));
    assert!(hits.iter().all(|h| h.file == file), "{:?}", texts(&hits));
    // The text comes back as it was written, not as it was indexed
    assert!(hits.iter().any(|h| h.text == "用Flyway吧,它用版本化的SQL文件管理数据库迁移。"));
    let hit = hits.iter().find(|h| h.role == "assistant").unwrap();
    assert_eq!(hit.context.as_ref().unwrap().text, "我们应该用什么数据库迁移工具?");
    // A question about something else finds nothing
    assert_eq!(env.search("北京烤鸭怎么做"), []);
}

#[test]
fn a_word_is_found_inside_a_longer_one_in_scripts_without_spaces() {
    let env = Env::new();
    let file = env.conversation(&[user("データベースの移行はどうしますか"), reply("データベースの移行にはFlywayを使います。")], "");
    env.sync();
    assert!(env.search("データ 移行").iter().any(|h| h.file == file));
    // The characters have to stand side by side, in that order
    assert_eq!(env.search("ベタ行移"), []);
    let thai = env.conversation(&[user("รหัสผ่านไวไฟคืออะไร"), reply("รหัสผ่านไวไฟอยู่ใต้เราเตอร์")], "");
    env.sync();
    assert!(env.search("รหัสผ่าน").iter().any(|h| h.file == thai));
}

// --- Only here: the index file --------------------------------------------------

#[test]
fn an_index_left_by_another_version_is_built_again() {
    let env = Env::new();
    env.flyway();
    env.sync();
    env.memory.close();
    let db = env.root().join("index").join("memory.db");
    {
        // What the JavaScript app would have left: its version mark, and a
        // passage of a conversation that is no longer there
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "UPDATE meta SET value = '1' WHERE key = 'schema';
             INSERT INTO sources(kind, ref, title) VALUES ('chat', 'gone.jsonl', 'Gone');",
        )
        .unwrap();
    }
    // Opened again: thrown away, since nothing of the other version can be trusted to match
    assert_eq!(env.status(), Status { conversations: 0, documents: 0, passages: 0, indexing: false });
    env.sync();
    assert_eq!(env.status().conversations, 1);
    assert!(env.search("Flyway migrations").iter().any(|h| h.text.contains("Flyway")));
    env.memory.close();
    let conn = rusqlite::Connection::open(&db).unwrap();
    let version: String = conn.query_row("SELECT value FROM meta WHERE key = 'schema'", [], |row| row.get(0)).unwrap();
    assert_eq!(version, "2");
}

#[test]
fn what_is_stored_is_the_text_with_the_question_before_a_reply() {
    let env = Env::new();
    env.conversation(&[user("  What is\n the 予算?  "), reply("About 😀 ten.")], "");
    env.sync();
    env.memory.close();
    let conn = rusqlite::Connection::open(env.root().join("index").join("memory.db")).unwrap();
    let rows: Vec<(i64, String, String, Option<String>, i64)> = conn
        .prepare("SELECT seq, role, body, raw, lead FROM chunks ORDER BY seq")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        rows,
        [
            // A space after each word, and after each character of a script without spaces; the original beside it
            (0, "user".to_owned(), "What  is \n the  予 算 ?".to_owned(), Some("What is\n the 予算?".to_owned()), 0),
            // The question on one line, a blank line, the reply; `lead` where the reply starts
            (
                1,
                "assistant".to_owned(),
                "What  is  the  予 算 ?\n\nAbout  😀 ten .".to_owned(),
                Some("What is the 予算?\n\nAbout 😀 ten.".to_owned()),
                17
            ),
        ]
    );
    let (title, next_seq): (String, i64) =
        conn.query_row("SELECT title, next_seq FROM sources", [], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
    assert_eq!((title.as_str(), next_seq), ("What is the 予算?", 2));
}

#[test]
fn a_line_still_being_written_is_left_for_the_next_sync() {
    let env = Env::new();
    let file = env.conversation(&[user("The orchard gate code is 7781."), reply("Orchard gate code 7781, noted.")], "");
    env.sync();
    let line = user("The beehive inspection is on Tuesday.").to_string();
    let (head, rest) = line.split_at(20);
    let mut handle = fs::OpenOptions::new().append(true).open(env.chat_path(&file)).unwrap();
    handle.write_all(head.as_bytes()).unwrap();
    handle.flush().unwrap();
    assert_eq!(env.sync(), 0);
    // What was indexed before can be used meanwhile
    assert!(env.search("orchard gate code").iter().any(|h| h.file == file));
    handle.write_all(format!("{rest}\n").as_bytes()).unwrap();
    drop(handle);
    assert_eq!(env.sync(), 1);
    let hits = env.search("beehive inspection Tuesday");
    assert_eq!(hits.iter().find(|h| h.file == file).map(|h| h.seq), Some(2));
}

#[test]
fn results_are_the_json_the_page_reads() {
    let env = Env::new();
    assert_eq!(
        serde_json::to_value(env.status()).unwrap(),
        json!({ "conversations": 0, "documents": 0, "passages": 0, "indexing": false })
    );
    let source = env.root().join("notes.md");
    fs::write(&source, "The cistern valve is behind the blue panel.").unwrap();
    let added = env.memory.add_document(&source).unwrap();
    assert_eq!(serde_json::to_value(&added).unwrap(), json!({ "file": "notes.md" }));
    let listed = serde_json::to_value(env.memory.list_documents().unwrap()).unwrap();
    let entry = listed[0].as_object().unwrap();
    assert_eq!(entry.keys().collect::<Vec<_>>(), ["file", "size", "mtime", "passages"]);
    assert_eq!((&entry["file"], &entry["size"], &entry["passages"]), (&json!("notes.md"), &json!(43), &json!(1)));
    assert!(entry["mtime"].as_f64().unwrap() > 1.6e12); // milliseconds
    let hits = serde_json::to_value(env.search("cistern valve panel")).unwrap();
    assert_eq!(
        hits,
        json!([{ "kind": "doc", "ref": "notes.md", "title": "notes.md", "seq": 0, "role": "", "date": "", "text": "The cistern valve is behind the blue panel.", "context": null }])
    );
    assert!(document_extensions().iter().any(|ext| ext == "md"));
    assert!(!document_extensions().iter().any(|ext| ext == "pdf"));
}

#[test]
fn documents_are_listed_by_name_whatever_the_case() {
    let env = Env::new();
    fs::create_dir_all(env.documents()).unwrap();
    for name in ["beta.md", "Alpha.md", "Echo.txt", "delta.txt", "charlie (2).md", ".hidden.md", "skipped.pdf"] {
        fs::write(env.documents().join(name), "x").unwrap();
    }
    let names: Vec<String> = env.memory.list_documents().unwrap().into_iter().map(|d| d.file).collect();
    assert_eq!(names, ["Alpha.md", "beta.md", "charlie (2).md", "delta.txt", "Echo.txt"]);
    // Listing them made no index
    assert!(!env.root().join("index").exists());
}

// --- Only here: the syncing thread ----------------------------------------------

/// Wait for something another thread does, without waiting forever for it.
fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn schedule_sync_returns_at_once_and_the_last_call_counts() {
    let env = Env::new();
    env.flyway();
    let started = Instant::now();
    env.memory.schedule_sync(Duration::from_secs(3600));
    env.memory.schedule_sync(Duration::from_secs(3600));
    assert!(started.elapsed() < Duration::from_secs(2));
    // Not yet: no index has been made
    std::thread::sleep(Duration::from_millis(50));
    assert!(!env.root().join("index").join("memory.db").exists());
    // A later call replaces the one before it
    env.memory.schedule_sync(Duration::from_millis(20));
    eventually("the scheduled sync", || env.status().conversations == 1 && !env.status().indexing);
    assert!(env.search("Flyway migrations").iter().any(|h| h.text.contains("Flyway")));
}

#[test]
fn close_does_not_wait_for_a_scheduled_sync_and_the_index_comes_back_on_the_next_use() {
    let env = Env::new();
    env.flyway();
    env.sync();
    env.memory.schedule_sync(Duration::from_secs(3600));
    let started = Instant::now();
    env.memory.close();
    env.memory.close(); // twice is once
    assert!(started.elapsed() < Duration::from_secs(5));
    // The file is let go of: it can be removed, here as on Windows
    for suffix in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(env.root().join("index").join(format!("memory.db{suffix}")));
    }
    assert!(!env.root().join("index").join("memory.db").exists());
    assert_eq!(env.status().conversations, 0);
    assert_eq!(env.sync(), 1);
    assert_eq!(env.status().conversations, 1);
}

#[test]
fn close_in_the_middle_of_a_long_sync_stops_it() {
    let env = Env::new();
    for i in 0..300 {
        env.conversation(&[user(&format!("Note {i} about the lighthouse lamp.")), reply(&format!("Lamp note {i} kept."))], "");
    }
    env.memory.schedule_sync(Duration::ZERO);
    eventually("the sync to start", || env.root().join("index").join("memory.db").exists());
    let started = Instant::now();
    env.memory.close();
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(!env.status().indexing);
    // What it had not come to is indexed by the next one
    env.sync();
    assert_eq!(env.status().conversations, 300);
}

#[test]
fn calls_from_many_threads_at_once_all_come_back() {
    let env = Env::new();
    env.report_and_descaler();
    for i in 0..40 {
        env.conversation(
            &[user(&format!("Harbour log entry {i}: the tide gauge reads {i} metres.")), reply(&format!("Tide gauge entry {i} recorded."))],
            "",
        );
    }
    let threads: Vec<_> = (0..8)
        .map(|n| {
            let memory = env.memory.clone();
            std::thread::spawn(move || {
                for round in 0..5 {
                    match (n + round) % 4 {
                        0 => {
                            memory.sync_index().unwrap();
                        }
                        1 => {
                            memory.recall(&SearchOptions::new("descaler aluminium kettle")).unwrap();
                        }
                        2 => {
                            memory.status().unwrap();
                        }
                        _ => memory.schedule_sync(Duration::ZERO),
                    }
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    env.sync();
    assert_eq!(env.status().conversations, 42);
    assert!(!env.recall("descaler aluminium kettle").is_empty());
}

#[test]
fn a_rebuild_asked_for_while_a_sync_is_under_way_still_rebuilds() {
    let env = Env::new();
    for i in 0..80 {
        env.conversation(
            &[user(&format!("Ledger line {i} for the ferry tickets.")), reply(&format!("Ferry ledger line {i} entered."))],
            "",
        );
    }
    env.memory.schedule_sync(Duration::ZERO);
    let status = env.memory.rebuild_index().unwrap();
    assert_eq!((status.conversations, status.passages, status.indexing), (80, 160, false));
    assert_eq!(env.sync(), 0);
}

#[test]
fn recall_does_not_wait_longer_than_it_is_told_to() {
    let env = Env::new();
    for i in 0..400 {
        env.conversation(&[user(&format!("Catalogue card {i} for the map room.")), reply(&format!("Map room card {i} filed."))], "");
    }
    // No time to catch up at all: the search runs on what there is, and the
    // catching up goes on behind it
    let hits = env.memory.recall_within(&SearchOptions::new("catalogue card map room"), Duration::ZERO).unwrap();
    assert!(hits.len() <= 6);
    eventually("the catch-up to finish", || env.status().conversations == 400 && !env.status().indexing);
    assert!(!env.search("catalogue card map room").is_empty());
}
