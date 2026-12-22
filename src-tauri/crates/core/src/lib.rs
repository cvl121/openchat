//! What every crate of OpenChat's Rust side shares. Nothing in it knows of Tauri: the pieces that
//! need the operating system (HTTP, the trash, the key store) are traits and closures the app
//! hands in, which keeps this crate and the ones built on it testable alone.
//!
//! # The modules
//!
//! The data folder and what is in it:
//! - [`data_folder`]: where the data folder is, the folders inside it, a child path that cannot
//!   leave its folder, the atomic write, the delete that goes to the trash.
//! - [`filenames`]: names that are safe to give a file on every system, and a name's extension.
//! - [`document_types`]: which files the document library takes in.
//! - [`image_types`]: the image formats the app stores and sends, with their MIME types.
//! - [`data_url`]: splitting a base64 `data:` URL, the form attachments and images travel in.
//! - [`zip`]: reading the images out of an archive a provider answered with.
//!
//! What both sides of the app agree on (the page is JavaScript, see below):
//! - [`shared`]: the tables of `src/shared/*.js` (providers, NovelAI options, command-line
//!   agents, the locales) and the names in them, read out when the crate is built.
//! - [`i18n`]: the user-facing strings in the current locale ([`t!`]).
//! - [`text`]: cutting a text by character, and the fold a search compares with.
//! - `version` (private): the order of version numbers, for the update check.
//! - [`js_compat`]: JavaScript's reading of white space, truth and JSON, for values the page
//!   sends and files that JavaScript wrote.
//!
//! What the app hands in, and what a reply hands back:
//! - [`http`]: [`http::Fetch`], the one way a request leaves the Rust side.
//! - [`secrets`]: [`secrets::SecretBox`], encryption of the stored API keys.
//! - [`reply`]: [`ReplyCallbacks`], how a reply reaches whoever asked for it.
//!
//! The rest:
//! - [`error`]: [`Error`], a failure as the message the user is shown.
//! - [`sync`]: taking a lock that a panic elsewhere has poisoned.
//! - [`updates`]: asking GitHub whether there is a newer release.
//!
//! # Building this crate needs Node
//!
//! `build.rs` runs `shared-tables.mjs` with Node (22 or later) to read the tables out of
//! `src/shared/*.js`, the modules the page imports. So each table has one home, and a change to
//! it reaches both sides with the next build. [`shared`] says how to add one.
//!
//! # Modules that have a JavaScript twin
//!
//! Three modules implement a rule that the page implements too, in a file of `src/shared/`. A
//! change to one side belongs in the other as well, together with its test:
//!
//! | here      | the page's              | the page's tests        |
//! |-----------|-------------------------|-------------------------|
//! | [`text`]  | `src/shared/text.js`    | `tests/i18n.test.js`    |
//! | `version` | `src/shared/version.js` | `tests/version.test.js` |
//! | [`i18n`]  | `src/shared/i18n.js`    | `tests/i18n.test.js`    |
//!
//! # Test support
//!
//! What another crate's tests need from this one (a stand-in for the network, an archive to
//! read) is in a submodule called `testing` of the module it belongs to: [`http::testing`],
//! [`zip::testing`]. It is compiled into the crate, because an item behind `#[cfg(test)]` is not
//! visible to another crate's tests; nothing outside a test calls it.

pub mod data_folder;
pub mod data_url;
pub mod document_types;
pub mod error;
pub mod filenames;
pub mod http;
pub mod i18n;
pub mod image_types;
pub mod js_compat;
pub mod reply;
pub mod secrets;
pub mod shared;
pub mod sync;
pub mod text;
pub mod updates;
mod version;
pub mod zip;

pub use data_folder::DataFolder;
pub use error::{Error, Result};
pub use reply::ReplyCallbacks;

// `t("key")`, the plain lookup. The macro `t!("key", name = value)` is exported at the crate's
// root too (`#[macro_export]` in i18n.rs puts it there). A function and a macro have separate
// namespaces, so `use openchat_core::t;` brings in both, and a caller writes `t("menu.file")` or
// `t!("errors.updateCheckFailed", status = 403)` as the string needs.
pub use i18n::t;

// The names `build.rs` writes as constants (they are in no source file: the values come from
// `src/shared/appInfo.js` and `src/shared/assistant.js`, through `shared-tables.mjs`):
//   APP_NAME        the product name
//   ASSISTANT_NAME  the built-in assistant's name, and the folder of its conversations
//   GITHUB_REPO     `owner/name` of the repository releases are published from
pub use shared::names::{APP_NAME, ASSISTANT_NAME, GITHUB_REPO};

/// How a request is stopped: the caller keeps a clone and cancels it.
pub use tokio_util::sync::CancellationToken;
