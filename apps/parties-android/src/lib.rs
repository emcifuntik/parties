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
//! | [`choices`] | A question the system puts on the screen, and who waits for its answer |
//! | [`client`] | The engine, the client database and the window's feed put together |
//! | [`clipboard`] | The texts of the phone's clipboard |
//! | [`copies`] | The copies of the files the user chose |
//! | [`downloads`] | The place of a file that is saved |
//! | [`file_names`] | The names files get on the phone |
//! | [`files`] | What the window asks of the files of the phone |
//! | `java` | The way to the library's own Java, on Android alone |
//! | [`keys`] | Ctrl and a letter of a connected keyboard, on their way into the window |
//! | `l10n` | The texts of the notification |
//! | [`links`] | `parties://` links on their way into the window |
//! | [`logging`] | What goes to the log of the system |
//! | [`notices`] | The notifications of what happens in a party |
//! | [`orders`] | What Java tells the client: the buttons, who looks at the window, and that the activity ends |
//! | `phone_clipboard` | The bridge to `Clipboard.java`; on Android alone |
//! | `phone_files` | The bridge to `Files.java`; on Android alone |
//! | `phone_notices` | The bridge to `Notices.java`; on Android alone |
//! | `phone_screen` | The bridge to the window of the activity: the bars of the system, the light of the screen, and who may take its picture; on Android alone |
//! | `phone_zone` | The bridge to `Zone.java`; on Android alone |
//! | [`phone_video`] | What the engine decodes a watched stream with |
//! | [`screen`] | What the screen of the phone does for a watched stream |
//! | [`secrets`] | Keeps pictures of a secret from being taken |
//! | `video_codecs` | The bridge to `VideoDecoders.java`; on Android alone |
//! | [`video_decoders`] | The video decoders of the phone as Java tells them |
//! | [`zone`] | The time zone of the phone, for the dates in the window |
//!
//! The camera and the screen as a source are not connected yet.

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
pub mod choices;
pub mod client;
pub mod clipboard;
pub mod copies;
pub mod downloads;
pub mod file_names;
pub mod files;
#[cfg(target_os = "android")]
mod java;
pub mod keys;
mod l10n;
pub mod links;
pub mod logging;
pub mod notices;
pub mod orders;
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
pub mod screen;
pub mod secrets;
#[cfg(target_os = "android")]
mod video_codecs;
pub mod video_decoders;
pub mod zone;
