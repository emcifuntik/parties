//! The pictures kept on disk, end to end, against the real server
//! (`docs/rust-rewrite/08-client-design.md` sections 2 and 6.4): a profile
//! picture and an image of a message are fetched once, and neither the
//! next entry to the party nor the next run of the client fetches them
//! again. What the server served is counted by the server.
//!
//! What is on disk is sealed with a key the server gives at sign-in: no
//! file holds the bytes of a picture or is named by its hash, nothing is
//! read without the key, a file that was changed, cut short or moved is
//! fetched again, and the folder of a server goes when the member is
//! kicked, banned or leaves. The key itself is in no line of the log and
//! in nothing the engine prints of itself.

mod support;

use core::fmt::Write as _;
use core::time::Duration;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use parties_core::{
    CacheUsage, Connect, ConnectionState, DisconnectReason, EngineConfig, InlineLookup, NewMessage,
    NewUpload, PictureHash, PictureLookup, ServerRef, SessionHandle,
};
use parties_proto::bytes::Bytes;
use parties_proto::v2::{self, ChannelKind};
use parties_store::settings::StorageSettings;
use support::real::{RealServer, TempDir};
use support::{Client, config, soon, wait_for};

const MIB: u64 = 1024 * 1024;

/// How often a test looks again at something that has no channel to wait
/// on. Each such wait is bounded by [`soon`].
const LOOK: Duration = Duration::from_millis(10);

/// What sealing adds to a file: a nonce of 12 bytes and a tag of 16.
const SEAL: u64 = 28;

// ---------------------------------------------------------------------
// The log of the test process
// ---------------------------------------------------------------------

/// Every event and every span of the process, at every level, as text:
/// the engine and the server of a test run in this process, so this is
/// the log of both.
struct Capture {
    text: Mutex<String>,
    spans: AtomicU64,
}

struct Fields<'a>(&'a mut String);

impl tracing::field::Visit for Fields<'_> {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn core::fmt::Debug) {
        let _ = write!(self.0, " {}={value:?}", field.name());
    }
}

impl Capture {
    fn line(&self, metadata: &tracing::Metadata<'_>, record: impl FnOnce(&mut Fields<'_>)) {
        let mut line = format!("{} {}", metadata.level(), metadata.target());
        record(&mut Fields(&mut line));
        line.push('\n');
        self.text.lock().expect("the log").push_str(&line);
    }

    fn text(&self) -> String {
        self.text.lock().expect("the log").clone()
    }
}

impl tracing::Subscriber for &'static Capture {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        self.line(span.metadata(), |fields| span.record(fields));
        tracing::span::Id::from_u64(self.spans.fetch_add(1, Ordering::Relaxed) + 1)
    }

    fn record(&self, _: &tracing::span::Id, values: &tracing::span::Record<'_>) {
        let mut line = String::from("RECORD");
        values.record(&mut Fields(&mut line));
        line.push('\n');
        self.text.lock().expect("the log").push_str(&line);
    }

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        self.line(event.metadata(), |fields| event.record(fields));
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// The log of this process, captured from the first call on. Every test
/// of this file starts it, so that the one that reads it has all of it.
fn log() -> &'static Capture {
    static LOG: OnceLock<&'static Capture> = OnceLock::new();
    LOG.get_or_init(|| {
        let capture: &'static Capture = Box::leak(Box::new(Capture {
            text: Mutex::new(String::new()),
            spans: AtomicU64::new(0),
        }));
        tracing::subscriber::set_global_default(capture)
            .expect("nothing else of this file sets a subscriber");
        capture
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Whether `text` holds any eight bytes in a row of `secret`, in one of
/// the forms a program prints bytes in: hexadecimal digits in either
/// case, the list of numbers `Debug` prints for a slice, or the escaped
/// string `Debug` prints for `Bytes`.
fn shows(text: &str, secret: &[u8]) -> bool {
    let lower = text.to_lowercase();
    secret.windows(8).any(|window| {
        let numbers: Vec<String> = window.iter().map(u8::to_string).collect();
        let escaped = format!("{:?}", Bytes::copy_from_slice(window));
        let escaped = escaped
            .strip_prefix("b\"")
            .and_then(|rest| rest.strip_suffix('"'))
            .expect("the form of Bytes");
        lower.contains(&hex(window)) || text.contains(&numbers.join(", ")) || text.contains(escaped)
    })
}

struct Seat {
    client: Client,
    handle: SessionHandle,
}

/// Signs a client in, and gives the handle of the session.
async fn enter(client: &Client, reference: ServerRef) -> SessionHandle {
    let session = match soon(client.engine.connect(reference))
        .await
        .expect("the server admits the session")
    {
        Connect::Connected(session) => session,
        Connect::TrustNeeded(_) => panic!("a link vouches for the key"),
    };
    client.engine.session(session).expect("the session")
}

async fn seat(client: Client, reference: ServerRef) -> Seat {
    let handle = enter(&client, reference).await;
    Seat { client, handle }
}

/// A file that starts as a PNG of 256 by 256 pixels does. Neither the
/// engine nor the server decodes a picture: both read its header.
fn profile_picture() -> Bytes {
    let mut picture = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    picture.extend_from_slice(&13_u32.to_be_bytes());
    picture.extend_from_slice(b"IHDR");
    picture.extend_from_slice(&256_u32.to_be_bytes());
    picture.extend_from_slice(&256_u32.to_be_bytes());
    picture.resize(40_000, 0x5A);
    Bytes::from(picture)
}

