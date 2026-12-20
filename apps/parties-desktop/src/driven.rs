//! The system as a test plays it: the services of a client started with
//! `--mcp` (feature `mcp`).
//!
//! A client a test drives runs beside a person at work on the same
//! machine. So it must not write that person's clipboard, open a file
//! dialog on their screen, start their file manager, show a notification
//! or come to the front. [`Driven`] takes the place of those services:
//! what the client asks of them is remembered, and the test reads it
//! (`app_state`, under `system`) and plays the system's part
//! (`system_answer_dialog`).
//!
//! | The client | With `--mcp` |
//! |---|---|
//! | copies a text | [`Driven`] keeps it: `system.clipboard`, and counts the copies: `system.copies` |
//! | asks for a file | the answer the test queued for that dialog, or "cancelled"; listed in `system.dialogs` |
//! | opens a folder | nothing is started; listed in `system.opened_folders` |
//! | shows a notification | nothing is shown; listed in `system.notifications` |
//! | brings its window to the front | the window is shown where it is and is not activated; counted in `system.window.activations_asked` |
//! | hides the pointer of the mouse | the pointer of the machine is left alone; what was asked last is told in `system.window.pointer_hidden` |
//! | makes or asks a passkey or a hardware key | answered in memory by `FakeAuthenticator`: the passkey dialog of the system is never opened |
//! | asks whether somebody looks at its window | what the test said (`system_attend`), since the window never has the focus; told in `system.window.attended` |
//!
//! `system.window` also says where the window is on the screen and
//! whether it is in front, which a test checks to know that it stayed
//! where the person at the machine does not work. A client that was told
//! where to be (`--position`, not on the main monitor) is also kept off
//! the main monitor by the platform, whatever is done to its windows:
//! `system.window.fence` says how many `windows` the fence is around and
//! counts what it took (`refused`: changes of a window's place that did
//! not happen; `breaches`: windows that were seen on the main monitor and
//! sent back). A test treats a refusal or a breach as a mistake of its
//! own.
//!
//! `system.window.place` and `size` are what the toolkit reports: the
//! place it asked for, which is not where the window is when the system
//! or the fence refused the move, and the size in logical pixels. Where
//! the windows really are is under `system.window.fence.showing`, read
//! from the system.
//!
//! Pasting needs nothing here: the toolkit's own MCP input pastes a text
//! the test gives, and refuses the key chord that would read the real
//! clipboard.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use parties_ui::live::authenticator::FakeAuthenticator;
use parties_ui::mcp::{HostTool, McpOptions};
use serde_json::{Value, json};

use crate::services::{
    Clipboard, FileDialogs, FileManager, Notification, Notifier, ServiceError, Services,
    WindowControl,
};

/// The most answers to dialogs that wait to be asked for.
pub const MAX_ANSWERS: usize = 64;
/// The most of each kind of thing that is remembered; the oldest go first.
pub const MAX_RECORDS: usize = 256;

/// The file dialogs of the client, as `system_answer_dialog` names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialog {
    /// A key file to restore from.
    OpenKeyFile,
    /// Where the recovery phrase is saved.
    SaveRecoveryPhrase,
    /// A picture for the profile or a party.
    OpenPicture,
    /// Files to attach to a message.
    OpenAttachments,
    /// Where a download is saved.
    SaveDownload,
}

impl Dialog {
    /// Every dialog.
    pub const ALL: [Self; 5] = [
        Self::OpenKeyFile,
        Self::SaveRecoveryPhrase,
        Self::OpenPicture,
        Self::OpenAttachments,
        Self::SaveDownload,
    ];

    /// Its name in the tools.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::OpenKeyFile => "open_key_file",
            Self::SaveRecoveryPhrase => "save_recovery_phrase",
            Self::OpenPicture => "open_picture",
            Self::OpenAttachments => "open_attachments",
            Self::SaveDownload => "save_download",
        }
    }

    fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|dialog| dialog.name() == name)
    }
}

