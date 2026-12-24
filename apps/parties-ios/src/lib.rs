//! The client for iOS: what `parties-phone` asks of a phone, answered by
//! UIKit and Foundation (`docs/architecture/18-ios-client.md` section 2).
//!
//! | Module | What it holds |
//! |---|---|
//! | [`attention`] | Who looks at the window, from what the system says of the application |
//! | [`cover`] | When a secret in the window is covered, and in which colour |
//! | [`data`] | The directory of the client's data |
//! | [`hosting`] | What the window tells the client |
//! | [`l10n`] | What this client alone says in its window |
//! | [`paste`] | A text of the clipboard as the system hands it over |
//! | `ios` | The application itself, and everything that calls the system |
//!
//! All but the last are rules, which are built and tested on every system. `ios`
//! is built for iOS alone, and is the only place with `unsafe`.

pub mod attention;
pub mod cover;
pub mod data;
pub mod hosting;
#[cfg(target_os = "ios")]
pub mod ios;
pub mod l10n;
pub mod paste;
