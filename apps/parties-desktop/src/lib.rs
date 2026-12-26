//! The Parties 2.0 client for the desktop: the executable `parties`.
//!
//! `docs/architecture/08-client-design.md` section 1 gives the client
//! three layers with one rule each: "the shell knows the operating system,
//! the UI knows how things look, the core knows everything else". This
//! crate is the shell. It puts the libraries together (`parties-core` the
//! engine, `parties-store` the client database and the keystore,
//! `parties-audio` the devices, `parties-ui` the window and its feed) and
//! gives them the operating system.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`cli`] | The command line, as a pure function of its arguments |
//! | [`paths`] | The data directory and what is in it |
//! | [`logging`] | The log: a file in the data directory that rotates by size |
//! | [`platform`] | The engine's platform services: keystore, client information, audio devices, and the video host (what can be captured, and the codecs) |
//! | [`keystore_file`] | A keystore in a folder, for a trial run only |
//! | [`services`] | What the shell asks of the system, each behind a small trait; the fakes of the tests |
//! | [`os`] | Those traits on a real system: Windows today |
//! | `l10n` | The texts outside of the window: the tray, the file dialogs |
//! | [`shell`] | The composition: everything started, wired and stopped. What `main` and the wiring test both run |
//! | [`hotkeys`] | Global shortcuts: matching, capture, defaults, names of keys, the thread that reads the keys |
//! | [`cues`] | The output the interface sounds play on |
//! | [`policy`] | Close to tray or quit, start hidden, who may register with the system |
//! | [`instance`] | One client per data directory; a second start hands its link over |
//! | [`crash_reports`] | Whether and where crashes are reported |
//!
//! What a phone's shell needs as well is in `parties-shell`: what the shell
//! follows of the engine and when that is a cue or a notification, the
//! links from outside, and the names of files to save.
//!
//! # Windows now, macOS next
//!
//! Everything of the operating system is behind the traits of
//! [`services`] (and [`hotkeys::KeySource`], and
//! `parties_store::Keystore`). The composition is written against them
//! and does not know Windows. What a macOS shell has to bring is listed in
//! [`os`]: an event tap for the keys, a login item, the bundle's URL
//! scheme, user notifications, the Keychain behind `parties_store`, and a
//! socket for the second instance. The clipboard, the file dialogs, the
//! tray and the time zone already come from crates that have a macOS
//! side; none of it has been built there.
//!
//! # What never runs in a test
//!
//! The tests of this crate run headless: on [`services::fake`], on a
//! temporary data directory, on synthetic audio devices, on test patterns
//! in place of the screen and the camera, against a real server in the
//! same process. They never open a window where the user sees one (the two
//! about windows, `tests/stream_window.rs` and `tests/full_screen.rs`, say
//! how), never show a tray icon or a notification, never read the keyboard,
//! never write the clipboard or the registry, never open a sound device,
//! never capture a screen, a window or a camera, never ask the graphics card
//! to encode or decode, never touch the credential store of the system, and
//! never ask the system for a passkey or a security key (that opens a dialog
//! and waits for a touch: the tests have credentials in memory instead,
//! `parties_ui::live::authenticator::FakeAuthenticator`). So nearly all
//! implementations in [`os`] are compiled and not run; the report of this
//! crate lists them one by one.
//!
//! # `unsafe`
//!
//! One module, [`os::windows::win32`], calls Win32 directly: the state of
//! a key, the client's own window in front, and the proportions of the
//! window of a popped-out stream while it is resized; and, in the modules
//! below it, the passkeys and security keys of the system
//! ([`os::windows::win32::webauthn`]), who signed an executable
//! ([`os::windows::win32::authenticode`]) and the window that fills its
//! monitor in full screen ([`os::windows::win32::full_screen`]). Every
//! other module is checked to hold none (`unsafe_code = "deny"` in the
//! crate's lint table).

pub mod cli;
pub mod crash_reports;
pub mod cues;
#[cfg(feature = "mcp")]
pub mod driven;
pub mod forget;
pub mod hotkeys;
pub mod instance;
pub mod keystore_file;
mod l10n;
pub mod logging;
pub mod os;
pub mod paths;
pub mod platform;
pub mod policy;
pub mod services;
pub mod share_sound;
pub mod shell;
pub mod updates;
