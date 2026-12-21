//! What every part of OpenChat's Rust side shares: the tables of
//! `src/shared/*.js` (locales, providers, command-line agents), the small
//! helpers those modules have a Rust twin of (file names, text, versions),
//! the data folder, and the injected pieces (HTTP, the OS trash, the key
//! store) that keep the other crates free of Tauri and testable alone.

pub mod data_folder;
pub mod dataurl;
pub mod document_types;
pub mod error;
pub mod filenames;
pub mod http;
pub mod i18n;
pub mod js;
pub mod reply;
pub mod secrets;
pub mod shared;
pub mod text;
pub mod updates;
pub mod version;
pub mod zip;

pub use data_folder::DataFolder;
pub use error::{Error, Result};
pub use i18n::t;
pub use reply::ReplyCallbacks;
pub use shared::names::*;

/// How a request is stopped: the caller keeps a clone and cancels it.
pub use tokio_util::sync::CancellationToken;