/// The bytes of an image of a message. The engine does not look at what
/// they are.
fn image() -> Bytes {
    let mut bytes = Vec::new();
    for n in 0..50_000_u32 {
        bytes.extend_from_slice(&n.wrapping_mul(2_654_435_761).to_le_bytes());
    }
    Bytes::from(bytes)
}

/// A party with an owner who has a profile picture and posted an image.
struct Party {
    server: RealServer,
    owner: Seat,
    link: ServerRef,
    picture: Bytes,
    picture_hash: PictureHash,
    image: Bytes,
    attachment: v2::Attachment,
}

impl Party {
    async fn start(seed: u8) -> Self {
        log();
        let server = RealServer::start(seed);
        let link = ServerRef::link(&server.link(None)).expect("a link");
        let owner = seat(
            Client::new(9),
            link.clone()
                .with_display_name("Mila")
                .with_join_code(server.owner_code()),
        )
        .await;

        let picture = profile_picture();
        let update = soon(owner.client.engine.set_picture(picture.clone()))
            .await
            .expect("a picture");
        let picture_hash = update.hash.expect("a hash");
        assert_eq!(update.sessions[0].1, Ok(()));

        let room = soon(owner.handle.request(v2::CreateChannel {
            kind: ChannelKind::Text as i32,
            name: "kitchen".to_owned(),
            ..v2::CreateChannel::default()
        }))
        .await
        .expect("a channel")
        .id;
        soon(owner.handle.open_chat(room)).await.expect("opens");
        let image = image();
        let upload = soon(owner.handle.upload(
            room,
            NewUpload::bytes("view.png", image.clone()).with_media_type("image/png"),
        ))
        .await
        .expect("the upload starts");
        soon(owner.handle.send_message(
            room,
            NewMessage {
                text: "the view".to_owned(),
                attachments: vec![upload],
                ..NewMessage::default()
            },
        ))
        .await
        .expect("queued");
        let mut reader = owner.handle.reader();
        let state = wait_for(&mut reader, |state| {
            state.transfers.is_empty()
                && state.chats.get(room).is_some_and(|chat| {
                    chat.messages
                        .values()
                        .any(|row| row.key.server_id().is_some() && !row.attachments.is_empty())
                })
        })
        .await;
        let attachment = state
            .chats
            .get(room)
            .expect("the chat")
            .messages
            .values()
            .find_map(|row| row.attachments.first().cloned())
            .expect("the image");
        assert_eq!(attachment.size, image.len() as u64);

        Self {
            server,
            owner,
            link,
            picture,
            picture_hash,
            image,
            attachment,
        }
    }

    /// What a member who comes in for the first time connects with: the
    /// link, with a join code of the owner's.
    async fn invitation(&self) -> ServerRef {
        let code = soon(self.owner.handle.request(v2::CreateJoinCode::default()))
            .await
            .expect("a join code")
            .code;
        self.link
            .clone()
            .with_display_name("Jonas")
            .with_join_code(support::real::secret(&code))
    }

    /// A member comes in for the first time, with a join code.
    async fn admit(&self, client: Client) -> Seat {
        seat(client, self.invitation().await).await
    }

    /// A member comes in again.
    async fn readmit(&self, client: Client) -> Seat {
        seat(client, self.link.clone().with_display_name("Jonas")).await
    }

    /// The member's window shows the owner's picture and the image: both
    /// are asked for until the engine has them, as a window does.
    async fn show(&self, member: &Seat) {
        self.show_in(&member.handle).await;
    }

    /// The same, for one session of a client that has several.
    async fn show_in(&self, member: &SessionHandle) {
        let owner = self.owner.handle.state().user_id;
        let mut reader = member.reader();
        wait_for(&mut reader, |state| {
            state
                .member(owner)
                .is_some_and(|row| row.picture_sha512.as_ref() == self.picture_hash.as_bytes())
        })
        .await;
        soon(async {
            loop {
                match member.picture(self.picture_hash) {
                    PictureLookup::Ready(picture) => {
                        assert_eq!(picture.bytes, self.picture);
                        break;
                    }
                    PictureLookup::Pending => tokio::time::sleep(LOOK).await,
                    other => panic!("the picture is to be had, not {other:?}"),
                }
            }
        })
        .await;
        soon(async {
            loop {
                match member.inline_attachment(&self.attachment) {
                    InlineLookup::Ready(bytes) => {
                        assert_eq!(bytes, self.image);
                        break;
                    }
                    InlineLookup::Pending => tokio::time::sleep(LOOK).await,
                    InlineLookup::Unavailable => panic!("the image is to be had"),
                }
            }
        })
        .await;
    }