/// A dialog the client asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Asked {
    dialog: Dialog,
    /// The file name it suggested, for a dialog that saves.
    suggested: Option<String>,
    /// What it was answered with; nothing is a dialog the user closed.
    answer: Vec<PathBuf>,
}

#[derive(Debug, Default)]
struct Record {
    /// Where the window is and how large, in physical pixels, once the
    /// toolkit said so.
    place: Option<(i32, i32)>,
    size: Option<(u32, u32)>,
    clipboard: Option<String>,
    /// How often a text was copied: the same text copied again is a copy
    /// too.
    copies: u64,
    answers: VecDeque<(Dialog, Vec<PathBuf>)>,
    asked: VecDeque<Asked>,
    folders: VecDeque<PathBuf>,
    notifications: VecDeque<Notification>,
}

/// Keeps `records` within [`MAX_RECORDS`] after `record` was added.
fn remember<T>(records: &mut VecDeque<T>, record: T) {
    if records.len() >= MAX_RECORDS {
        records.pop_front();
    }
    records.push_back(record);
}

/// What the platform's fence around the main monitor is around and had
/// to do so far, for a driven client.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fence {
    /// The windows it is around now.
    pub windows: u32,
    /// Where those of them that show are, as the system says it: left,
    /// top, width and height in physical pixels of the screen.
    pub showing: Vec<[i32; 4]>,
    /// Changes of a window's place it refused.
    pub refused: u32,
    /// Windows that were seen on the main monitor and sent back.
    pub breaches: u32,
}

/// Reads the fence of the platform; `None` without a fence.
pub type FenceCounts = Arc<dyn Fn() -> Option<Fence> + Send + Sync>;

/// The services a driven client uses in place of the system's.
#[derive(Default)]
pub struct Driven {
    record: Mutex<Record>,
    activations_asked: AtomicU64,
    /// Whether the test says that somebody looks at the window
    /// (`system_attend`).
    attended: AtomicBool,
    /// Whether the client last asked for the pointer to be hidden.
    pointer_hidden: AtomicBool,
    /// The counts of the fence, once the platform put one up.
    fence: OnceLock<FenceCounts>,
}

impl core::fmt::Debug for Driven {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("Driven")
            .field("record", &self.record)
            .field("activations_asked", &self.activations_asked)
            .field("attended", &self.attended)
            .field("pointer_hidden", &self.pointer_hidden)
            .field("fenced", &self.fence.get().is_some())
            .finish()
    }
}

impl Driven {
    fn record(&self) -> MutexGuard<'_, Record> {
        self.record.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Queues what the next `dialog` is answered with; no path is a
    /// dialog the user closes. Returns whether there was room.
    pub fn answer(&self, dialog: Dialog, paths: Vec<PathBuf>) -> bool {
        let mut record = self.record();
        if record.answers.len() >= MAX_ANSWERS {
            return false;
        }
        record.answers.push_back((dialog, paths));
        true
    }

    /// The window moved: its top left corner in physical pixels of the
    /// screen.
    pub fn window_moved(&self, x: i32, y: i32) {
        self.record().place = Some((x, y));
    }

    /// The window changed its size, in physical pixels.
    pub fn window_resized(&self, width: u32, height: u32) {
        self.record().size = Some((width, height));
    }

    /// The platform keeps the windows off the main monitor from now on,
    /// and `counts` tells what that took. The first fence stays.
    pub fn set_fence(&self, counts: FenceCounts) {
        // A second fence is not put up: the first one is still there.
        let _ = self.fence.set(counts);
    }

    /// The client asks for `dialog`: the oldest answer queued for it, or
    /// nothing.
    fn ask(&self, dialog: Dialog, suggested: Option<&str>) -> Vec<PathBuf> {
        let mut record = self.record();
        let answer = record
            .answers
            .iter()
            .position(|(queued, _)| *queued == dialog)
            .and_then(|index| record.answers.remove(index))
            .map(|(_, paths)| paths)
            .unwrap_or_default();
        remember(
            &mut record.asked,
            Asked {
                dialog,
                suggested: suggested.map(str::to_owned),
                answer: answer.clone(),
            },
        );
        answer
    }

