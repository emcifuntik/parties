//! What reaches the client from outside its window and what it tells the phone
//! back: links, files and the time zone, against a real server in this process.
#![cfg(not(target_os = "android"))]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use common::{STEP, create_identity, heedless, new_client, server, shows, signed_in, tempdir};
use parties_android::call::CallNotice;
use parties_android::call_watch::CallDisplay;
use parties_android::choices::Choices;
use parties_android::client::{Client, Services};
use parties_android::copies::{NotCopied, Provider, RESERVE};
use parties_android::downloads::Folder;
use parties_android::files::{Access, FilesOfPhone, Wanted};
use parties_android::links::Links;
use parties_android::zone::{Zone, ZoneOfPhone};
use parties_ui::Command;
use parties_ui::model::{Attachment, Chat, ChatItem, Message, Transfer};
use parties_ui::window::Clipboard;
use tokio::runtime::Runtime;

/// What the call is told is of no interest here.
struct AnyCall;

impl CallDisplay for AnyCall {
    fn show(&self, _notice: Option<&CallNotice>) {}
}

/// Waits until `look` finds something.
#[track_caller]
fn soon<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + STEP;
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(Instant::now() < deadline, "{what} never came");
        std::thread::sleep(Duration::from_millis(5));
    }
}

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

impl Clipboard for Copied {
    fn write(&self, text: &str) -> bool {
        self.0.lock().expect("no test panics").push(text.to_owned());
        true
    }

