//! Search: what is found for a question, and what is not. A passage has to be about the
//! question, not just share a word with it; what the prompt already carries is left out; a
//! conversation hit comes with the other half of its exchange.

use crate::support::{Env, reply, texts, user};
use openchat_memory::{Exclude, Hit, SearchOptions, Status};
use serde_json::json;
use std::fs;

#[test]
fn nothing_is_found_and_no_index_file_is_made_before_a_sync_runs() {
    let env = Env::new();
    assert_eq!(env.search("anything at all"), []);
    assert_eq!(env.status(), Status { conversations: 0, documents: 0, passages: 0, indexing: false });
    assert!(!env.root().join("index").join("memory.db").exists());
}

#[test]
fn a_reply_is_found_with_the_question_it_answered() {
    let env = Env::new();
    let file = env.database_tooling_chat();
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
fn sharing_a_common_word_with_the_question_is_not_enough() {
    let env = Env::new();
    env.database_tooling_chat();
    env.report_chat_and_descaler_chat();
    env.sync();
    // "report" is in the index, but the question is about something else
    assert_eq!(env.search("report on xylophone tuning frequencies"), []);
    assert!(!env.search("descaler for aluminium kettle").is_empty());
    assert_eq!(env.search("thanks, and how about that?"), []);
}

#[test]
fn a_question_about_two_things_finds_a_passage_on_each() {
    let env = Env::new();
    env.database_tooling_chat();
    env.report_chat_and_descaler_chat();
    env.sync();
    // Neither passage covers half of the question; each holds two of its distinctive words
    let hits = env.search("What did we decide about Flyway for migrations? And is the descaler safe for an aluminium kettle?");
    assert!(hits.iter().any(|h| h.text.contains("Flyway")), "{:?}", texts(&hits));
    assert!(hits.iter().any(|h| h.text.contains("descaler")));
}

#[test]
fn in_a_large_index_a_word_found_everywhere_does_not_make_a_passage_relevant() {
    let env = Env::new();
    env.database_tooling_chat();
    env.report_chat_and_descaler_chat();
    // Sixty conversations that all mention the same two words, one of them about the question
    env.sixty_sprint_review_chats();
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
fn a_kind_that_is_not_searched_does_not_count_towards_how_rare_a_word_is() {
    let env = Env::new();
    // More than sixty chat conversations mentioning "planning" and "review".
    // Add one document mentioning those words and search documents only: with chats
    // excluded from corpus stats, the document index is small and matches cleanly.
    env.sixty_sprint_review_chats();
    env.sync();
    let src = env.root().join("doc-only-check.md");
    fs::write(&src, "Quarterly planning review for the chrysalis observatory.").unwrap();
    let file = env.memory.add_document(&src).unwrap().file;
    let hits = env.search_with(json!({ "query": "planning review chrysalis", "conversations": false, "documents": true }));
    assert!(hits.iter().any(|h| h.file == file), "document hit should pass relevance gate when conversations are disabled");
    env.memory.remove_document(&file).unwrap();
}

#[test]
fn the_messages_the_prompt_already_carries_are_left_out() {
    let env = Env::new();
    env.report_chat_and_descaler_chat();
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
fn the_question_being_in_the_index_already_does_not_raise_the_bar_for_what_answers_it() {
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

#[test]
fn a_reply_in_several_passages_takes_the_place_of_its_own_question_only() {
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
