//! The Parties client for Android (`docs/architecture/20-android-client.md`).
//!
//! The library an activity loads. The activity is a few lines of Java in
//! `host/`; from `android_main` on everything is here and in `parties-phone`,
//! which has what is no matter of Android: the client put together, and what
//! follows it for the phone.
//!
//! | Module | What it holds |
//! |---|---|
//! | `activity` | `android_main`, the start and the end, on Android alone |
//! | `call_audio` | The bridge to `CallAudio.java`: the devices, the mode and the interruptions of a call, the permission for the microphone; on Android alone |
//! | [`call_devices`] | The devices of a call as Java tells them |
//! | `call_notification` | The bridge to the notification of a call and its service, `CallService.java`; on Android alone |
//! | [`call_state`] | What interrupts a call, as Java tells it |
//! | [`choices`] | A question the system puts on the screen, and who waits for its answer |
//! | [`copies`] | The copies of the files the user chose |
//! | [`downloads`] | The place of a file that is saved |
//! | `drawn_buffers` | The pictures of the decoders of the phone in the window, without a copy; on Android alone |
//! | [`file_names`] | The names files get on the phone |
//! | [`files`] | What the window asks of the files of the phone |
//! | `java` | The way to the library's own Java, on Android alone |
//! | [`java_numbers`] | The numbers the library and its own Java agree on |
//! | [`keys`] | Ctrl and a letter of a connected keyboard, on their way into the window |
//! | `l10n` | What is said of files |
//! | [`logging`] | What goes to the log of the system |
//! | `phone_clipboard` | The bridge to `Clipboard.java`; on Android alone |
//! | `phone_files` | The bridge to `Files.java`; on Android alone |
//! | `phone_notices` | The bridge to `Notices.java`; on Android alone |
//! | `phone_screen` | The bridge to the window of the activity: the bars of the system, the light of the screen, and who may take its picture; on Android alone |
//! | `phone_zone` | The bridge to `Zone.java`; on Android alone |
//! | [`phone_video`] | What the engine decodes a watched stream with |
//! | `video_codecs` | The bridge to `VideoDecoders.java`; on Android alone |
//! | [`video_decoders`] | The video decoders of the phone as Java tells them |
//!
//! The camera and the screen as a source are not connected yet.

#[cfg(target_os = "android")]
mod activity;
#[cfg(target_os = "android")]
mod call_audio;
pub mod call_devices;
#[cfg(target_os = "android")]
mod call_notification;
pub mod call_state;
pub mod choices;
pub mod copies;
pub mod downloads;
#[cfg(target_os = "android")]
mod drawn_buffers;
pub mod file_names;
pub mod files;
#[cfg(target_os = "android")]
mod java;
pub mod java_numbers;
pub mod keys;
mod l10n;
pub mod logging;
#[cfg(target_os = "android")]
mod phone_clipboard;
#[cfg(target_os = "android")]
mod phone_files;
#[cfg(target_os = "android")]
mod phone_notices;
#[cfg(target_os = "android")]
mod phone_screen;
pub mod phone_video;
#[cfg(target_os = "android")]
mod phone_zone;
#[cfg(target_os = "android")]
mod video_codecs;
pub mod video_decoders;
