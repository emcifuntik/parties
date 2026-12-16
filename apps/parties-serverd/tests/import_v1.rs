//! `parties-server import-v1`, end to end: a small 1.x directory is built
//! the way `crates/parties-server/tests/import_v1.rs` builds one, imported
//! through the subcommand's code path, served, and used by a client that
//! signs in with an imported key.

use core::time::Duration;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parties_identity::SigningKey;
use parties_proto::bytes::BytesMut;
use parties_proto::frame::FrameCodec;
use parties_proto::stream::StreamType;
use parties_proto::transfer;
use parties_proto::v2::{self, client_frame::Body, response::Payload};
use parties_server::net::Server;
use parties_serverd::{config, import, serve};
use parties_transport::handshake::client::{Authentication, ClientInfo, Login, ServerCheck};
use parties_transport::{ClientConfig, ClientEndpoint, FrameReader, FrameWriter, ServerTrust};
use rusqlite::{Connection, params};
use sha2::{Digest, Sha512};

const STEP: Duration = Duration::from_secs(10);

async fn soon<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(STEP, future)
        .await
        .expect("the step finishes in time")
}

/// The 1.x schema of the current 1.x (`server/src/database.cpp`).
const SCHEMA: &str = r"
    CREATE TABLE IF NOT EXISTS users (
        id            INTEGER PRIMARY KEY AUTOINCREMENT,
        public_key    BLOB NOT NULL UNIQUE,
        display_name  TEXT NOT NULL DEFAULT '',
        fingerprint   TEXT NOT NULL,
        role          INTEGER NOT NULL DEFAULT 3,
        created_at    TEXT NOT NULL DEFAULT (datetime('now')),
        last_login    TEXT
    );
    CREATE TABLE IF NOT EXISTS channels (
        id         INTEGER PRIMARY KEY AUTOINCREMENT,
        name       TEXT NOT NULL UNIQUE,
        max_users  INTEGER NOT NULL DEFAULT 0,
        sort_order INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL DEFAULT (datetime('now'))
    );
    CREATE TABLE IF NOT EXISTS channel_permissions (
        channel_id INTEGER NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
        role       INTEGER NOT NULL,
        permission INTEGER NOT NULL,
        PRIMARY KEY (channel_id, role)
    );
    CREATE TABLE IF NOT EXISTS server_meta (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    INSERT OR IGNORE INTO channels (id, name, sort_order) VALUES (1, 'General', 0);
    CREATE TABLE IF NOT EXISTS text_channels (
        id         INTEGER PRIMARY KEY AUTOINCREMENT,
        name       TEXT NOT NULL UNIQUE,
        sort_order INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL DEFAULT (datetime('now'))
    );
    INSERT OR IGNORE INTO text_channels (id, name, sort_order) VALUES (1, 'general', 0);
    CREATE TABLE IF NOT EXISTS messages (
        id          INTEGER PRIMARY KEY AUTOINCREMENT,
        channel_id  INTEGER NOT NULL REFERENCES text_channels(id) ON DELETE CASCADE,
        sender_id   INTEGER NOT NULL REFERENCES users(id),
        sender_name TEXT NOT NULL,
        text        TEXT NOT NULL DEFAULT '',
        pinned      INTEGER NOT NULL DEFAULT 0,
        created_at  INTEGER NOT NULL,
        deleted     INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE IF NOT EXISTS file_attachments (
        id          INTEGER PRIMARY KEY AUTOINCREMENT,
        message_id  INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
        file_name   TEXT NOT NULL,
        file_size   INTEGER NOT NULL,
        mime_type   TEXT NOT NULL DEFAULT 'application/octet-stream',
        disk_path   TEXT NOT NULL,
        uploaded    INTEGER NOT NULL DEFAULT 0,
        created_at  TEXT NOT NULL DEFAULT (datetime('now'))
    );
";

/// The 1.x time of the message, in seconds: an hour ago. Not a fixed date:
/// the imported file retention (30 days, the 1.x default) would remove an
/// older file at the first start.
fn an_hour_ago() -> i64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after 1970")
        .as_secs();
    i64::try_from(now).expect("in range") - 3600
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "parties-serverd-import-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("old").join("uploads").join("2026"))
            .expect("a scratch directory");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn key(seed: u8) -> SigningKey {
    SigningKey::from_seed(&[seed; 32])
}

/// A 1.x server: an owner and a member, one message with one file, a
/// `server.toml` that moves the files.
fn build_v1(old: &Path) -> Vec<u8> {
    std::fs::write(
        old.join("server.toml"),
        "[server]\nname = \"Old Den\"\nport = 7800\n\n[chat]\nfile_storage_path = \"uploads\"\n",
    )
    .expect("server.toml");
    let picture: Vec<u8> = b"\x89PNG\r\n\x1a\n"
        .iter()
        .copied()
        .chain((0..5000_u32).map(|n| (n % 251) as u8))
        .collect();
    std::fs::write(old.join("uploads").join("2026").join("p.bin"), &picture).expect("the upload");

    let db = Connection::open(old.join("parties.db")).expect("a 1.x database");
    db.pragma_update(None, "journal_mode", "WAL").expect("WAL");
    db.execute_batch(SCHEMA).expect("the 1.x schema");
    for (id, seed, name, role) in [(1, 1_u8, "Olga", 0), (2, 2, "Petr", 3)] {
        db.execute(
            "INSERT INTO users (id, public_key, display_name, fingerprint, role, created_at, \
             last_login) VALUES (?1, ?2, ?3, ?4, ?5, '2026-03-01 10:00:00', \
             '2026-05-01 08:30:00')",
            params![
                id,
                key(seed).public_key().as_bytes(),
                name,
                format!("fp-{id}"),
                role
            ],
        )
        .expect("a user");
    }
    db.execute(
        "INSERT INTO messages (id, channel_id, sender_id, sender_name, text, created_at) \
         VALUES (1, 1, 1, 'Olga', 'hello from 1.x', ?1)",
        params![an_hour_ago()],
    )
    .expect("a message");
    // 1.x claimed a type the content contradicts.
    db.execute(
        "INSERT INTO file_attachments (id, message_id, file_name, file_size, mime_type, \
         disk_path, uploaded) VALUES (1, 1, 'picture.png', ?1, 'text/plain', '2026/p.bin', 1)",
        params![i64::try_from(picture.len()).expect("small")],
    )
    .expect("an attachment");
    drop(db);
    picture
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_imported_server_serves_its_members_messages_and_files() {
    let scratch = Scratch::new("e2e");
    let old = scratch.0.join("old");
    let new = scratch.0.join("new");
    let picture = build_v1(&old);
    let none = |_: &str| None;

    // The dry run writes nothing.
    let choices = import::Choices::default();
    let (_, plan) = import::import(&old, &new, true, choices, none).expect("a plan");
    assert!(plan.dry_run);
    assert!(!new.exists());
    // The host names an owner the 1.x data does not hold: the import
    // stops with the question and writes nothing.
    let nobody = import::Choices {
        owner: Some(99),
        ..choices
    };
    let Err(error) = import::import(&old, &new, false, nobody, none) else {
        panic!("an owner that is not imported was accepted");
    };
    assert!(error.to_string().contains("--owner"), "{error}");
    assert!(!new.exists(), "a refused import leaves nothing");
    // The host names the other user: that one owns the new server, and
    // the 1.x owner is an administrator of it.
    let petr_owns = scratch.0.join("petr-owns");
    let named = import::Choices {
        owner: Some(2),
        ..choices
    };
    import::import(&old, &petr_owns, false, named, none).expect("imported");
    {
        let mut config =
            config::parse("", None, none, Some(petr_owns), None).expect("a configuration");
        config.addresses = vec!["127.0.0.1".parse().expect("an address")];
        let opened = serve::open(&config).expect("opened");
        let owner = opened.world.durable().owner;
        assert!(owner.is_some());
        assert_eq!(owner, opened.world.user_of_key(&key(2).public_key()));
        assert_ne!(owner, opened.world.user_of_key(&key(1).public_key()));
        drop(opened.world.into_storage());
        drop(opened.lock);
    }

    // The import, through the subcommand's code.
    let (read, report) = import::import(&old, &new, false, choices, none).expect("imported");
    assert!(!report.dry_run);
    assert!(read.fallbacks.is_empty());
    assert_eq!(read.source.config.server_name, "Old Den");
    assert!(report.to_string().contains("\"Old Den\""));

    // The server, as `parties-server --data-dir new` opens it.
    let mut config =
        config::parse("", None, none, Some(new.clone()), None).expect("a configuration");
    config.addresses = vec!["127.0.0.1".parse().expect("an address")];
    let opened = serve::open(&config).expect("opened");
    assert!(
        !opened.first_start,
        "the import made the identity key: a database without one is a server that lost it"
    );
    assert!(
        matches!(opened.first_code, serve::FirstCode::NotNeeded),
        "the 1.x owner is the owner"
    );
    let mut net = serve::net_config(&config, &opened.dir);
    net.listen = vec!["127.0.0.1:0".parse().expect("an address")];
    let server = Server::start(opened.world, Arc::new(opened.key), net).expect("the server starts");
    let address = server.local_addrs()[0];

    // Olga signs in with her 1.x key and no credential: she is a member.
    let endpoint = ClientEndpoint::bind(
        "127.0.0.1:0".parse().expect("an address"),
        ClientConfig::default(),
    )
    .expect("a client socket");
    let check = soon(endpoint.connect(address, &ServerTrust::pinned(*server.public_key())))
        .await
        .expect("connected");
    let ServerCheck::Trusted(trusted) = check else {
        panic!("pinned");
    };
    let greeted = soon(trusted.hello(&ClientInfo {
        name: "parties-serverd tests".to_owned(),
        version: "2.0.0".to_owned(),
        platform: "loopback".to_owned(),
    }))
    .await
    .expect("greeted");
    let Authentication::Accepted(session) = soon(greeted.authenticate(
        &key(1),
        &Login {
            display_name: "Olga".to_owned(),
            ..Login::default()
        },
    ))
    .await
    .expect("an answer") else {
        panic!("an imported member is admitted");
    };
    assert_eq!(session.ready.owner_id, session.accepted.user_id);
    assert_eq!(session.server.server_name, "Old Den");
    let general = session
        .ready
        .channels
        .iter()
        .find(|channel| channel.name == "general")
        .expect("the 1.x text channel")
        .id;

    // The imported message, with its file.
    let (send, recv) = soon(session.connection.open_stream(StreamType::Bulk))
        .await
        .expect("a bulk stream");
    let mut writer = FrameWriter::<v2::ClientFrame>::new(send, FrameCodec::BULK);
    soon(writer.send(&v2::ClientFrame {
        request_id: 1,
        reason: String::new(),
        body: Some(Body::FetchHistory(v2::FetchHistory {
            channel_id: general,
            limit: 10,
            ..v2::FetchHistory::default()
        })),
    }))
    .await
    .expect("sent");
    writer.stream_mut().finish().expect("finished");
    let mut reader = FrameReader::<v2::Response>::new(recv, FrameCodec::BULK);
    let mut messages = Vec::new();
    while let Some(frame) = soon(reader.next()).await.expect("a frame") {
        if let Some(Payload::FetchHistory(page)) = frame.payload {
            messages.extend(page.messages);
        }
    }
    let message = messages
        .iter()
        .find(|message| message.text == "hello from 1.x")
        .expect("the imported message");
    assert_eq!(message.author_id, session.accepted.user_id);
    let Some(attachment) = message.attachments.first() else {
        panic!("its file: {message:?}");
    };
    assert_eq!(attachment.name, "picture.png");
    assert_eq!(
        attachment.media_type, "image/png",
        "detected from the content"
    );

    // The file comes down with its hash.
    let (mut send, recv) = soon(session.connection.open_stream(StreamType::Download))
        .await
        .expect("a download stream");
    let mut header = BytesMut::new();
    transfer::open(
        &v2::DownloadHeader {
            attachment_id: attachment.id,
            offset: 0,
        },
        &mut header,
    )
    .expect("a header");
    soon(send.write_all(&header.split_off(1)))
        .await
        .expect("written");
    send.finish().expect("finished");
    let mut reader = FrameReader::<v2::DownloadReply>::new(recv, FrameCodec::TRANSFER);
    let accepted = match soon(reader.next())
        .await
        .expect("a reply")
        .expect("a frame")
        .kind
    {
        Some(v2::download_reply::Kind::Accepted(accepted)) => accepted,
        other => panic!("accepted: {other:?}"),
    };
    assert_eq!(accepted.size, picture.len() as u64);
    let bytes = soon(reader.stream_mut().read_to_end(1 << 20))
        .await
        .expect("the bytes");
    assert_eq!(bytes, picture);
    assert_eq!(
        accepted.sha512.as_ref(),
        Sha512::digest(&picture).as_slice()
    );

    drop(session);
    let world = soon(server.shutdown()).await.expect("stopped");
    drop(world);
}
