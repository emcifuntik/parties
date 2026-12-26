//! What reaches the client from outside its window and what it tells the phone
//! back: links, the clipboard, files and the time zone.
#![cfg(not(target_os = "android"))]

#[path = "common/chat.rs"]
mod chat;
mod common;

use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

use chat::{AnyCall, in_a_chat, messages, soon};
use common::{STEP, create_identity, heedless, new_client, server, shows, tempdir};
use parties_phone::client::{Client, Services};
use parties_phone::clipboard::ClipboardOfPhone;
use parties_phone::files::{FileService, Words};
use parties_phone::links::Links;
use parties_phone::zone::{Zone, ZoneOfPhone};
use parties_ui::Command;
use parties_ui::live::FileRequest;
use parties_ui::model::Delivery;
use tokio::runtime::Runtime;

/// A link that started the application waits for the end of the first start,
/// and then opens the dialog: on the thread of the window, which this test is.
#[test]
fn a_link_that_came_first_opens_the_dialog_after_the_first_start() {
    const LINK: &str = "parties://127.0.0.1:1#h=AAAAAAAAAAAAAAAAAAAAAA";
    let data = tempdir();
    let links = Arc::new(Links::default());
    links.arrived(LINK);
    let services = Services {
        links: Arc::clone(&links),
        ..Services::default()
    };
    let client = new_client(data.path(), heedless(Arc::new(AnyCall)), services);
    let (wakes, woken) = mpsc::channel();
    links.window_opens(move || {
        // The window is gone at the end of the test.
        let _ = wakes.send(());
    });
    let opens = client.opens_links();
    woken.recv_timeout(STEP).expect("the link is told at once");
    opens();
    let state = client.model().snapshot();
    assert!(state.join.is_none() && state.onboarding.is_some());

    create_identity(&client);
    let dialog = soon("the dialog", || {
        while woken.try_recv().is_ok() {
            opens();
        }
        client.model().snapshot().join
    });
    assert_eq!(dialog.code, LINK);

    // One that comes while the client runs takes its place.
    let second = LINK.replace(":1#", ":2#");
    links.arrived(&second);
    let code = || client.model().join_code_dialog_signal().get();
    soon("the second link", || {
        while woken.try_recv().is_ok() {
            opens();
        }
        (code() == second).then_some(())
    });
    client.stop();
    // The window may be told once more after the client: nothing happens.
    links.arrived(LINK);
    opens();
}

/// The clipboard of a phone.
#[derive(Default)]
struct Copied(Mutex<Vec<String>>);

impl ClipboardOfPhone for Copied {
    fn put(&self, text: &str) -> bool {
        self.0.lock().expect("no test panics").push(text.to_owned());
        true
    }

    fn take(&self, _most: usize) -> Option<String> {
        panic!("nobody pastes");
    }
}

#[test]
fn what_is_copied_is_on_the_clipboard_of_the_phone() {
    let data = tempdir();
    let copied = Arc::new(Copied::default());
    let services = Services {
        clipboard: Some(copied.clone()),
        ..Services::default()
    };
    let client = new_client(data.path(), heedless(Arc::new(AnyCall)), services);
    assert!(client.model().copies_texts());
    create_identity(&client);
    client.model().dispatch(Command::CopyFingerprint);
    let copied = soon("the fingerprint", || {
        copied.0.lock().expect("no test panics").pop()
    });
    // The window shows the beginning of what is copied.
    let shown = client.model().snapshot().home.identity.fingerprint;
    assert!(!shown.is_empty() && copied.len() > shown.len());
    assert!(copied.to_uppercase().starts_with(&shown), "{copied}");
    client.stop();
}

/// Sends a message, which the party has then.
fn says_something(client: &Client) {
    let model = client.model();
    model.draft_signal().set("hello".to_owned());
    soon("the message", || {
        model.dispatch(Command::SendDraft);
        let chat = model.snapshot().chat;
        let sent = messages(&chat).any(|message| message.delivery == Delivery::Sent);
        sent.then_some(())
    });
}

/// A phone so many seconds ahead of UTC.
struct Clock(AtomicI32);

impl ZoneOfPhone for Clock {
    fn offset_seconds(&self, _unix_ms: i64) -> Option<i32> {
        Some(self.0.load(Ordering::Relaxed))
    }
}

#[test]
fn the_times_in_the_window_follow_the_zone_of_the_phone() {
    let runtime = Runtime::new().expect("a runtime");
    let (data, server_data) = (tempdir(), tempdir());
    let (server, link) = server(&runtime, server_data.path(), 200);
    let clock = Arc::new(Clock(AtomicI32::new(0)));
    let zone = Arc::new(Zone::new(clock.clone()));
    let services = Services {
        zone: Some(Arc::clone(&zone)),
        ..Services::default()
    };
    let client = in_a_chat(data.path(), services, &link);
    says_something(&client);
    // The minute of the day of the message.
    let sent = || {
        let state = client.model().snapshot();
        let message = messages(&state.chat).next().expect("it is sent");
        let (hour, minute) = message.time.split_once(':').expect("a time of day");
        let number = |text: &str| text.parse::<i32>().expect("a number");
        number(hour) * 60 + number(minute)
    };
    let in_utc = sent();
    let ahead = 5 * 60 + 30;
    clock.0.store(ahead * 60, Ordering::Relaxed);
    zone.changed();
    let wanted = (in_utc + ahead) % (24 * 60);
    soon("the time in India", || (sent() == wanted).then_some(()));
    client.stop();
    runtime.block_on(server.shutdown()).expect("it stops");
}

/// An application whose user says a word and never chooses.
#[derive(Default)]
struct Undecided {
    ended: Mutex<bool>,
    changed: Condvar,
}

impl FileService for Undecided {
    fn paths(&self, _request: &FileRequest, words: &Words, _chosen: &dyn Fn()) -> Vec<PathBuf> {
        words.say(true, "Take your time".to_owned());
        let ended = self.ended.lock().expect("no test panics");
        drop(self.changed.wait_while(ended, |ended| !*ended));
        Vec::new()
    }

    fn end(&self) {
        *self.ended.lock().expect("no test panics") = true;
        self.changed.notify_all();
    }
}

#[test]
fn who_waits_for_a_file_is_heard_and_released_when_the_client_stops() {
    let runtime = Runtime::new().expect("a runtime");
    let (data, server_data) = (tempdir(), tempdir());
    let (server, link) = server(&runtime, server_data.path(), 200);
    let services = Services {
        files: Some(Arc::new(Undecided::default())),
        ..Services::default()
    };
    let client = in_a_chat(data.path(), services, &link);
    client.model().dispatch(Command::AttachFile);
    shows(&client, "the word", |state| {
        let mut toasts = state.toasts.iter();
        toasts.any(|toast| toast.text == "Take your time")
    });
    let stopping = Instant::now();
    client.stop();
    assert!(stopping.elapsed() < Duration::from_secs(2));
    runtime.block_on(server.shutdown()).expect("it stops");
}
