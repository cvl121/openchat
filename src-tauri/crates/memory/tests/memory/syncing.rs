//! The index follows the conversation files: what a sync reads, and how little of a file it
//! reads when the file has only grown.

use crate::support::{Env, reply, user};
use std::fs;
use std::io::Write;

#[test]
fn only_this_apps_conversations_are_read() {
    let env = Env::new();
    // Another folder under `chats/`, which a data folder may hold: never indexed
    let other = env.root().join("chats").join("Somebody");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("old.jsonl"), format!("{{}}\n{}\n", user("The vault passphrase is quetzalcoatl."))).unwrap();
    env.sync();
    assert_eq!(env.search("vault passphrase quetzalcoatl"), []);
    assert_eq!(env.status().conversations, 0);
}

#[test]
fn appended_messages_are_picked_up_without_re_reading_the_conversation() {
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
fn an_append_gives_a_conversation_indexed_while_empty_its_title() {
    let env = Env::new();
    let file = env.empty_chat();
    env.sync(); // indexed with empty messages and no title
    env.append(&file, &user("Where is the astrolabe blueprint stored?"));
    env.append(&file, &reply("The astrolabe blueprint is in locker nine."));
    let hits = env.recall("astrolabe blueprint locker nine");
    let hit = hits.iter().find(|h| h.file == file).expect("should recall the incrementally appended chat");
    assert!(hit.title.contains("astrolabe blueprint"), "expected title from first user message, got \"{}\"", hit.title);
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
fn recall_finds_a_reply_that_has_just_landed_without_a_sync_in_between() {
    let env = Env::new();
    let file = env.conversation(&[user("Where does the marmalade quokka live?"), reply("The marmalade quokka lives on Rottnest.")], "");
    assert!(env.recall("marmalade quokka home").iter().any(|h| h.file == file));
}
