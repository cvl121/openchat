//! The two switches that guard the command-line agents, and the question the user is asked
//! before one goes on.
//!
//! Both are off until the user turns them on:
//!
//! - `enabled`: whether the app may ask a program for a reply. Off, [`send_message`] refuses
//!   before it has looked for a program. (Settings shows each program's version in either
//!   position: `status` starts a program it finds with `--version` and nothing else.)
//! - `data_access`: whether a program is told where the app's documents, conversations and
//!   attachments are and, for Claude Code, given tools to read them. The module `data_access`
//!   says exactly what each program gets. It has no meaning while `enabled` is off.
//!
//! The switches belong to the Rust side. They are stored in the settings (`settings.cliAgents`),
//! and the settings store changes them only when asked through [`Switches::set`]; what the page
//! sends when it saves the settings does not touch them. The one caller of `set` is
//! [`configure`], which asks the user first, in a native dialog the page cannot answer.
//!
//! [`send_message`]: crate::CliAgents::send_message
//! [`configure`]: crate::CliAgents::configure

use serde::{Deserialize, Serialize};

/// The two switches (`settings.cliAgents`): whether the app may start
/// command-line agents at all, and whether they may read the app's data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchState {
    /// The app may ask command-line agents for replies.
    pub enabled: bool,
    /// A started program may read the documents, the conversations and their attachments
    /// (`dataAccess` in the settings and for the page).
    pub data_access: bool,
}

/// Where the switches are kept. The app implements this over the settings
/// store, which is the only place they change (a save from the page does not
/// touch them).
pub trait Switches: Send + Sync {
    /// The switches as they are stored now.
    fn state(&self) -> SwitchState;
    /// Store the switches and return them as they now are.
    fn set(&self, next: SwitchState) -> openchat_core::Result<SwitchState>;
}

/// What the user is asked before a switch goes on. The app shows the question in a dialog of
/// its own ([`configure`](crate::CliAgents::configure) is handed the function that does).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Question {
    /// May the app start command-line agents?
    #[serde(rename = "enable")]
    Enable,
    /// May they read the documents and conversations?
    #[serde(rename = "dataAccess")]
    DataAccess,
}
