//! The pictures kept on disk, end to end, against the real server
//! (`docs/rust-rewrite/08-client-design.md` section 2): a profile picture
//! and an image of a message are fetched once, and neither the next entry
//! to the party nor the next run of the client fetches them again. What
//! the server served is counted by the server.

mod support;

use core::time::Duration;
use std::path::{Path, PathBuf};

use parties_core::{
    CacheUsage, Connect, EngineConfig, InlineLookup, NewMessage, NewUpload, PictureHash,
    PictureLookup, ServerRef, SessionHandle,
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

struct Seat {
    client: Client,
    handle: SessionHandle,
}

async fn seat(client: Client, reference: ServerRef) -> Seat {
    let session = match soon(client.engine.connect(reference))
        .await
        .expect("the server admits the session")
    {
        Connect::Connected(session) => session,
        Connect::TrustNeeded(_) => panic!("a link vouches for the key"),
    };
    let handle = client.engine.session(session).expect("the session");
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
        let server = RealServer::start(seed);
        let link = ServerRef::link(&server.link(None)).expect("a link");
        let owner = seat(
            Client::new(9),
            link.clone()
                .with_display_name("Mila")
                .with_owner_claim(server.claim_token()),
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

    /// A member comes in for the first time, with a join code.
    async fn admit(&self, client: Client) -> Seat {
        let code = soon(self.owner.handle.request(v2::CreateJoinCode::default()))
            .await
            .expect("a join code")
            .code;
        seat(
            client,
            self.link
                .clone()
                .with_display_name("Jonas")
                .with_join_code(code.parse().expect("a join code")),
        )
        .await
    }

    /// A member comes in again.
    async fn readmit(&self, client: Client) -> Seat {
        seat(client, self.link.clone().with_display_name("Jonas")).await
    }

    /// The member's window shows the owner's picture and the image: both
    /// are asked for until the engine has them, as a window does.
    async fn show(&self, member: &Seat) {
        let owner = self.owner.handle.state().user_id;
        let mut reader = member.handle.reader();
        wait_for(&mut reader, |state| {
            state
                .member(owner)
                .is_some_and(|row| row.picture_sha512.as_ref() == self.picture_hash.as_bytes())
        })
        .await;
        soon(async {
            loop {
                match member.handle.picture(self.picture_hash) {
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
                match member.handle.inline_attachment(&self.attachment) {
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
    assert_eq!(
        usage.bytes,
        (party.picture.len() + party.image.len()) as u64
    );
    assert_eq!(usage.limit, 256 * MIB);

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
    // Two files, each named by the hash of its bytes, and nothing else.
    let files = files_in(dir.path());
    assert_eq!(files.len(), 2, "{files:?}");
    for file in &files {
        let name = file.file_name().expect("a name").to_string_lossy();
        assert_eq!(name.len(), 128);
        let bytes = std::fs::read(file).expect("the file");
        assert!(bytes == party.picture || bytes == party.image);
    }
    // The client ends.
    assert!(jonas.client.engine.disconnect(jonas.handle.id()).await);
    jonas.client.engine.close().await;
    drop(jonas);

    // The same user starts the client again, on the same folder: a new
    // engine with nothing in memory. It shows both without a fetch.
    let jonas = party.readmit(keeping(10, dir.path())).await;
    party.show(&jonas).await;
    assert_eq!(party.served(), first);
    let counters = jonas.client.engine.picture_cache().counters();
    assert_eq!((counters.hits, counters.misses), (2, 0));
    assert_eq!((counters.stored, counters.rejected), (0, 0));
    assert_eq!(kept(&jonas.client, 2).await.files, 2);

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

    // Between two runs somebody changes the picture on disk, and cuts the
    // image short.
    for file in files_in(dir.path()) {
        let mut bytes = std::fs::read(&file).expect("the file");
        if bytes == party.picture {
            let last = bytes.len() - 1;
            bytes[last] ^= 1;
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
    // And the folder holds the right bytes again.
    soon(async {
        while jonas.client.engine.picture_cache().counters().stored < 2 {
            tokio::time::sleep(LOOK).await;
        }
    })
    .await;
    for file in files_in(dir.path()) {
        let bytes = std::fs::read(&file).expect("the file");
        assert!(bytes == party.picture || bytes == party.image);
    }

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
    assert_eq!(files_in(dir.path()).len(), 2);

    drop(jonas);
    party.stop().await;
}

/// Writes a file of the cache into `dir` by hand: `len` bytes under the
/// name of the hash of `mark`, last used at `used`. The name is not the
/// hash of the bytes; nothing reads the file in the test that uses this.
fn plant(dir: &Path, mark: u8, len: u64, used: u64) -> PathBuf {
    let name: String = PictureHash::of(&[mark])
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let folder = dir.join(&name[..2]);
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
