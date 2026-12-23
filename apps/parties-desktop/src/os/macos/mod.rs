//! The services of the client on macOS.
//!
//! | Module | What it is |
//! |---|---|
//! | [`app`] | The application among the others: in front, closed by hand or told to quit, brought back by the Dock; the screens; the languages |
//! | [`disk_image`] | A disk image that is open for a moment: how an update arrives |
//! | [`installer`] | The new client of an update, put in the place of this one |
//! | [`keys`] | The keys that are down, for the global shortcuts |
//! | [`launch_agent`] | The start at sign-in: a launch agent of the user |
//! | [`notifications`] | The notifications of the system |
//! | [`native`] | The few calls that have no safe wrapper |
//! | [`relaunch`] | The start of the new client once this one has ended |
//! | [`stream_window`] | The window of a popped-out stream, kept in the proportions of its picture |
//! | [`tools`] | Running a program of the system, with an end to the waiting |
//!
//! Some of it is the system's to give to a **bundle** (`Parties.app`) only:
//! notifications, the links of `parties://` and the microphone all go by
//! the identifier and the `Info.plist` of one. A client that runs as a bare
//! executable, as a build does, has none of them and says so
//! ([`app::is_bundled`]).

pub mod app;
pub mod disk_image;
pub mod installer;
pub mod keys;
pub mod launch_agent;
pub mod native;
pub mod notifications;
pub mod relaunch;
pub mod stream_window;
pub mod tools;
