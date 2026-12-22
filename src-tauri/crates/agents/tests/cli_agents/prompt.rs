//! How a conversation becomes one prompt (`prompt_from_messages`).

use crate::support::messages;
use openchat_agents::{Prompt, prompt_from_messages};
use serde_json::json;

#[test]
fn prompt_from_messages_a_first_message_is_the_prompt_the_system_message_the_system_prompt() {
    let Prompt { system, prompt } = prompt_from_messages(&messages(json!([
        { "role": "system", "content": "You are a helpful assistant." },
        { "role": "user", "content": "Hello there" },
    ])));
    assert_eq!(system, "You are a helpful assistant.");
    assert_eq!(prompt, "Hello there");
}

#[test]
fn prompt_from_messages_earlier_turns_are_given_as_context_the_latest_message_as_the_request() {
    let Prompt { prompt, .. } = prompt_from_messages(&messages(json!([
        { "role": "system", "content": "S" },
        { "role": "user", "content": "What is Flyway?" },
        { "role": "assistant", "content": "A migration tool." },
        { "role": "system", "content": "Excerpts found: [1] ...", "volatile": true },
        { "role": "user", "content": "And Sqitch?" },
    ])));
    assert!(
        prompt.contains(
            "<conversation>\nUser: What is Flyway?\n\nAssistant: A migration tool.\n\n[Note from the app]\nExcerpts found: [1] ...\n</conversation>"
        ),
        "{prompt}"
    );
    assert!(prompt.ends_with("Latest message from the user:\n\nAnd Sqitch?"));
    assert!(!prompt.contains("volatile"));
}

#[test]
fn prompt_from_messages_a_reply_to_be_continued_follows_the_request_attachments_are_named_not_sent() {
    let Prompt { prompt, .. } = prompt_from_messages(&messages(json!([
        { "role": "user", "content": "Describe this", "images": ["data:image/png;base64,AAAA"], "files": [{ "name": "a.pdf" }] },
        { "role": "assistant", "content": "It shows a" },
    ])));
    assert!(
        prompt.starts_with("Describe this\n[1 image and 1 file attached in the app; attachments are not passed to command-line agents]")
    );
    assert!(prompt.ends_with("Your reply so far, to be continued from where it stops:\nIt shows a"));
    assert!(!prompt.contains("base64"));
}

#[test]
fn prompt_from_messages_several_leading_system_messages_join_nothing_from_the_user_is_still_a_prompt() {
    let Prompt { system, prompt } = prompt_from_messages(&messages(json!([
        { "role": "system", "content": "One" },
        { "role": "system", "content": "Two" },
        { "role": "assistant", "content": "Hello." },
    ])));
    assert_eq!(system, "One\n\nTwo");
    assert_eq!(prompt, "Assistant: Hello.");
}

#[test]
fn prompt_from_messages_a_volatile_system_message_stays_in_its_place_and_out_of_the_system_prompt() {
    let Prompt { system, prompt } = prompt_from_messages(&messages(json!([
        { "role": "system", "content": "Base system" },
        { "role": "system", "content": "Recalled excerpt", "volatile": true },
        { "role": "user", "content": "Question" },
    ])));
    assert_eq!(system, "Base system");
    assert!(prompt.contains("[Note from the app]\nRecalled excerpt"));
}
