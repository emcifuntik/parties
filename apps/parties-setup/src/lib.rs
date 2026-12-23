//! The Windows installer of the Parties client.
//!
//! One executable that carries the files of a release inside itself
//! ([`parties_update::bundle`]) and puts them into
//! `%LOCALAPPDATA%\Programs\Parties`: for the current user, without
//! elevation. Built without a package it is the program that removes the
//! client; it is installed next to it as `uninstall.exe`.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`args`] | The command line |
//! | [`run`] | What a start does: the questions, the exit code |
//! | [`install`] | Installing and updating, so that an interruption leaves a client that works |
//! | [`uninstall`] | Removing what was installed, and only that |
//! | [`version`] | Which version may be installed over which |
//! | [`texts`] | What the dialogs say |
//! | [`system`] | What the two reach of the system, as traits |
//! | `windows` | The implementation of those on Windows |
//!
//! # It asks, and it waits
//!
//! The files of a client that runs cannot be replaced. The installer asks
//! it to close, over the pipe a second start of the client uses, and waits
//! until Windows says that the executable is free. It never ends a
//! process: a client whose user is in a call answers so and stays, and the
//! installer says that and changes nothing.

pub mod args;
pub mod install;
pub mod run;
pub mod system;
#[cfg(test)]
mod testing;
pub mod texts;
pub mod uninstall;
pub mod version;
#[cfg(windows)]
pub mod windows;
