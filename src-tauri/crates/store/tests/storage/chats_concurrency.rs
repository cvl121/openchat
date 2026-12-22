//! Operations on conversations from several threads at once: each lands whole, a list never
//! sees half of one, and a quit waits for what is under way. Where a test has to catch an
//! operation in the middle, it holds it there with a trash that does not let go
//! (`support::with_a_slow_trash`).

use crate::support::{fresh, user, with_a_slow_trash};
use openchat_store::Store;
use serde_json::Value;
use std::fs;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn a_list_taken_while_an_append_is_in_flight_does_not_double_count_it() {
    let (_dir, store) = fresh();
    let store = Arc::new(store);
    let chat = store.create_chat("Racer", Some("User")).unwrap();
    store.list_chats("Racer").unwrap(); // prime the cache
    for round in 1..=40u64 {
        let appending = {
            let (store, file) = (store.clone(), chat.file.clone());
            thread::spawn(move || store.append_message("Racer", &file, &user("one")).unwrap())
        };
        // The list sees the append whole or not at all, never the file without the cache
        let mid = store.list_chats("Racer").unwrap()[0].message_count;
        assert!(mid == round - 1 || mid == round, "{mid} in round {round}");
        appending.join().unwrap();
        assert_eq!(store.list_chats("Racer").unwrap()[0].message_count, round);
    }
    assert_eq!(store.load_chat("Racer", &chat.file).unwrap().messages.len(), 40);
}

#[test]
fn appends_from_many_threads_each_land_whole() {
    let (_dir, store) = fresh();
    let store = Arc::new(store);
    let chat = store.create_chat("Crowd", Some("User")).unwrap();
    store.list_chats("Crowd").unwrap();
    let writers: Vec<_> = (0..8)
        .map(|writer| {
            let (store, file) = (store.clone(), chat.file.clone());
            thread::spawn(move || {
                for n in 0..25 {
                    store.append_message("Crowd", &file, &user(&format!("{writer}:{n} {}", "x".repeat(2000)))).unwrap();
                }
            })
        })
        .collect();
    for writer in writers {
        writer.join().unwrap();
    }
    let loaded = store.load_chat("Crowd", &chat.file).unwrap();
    assert_eq!((loaded.messages.len(), loaded.bad_lines), (200, 0));
    assert_eq!(store.list_chats("Crowd").unwrap()[0].message_count, 200);
    assert!(!store.has_pending_chat_writes());
}

#[test]
fn a_quit_waits_for_an_operation_under_way_and_never_longer_than_its_bound() {
    let dir = tempfile::tempdir().unwrap();
    let (data, in_the_trash, release) = with_a_slow_trash(dir.path());
    let store = Arc::new(Store::new(data, None).unwrap());
    let chat = store.create_chat("Flusher", Some("User")).unwrap();
    let full = dir.path().join("chats").join("Flusher").join(&chat.file);
    let messages: Vec<Value> = (0..200).map(|i| user(&format!("message {i}"))).collect();
    // A call returns when its write is on disk: nothing is left to wait for
    store.rewrite_chat("Flusher", &chat.file, &chat.metadata, &messages).unwrap();
    assert!(!store.has_pending_chat_writes());
    assert_eq!(fs::read_to_string(&full).unwrap().trim().split('\n').count(), 201);
    // Nothing under way: returns at once, and a zero bound never hangs
    assert!(store.flush_chat_writes(Duration::ZERO));

    // An operation another thread is in the middle of (here: a delete whose
    // file is on its way to the trash) is what quitting waits for
    let deleting = {
        let (store, file) = (store.clone(), chat.file.clone());
        thread::spawn(move || store.delete_chat("Flusher", &file))
    };
    in_the_trash.recv().unwrap();
    assert!(store.has_pending_chat_writes());
    let started = Instant::now();
    assert!(!store.flush_chat_writes(Duration::ZERO));
    assert!(!store.flush_chat_writes(Duration::from_millis(50)));
    assert!(started.elapsed() < Duration::from_secs(5)); // never longer than its bound
    assert!(full.exists());
    release.send(()).unwrap();
    assert!(store.flush_chat_writes(Duration::from_secs(5)));
    assert!(!store.has_pending_chat_writes());
    assert!(!full.exists()); // done by the time the flush returns
    assert!(deleting.join().unwrap().unwrap());
}

#[test]
fn a_conversation_on_its_way_to_the_trash_is_not_listed_and_takes_no_writes() {
    let dir = tempfile::tempdir().unwrap();
    let (data, in_the_trash, release) = with_a_slow_trash(dir.path());
    let store = Arc::new(Store::new(data, None).unwrap());
    let chat = store.create_chat("Going", Some("User")).unwrap();
    let other = store.create_chat("Going", Some("User")).unwrap();
    let full = dir.path().join("chats").join("Going").join(&chat.file);
    let before = fs::read_to_string(&full).unwrap();
    let deleting = {
        let (store, file) = (store.clone(), chat.file.clone());
        thread::spawn(move || store.delete_chat("Going", &file))
    };
    in_the_trash.recv().unwrap();
    // Other conversations are not held up by the trash
    store.append_message("Going", &other.file, &user("meanwhile")).unwrap();
    assert!(store.append_message("Going", &chat.file, &user("late")).unwrap());
    assert!(store.rewrite_chat("Going", &chat.file, &chat.metadata, &[user("late")]).unwrap());
    assert_eq!(fs::read_to_string(&full).unwrap(), before);
    let listed = store.list_chats("Going").unwrap();
    assert_eq!(listed.iter().map(|chat| chat.file.as_str()).collect::<Vec<_>>(), [other.file.as_str()]);
    assert_eq!(listed[0].message_count, 1);
    release.send(()).unwrap();
    assert!(deleting.join().unwrap().unwrap());
    assert!(!full.exists());
}
