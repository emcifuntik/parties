//! The Parties client for Android (`docs/architecture/20-android-client.md`).
//!
//! The library an activity loads. The activity is a few lines of Java in
//! `host/`; from `android_main` on everything is here:
//!
//! | Module | What it holds |
//! |---|---|
//! | `activity` | `android_main`, the start and the end, on Android alone |
//! | [`call`] | The voice room the user is in, and what the notification says of it |
//! | `call_audio` | The bridge to `CallAudio.java`: the devices, the mode and the interruptions of a call, the permission for the microphone; on Android alone |
//! | [`call_devices`] | The devices of a call as Java tells them |
//! | `call_notification` | The bridge to the notification of a call and its service, `CallService.java`; on Android alone |
//! | [`call_state`] | What interrupts a call, as Java tells it |
//! | [`call_watch`] | The task that follows the room, tells the notification, and carries out its buttons |
//! | [`client`] | The engine, the client database and the window's feed put together |
//! | `java` | The way to the library's own Java, on Android alone |
//! | `l10n` | The texts of the notification |
//! | [`logging`] | What goes to the log of the system |
//! | [`orders`] | What Java tells the client: the buttons, and that the activity ends |
//!
//! It shows the window of the desktop until the phone layout is there. The
//! camera, the screen and the clipboard of the phone are not connected yet.

#[cfg(target_os = "android")]
mod activity;
pub mod call;
#[cfg(target_os = "android")]
mod call_audio;
pub mod call_devices;
#[cfg(target_os = "android")]
mod call_notification;
pub mod call_state;
pub mod call_watch;
pub mod client;
#[cfg(target_os = "android")]
mod java;
mod l10n;
pub mod logging;
pub mod orders;
