//! What the shells of all clients share.
//!
//! A shell gives a client the operating system
//! (`docs/architecture/08-client-design.md` section 1): `parties-desktop`
//! is one, `parties-android` another. What is a rule and not a call into a
//! system is here, once: this crate knows no system, opens no window and
//! shows nothing by itself.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`facts`] | What a shell follows of the engine, and when that is a cue or a notification |
//! | [`follow()`] | The task that reads the engine for it |
//! | [`links`] | `parties://` links from outside: their check, and the wait until the join dialog can take one |
//! | [`file_names`] | The name a file of another member is saved under |
//! | `l10n` | The texts of the notifications |

pub mod facts;
pub mod file_names;
mod follow;
mod l10n;
pub mod links;

pub use follow::follow;
