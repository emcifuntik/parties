//! The files of the phone, on their way into a party and back, against a real
//! server in this process.
#![cfg(not(target_os = "android"))]

#[path = "../../../crates/parties-phone/tests/common/chat.rs"]
mod chat;
#[path = "../../../crates/parties-phone/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chat::{in_a_chat, messages, soon};
use common::{server, shows, tempdir};
use parties_android::choices::Choices;
use parties_android::copies::{NotCopied, Provider, RESERVE};
use parties_android::downloads::Folder;
use parties_android::files::{Access, Files, FilesOfPhone, Wanted};
use parties_phone::client::{Client, Services};
use parties_ui::Command;
use parties_ui::model::{Attachment, Chat, Transfer};
use tokio::runtime::Runtime;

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
        files: Some(Arc::new(Files::new(files))),
        ..Services::default()
    };
    (phone, services)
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
