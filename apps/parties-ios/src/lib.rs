//! The client for iOS: what `parties-phone` asks of a phone, answered by
//! UIKit and Foundation (`docs/architecture/18-ios-client.md` section 2).
//!
//! | Module | What it holds |
//! |---|---|
//! | [`attention`] | Who looks at the window, from what the system says of the application |
//! | [`call_rule`] | Whether iOS is told of the voice room as of a call |
//! | [`cover`] | When a secret in the window is covered, and in which colour |
//! | [`data`] | The directory of the client's data |
//! | [`files`] | The files of the phone, for the feed of the window |
//! | [`hosting`] | What the window tells the client |
//! | [`l10n`] | What this client alone says in its window |
//! | [`notices`] | The notifications of a party as iOS is asked for them |
//! | [`paste`] | A text of the clipboard as the system hands it over |
//! | [`permission`] | When the user is asked whether the client may show them |
//! | [`photos`] | What becomes of a photo before it is sent |
//! | [`question`] | How the sheets of a question end in one answer |
//! | [`temporary`] | The files that are only there to be sent |
//! | [`voice_call`] | The voice room as a call of iOS: what it is asked, told and answered |
//! | `ios` | The application itself, and everything that calls the system |
//!
//! All but the last are rules, which are built and tested on every system. `ios`
//! is built for iOS alone, and is the only place with `unsafe`.

pub mod attention;
pub mod call_rule;
pub mod cover;
pub mod data;
pub mod files;
pub mod hosting;
#[cfg(target_os = "ios")]
pub mod ios;
pub mod l10n;
pub mod notices;
pub mod paste;
pub mod permission;
pub mod photos;
pub mod question;
pub mod temporary;
pub mod voice_call;
