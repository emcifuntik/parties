//! The pictures kept on disk behind the window, end to end: an image of a
//! chat is fetched once and the next run of the client shows it without a
//! fetch; the Storage page says how much is kept, takes the limit and
//! empties the cache. What is on disk is sealed: the file of an image is
//! not the image, the next run counts it before it has signed in and
//! reads it only afterwards, and leaving the party removes it.
//!
//! The party is the real server in process, and what it served is counted
//! by the server. Two windows (their view models, without a window) sit in
//! it; the one that is looked at keeps its pictures in a folder of the
//! build's directory.

#![cfg(feature = "live")]

mod live_support;

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use live_support::real::{RealServer, TempDir};
use live_support::{Live, POLL, Setup, config, soon};
use parties_core::EngineConfig;
use parties_identity::JoinLink;
use parties_ui::Command;
use parties_ui::live::{FileRequest, LiveOptions, text};
use parties_ui::model::{
    Attachment, ChannelId, ChatItem, ListField, Prompt, SettingsPage, ShellState, StorageSettings,
    Transfer, View,
};

const MIB: u64 = 1024 * 1024;

/// What sealing adds to a file: a nonce of 12 bytes and a tag of 16.
const SEAL: u64 = 28;

/// A client with the identity of `seed`, which keeps pictures in `cache`
/// when there is one, and whose "attach a file" hands out `attach`.
async fn client(seed: u8, name: &'static str, cache: Option<&Path>, attach: Vec<PathBuf>) -> Live {
    Live::with(Setup {
        identity: Some(seed),
        name,
        options: LiveOptions {
            files: Some(Arc::new(
                move |request: &FileRequest, _: &dyn Fn()| match request {
                    FileRequest::Attach { .. } => attach.clone(),
                    _ => Vec::new(),
                },
            )),
            ..LiveOptions::default()
        },
        config: EngineConfig {
            picture_cache: cache.map(Path::to_owned),
            ..config()
        },
        ..Setup::default()
    })
    .await
}

/// Comes into a new server as its owner, with the first join code of the
/// server pasted into the join dialog.
async fn claim(live: &Live, server: &RealServer) {
    live.dispatch(Command::JoinWithCode);
    live.model
        .join_code_dialog_signal()
        .set(server.first_code());
    live.dispatch(Command::ContinueJoin);
    live.until("the party it owns", |state| {
        matches!(state.switcher.view, View::Party(_)) && state.party.owned
    })
    .await;
}

/// The owner makes a join code through the party menu; this is its link.
async fn invite(owner: &Live) -> JoinLink {
    owner.dispatch(Command::CreatePartyJoinCode);
    owner
        .until(
            "the dialog of a new join code",
            |state| matches!(&state.prompt, Some(Prompt::JoinCode(code)) if !code.is_made()),
        )
        .await;
    owner.dispatch(Command::AcceptPrompt);
    let state = owner
        .until(
            "the new join code",
            |state| matches!(&state.prompt, Some(Prompt::JoinCode(code)) if code.is_made()),
        )
        .await;
    let Some(Prompt::JoinCode(code)) = state.prompt else {
        unreachable!("the dialog shows the code");
    };
    owner.dispatch(Command::CancelPrompt);
    code.link.parse().expect("a join link")
}

/// Joins through a link pasted into the join dialog.
async fn join(live: &Live, link: &JoinLink) {
    live.dispatch(Command::JoinWithCode);
    live.model
        .join_code_dialog_signal()
        .set(link.to_uri().as_str().to_owned());
    live.dispatch(Command::ContinueJoin);
    live.until("the party it joined", |state| {
        matches!(state.switcher.view, View::Party(_)) && state.me.user.0 != 0
    })
    .await;
}

/// Opens a channel and waits until the window is on it.
async fn open(live: &Live, channel: ChannelId) {
    live.until("the channel in the list", |state| {
        state
            .text_channels
            .iter()
            .any(|listed| listed.id == channel)
    })
    .await;
    live.dispatch(Command::SelectChannel(channel));
    live.until("the channel", |state| state.chat.channel == channel)
        .await;
}

/// Whether the window draws the picture of the image of the message that
/// says `said`.
fn picture_drawn(state: &ShellState, said: &str) -> bool {
    state.chat.items.iter().any(|item| match item {
        ChatItem::Message(message) => {
            message.text == said
                && matches!(
                    message.attachments.first(),
                    Some(Attachment::Image {
                        picture: Some(_),
                        ..
                    })
                )
        }
        _ => false,
    })
}