    /// What the server served so far: requests for profile pictures it
    /// answered, and transfer streams it took (uploads and downloads
    /// alike).
    fn served(&self) -> Served {
        let text = self.server.server.metrics_text();
        let value = |line_start: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(line_start))
                .map_or(0, |rest| rest.trim().parse::<u64>().expect("a count"))
        };
        Served {
            pictures: value("parties_requests_total{kind=\"FetchPicture\",status=\"ok\"}"),
            streams: value("parties_transfers_total{result=\"started\"}"),
        }
    }

    async fn stop(self) {
        drop(self.owner);
        self.server.shutdown().await;
    }

    /// Stops the party, and says what its cache key was.
    async fn stop_reading_cache_key(self) -> Vec<u8> {
        drop(self.owner);
        self.server.shutdown_reading_cache_key().await
    }

    /// The owner removes a member: kicks, or bans.
    async fn remove(&self, member: u64, ban: bool) {
        if ban {
            soon(self.owner.handle.request(v2::BanMember {
                user_id: member,
                ..v2::BanMember::default()
            }))
            .await
            .expect("banned");
        } else {
            soon(
                self.owner
                    .handle
                    .request(v2::KickMember { user_id: member }),
            )
            .await
            .expect("kicked");
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Served {
    pictures: u64,
    streams: u64,
}

/// A client that keeps pictures in `dir`.
fn keeping(seed: u8, dir: &Path) -> Client {
    Client::with_config(
        seed,
        EngineConfig {
            picture_cache: Some(dir.to_owned()),
            ..config()
        },
    )
}

/// Waits until the cache on disk of a client holds `files` files.
async fn kept(client: &Client, files: usize) -> CacheUsage {
    soon(async {
        loop {
            let usage = client
                .engine
                .picture_cache()
                .usage()
                .expect("the client keeps pictures");
            if usage.files == files {
                return usage;
            }
            tokio::time::sleep(LOOK).await;
        }
    })
    .await
}

/// Waits until the cache on disk of a client has written `stored` files
/// in this run.
async fn stored(client: &Client, stored: u64) {
    soon(async {
        while client.engine.picture_cache().counters().stored < stored {
            tokio::time::sleep(LOOK).await;
        }
    })
    .await;
}

/// The folders right under `dir`: one for each server the cache holds
/// something of.
fn folders_in(dir: &Path) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    found.sort();
    found
}

/// The pictures under `dir`: every file but the marks of the folders.
fn pictures_in(dir: &Path) -> Vec<PathBuf> {
    files_in(dir)
        .into_iter()
        .filter(|file| file.file_name().is_some_and(|name| name != "key-check"))
        .collect()
}

/// Whether `file` holds any 16 bytes in a row of `content`, looking at
/// every 64th place of the content: enough for content that was stored
/// as it is, or in pieces.
fn holds_a_run_of(file: &[u8], content: &[u8]) -> bool {
    content
        .windows(16)
        .step_by(64)
        .any(|wanted| file.windows(16).any(|found| found == wanted))
}

/// Checks that nothing under `dir` tells what the party's two pictures
/// are: no file holds their bytes, and no name is, or is part of, the
/// hash of one, which is what a file was named by before the files were
/// sealed.
fn tells_nothing(dir: &Path, party: &Party) {
    let hashes = [
        hex(PictureHash::of(&party.picture).as_bytes()),
        hex(PictureHash::of(&party.image).as_bytes()),
    ];
    for file in files_in(dir) {
        let held = std::fs::read(&file).expect("the file");
        for content in [&party.picture, &party.image] {
            assert!(held != **content, "{} is a picture", file.display());
            assert!(
                !holds_a_run_of(&held, content),
                "{} holds bytes of a picture",
                file.display()
            );
        }
        let relative = file.strip_prefix(dir).expect("under the folder");
        for part in relative.iter() {
            let part = part.to_string_lossy();
            for hash in &hashes {
                assert_eq!(hash.len(), 128);
                assert_ne!(&*part, hash, "a file is named by the hash of its content");
                assert!(
                    part.len() <= 2 || !hash.contains(&*part),
                    "{part} is a part of a content hash"
                );
                assert!(!part.contains(&hash[..16]) && !part.contains(&hash[112..]));
            }
        }
    }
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
    found.sort();
    found
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn entering_a_party_again_fetches_nothing() {
    let dir = TempDir::new("cache-again");
    let party = Party::start(210).await;
    let before = party.served();

    let jonas = party.admit(keeping(10, dir.path())).await;
    party.show(&jonas).await;
    // One request for the picture, one stream for the image.
    let first = party.served();
    assert_eq!(first.pictures, before.pictures + 1);
    assert_eq!(first.streams, before.streams + 1);
    let usage = kept(&jonas.client, 2).await;
    // What the folder holds: both, and what sealing adds to each.
    assert_eq!(
        usage.bytes,
        (party.picture.len() + party.image.len()) as u64 + 2 * SEAL
    );
    assert_eq!(usage.limit, 256 * MIB);
    tells_nothing(dir.path(), &party);

    // Leave, and enter again: both are shown, and the server served
    // nothing more.
    let client = jonas.client;
    assert!(client.engine.disconnect(jonas.handle.id()).await);
    let jonas = party.readmit(client).await;
    party.show(&jonas).await;
    assert_eq!(party.served(), first);
    assert_eq!(jonas.handle.chat_diagnostics(), Default::default());

    drop(jonas);
    party.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_next_run_of_the_client_fetches_nothing() {
    let dir = TempDir::new("cache-run");
    let party = Party::start(211).await;

    let jonas = party.admit(keeping(10, dir.path())).await;
    party.show(&jonas).await;
    kept(&jonas.client, 2).await;
    let first = party.served();
    // One folder, of the one server: two files with names of 64 digits,
    // each as long as a picture and what sealing adds, and the mark of
    // the folder. Nothing of it tells which pictures they are.
    let folders = folders_in(dir.path());
    assert_eq!(folders.len(), 1, "{folders:?}");
    assert_eq!(folders[0].len(), 32);
    let files = pictures_in(dir.path());
    assert_eq!(files.len(), 2, "{files:?}");
    assert_eq!(files_in(dir.path()).len(), 3);
    let mut lengths = Vec::new();
    for file in &files {
        let name = file.file_name().expect("a name").to_string_lossy();
        assert_eq!(name.len(), 64);
        lengths.push(std::fs::metadata(file).expect("the file").len());
    }
    lengths.sort_unstable();
    assert_eq!(
        lengths,
        [
            party.picture.len() as u64 + SEAL,
            party.image.len() as u64 + SEAL
        ]
    );
    tells_nothing(dir.path(), &party);
    let before: Vec<Vec<u8>> = files
        .iter()
        .map(|file| std::fs::read(file).expect("the file"))
        .collect();
    // The client ends.
    assert!(jonas.client.engine.disconnect(jonas.handle.id()).await);
    jonas.client.engine.close().await;
    drop(jonas);

    // The same user starts the client again, on the same folder: a new
    // engine with nothing in memory. Until it has signed in it has no
    // key: the files are counted, and none is read.
    let client = keeping(10, dir.path());
    let usage = kept(&client, 2).await;
    assert_eq!(
        usage.bytes,
        (party.picture.len() + party.image.len()) as u64 + 2 * SEAL
    );
    assert_eq!(client.engine.picture_cache().counters(), Default::default());
    assert_eq!(pictures_in(dir.path()), files);

    // Signed in, it shows both without a fetch.
    let jonas = party.readmit(client).await;
    party.show(&jonas).await;
    assert_eq!(party.served(), first);
    let counters = jonas.client.engine.picture_cache().counters();
    assert_eq!((counters.hits, counters.misses), (2, 0));
    assert_eq!((counters.stored, counters.rejected), (0, 0));
    assert_eq!(kept(&jonas.client, 2).await.files, 2);
    // Reading changed nothing of what the folder holds.
    let after: Vec<Vec<u8>> = pictures_in(dir.path())
        .iter()
        .map(|file| std::fs::read(file).expect("the file"))
        .collect();
    assert_eq!(after, before);

    drop(jonas);
    party.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_that_was_changed_on_disk_is_not_shown_and_is_fetched_again() {
    let dir = TempDir::new("cache-tamper");
    let party = Party::start(212).await;

    let jonas = party.admit(keeping(10, dir.path())).await;
    party.show(&jonas).await;
    kept(&jonas.client, 2).await;
    let first = party.served();
    assert!(jonas.client.engine.disconnect(jonas.handle.id()).await);
    jonas.client.engine.close().await;
    drop(jonas);

    // Between two runs somebody changes one bit of the picture on disk,
    // and cuts the image short.
    for file in pictures_in(dir.path()) {
        let mut bytes = std::fs::read(&file).expect("the file");
        if bytes.len() as u64 == party.picture.len() as u64 + SEAL {
            let middle = bytes.len() / 2;
            bytes[middle] ^= 1;
        } else {
            bytes.truncate(bytes.len() / 2);
        }
        std::fs::write(&file, bytes).expect("written over");
    }

    // The next run shows what the party serves, not what the disk held:
    // `show` compares the bytes. Both were fetched again.
    let jonas = party.readmit(keeping(10, dir.path())).await;
    party.show(&jonas).await;
    let again = party.served();
    assert_eq!(again.pictures, first.pictures + 1);
    assert_eq!(again.streams, first.streams + 1);
    let counters = jonas.client.engine.picture_cache().counters();
    assert_eq!((counters.hits, counters.rejected), (0, 2));
    // And the folder holds both again, whole: the run after this one
    // fetches nothing.
    stored(&jonas.client, 2).await;
    assert_eq!(pictures_in(dir.path()).len(), 2);
    tells_nothing(dir.path(), &party);
    assert!(jonas.client.engine.disconnect(jonas.handle.id()).await);
    jonas.client.engine.close().await;
    drop(jonas);
    let jonas = party.readmit(keeping(10, dir.path())).await;
    party.show(&jonas).await;
    assert_eq!(party.served(), again);

    drop(jonas);
    party.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_that_changed_places_are_not_shown_and_are_fetched_again() {
    let dir = TempDir::new("cache-moved");
    let party = Party::start(215).await;

    let jonas = party.admit(keeping(10, dir.path())).await;
    party.show(&jonas).await;
    kept(&jonas.client, 2).await;
    let first = party.served();
    assert!(jonas.client.engine.disconnect(jonas.handle.id()).await);
    jonas.client.engine.close().await;
    drop(jonas);

    // Between two runs somebody gives each of the two files the name of
    // the other. Both are whole, and sealed with the right key.
    let files = pictures_in(dir.path());
    assert_eq!(files.len(), 2);
    let held: Vec<Vec<u8>> = files
        .iter()
        .map(|file| std::fs::read(file).expect("the file"))
        .collect();
    std::fs::write(&files[0], &held[1]).expect("written over");
    std::fs::write(&files[1], &held[0]).expect("written over");

    // Neither is shown as the other: `show` compares the bytes. Both
    // went, and both were fetched again.
    let jonas = party.readmit(keeping(10, dir.path())).await;
    party.show(&jonas).await;
    let again = party.served();
    assert_eq!(again.pictures, first.pictures + 1);
    assert_eq!(again.streams, first.streams + 1);
    let counters = jonas.client.engine.picture_cache().counters();
    assert_eq!((counters.hits, counters.rejected), (0, 2));
    stored(&jonas.client, 2).await;
    assert_eq!(pictures_in(dir.path()), files);

    drop(jonas);
    party.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn emptying_the_cache_makes_the_next_entry_fetch_again() {
    let dir = TempDir::new("cache-clear");
    let party = Party::start(213).await;

    let jonas = party.admit(keeping(10, dir.path())).await;
    party.show(&jonas).await;
    kept(&jonas.client, 2).await;
    let first = party.served();

    let control = jonas.client.engine.picture_cache();
    let mut watched = control.watch().expect("the client keeps pictures");
    watched.borrow_and_update();
    let usage = soon(control.clear()).await.expect("emptied");
    assert_eq!((usage.files, usage.bytes), (0, 0));
    assert_eq!(usage.limit, 256 * MIB);
    assert!(files_in(dir.path()).is_empty());
    assert!(folders_in(dir.path()).is_empty());
    assert!(watched.has_changed().expect("the cache lives"));
    // Nothing was fetched for it.
    assert_eq!(party.served(), first);

    // The next entry fetches both again, and keeps them again.
    let client = jonas.client;
    assert!(client.engine.disconnect(jonas.handle.id()).await);
    let jonas = party.readmit(client).await;
    party.show(&jonas).await;
    let again = party.served();
    assert_eq!(again.pictures, first.pictures + 1);
    assert_eq!(again.streams, first.streams + 1);
    kept(&jonas.client, 2).await;
    assert_eq!(pictures_in(dir.path()).len(), 2);

    drop(jonas);
    party.stop().await;
}

/// Writes a file of the cache into `dir` by hand, as an earlier run with
/// some server left it: `len` bytes in the folder of a server (one for
/// the even marks, one for the odd), under a name of 64 digits that
/// depends on `mark`, last used at `used`. Nobody has the key of such a
/// file, and nothing reads it: it is counted and removed by its name.
fn plant(dir: &Path, mark: u8, len: u64, used: u64) -> PathBuf {
    let name = hex(&PictureHash::of(&[mark]).as_bytes()[..32]);
    let server = hex(&[0xA0 | (mark & 1); 16]);
    let folder = dir.join(server).join(&name[..2]);
    std::fs::create_dir_all(&folder).expect("a folder");
    let path = folder.join(name);
    let file = std::fs::File::create(&path).expect("a file");
    file.set_len(len).expect("a length");
    file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(used))
        .expect("a time");
    path
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lowered_limit_shrinks_the_folder_at_once() {
    let dir = TempDir::new("cache-limit");
    // Nine files of 8 MiB from earlier runs: 72 MiB. The third was used
    // longest ago, then the first.
    let planted: Vec<PathBuf> = (0..9_u8)
        .map(|mark| {
            let used = match mark {
                2 => 1_000,
                0 => 2_000,
                other => 10_000 + u64::from(other),
            };
            plant(dir.path(), mark, 8 * MIB, used)
        })
        .collect();

    let client = keeping(10, dir.path());
    let usage = kept(&client, 9).await;
    assert_eq!((usage.bytes, usage.limit), (72 * MIB, 256 * MIB));

    // The setting goes down to its floor: when the write returns the
    // folder is within it, and the file used longest ago is the one that
    // went.
    client
        .store(|store| {
            store.set_storage_settings(&StorageSettings {
                picture_cache_mib: 64,
            })
        })
        .await
        .expect("stored");
    let usage = client.engine.picture_cache().usage().expect("kept");
    assert_eq!(
        usage,
        CacheUsage {
            files: 8,
            bytes: 64 * MIB,
            limit: 64 * MIB
        }
    );
    let there: Vec<bool> = planted.iter().map(|path| path.exists()).collect();
    assert_eq!(
        there,
        [true, true, false, true, true, true, true, true, true]
    );

    // A setting below the floor is the floor; one that is raised removes
    // nothing and brings nothing back.
    client
        .store(|store| {
            store.set_storage_settings(&StorageSettings {
                picture_cache_mib: 1,
            })
        })
        .await
        .expect("stored");
    assert_eq!(
        client.engine.picture_cache().usage().expect("kept").limit,
        64 * MIB
    );
    client
        .store(|store| {
            store.set_storage_settings(&StorageSettings {
                picture_cache_mib: 1024,
            })
        })
        .await
        .expect("stored");
    let usage = client.engine.picture_cache().usage().expect("kept");
    assert_eq!((usage.files, usage.limit), (8, 1024 * MIB));
    assert_eq!(client.engine.picture_cache().counters().evicted, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_starts_within_the_limit_its_database_holds() {
    let dir = TempDir::new("cache-start");
    for mark in 0..9_u8 {
        plant(dir.path(), mark, 8 * MIB, 1_000 + u64::from(mark));
    }
    // The first run sets the limit and ends.
    let client = keeping(10, dir.path());
    kept(&client, 9).await;
    client
        .store(|store| {
            store.set_storage_settings(&StorageSettings {
                picture_cache_mib: 64,
            })
        })
        .await
        .expect("stored");
    assert_eq!(files_in(dir.path()).len(), 8);
    drop(client);

    // A folder that grew behind the client's back is cut by the next
    // start. The database of the test's client is in memory, so the limit
    // is the default again: plant enough to be over it.
    for mark in 20..50_u8 {
        plant(dir.path(), mark, 8 * MIB, 5_000 + u64::from(mark));
    }
    assert_eq!(files_in(dir.path()).len(), 38);
    let client = keeping(10, dir.path());
    let usage = kept(&client, 32).await;
    assert_eq!((usage.bytes, usage.limit), (256 * MIB, 256 * MIB));
    assert_eq!(files_in(dir.path()).len(), 32);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_without_a_folder_keeps_nothing_on_disk() {
    let party = Party::start(214).await;
    let before = party.served();
    let jonas = party.admit(Client::new(10)).await;
    party.show(&jonas).await;
    let control = jonas.client.engine.picture_cache();
    assert_eq!(control.usage(), None);
    assert!(control.watch().is_none());
    assert_eq!(control.counters(), Default::default());
    assert_eq!(soon(control.clear()).await, None);
    // Emptying still forgets what memory held: the next lookup fetches.
    party.show(&jonas).await;
    let after = party.served();
    assert_eq!(after.pictures, before.pictures + 2);
    assert_eq!(after.streams, before.streams + 2);

    drop(jonas);
    party.stop().await;
}

// ---------------------------------------------------------------------
// The key of a server, and the end of a membership
// ---------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_another_key_nothing_opens_and_everything_is_fetched_again() {
    let dir = TempDir::new("cache-rekeyed");
    let party = Party::start(216).await;
    let jonas = party.admit(keeping(10, dir.path())).await;
    party.show(&jonas).await;
    kept(&jonas.client, 2).await;
    let folders = folders_in(dir.path());
    let earlier = pictures_in(dir.path());
    assert!(jonas.client.engine.disconnect(jonas.handle.id()).await);
    jonas.client.engine.close().await;
    drop(jonas);
    let first_key = party.stop_reading_cache_key().await;

    // The party is set up anew under the identity key it had: the same
    // server to the client, the same folder, and another cache key. Its
    // owner has the same picture and posts the same image.
    let party = Party::start(216).await;
    let before = party.served();
    let client = keeping(10, dir.path());
    // The folder is read: two files, which this run will have no key for.
    kept(&client, 2).await;
    let jonas = party.admit(client).await;
    party.show(&jonas).await;

    // Nothing opened: both were fetched, and the two files went.
    let after = party.served();
    assert_eq!(after.pictures, before.pictures + 1);
    assert_eq!(after.streams, before.streams + 1);
    let counters = jonas.client.engine.picture_cache().counters();
    assert_eq!((counters.hits, counters.rejected), (0, 2));
    // What was fetched is kept under the new key: the same folder, two
    // files, under other names.
    stored(&jonas.client, 2).await;
    assert_eq!(folders_in(dir.path()), folders);
    let now = pictures_in(dir.path());
    assert_eq!(now.len(), 2);
    assert!(now.iter().all(|file| !earlier.contains(file)), "{now:?}");
    assert_eq!(kept(&jonas.client, 2).await.files, 2);

    drop(jonas);
    let second_key = party.stop_reading_cache_key().await;
    assert_eq!((first_key.len(), second_key.len()), (32, 32));
    assert_ne!(first_key, second_key, "each server makes a key of its own");
}

/// A client in two parties, with the pictures of both on disk: the
/// handles of its sessions, and the folders of the two servers.
struct InTwo {
    client: Client,
    first: SessionHandle,
    second: SessionHandle,
    first_folder: String,
    second_folder: String,
}

/// Enters two parties whose owners have the same picture and posted the
/// same image, shows both, and waits until all of it is on disk: twice,
/// once for each server.
async fn in_two(dir: &Path, first: &Party, second: &Party) -> InTwo {
    // One run of the client is a member of the first party only.
    let client = keeping(10, dir);
    let in_first = enter(&client, first.invitation().await).await;
    first.show_in(&in_first).await;
    kept(&client, 2).await;
    let folders = folders_in(dir);
    assert_eq!(folders.len(), 1);
    let first_folder = folders[0].clone();
    client.engine.close().await;
    drop(in_first);
    drop(client);

    // The next run enters the second party, whose pictures are the same
    // two. The disk holds them, in the folder of a server this run has
    // no key of: they are not read, they are fetched from the second
    // server, and kept a second time, in its folder.
    let client = keeping(10, dir);
    kept(&client, 2).await;
    let before = second.served();
    let in_second = enter(&client, second.invitation().await).await;
    second.show_in(&in_second).await;
    let after = second.served();
    assert_eq!(after.pictures, before.pictures + 1);
    assert_eq!(after.streams, before.streams + 1);
    let usage = kept(&client, 4).await;
    assert_eq!(
        usage.bytes,
        2 * ((first.picture.len() + first.image.len()) as u64 + 2 * SEAL)
    );
    assert_eq!(client.engine.picture_cache().counters().hits, 0);
    let folders = folders_in(dir);
    assert_eq!(folders.len(), 2);
    let second_folder = folders
        .iter()
        .find(|folder| **folder != first_folder)
        .expect("a second folder")
        .clone();
    // Two files of each picture, and no two files alike.
    let files = pictures_in(dir);
    assert_eq!(files.len(), 4);
    let held: Vec<Vec<u8>> = files
        .iter()
        .map(|file| std::fs::read(file).expect("the file"))
        .collect();
    for (at, one) in held.iter().enumerate() {
        for other in &held[at + 1..] {
            assert!(one != other && !holds_a_run_of(one, other));
        }
    }
    let mut names: Vec<_> = files.iter().map(|file| file.file_name()).collect();
    names.sort();
    names.dedup();
    assert_eq!(
        names.len(),
        4,
        "the same picture has a name for each server"
    );
    tells_nothing(dir, first);

    // And the first party again, where it is a member already.
    let in_first = enter(&client, first.link.clone().with_display_name("Jonas")).await;
    first.show_in(&in_first).await;

    InTwo {
        client,
        first: in_first,
        second: in_second,
        first_folder,
        second_folder,
    }
}

/// What the folder of a server holds, file by file.
fn folder_content(dir: &Path, folder: &str) -> Vec<(PathBuf, Vec<u8>)> {
    files_in(&dir.join(folder))
        .into_iter()
        .map(|file| {
            let bytes = std::fs::read(&file).expect("the file");
            (file, bytes)
        })
        .collect()
}

/// A member with the pictures of two parties on disk is removed from the
/// first by its owner. When the session has ended, the folder of that
/// server is gone and the folder of the other is as it was.
async fn removed_from_one_of_two(name: &str, seeds: (u8, u8), ban: bool) {
    let dir = TempDir::new(name);
    let first = Party::start(seeds.0).await;
    let second = Party::start(seeds.1).await;
    let jonas = in_two(dir.path(), &first, &second).await;
    let untouched = folder_content(dir.path(), &jonas.second_folder);
    assert_eq!(untouched.len(), 3);
    assert_eq!(folder_content(dir.path(), &jonas.first_folder).len(), 3);

    first.remove(jonas.first.state().user_id, ban).await;
    let mut reader = jonas.first.reader();
    let state = wait_for(&mut reader, |state| {
        matches!(state.connection, ConnectionState::Disconnected(_))
    })
    .await;
    // The moment the session says that it is over, the folder is gone.
    assert_eq!(folders_in(dir.path()), [jonas.second_folder.as_str()]);
    let ConnectionState::Disconnected(reason) = &state.connection else {
        panic!("the session is over");
    };
    assert!(
        matches!(
            reason,
            DisconnectReason::Removed(_) | DisconnectReason::Closed(_)
        ),
        "{reason:?}"
    );

    // The other server's folder is what it was, byte for byte, and its
    // session reads from it: a new look at the pictures fetches nothing.
    assert_eq!(folder_content(dir.path(), &jonas.second_folder), untouched);
    let usage = kept(&jonas.client, 2).await;
    assert_eq!(
        usage.bytes,
        (second.picture.len() + second.image.len()) as u64 + 2 * SEAL
    );
    let served = second.served();
    second.show_in(&jonas.second).await;
    assert_eq!(second.served(), served);

    // Nothing of the party that is over comes back to the disk.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(folders_in(dir.path()), [jonas.second_folder.as_str()]);
    assert_eq!(jonas.client.engine.picture_cache().counters().stored, 2);

    drop(jonas);
    first.stop().await;
    second.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_kicked_member_keeps_nothing_of_that_party() {
    removed_from_one_of_two("cache-kicked", (217, 218), false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_banned_member_keeps_nothing_of_that_party() {
    removed_from_one_of_two("cache-banned", (219, 220), true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_banned_while_away_keeps_nothing_once_the_sign_in_is_refused() {
    let dir = TempDir::new("cache-refused");
    let first = Party::start(221).await;
    let second = Party::start(222).await;
    let jonas = in_two(dir.path(), &first, &second).await;
    let member = jonas.first.state().user_id;
    let second_folder = jonas.second_folder.clone();
    // The client ends, a member of both.
    jonas.client.engine.close().await;
    drop(jonas);
    assert_eq!(folders_in(dir.path()).len(), 2);

    first.remove(member, true).await;

    // The next run has no key of either server. It tries the first, and
    // is refused: what the disk held of that server goes with the
    // refusal.
    let client = keeping(10, dir.path());
    kept(&client, 4).await;
    let refused = soon(
        client
            .engine
            .connect(first.link.clone().with_display_name("Jonas")),
    )
    .await;
    assert!(refused.is_err(), "a banned member is not admitted");
    assert_eq!(folders_in(dir.path()), [second_folder]);
    assert_eq!(kept(&client, 2).await.files, 2);
    assert_eq!(client.engine.picture_cache().counters().hits, 0);

    // The second party is entered as before, and nothing is fetched.
    let served = second.served();
    let in_second = enter(&client, second.link.clone().with_display_name("Jonas")).await;
    second.show_in(&in_second).await;
    assert_eq!(second.served(), served);

    drop(client);
    first.stop().await;
    second.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leaving_a_party_removes_what_was_kept_of_it() {
    let dir = TempDir::new("cache-left");
    let first = Party::start(223).await;
    let second = Party::start(224).await;
    let jonas = in_two(dir.path(), &first, &second).await;
    let untouched = folder_content(dir.path(), &jonas.second_folder);

    // The user leaves the first party: the session ends, and the party
    // goes from the list. When the list is written, the folder is gone.
    let server_key = jonas.first.state().server_key;
    assert!(jonas.client.engine.disconnect(jonas.first.id()).await);
    assert_eq!(folders_in(dir.path()).len(), 2, "a disconnect keeps");
    let removed = jonas
        .client
        .store(move |store| {
            let party = store
                .parties()
                .expect("the list")
                .into_iter()
                .find(|party| party.pin.is_some_and(|pin| pin.key == server_key))
                .expect("the party is on the list");
            store.remove_party(party.id).expect("removed")
        })
        .await;
    assert!(removed);
    assert_eq!(folders_in(dir.path()), [jonas.second_folder.as_str()]);
    assert_eq!(folder_content(dir.path(), &jonas.second_folder), untouched);
    assert_eq!(kept(&jonas.client, 2).await.files, 2);
    let served = second.served();
    second.show_in(&jonas.second).await;
    assert_eq!(second.served(), served);

    // "Clear" still empties everything.
    let usage = soon(jonas.client.engine.picture_cache().clear())
        .await
        .expect("emptied");
    assert_eq!((usage.files, usage.bytes), (0, 0));
    assert!(folders_in(dir.path()).is_empty());

    drop(jonas);
    first.stop().await;
    second.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_an_earlier_build_kept_unsealed_is_removed_at_the_start() {
    let dir = TempDir::new("cache-unsealed");
    let party = Party::start(225).await;
    // What a build before this one left: the two pictures as they are,
    // each named by its hash, and a write that was not finished.
    let mut raw = Vec::new();
    for content in [&party.picture, &party.image] {
        let name = hex(PictureHash::of(content).as_bytes());
        let folder = dir.path().join(&name[..2]);
        std::fs::create_dir_all(&folder).expect("a folder");
        std::fs::write(folder.join(&name), content).expect("a raw file");
        raw.push(folder.join(&name));
    }
    std::fs::create_dir_all(dir.path().join("new")).expect("a folder");
    let part = dir.path().join("new").join("1-0.part");
    std::fs::write(&part, &party.picture[..1000]).expect("a part file");

    // The start removes them, signed in or not.
    let client = keeping(10, dir.path());
    soon(async {
        while raw.iter().any(|file| file.exists()) || part.exists() {
            tokio::time::sleep(LOOK).await;
        }
    })
    .await;
    assert!(files_in(dir.path()).is_empty());
    assert_eq!(
        client.engine.picture_cache().usage().expect("kept").files,
        0
    );

    // Nothing of them was carried over: both pictures are fetched.
    let before = party.served();
    let jonas = party.admit(client).await;
    party.show(&jonas).await;
    let after = party.served();
    assert_eq!(after.pictures, before.pictures + 1);
    assert_eq!(after.streams, before.streams + 1);
    assert_eq!(jonas.client.engine.picture_cache().counters().hits, 0);
    stored(&jonas.client, 2).await;
    tells_nothing(dir.path(), &party);

    drop(jonas);
    party.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_key_of_a_party_is_in_no_line_of_the_log_and_in_nothing_that_is_printed() {
    let log = log();
    let dir = TempDir::new("cache-secret");
    let party = Party::start(226).await;
    let mut printed = String::new();

    // A session's whole life: signed in for the first time, pictures
    // fetched and kept, disconnected, signed in again, pictures read
    // from disk, emptied, fetched again.
    let jonas = party.admit(keeping(10, dir.path())).await;
    party.show(&jonas).await;
    kept(&jonas.client, 2).await;
    let _ = write!(
        printed,
        "{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n",
        jonas.handle.state(),
        jonas.handle,
        jonas.client.engine.state().engine(),
        jonas.client.engine.picture_cache(),
        jonas.handle.chat_diagnostics(),
    );
    let client = jonas.client;
    assert!(client.engine.disconnect(jonas.handle.id()).await);
    let _ = writeln!(printed, "{:?}", jonas.handle.state());
    let jonas = party.readmit(client).await;
    party.show(&jonas).await;
    soon(jonas.client.engine.picture_cache().clear()).await;
    party.show(&jonas).await;
    stored(&jonas.client, 4).await;
    let _ = write!(
        printed,
        "{:?}\n{:?}\n{:?}\n",
        jonas.handle.state(),
        jonas.client.engine.picture_cache().counters(),
        jonas.client.engine.picture_cache().usage(),
    );
    // And a sign-in that is refused: an identity that is no member.
    let stranger = Client::new(11);
    let refused = soon(
        stranger
            .engine
            .connect(party.link.clone().with_display_name("Nobody")),
    )
    .await;
    let _ = writeln!(printed, "{refused:?}");
    assert!(refused.is_err());

    jonas.client.engine.close().await;
    drop(jonas);
    let key = party.stop_reading_cache_key().await;
    assert_eq!(key.len(), 32);
    assert!(key.iter().any(|byte| *byte != key[0]), "the key is random");

    // The log was written, by the engine or the server of this test or
    // of the others that run next to it, and what looks for the key in
    // it finds one in each of the forms bytes are printed in.
    let other = PictureHash::of(b"not the key of any party");
    let other = &other.as_bytes()[..32];
    tracing::trace!(control = %hex(other), "a control");
    assert!(shows(&log.text(), other));
    assert!(shows(&format!("{other:?}"), other));
    assert!(shows(
        &format!("{:?}", Bytes::copy_from_slice(other)),
        other
    ));
    assert!(shows(&hex(other).to_uppercase(), other));
    assert!(!shows(
        &log.text(),
        &other.iter().rev().copied().collect::<Vec<_>>()
    ));

    let text = log.text();
    assert!(text.lines().count() > 1, "the log holds only the control");
    assert!(!shows(&text, &key), "the key of the party is in the log");
    assert!(!printed.is_empty());
    assert!(!shows(&printed, &key), "the key of the party is printed");
    // Nor is it in any file the client wrote.
    for file in files_in(dir.path()) {
        let held = std::fs::read(&file).expect("the file");
        assert!(
            !held
                .windows(8)
                .any(|window| key.windows(8).any(|part| part == window)),
            "{} holds the key",
            file.display()
        );
    }
}
