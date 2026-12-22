//! The syncing thread: scheduling, closing, a rebuild asked for during a sync, calls from
//! many threads, and how long a recall waits for the index to catch up.

use crate::support::{Env, eventually, reply, user};
use openchat_memory::SearchOptions;
use std::fs;
use std::time::{Duration, Instant};

#[test]
fn schedule_sync_returns_at_once_and_the_last_call_counts() {
    let env = Env::new();
    env.database_tooling_chat();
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
fn calls_from_many_threads_at_once_all_come_back() {
    let env = Env::new();
    env.report_chat_and_descaler_chat();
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
fn close_does_not_wait_for_a_scheduled_sync_and_the_index_comes_back_on_the_next_use() {
    let env = Env::new();
    env.database_tooling_chat();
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