/// How many transfer streams the server has served so far: uploads and
/// downloads alike.
fn transfers_started(server: &RealServer) -> u64 {
    server
        .server
        .metrics_text()
        .lines()
        .find_map(|line| line.strip_prefix("parties_transfers_total{result=\"started\"} "))
        .and_then(|count| count.trim().parse().ok())
        .expect("the counter of the transfers")
}

/// Every file under `dir`.
fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![dir.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found
}

/// The pictures under `dir`: every file but the marks of the folders of
/// the servers.
fn pictures_in(dir: &Path) -> Vec<PathBuf> {
    files_in(dir)
        .into_iter()
        .filter(|file| file.file_name().is_some_and(|name| name != "key-check"))
        .collect()
}

/// Goes to the Storage page and waits until it says `kept`.
async fn storage_says(live: &Live, kept: &str) -> StorageSettings {
    live.dispatch(Command::ShowView(View::Settings));
    live.dispatch(Command::ShowSettingsPage(SettingsPage::Storage));
    live.until(&format!("the Storage page saying {kept:?}"), |state| {
        state.settings_page == SettingsPage::Storage && state.storage.pictures_kept == kept
    })
    .await
    .storage
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_next_run_shows_an_image_without_a_fetch_until_the_cache_is_cleared() {
    let dir = TempDir::new("live-cache");
    let cache = dir.path().join("cache").join("pictures");
    let server = RealServer::start(220);

    // The owner posts a photograph in a text channel.
    let photo = dir.file("holiday.png");
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_fn(800, 600, |x, y| {
        image::Rgba([(x / 4) as u8, (y / 3) as u8, 90, 255])
    }))
    .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
    .expect("a PNG");
    std::fs::write(&photo, &png).expect("the file is written");
    let mila = client(9, "Mila", None, vec![photo]).await;
    claim(&mila, &server).await;
    mila.dispatch(Command::AskCreateChannel { voice: false });
    mila.model.prompt_name_signal().set("kitchen".to_owned());
    mila.dispatch(Command::AcceptPrompt);
    let kitchen = mila
        .until("the new channel", |state| {
            state
                .text_channels
                .iter()
                .any(|listed| listed.name == "kitchen")
        })
        .await
        .text_channels
        .iter()
        .find(|listed| listed.name == "kitchen")
        .map(|listed| listed.id)
        .expect("the channel is listed");
    open(&mila, kitchen).await;
    // A chat that was opened a moment ago takes no file until its first
    // page is there: she asks until it does. Asking twice attaches the
    // same file twice, which is one file to the party and to the cache.
    soon(async {
        'attached: loop {
            mila.dispatch(Command::AttachFile);
            for _ in 0..100 {
                if !mila.state().chat.uploads.is_empty() {
                    break 'attached;
                }
                tokio::time::sleep(POLL).await;
            }
        }
    })
    .await;
    mila.until("the upload", |state| {
        state
            .chat
            .uploads
            .iter()
            .all(|upload| upload.state == Transfer::Done)
    })
    .await;
    soon(async {
        loop {
            mila.model.draft_signal().set("from the trip".to_owned());
            mila.dispatch(Command::SendDraft);
            if mila.state().draft.is_empty() {
                break;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    mila.until("her own picture", |state| {
        picture_drawn(state, "from the trip")
    })
    .await;
    let link = invite(&mila).await;
    let again = server.link(None);

    // The first run of a second member, who keeps pictures on disk: the
    // Storage page says that nothing is kept yet.
    let jonas = client(10, "Jonas", Some(&cache), Vec::new()).await;
    let page = storage_says(&jonas, StorageSettings::nothing_kept()).await;
    assert_eq!(
        page,
        StorageSettings {
            picture_limit: "256 MB".to_owned(),
            pictures_kept: StorageSettings::nothing_kept().to_owned(),
            can_clear: false,
            keeps_pictures: true,
        }
    );
    assert!(
        !cache.exists(),
        "nothing is created before something is kept"
    );
    // "Clear" has nothing to clear.
    jonas.dispatch(Command::ClearPictureCache);
    jonas.settled().await;

    // He joins and looks at the channel: the image is fetched and drawn.
    let before = transfers_started(&server);
    join(&jonas, &link).await;
    open(&jonas, kitchen).await;
    jonas
        .until("the picture", |state| picture_drawn(state, "from the trip"))
        .await;
    let fetched = transfers_started(&server);
    assert_eq!(fetched, before + 1);
    // The page says what is kept: the file the party served, as long as
    // it is on disk, which is a little longer than the image.
    let kept = format!("{} in 1 picture", text::size(png.len() as u64 + SEAL));
    let page = storage_says(&jonas, &kept).await;
    assert!(page.can_clear);
    let files = pictures_in(&cache);
    assert_eq!(files.len(), 1, "{files:?}");
    // The file is not the image, holds no stretch of it, and its name
    // is not made of the hash of the image.
    let held = std::fs::read(&files[0]).expect("the file");
    assert_eq!(held.len() as u64, png.len() as u64 + SEAL);
    assert!(
        !png.windows(16)
            .step_by(16)
            .any(|part| held.windows(16).any(|window| window == part)),
        "the file holds bytes of the image"
    );
    let name = files[0]
        .file_name()
        .expect("a name")
        .to_string_lossy()
        .into_owned();
    assert_eq!(name.len(), 64);
    jonas.core.stop().await;

    // The next run: the same user, the same folder, nothing in memory.
    // Before it has signed in the page counts what is kept, and nothing
    // of it is read or shown.
    let jonas = client(10, "Jonas", Some(&cache), Vec::new()).await;
    let page = storage_says(&jonas, &kept).await;
    assert!(page.can_clear);
    assert!(jonas.state().chat.items.is_empty());
    assert_eq!(std::fs::read(&files[0]).expect("the file"), held);
    // Signed in, the image is drawn, and the party was asked for no
    // file.
    join(&jonas, &again).await;
    open(&jonas, kitchen).await;
    jonas
        .until("the picture, from the disk", |state| {
            picture_drawn(state, "from the trip")
        })
        .await;
    assert_eq!(transfers_started(&server), fetched);
    let page = storage_says(&jonas, &kept).await;
    assert!(page.can_clear && page.keeps_pictures);

    // "Clear": the page says that nothing is kept, the button has nothing
    // more to do, and the folder holds no file.
    jonas.dispatch(Command::ClearPictureCache);
    let state = jonas
        .until("an empty cache", |state| {
            state.storage.pictures_kept == StorageSettings::nothing_kept()
        })
        .await;
    assert!(!state.storage.can_clear);
    jonas.settled().await;
    assert!(files_in(&cache).is_empty());
    // Nothing was fetched for it, and no notice was needed.
    assert_eq!(transfers_started(&server), fetched);
    assert!(state.toasts.is_empty(), "{:?}", state.toasts);
    jonas.core.stop().await;

    // The run after that fetches the image again, once, and keeps it.
    let jonas = client(10, "Jonas", Some(&cache), Vec::new()).await;
    join(&jonas, &again).await;
    open(&jonas, kitchen).await;
    jonas
        .until("the picture, fetched again", |state| {
            picture_drawn(state, "from the trip")
        })
        .await;
    assert_eq!(transfers_started(&server), fetched + 1);
    soon(async {
        while pictures_in(&cache).len() != 1 {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;

    // He leaves the party: what was kept of it is gone when the party is
    // off the list, and the page says that nothing is kept.
    jonas.dispatch(Command::AskLeaveParty);
    assert!(matches!(jonas.state().prompt, Some(Prompt::Confirm(_))));
    jonas.dispatch(Command::AcceptPrompt);
    jonas
        .until("Home without the party", |state| {
            state.home.parties.is_empty() && state.switcher.view == View::Home
        })
        .await;
    assert!(files_in(&cache).is_empty(), "{:?}", files_in(&cache));
    let page = storage_says(&jonas, StorageSettings::nothing_kept()).await;
    assert!(!page.can_clear && page.keeps_pictures);

    jonas.core.stop().await;
    mila.core.stop().await;
    server.shutdown().await;
}

/// Writes a file of the cache into `dir` by hand, as an earlier run with
/// some party left it: `len` bytes in the folder of a server, under a
/// name of 64 hexadecimal digits made of `mark`, last used at `used`.
/// Nobody has the key of such a file, and nothing reads it: it is
/// counted and removed by its name.
fn plant(dir: &Path, mark: u8, len: u64, used: u64) -> PathBuf {
    let name = format!("{mark:02x}").repeat(32);
    let folder = dir.join("5e".repeat(16)).join(&name[..2]);
    std::fs::create_dir_all(&folder).expect("a folder");
    let path = folder.join(name);
    let file = std::fs::File::create(&path).expect("a file");
    file.set_len(len).expect("a length");
    file.set_modified(std::time::UNIX_EPOCH + core::time::Duration::from_secs(used))
        .expect("a time");
    path
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_limit_is_chosen_from_a_list_and_a_lower_one_shrinks_the_cache_at_once() {
    let dir = TempDir::new("live-cache-limit");
    let cache = dir.path().join("pictures");
    // Nine files of 8 MiB from earlier runs; the fourth was used longest
    // ago.
    let planted: Vec<PathBuf> = (0..9_u8)
        .map(|mark| {
            let used = if mark == 3 {
                1_000
            } else {
                5_000 + u64::from(mark)
            };
            plant(&cache, mark + 1, 8 * MIB, used)
        })
        .collect();

    let live = client(10, "Jonas", Some(&cache), Vec::new()).await;
    let page = storage_says(&live, "72.0 MB in 9 pictures").await;
    assert_eq!(page.picture_limit, "256 MB");
    assert!(page.can_clear);

    // The field opens the list of limits, with the one in use marked.
    live.dispatch(Command::OpenList(ListField::PictureCacheLimit));
    let list = live.state().open_list.expect("the list is open");
    assert_eq!(list.field, ListField::PictureCacheLimit);
    let labels: Vec<&str> = list
        .options
        .iter()
        .map(|option| option.label.as_str())
        .collect();
    assert_eq!(
        labels,
        [
            "64 MB", "128 MB", "256 MB", "512 MB", "1 GB", "2 GB", "4 GB"
        ]
    );
    let marked: Vec<bool> = list.options.iter().map(|option| option.selected).collect();
    assert_eq!(marked, [false, false, true, false, false, false, false]);

    // The smallest: the field says so at once, and the cache is within it
    // as soon as the setting is written. The file used longest ago went.
    live.dispatch(Command::ChooseListOption(0));
    let state = live.state();
    assert_eq!(state.storage.picture_limit, "64 MB");
    assert_eq!(state.open_list, None);
    live.until("a smaller cache", |state| {
        state.storage.pictures_kept == "64.0 MB in 8 pictures"
    })
    .await;
    live.settled().await;
    let there: Vec<bool> = planted.iter().map(|path| path.exists()).collect();
    assert_eq!(
        there,
        [true, true, true, false, true, true, true, true, true]
    );
    assert_eq!(
        live.store(|store| store.storage_settings())
            .await
            .expect("the settings")
            .picture_cache_mib,
        64
    );

    // A larger one brings nothing back and removes nothing.
    live.dispatch(Command::OpenList(ListField::PictureCacheLimit));
    live.dispatch(Command::ChooseListOption(4));
    assert_eq!(live.state().storage.picture_limit, "1 GB");
    live.settled().await;
    assert_eq!(files_in(&cache).len(), 8);
    assert_eq!(live.state().storage.pictures_kept, "64.0 MB in 8 pictures");

    // "Clear" empties it.
    live.dispatch(Command::ClearPictureCache);
    live.until("an empty cache", |state| {
        state.storage.pictures_kept == StorageSettings::nothing_kept() && !state.storage.can_clear
    })
    .await;
    live.settled().await;
    assert!(files_in(&cache).is_empty());
    // The limit is still the user's.
    assert_eq!(live.state().storage.picture_limit, "1 GB");
    live.core.stop().await;

    // The next run starts with the limit the database kept... which, for
    // the client of a test, is in memory: the default again.
    let live = client(10, "Jonas", Some(&cache), Vec::new()).await;
    let page = storage_says(&live, StorageSettings::nothing_kept()).await;
    assert_eq!(page.picture_limit, "256 MB");
    live.core.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_that_keeps_no_pictures_says_so_and_offers_nothing() {
    let live = client(10, "Jonas", None, Vec::new()).await;
    let page = storage_says(&live, StorageSettings::not_kept()).await;
    assert_eq!(
        page,
        StorageSettings {
            picture_limit: "256 MB".to_owned(),
            pictures_kept: StorageSettings::not_kept().to_owned(),
            can_clear: false,
            keeps_pictures: false,
        }
    );
    // The list does not open, and "Clear" does nothing.
    live.dispatch(Command::OpenList(ListField::PictureCacheLimit));
    assert_eq!(live.state().open_list, None);
    live.dispatch(Command::ClearPictureCache);
    live.settled().await;
    assert_eq!(live.state().storage, page);
    assert!(live.state().toasts.is_empty());
    live.core.stop().await;
}