    /// What the client did to the system, for `app_state`.
    #[must_use]
    pub fn state(&self, window: &dyn WindowControl) -> Value {
        let record = self.record();
        json!({
            "clipboard": record.clipboard,
            "copies": record.copies,
            "dialogs": record.asked.iter().map(|asked| json!({
                "dialog": asked.dialog.name(),
                "suggested": asked.suggested,
                "answer": asked.answer,
            })).collect::<Vec<_>>(),
            "answers_waiting": record.answers.iter().map(|(dialog, _)| dialog.name()).collect::<Vec<_>>(),
            "opened_folders": record.folders,
            "notifications": record.notifications.iter().map(|notification| json!({
                "title": notification.title,
                "body": notification.body,
            })).collect::<Vec<_>>(),
            "window": {
                "place": record.place.map(|(x, y)| [x, y]),
                "size": record.size.map(|(width, height)| [width, height]),
                "visible": window.is_visible(),
                "in_front": window.is_in_front(),
                "attended": self.attended.load(Ordering::Relaxed),
                "pointer_hidden": self.pointer_hidden.load(Ordering::Relaxed),
                "activations_asked": self.activations_asked.load(Ordering::Relaxed),
                "fence": self.fence.get().and_then(|counts| counts()).map(|fence| json!({
                    "windows": fence.windows,
                    "showing": fence.showing,
                    "refused": fence.refused,
                    "breaches": fence.breaches,
                })),
            },
        })
    }
}

impl Clipboard for Driven {
    fn set_text(&self, text: &str) -> Result<(), ServiceError> {
        let mut record = self.record();
        record.clipboard = Some(text.to_owned());
        record.copies = record.copies.saturating_add(1);
        Ok(())
    }
}

impl FileDialogs for Driven {
    fn open_key_file(&self) -> Option<PathBuf> {
        self.ask(Dialog::OpenKeyFile, None).into_iter().next()
    }

    fn save_recovery_phrase(&self, suggested: &str) -> Option<PathBuf> {
        self.ask(Dialog::SaveRecoveryPhrase, Some(suggested))
            .into_iter()
            .next()
    }

    fn open_picture(&self) -> Option<PathBuf> {
        self.ask(Dialog::OpenPicture, None).into_iter().next()
    }

    fn open_attachments(&self) -> Vec<PathBuf> {
        self.ask(Dialog::OpenAttachments, None)
    }

    fn save_download(&self, suggested: &str) -> Option<PathBuf> {
        self.ask(Dialog::SaveDownload, Some(suggested))
            .into_iter()
            .next()
    }
}

impl FileManager for Driven {
    fn open_folder(&self, path: &Path) -> Result<(), ServiceError> {
        remember(&mut self.record().folders, path.to_path_buf());
        Ok(())
    }
}

impl Notifier for Driven {
    fn notify(&self, notification: &Notification) -> Result<(), ServiceError> {
        remember(&mut self.record().notifications, notification.clone());
        Ok(())
    }
}

/// The main window of a driven client: the system's, which never comes to
/// the front.
struct QuietWindow {
    window: Arc<dyn WindowControl>,
    driven: Arc<Driven>,
}

impl WindowControl for QuietWindow {
    fn show(&self, activate: bool) {
        if activate {
            self.driven
                .activations_asked
                .fetch_add(1, Ordering::Relaxed);
        }
        self.window.show(false);
    }

    fn hide(&self) {
        self.window.hide();
    }

    fn is_in_front(&self) -> bool {
        // The window never has the focus: whether somebody looks at it is
        // what the test says.
        self.driven.attended.load(Ordering::Relaxed) || self.window.is_in_front()
    }

    fn is_visible(&self) -> bool {
        self.window.is_visible()
    }

