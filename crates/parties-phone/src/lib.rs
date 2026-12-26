//! What the clients for phones share
//! (`docs/architecture/18-ios-client.md` section 2).
//!
//! It puts the engine, the client database and the window's feed together, and
//! follows them for what a phone shows outside of the window. It knows no
//! system and opens no window: the application hands in what is its own, as
//! traits ([`client::Displays`], [`client::Services`]) and as numbers
//! ([`client::Application`]). `parties-android` is such an application.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`call`] | The voice room the user is in, and what the notification says of it |
//! | [`call_watch`] | The task that follows the room, tells the notification, and carries out its buttons |
//! | [`choices`] | A question the system puts on the screen, and who waits for its answer |
//! | [`client`] | The engine, the client database and the window's feed put together |
//! | [`clipboard`] | The texts of the phone's clipboard |
//! | [`downloads`] | The place of a file that is saved |
//! | [`file_names`] | The names files get on the phone |
//! | [`files`] | Who answers what the window asks of files, and the words about them |
//! | `l10n` | The texts of the notifications, and what is said of files |
//! | [`links`] | `parties://` links on their way into the window |
//! | [`notices`] | The notifications of what happens in a party |
//! | [`orders`] | What the application tells the client: the buttons, who looks at the window, and that it ends |
//! | [`screen`] | What the screen of the phone does for a watched stream |
//! | [`secrets`] | Keeps pictures of a secret from being taken |
//! | [`zone`] | The time zone of the phone, for the dates in the window |

pub mod call;
pub mod call_watch;
pub mod choices;
pub mod client;
pub mod clipboard;
pub mod downloads;
pub mod file_names;
pub mod files;
mod l10n;
pub mod links;
pub mod notices;
pub mod orders;
pub mod screen;
pub mod secrets;
pub mod zone;
