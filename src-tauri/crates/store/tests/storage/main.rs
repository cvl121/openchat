//! The store through its public interface: a `Store` over a data folder of its own for every
//! test, real files, no stand-in for the file system. What is asserted is what the app and the
//! page rely on: the values the calls return, the JSON those serialize to, and the bytes that
//! end up on disk.
//!
//! One file for each subject:
//! - `settings`: defaults, loading over the defaults, repairs, the layout of the file.
//! - `api_keys`: the keys in the settings file, with and without a key store.
//! - `cli_agents`: the command-line agent switches, which the page cannot change.
//! - `chats`: create, list, load, append, rewrite, delete, and files that are damaged.
//! - `chats_concurrency`: operations from several threads, and what a quit waits for.
//! - `chat_search`: searching the messages.
//! - `chat_import_export`: a conversation file coming in and going out.
//! - `presets`, `uploads`: those two folders.
//! - `data_folder_import`: taking in another data folder.
//! - `leftovers`: folders in a data folder that are not this app's stay untouched.
//! - `path_safety`: names that try to lead out of their folder.
//! - `full_disk`: a write that runs out of room.
//!
//! `support` holds what they share. Private helpers and exact file formats are tested next to
//! the code, in `src/`.
//!
//! The tests assert English messages, so none of them may change the locale: it is one value
//! for the whole process (`openchat_core::i18n`).

mod api_keys;
mod chat_import_export;
mod chat_search;
mod chats;
mod chats_concurrency;
mod cli_agents;
mod data_folder_import;
mod full_disk;
mod leftovers;
mod path_safety;
mod presets;
mod settings;
mod support;
mod uploads;
