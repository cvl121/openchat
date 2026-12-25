//! The two safety rules of recall, whose results are sent to the provider: nothing is used
//! from a file that has changed since it was indexed, and a deleted conversation is out of the
//! index at once. (A removed document: `documents.rs`.)

use crate::support::{Env, reply, user};
use std::fs;

#[test]
fn an_edit_replaces_what_was_indexed_and_a_deleted_conversation_is_gone_at_once() {
    let env = Env::new();
    let file = env.conversation(&[user("The launch codename is Marzipan."), reply("Understood, Marzipan.")], "");
    env.sync();
    assert!(!env.search("launch codename Marzipan").is_empty());
    env.rewrite(&file, &env.metadata(&file), &[user("The launch codename is Nougat."), reply("Understood, Nougat.")]);
    env.sync();
    assert_eq!(env.search("launch codename Marzipan").into_iter().filter(|h| h.text.contains("Marzipan")).count(), 0);
    assert!(env.search("launch codename Nougat").iter().any(|h| h.file == file));

    env.delete_chat(&file);
    env.memory.forget_chat(&file).unwrap(); // what the app does when it deletes a conversation
    assert!(!env.search("launch codename Nougat").iter().any(|h| h.file == file));
}

#[test]
fn a_message_that_was_just_edited_or_deleted_is_not_found_caught_up_or_not() {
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
fn a_conversation_removed_behind_the_apps_back_is_not_recalled() {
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
fn editing_an_earlier_message_and_then_appending_still_purges_the_old_text() {
    let env = Env::new();
    let padding = "A long assistant reply exceeding sixty-four bytes so trailing bytes stay completely identical across edits.";
    let file = env.conversation(&[user("The vault PIN is 4471."), reply(padding)], "");
    env.sync();
    assert!(!env.search("vault PIN 4471").is_empty());

    // Same-length edit of message 0, followed immediately by an append before the next sync
    env.rewrite(&file, &env.metadata(&file), &[user("The vault PIN is XXXX."), reply(padding)]);
    // Even before sync catches up, same-size / grown file with altered prefix must not return stale hits
    assert_eq!(env.search("vault PIN 4471").into_iter().filter(|h| h.file == file).count(), 0);
    env.append(&file, &user("Another follow-up question."));
    assert_eq!(env.search("vault PIN 4471").into_iter().filter(|h| h.file == file).count(), 0);

    // After sync, the old text must be completely gone from the index and the new text searchable
    env.sync();
    assert_eq!(env.search("vault PIN 4471").into_iter().filter(|h| h.text.contains("4471")).count(), 0);
    assert!(env.search("4471").is_empty());
    assert!(env.search("vault PIN XXXX").iter().any(|h| h.file == file && h.text.contains("XXXX")));
}
