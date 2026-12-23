//! The Parties client for Android (`docs/architecture/20-android-client.md`).
//!
//! The library an activity loads. The activity is a few lines of Java in
//! `host/`; from `android_main` on everything is here:
//!
//! | Module | What it holds |
//! |---|---|
//! | `activity` | `android_main`, the start and the end, on Android alone |
//! | `call_audio` | The bridge to `CallAudio.java`: the devices and the mode of a call, the permission for the microphone; on Android alone |
//! | [`call_devices`] | The devices of a call as Java tells them |
//! | [`client`] | The engine, the client database and the window's feed put together |
//! | [`logging`] | What goes to the log of the system |
//!
//! It shows the window of the desktop until the phone layout is there. The
//! camera, the screen and the clipboard of the phone are not connected yet.

#[cfg(target_os = "android")]
mod activity;
#[cfg(target_os = "android")]
mod call_audio;
pub mod call_devices;
pub mod client;
pub mod logging;