    fn read(&self) -> Option<String> {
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

/// A phone whose user chooses the files the test puts here, once it does.
struct Phone {
    choices: Arc<Choices>,
    asked: Mutex<Vec<i32>>,
    downloads: Folder,
}

impl Provider for Phone {
    fn name_of(&self, address: &str) -> Option<String> {
        address.rsplit('/').next().map(str::to_owned)
    }

    fn free_bytes(&self) -> u64 {
        2 * RESERVE
    }

    fn copy(&self, _address: &str, to: &Path, _most: u64) -> Result<(), NotCopied> {
        fs::write(to, CONTENT).map_err(|_| NotCopied::Unreadable)
    }
}

impl FilesOfPhone for Phone {
    fn choose(&self, number: i32, _wanted: Wanted) -> bool {
        self.asked.lock().expect("no test panics").push(number);
        true
    }

    fn downloads(&self) -> Option<Folder> {
        Some(self.downloads.clone())
    }
}

const CONTENT: &[u8] = b"minutes of the meeting";

/// The services of a phone whose files are under `place`.
fn with_files(place: &Path) -> (Arc<Phone>, Services) {
    let choices = Arc::new(Choices::default());
    let phone = Arc::new(Phone {
        choices: Arc::clone(&choices),
        asked: Mutex::default(),
        downloads: Folder {
            path: place.join("Download"),
            shared: true,
        },
    });
    let files = Access {
        phone: Arc::clone(&phone) as Arc<dyn FilesOfPhone>,
        choices,
        copies: place.join("chosen"),
    };
    let services = Services {
        files: Some(files),
        ..Services::default()
    };
    (phone, services)
}

/// A client with the first text channel of the party of `link` in front.
fn in_a_chat(data: &Path, services: Services, link: &str) -> Client {
    let client = signed_in(data, Arc::new(AnyCall), services, link);
    let channel = client.model().snapshot().text_channels[0].id;
    client.model().dispatch(Command::SelectChannel(channel));
    shows(&client, "the chat", |state| {
        state.chat.channel == channel && !state.chat.loading
    });
    client
}

fn question(phone: &Phone) -> i32 {
    soon("the choice", || {
        phone.asked.lock().expect("no test panics").pop()
    })
}

/// Chooses a file and sends it: its number in the message.
fn sends_a_file(client: &Client, phone: &Phone) -> u64 {
    let model = client.model();
    model.dispatch(Command::AttachFile);
    let chosen = vec!["content://documents/minutes.txt".to_owned()];
    phone.choices.answer(question(phone), Some(chosen));
    shows(client, "the file at the message", |state| {
        let mut files = state.chat.uploads.iter();
        files.any(|file| file.name == "minutes.txt")
    });
    soon("the message with the file", || {
        model.dispatch(Command::SendDraft);
        attachment(&model.snapshot().chat).map(|(id, _)| id)
    })
}

#[test]
fn a_chosen_file_is_sent_and_comes_back_into_the_downloads() {
    let runtime = Runtime::new().expect("a runtime");
    let (data, server_data, place) = (tempdir(), tempdir(), tempdir());
    let (server, link) = server(&runtime, server_data.path(), 200);
    let (phone, services) = with_files(place.path());
    let client = in_a_chat(data.path(), services, &link);
    let id = sends_a_file(&client, &phone);
    client.model().dispatch(Command::DownloadAttachment(id));
    let saved = place.path().join("Download").join("minutes.txt");
    soon("the file", || {
        fs::read(&saved).ok().filter(|it| it == CONTENT)
    });
    // A word says where it went.
    shows(&client, "where it went", |state| !state.toasts.is_empty());
    client.stop();
    runtime.block_on(server.shutdown()).expect("it stops");
}

fn messages(chat: &Chat) -> impl Iterator<Item = &Message> {
    chat.items.iter().filter_map(|item| match item {
        ChatItem::Message(message) => Some(&**message),
        _ => None,
    })
}

/// The number of the file that is sent, and how far it is saved.
fn attachment(chat: &Chat) -> Option<(u64, Transfer)> {
    messages(chat)
        .flat_map(|message| &message.attachments)
        .find_map(|attachment| match attachment {
            Attachment::File { id, download, .. } => Some((*id, *download)),
            Attachment::Image { .. } => None,
        })
}

/// The party loses the file while it is saved, and has it again when the user
/// tries once more.
#[test]
fn a_download_that_failed_goes_on_at_its_path_when_it_is_tried_again() {
    let runtime = Runtime::new().expect("a runtime");
    let (data, server_data, place) = (tempdir(), tempdir(), tempdir());
    let (server, link) = server(&runtime, server_data.path(), 200);
    let (phone, services) = with_files(place.path());
    let client = in_a_chat(data.path(), services, &link);
    let id = sends_a_file(&client, &phone);
    // The one file of the server, in the one directory of its files.
    let only_in = |directory: PathBuf| {
        let mut entries = fs::read_dir(directory).expect("a directory");
        entries
            .next()
            .expect("one entry")
            .expect("one entry")
            .path()
    };
    let kept = only_in(only_in(server_data.path().join("files")));
    let saves = |ends: Transfer| {
        client.model().dispatch(Command::DownloadAttachment(id));
        shows(&client, "the end of the download", |state| {
            attachment(&state.chat).is_some_and(|(_, download)| download == ends)
        });
    };

    fs::write(&kept, "").expect("the server lost it");
    saves(Transfer::Failed);
    let folder = place.path().join("Download");
    let unfinished = folder.join("minutes.txt.part");
    assert!(unfinished.exists(), "it is kept for a second try");
    // What had come of it, and a server whose file is good behind that alone:
    // a try from the start would get another file.
    let (came, comes) = CONTENT.split_at(CONTENT.len() / 2);
    fs::write(&unfinished, came).expect("half of it");
    fs::write(&kept, [&vec![0; came.len()], comes].concat()).expect("it is there");
    saves(Transfer::Done);
    let names: Vec<_> = fs::read_dir(&folder)
        .expect("the downloads")
        .map(|entry| entry.expect("a file").file_name())
        .collect();
    assert_eq!(names, ["minutes.txt"]);
    let saved = fs::read(folder.join("minutes.txt")).expect("the file");
    assert_eq!(saved, CONTENT);
    client.stop();
    runtime.block_on(server.shutdown()).expect("it stops");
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
    let (data, server_data, place) = (tempdir(), tempdir(), tempdir());
    let (server, link) = server(&runtime, server_data.path(), 200);
    let (phone, services) = with_files(place.path());
    let clock = Arc::new(Clock(AtomicI32::new(0)));
    let zone = Arc::new(Zone::new(clock.clone()));
    let services = Services {
        zone: Some(Arc::clone(&zone)),
        ..services
    };
    let client = in_a_chat(data.path(), services, &link);
    sends_a_file(&client, &phone);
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

/// The user leaves with the choice of the system still open.
#[test]
fn a_choice_that_is_open_does_not_keep_the_client_from_stopping() {
    let runtime = Runtime::new().expect("a runtime");
    let (data, server_data, place) = (tempdir(), tempdir(), tempdir());
    let (server, link) = server(&runtime, server_data.path(), 200);
    let (phone, services) = with_files(place.path());
    let client = in_a_chat(data.path(), services, &link);
    client.model().dispatch(Command::AttachFile);
    question(&phone);
    let stopping = Instant::now();
    client.stop();
    assert!(stopping.elapsed() < Duration::from_secs(2));
    runtime.block_on(server.shutdown()).expect("it stops");
}
