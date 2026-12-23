//! The Parties client for Android (`docs/architecture/20-android-client.md`).
//!
//! The library an activity loads. The activity is a few lines of Java in
//! `host/`; from `android_main` on everything is here:
//!
//! | Module | What it holds |
//! |---|---|
//! | `activity` | `android_main`, the start and the end, on Android alone |
//! | [`client`] | The engine, the client database and the window's feed put together |
//! | [`logging`] | What goes to the log of the system |
//!
//! It shows the window of the desktop until the phone layout is there. The
//! microphone, the camera, the screen and the clipboard of the phone are not
//! connected yet.

#[cfg(target_os = "android")]
mod activity;
pub mod client;
pub mod logging;
