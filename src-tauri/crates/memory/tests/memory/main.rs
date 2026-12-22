//! Recall through its public API (`Memory`), on real files: every test makes a data folder of
//! its own (`support::Env`), writes conversation files and documents into it the way the app
//! does, and looks at what a sync indexes and a search finds. Nothing here needs the network.
//!
//! One file per subject. The pure functions underneath (splitting text into words, chunking,
//! reading a conversation file) are tested in the modules that hold them.

mod support;

// What a search finds
mod scripts;
mod search;

// How the index follows the files
mod changed_files;
mod documents;
mod index_file;
mod syncing;
mod worker;

// What the page receives
mod page_json;