    fn on_screen(&self, x: i32, y: i32) -> bool {
        self.window.on_screen(x, y)
    }

    fn set_full_screen(&self, full_screen: bool) {
        self.window.set_full_screen(full_screen);
    }

    fn set_pointer_hidden(&self, hidden: bool) {
        // The pointer of the machine is its user's: what the client asked
        // is kept for the test, and the system is not told.
        self.driven.pointer_hidden.store(hidden, Ordering::Relaxed);
    }

    fn quit(&self) {
        self.window.quit();
    }
}

/// Puts [`Driven`] in the place of the services of `services` that reach
/// the user's desktop, and answers with it and with how the window serves
/// MCP.
#[must_use]
pub fn install(services: &mut Services) -> (Arc<Driven>, McpOptions) {
    let driven = Arc::new(Driven::default());
    let window = Arc::clone(&services.window);
    services.clipboard = Arc::clone(&driven) as Arc<dyn Clipboard>;
    services.dialogs = Arc::clone(&driven) as Arc<dyn FileDialogs>;
    services.files = Arc::clone(&driven) as Arc<dyn FileManager>;
    services.notifier = Arc::clone(&driven) as Arc<dyn Notifier>;
    // The passkey interface of the system opens a dialog on the user's
    // screen and waits for their touch: a driven client never reaches it.
    // Its credentials are made and asked in memory.
    services.authenticator = Some(Arc::new(FakeAuthenticator::new()));
    services.window = Arc::new(QuietWindow {
        window: Arc::clone(&window),
        driven: Arc::clone(&driven),
    });
    let options = McpOptions {
        port: None,
        state: Some(Arc::new({
            let driven = Arc::clone(&driven);
            let window = Arc::clone(&window);
            move || driven.state(window.as_ref())
        })),
        tools: vec![
            answer_tool(Arc::clone(&driven)),
            attend_tool(Arc::clone(&driven)),
            screen_tool(window),
        ],
    };
    (driven, options)
}

fn answer_tool(driven: Arc<Driven>) -> HostTool {
    HostTool {
        name: "system_answer_dialog",
        description: "Queue what the next file dialog of a kind is answered with, before \
                      the press that opens it: `paths` are the files the user would choose \
                      (one, or several for open_attachments); none is a dialog the user \
                      closes, which is also what a dialog without an answer gets. \
                      app_state lists the dialogs the client asked for under \
                      system.dialogs.",
        input: json!({
            "type": "object",
            "properties": {
                "dialog": {
                    "type": "string",
                    "enum": Dialog::ALL.map(Dialog::name),
                },
                "paths": { "type": "array", "items": { "type": "string" } }
            },
            "required": ["dialog"]
        }),
        read_only: false,
        run: Arc::new(move |args| {
            let dialog = args
                .get("dialog")
                .and_then(Value::as_str)
                .and_then(Dialog::named)
                .ok_or("dialog is one of the five dialogs")?;
            let paths: Vec<PathBuf> = args
                .get("paths")
                .and_then(Value::as_array)
                .map(|paths| {
                    paths
                        .iter()
                        .filter_map(Value::as_str)
                        .map(PathBuf::from)
                        .collect()
                })
                .unwrap_or_default();
            if driven.answer(dialog, paths) {
                Ok(json!({ "queued": dialog.name() }))
            } else {
                Err(format!("{MAX_ANSWERS} answers wait already"))
            }
        }),
    }
}

fn attend_tool(driven: Arc<Driven>) -> HostTool {
    HostTool {
        name: "system_attend",
        description: "Say whether somebody looks at the window. A driven client never has \
                      the focus, which is how the client tells otherwise; what depends on it \
                      (a chat on show is read, a shortcut can be captured) follows this \
                      within a second. It starts as false. app_state tells it under \
                      system.window.attended, and the real answer of the system under \
                      system.window.in_front.",
        input: json!({
            "type": "object",
            "properties": { "attended": { "type": "boolean" } },
            "required": ["attended"]
        }),
        read_only: false,
        run: Arc::new(move |args| {
            let attended = args
                .get("attended")
                .and_then(Value::as_bool)
                .ok_or("attended is true or false")?;
            driven.attended.store(attended, Ordering::Relaxed);
            Ok(json!({ "attended": attended }))
        }),
    }
}

