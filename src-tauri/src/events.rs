//! The events: what the Rust side tells the page without being asked. Each is a name and a
//! payload, sent with Tauri's `emit` and received on the page through `window.tavern.on(name,
//! callback)` (`src/renderer/js/bridge.js`, which holds the same list of names and refuses any
//! other). `tests/commands.test.js` checks that the two lists agree.
//!
//! The names are constants here so that each has one spelling on this side. The table of who
//! emits which is in [`crate::commands`]; the payload of each is on its constant below, as the
//! JSON the page's callback is handed.
//!
//! To add an event: add the constant here and its row to the table in `commands/mod.rs`, emit
//! it (`app.emit(events::NAME, payload)`), and add the name to `EVENTS` in `bridge.js`.

/// A piece of a reply's text, as it arrives: `{ requestId, text }`. Pieces are gathered for a
/// few milliseconds before they are sent (`commands/llm.rs`).
pub const LLM_CHUNK: &str = "llm:chunk";

/// A piece of a reply's reasoning (what a model shows of its thinking): `{ requestId, text }`.
pub const LLM_REASONING: &str = "llm:reasoning";

/// An image a model answered with, as a `data:` URL: `{ requestId, dataURL }`.
pub const LLM_IMAGE: &str = "llm:image";

/// A streamed reply has ended well: `{ requestId, text, finishReason, usage }`, with the whole
/// text, and `null` for what the provider did not say. Nothing follows it for that request.
pub const LLM_DONE: &str = "llm:done";

/// A streamed reply has ended without a result: `{ requestId, error, aborted }`. `aborted` is
/// true when it was stopped on purpose, which the page does not show as a failure. Nothing
/// follows it for that request.
pub const LLM_ERROR: &str = "llm:error";

/// The menu's New Chat was chosen. No payload, like every `menu:` event.
pub const MENU_NEW_CHAT: &str = "menu:newChat";

/// The menu's Settings… was chosen.
pub const MENU_SETTINGS: &str = "menu:settings";

/// The menu's Search was chosen.
pub const MENU_SEARCH: &str = "menu:search";

/// The menu's Chat History was chosen.
pub const MENU_HISTORY: &str = "menu:history";

/// The menu's Regenerate Last Response was chosen.
pub const MENU_REGENERATE: &str = "menu:regenerate";

/// The daily check found a newer release: `{ version, url }`, the release's version and the
/// address of its page.
pub const UPDATES_AVAILABLE: &str = "updates:available";

/// How much of an update has been downloaded: a whole number from 0 to 100, sent when it
/// changes.
pub const UPDATES_PROGRESS: &str = "updates:progress";

/// The window is about to close, or the app to quit: the page writes what it has pending and
/// answers with the command `app_ready_to_close`. No payload. The whole exchange is described
/// in `window.rs`.
pub const APP_BEFORE_CLOSE: &str = "app:beforeClose";
