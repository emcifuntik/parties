//! Views and view models of the Parties client, built with the lurq toolkit.
//!
//! This crate draws; it does not decide. The split:
//!
//! - [`model`]: what the main window shows, as plain data ([`ShellState`]).
//! - [`commands`]: what the user can ask for ([`Command`]).
//! - [`view_model`]: [`ShellModel`], the state as reactive signals. Views read
//!   it; the owner of the state writes it with `apply`; controls call
//!   `dispatch`.
//! - [`components`]: the views, rooted at [`Shell`] in a window of the
//!   desktop and at [`PhoneShell`] on a phone.
//! - [`l10n`]: every text the window shows, from Fluent files.
//! - [`theme`]: lights, colour tokens and typography roles.
//! - [`fixtures`]: the design's chat window as data, and an in-memory
//!   stand-in for the client core.
//! - [`live`] (feature `live`): the client core behind the window. It turns
//!   the state of a `parties_core::Engine` into a [`ShellState`] and the
//!   user's commands into requests.
//! - [`window`] (feature `window`): the frameless window the shell runs in.
//!
//! ```no_run
//! use parties_ui::{ShellModel, fixtures};
//!
//! let model = ShellModel::new(fixtures::glass_shell(&fixtures::Pictures::none()));
//! # #[cfg(feature = "window")]
//! parties_ui::window::run(model);
//! ```

/// Whether the client runs on a Mac, where some things have another name
/// (the menu bar for the tray, Option for Alt) and another place.
pub const ON_A_MAC: bool = cfg!(target_os = "macos");

pub mod commands;
pub mod components;
pub mod fixtures;
pub mod l10n;
#[cfg(feature = "live")]
pub mod live;
#[cfg(feature = "mcp")]
pub mod mcp;
pub mod model;
pub mod theme;
pub mod view_model;
#[cfg(feature = "window")]
pub mod window;

pub(crate) use l10n::msg;

pub use commands::Command;
pub use components::phone::PhoneShell;
pub use components::pop_out::PopOut;
pub use components::shell::Shell;
pub use model::ShellState;
pub use view_model::ShellModel;