fn screen_tool(window: Arc<dyn WindowControl>) -> HostTool {
    HostTool {
        name: "system_point_on_screen",
        description: "Whether a point of the virtual screen, in physical pixels, is on a \
                      monitor. The main monitor has its top left corner at 0,0.",
        input: json!({
            "type": "object",
            "properties": { "x": { "type": "integer" }, "y": { "type": "integer" } },
            "required": ["x", "y"]
        }),
        read_only: true,
        run: Arc::new(move |args| {
            let coordinate = |name: &str| {
                args.get(name)
                    .and_then(Value::as_i64)
                    .and_then(|value| i32::try_from(value).ok())
                    .ok_or("x and y are whole numbers")
            };
            let (x, y) = (coordinate("x")?, coordinate("y")?);
            Ok(json!({ "on_screen": window.on_screen(x, y) }))
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::fake::Fakes;

    fn tool<'a>(options: &'a McpOptions, name: &str) -> &'a HostTool {
        options
            .tools
            .iter()
            .find(|tool| tool.name == name)
            .expect("the tool")
    }

    #[test]
    fn what_the_client_asks_of_the_system_is_kept_and_not_done() {
        let fakes = Fakes::new();
        let mut services = fakes.services(0);
        fakes.window.set_in_front(false);
        let (_driven, options) = install(&mut services);
        let state = options.state.clone().expect("the state");

        services.clipboard.set_text("parties://example").unwrap();
        services.files.open_folder(Path::new("logs")).unwrap();
        services
            .notifier
            .notify(&Notification {
                title: "Den".to_owned(),
                body: "Mila joined Lobby".to_owned(),
            })
            .unwrap();
        services.window.show(true);

        let state = state();
        assert_eq!(state["clipboard"], "parties://example");
        assert_eq!(state["copies"], 1);
        assert_eq!(state["opened_folders"], json!(["logs"]));
        assert_eq!(state["notifications"][0]["body"], "Mila joined Lobby");
        assert_eq!(state["window"]["activations_asked"], 1);
        assert_eq!(state["window"]["place"], Value::Null);
        // None of it reached the services underneath, and the window was
        // shown without being brought to the front.
        assert_eq!(state["window"]["in_front"], false);
        assert!(fakes.clipboard.texts().is_empty());
        assert!(fakes.files.opened().is_empty());
        assert!(fakes.notifier.shown().is_empty());
        assert_eq!(fakes.window.shown(), 0);
        assert!(!fakes.window.is_in_front());
    }

    #[test]
    fn a_dialog_gets_the_answer_queued_for_it_or_none() {
        let mut services = Fakes::new().services(0);
        let (_driven, options) = install(&mut services);
        let state = options.state.clone().expect("the state");
        let answer = &tool(&options, "system_answer_dialog").run;

        // Without an answer the user closed the dialog.
        assert_eq!(services.dialogs.open_picture(), None);
        answer(&json!({"dialog": "save_download", "paths": ["out/a.txt"]})).unwrap();
        answer(&json!({"dialog": "open_attachments", "paths": ["a.png", "b.png"]})).unwrap();
        answer(&json!({"dialog": "open_attachments"})).unwrap();
        assert!(answer(&json!({"dialog": "format_disk"})).is_err());
        // Each dialog takes its own answers, in their order.
        assert_eq!(
            services.dialogs.open_attachments(),
            [PathBuf::from("a.png"), PathBuf::from("b.png")]
        );
        assert_eq!(services.dialogs.open_attachments(), Vec::<PathBuf>::new());
        assert_eq!(
            services.dialogs.save_download("report.txt"),
            Some(PathBuf::from("out/a.txt"))
        );
        assert_eq!(services.dialogs.save_download("report.txt"), None);

        let state = state();
        let asked = state["dialogs"].as_array().unwrap();
        assert_eq!(asked.len(), 5);
        assert_eq!(asked[0]["dialog"], "open_picture");
        assert_eq!(asked[3]["suggested"], "report.txt");
        assert_eq!(asked[3]["answer"], json!(["out/a.txt"]));
        assert_eq!(state["answers_waiting"], json!([]));
    }

    #[test]
    fn the_place_of_the_window_is_told_once_it_is_known() {
        let mut services = Fakes::new().services(0);
        let (driven, options) = install(&mut services);
        driven.window_moved(-30000, 200);
        driven.window_resized(2160, 1350);
        let state = options.state.clone().expect("the state")();
        assert_eq!(state["window"]["place"], json!([-30000, 200]));
        assert_eq!(state["window"]["size"], json!([2160, 1350]));
    }

    #[test]
    fn a_test_says_whether_somebody_looks_at_the_window() {
        let fakes = Fakes::new();
        let mut services = fakes.services(0);
        let (_driven, options) = install(&mut services);
        let state = options.state.clone().expect("the state");
        let attend = &tool(&options, "system_attend").run;
        // The window is not in front, and nobody said that somebody looks.
        fakes.window.set_in_front(false);
        assert!(!services.window.is_in_front());
        assert_eq!(state()["window"]["attended"], false);
        attend(&json!({"attended": true})).expect("said");
        // The client is told so; the system's own answer is still told
        // apart from it.
        assert!(services.window.is_in_front());
        assert_eq!(state()["window"]["attended"], true);
        assert_eq!(state()["window"]["in_front"], false);
        attend(&json!({"attended": false})).expect("said");
        assert!(!services.window.is_in_front());
        assert!(attend(&json!({"attended": "yes"})).is_err());
    }

    #[test]
    fn what_the_fence_had_to_do_is_told_once_there_is_one() {
        let mut services = Fakes::new().services(0);
        let (driven, options) = install(&mut services);
        let state = options.state.clone().expect("the state");
        assert_eq!(state()["window"]["fence"], Value::Null);
        driven.set_fence(Arc::new(|| {
            Some(Fence {
                windows: 1,
                showing: vec![[-30_000, 200, 2160, 1350]],
                refused: 2,
                breaches: 1,
            })
        }));
        assert_eq!(
            state()["window"]["fence"],
            json!({"windows": 1, "showing": [[-30_000, 200, 2160, 1350]], "refused": 2, "breaches": 1})
        );
        // The first fence stays.
        driven.set_fence(Arc::new(|| None));
        assert_eq!(state()["window"]["fence"]["refused"], 2);
    }

    #[test]
    fn what_is_kept_is_bounded() {
        let driven = Driven::default();
        for index in 0..MAX_RECORDS + 10 {
            driven.open_folder(Path::new(&index.to_string())).unwrap();
        }
        assert_eq!(driven.record().folders.len(), MAX_RECORDS);
        assert_eq!(driven.record().folders[0], PathBuf::from("10"));
        for _ in 0..MAX_ANSWERS {
            assert!(driven.answer(Dialog::OpenPicture, Vec::new()));
        }
        assert!(!driven.answer(Dialog::OpenPicture, Vec::new()));
    }

    #[test]
    fn the_screen_tool_asks_the_window() {
        // The fake window has one monitor of 1920 by 1080 at the origin.
        let mut services = Fakes::new().services(0);
        let (_driven, options) = install(&mut services);
        let on_screen = &tool(&options, "system_point_on_screen").run;
        assert_eq!(
            on_screen(&json!({"x": 10, "y": 10})).unwrap()["on_screen"],
            true
        );
        assert_eq!(
            on_screen(&json!({"x": -10, "y": 10})).unwrap()["on_screen"],
            false
        );
        assert!(on_screen(&json!({"x": "left"})).is_err());
    }
}
