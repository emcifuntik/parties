//! The import of a 1.x server, end to end: a 1.x data directory is built
//! with the statements the C++ server runs, imported, and the result is
//! opened as a 2.0 server and used.
//!
//! The 1.x databases are made here, with `rusqlite` and the schemas below.
//! No database of a real 1.x server is part of the tests.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use common::{
    Client, Harness, Login, T0, check_durable, exporter, kdf_params, public_key, viewable,
};
use parties_identity::handshake::PasswordKey;
use parties_perm::{ChannelId, Permissions, Timestamp, UserId};
use parties_proto::ids::{AttachmentId, TimeSortableId};
use parties_proto::v2::{self, client_frame::Body, response::Payload};
use parties_server::Storage;
use parties_server::import_v1::report::{ItemKind, Reason, RoleTarget, ShapeNote};
use parties_server::import_v1::v1::{self, permission};
use parties_server::import_v1::{
    self, ImportError, MESSAGE_BATCH, Options, OwnerQuestion, Progress, Report, Source,
    default_file_path, permissions_for,
};
use parties_server::model::{ChannelKind, Durable};
use parties_server::settings::{JoinPolicy, WorldConfig};
use parties_transport::Refusal;
use rusqlite::{Connection, params};
use sha2::{Digest, Sha512};

// ----------------------------------------------------------------------
// The schemas of 1.x, as `server/src/database.cpp` creates them
// ----------------------------------------------------------------------

/// What every 1.x since the first commit creates.
const SCHEMA_CHANNELS: &str = r"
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
";

/// The users of the first commit (February 2026): accounts with passwords.
const SCHEMA_USERS_WITH_PASSWORDS: &str = r"
    CREATE TABLE IF NOT EXISTS users (
        id            INTEGER PRIMARY KEY AUTOINCREMENT,
        username      TEXT NOT NULL UNIQUE COLLATE NOCASE,
        password_hash TEXT NOT NULL,
        role          INTEGER NOT NULL DEFAULT 3,
        created_at    TEXT NOT NULL DEFAULT (datetime('now')),
        last_login    TEXT
    );
";

/// The users since key identities (March 2026).
const SCHEMA_USERS: &str = r"
    CREATE TABLE IF NOT EXISTS users (
        id            INTEGER PRIMARY KEY AUTOINCREMENT,
        public_key    BLOB NOT NULL UNIQUE,
        display_name  TEXT NOT NULL DEFAULT '',
        fingerprint   TEXT NOT NULL,
        role          INTEGER NOT NULL DEFAULT 3,
        created_at    TEXT NOT NULL DEFAULT (datetime('now')),
        last_login    TEXT
    );
";

/// The chat (since March 2026).
const SCHEMA_CHAT: &str = r"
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

    CREATE INDEX IF NOT EXISTS idx_messages_channel_id
        ON messages(channel_id, id DESC);
    CREATE INDEX IF NOT EXISTS idx_messages_pinned
        ON messages(channel_id, pinned) WHERE pinned = 1;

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

    CREATE INDEX IF NOT EXISTS idx_attachments_message
        ON file_attachments(message_id);

    CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
        text,
        content='messages',
        content_rowid='id'
    );

    CREATE TRIGGER IF NOT EXISTS messages_fts_insert AFTER INSERT ON messages BEGIN
        INSERT INTO messages_fts(rowid, text) VALUES (new.id, new.text);
    END;

    CREATE TRIGGER IF NOT EXISTS messages_fts_delete AFTER UPDATE OF deleted ON messages
        WHEN new.deleted = 1 BEGIN
        INSERT INTO messages_fts(messages_fts, rowid, text)
            VALUES ('delete', old.id, old.text);
    END;
";

/// What the builds with the plugin API (June 2026) added to `users` when
/// they opened a database.
const SCHEMA_BOT_COLUMNS: &str = r"
    ALTER TABLE users ADD COLUMN is_bot INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE users ADD COLUMN bot_owner_plugin TEXT;
    ALTER TABLE users ADD COLUMN bot_key TEXT;
    CREATE UNIQUE INDEX IF NOT EXISTS idx_users_bot_identity
        ON users(bot_owner_plugin, bot_key) WHERE is_bot = 1;
";

/// The shape of the current 1.x.
fn current_schema() -> String {
    [SCHEMA_USERS, SCHEMA_CHANNELS, SCHEMA_CHAT].concat()
}

// ----------------------------------------------------------------------
// A 1.x data directory in a temporary place
// ----------------------------------------------------------------------

/// The 1.x time of the first message of the tests, in seconds: before
/// [`T0`], after 2026-01-01.
const T: i64 = 1_779_000_000;

/// A directory of its own for one test, removed when the test ends.
struct Scratch {
    root: PathBuf,
}

impl Scratch {
    fn new(test: &str) -> Self {
        let name = format!("parties-import-v1-{}-{test}", std::process::id());
        let root = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("old").join("files")).expect("a scratch directory");
        Self { root }
    }

    fn database(&self) -> PathBuf {
        self.root.join("old").join("parties.db")
    }

    fn files(&self) -> PathBuf {
        self.root.join("old").join("files")
    }

    fn target(&self) -> PathBuf {
        self.root.join("new")
    }

    /// Creates the 1.x database the way the C++ opens one.
    fn create(&self, schema: &str) -> Connection {
        let connection = Connection::open(self.database()).expect("a new database");
        connection
            .pragma_update(None, "journal_mode", "WAL")
            .expect("WAL");
        connection
            .pragma_update(None, "foreign_keys", true)
            .expect("foreign keys");
        connection.execute_batch(schema).expect("the 1.x schema");
        connection
    }

    fn source(&self, config: v1::Config) -> Source {
        Source {
            database: self.database(),
            files: self.files(),
            config,
            owner: None,
            max_file_storage: None,
        }
    }

    /// Writes an uploaded file and returns its content.
    fn upload(&self, disk_path: &str, content: &[u8]) -> Vec<u8> {
        let path = self.files().join(disk_path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("the directory");
        std::fs::write(path, content).expect("the file");
        content.to_vec()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Every file and directory below `root`, with the bytes of the files.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn walk(directory: &Path, root: &Path, found: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        for entry in std::fs::read_dir(directory).expect("a directory") {
            let path = entry.expect("an entry").path();
            let relative = path
                .strip_prefix(root)
                .expect("below the root")
                .to_path_buf();
            if path.is_dir() {
                found.insert(relative, None);
                walk(&path, root, found);
            } else {
                found.insert(relative, Some(std::fs::read(&path).expect("a file")));
            }
        }
    }
    let mut found = BTreeMap::new();
    walk(root, root, &mut found);
    found
}

/// The names and the lengths of the files below `root`: what can be
/// looked at while a database is open.
fn listing(root: &Path) -> BTreeMap<PathBuf, u64> {
    fn walk(directory: &Path, root: &Path, found: &mut BTreeMap<PathBuf, u64>) {
        for entry in std::fs::read_dir(directory).expect("a directory") {
            let entry = entry.expect("an entry");
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .expect("below the root")
                .to_path_buf();
            if path.is_dir() {
                found.insert(relative, 0);
                walk(&path, root, found);
            } else {
                found.insert(relative, entry.metadata().expect("metadata").len());
            }
        }
    }
    let mut found = BTreeMap::new();
    walk(root, root, &mut found);
    found
}

fn add_user(db: &Connection, id: i64, key: &[u8], name: &str, role: i64) {
    db.execute(
        "INSERT INTO users (id, public_key, display_name, fingerprint, role, created_at, \
         last_login) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            id,
            key,
            name,
            format!("fingerprint-{id}"),
            role,
            format!("2026-03-{:02} 10:00:00", id.min(28)),
            "2026-05-01 08:30:00",
        ],
    )
    .expect("a user");
}

/// A user whose key is the key of `seed` in the harness.
fn add_member(db: &Connection, id: i64, seed: u8, name: &str, role: i64) {
    add_user(db, id, public_key(seed).as_bytes(), name, role);
}

fn add_message(db: &Connection, id: i64, channel: i64, sender: i64, text: &str, at: i64) {
    db.execute(
        "INSERT INTO messages (id, channel_id, sender_id, sender_name, text, created_at) \
         VALUES (?1, ?2, ?3, 'a name of then', ?4, ?5)",
        params![id, channel, sender, text, at],
    )
    .expect("a message");
}

fn add_attachment(
    db: &Connection,
    id: i64,
    message: i64,
    name: &str,
    size: i64,
    disk_path: &str,
    uploaded: bool,
) {
    db.execute(
        "INSERT INTO file_attachments (id, message_id, file_name, file_size, mime_type, \
         disk_path, uploaded) VALUES (?1, ?2, ?3, ?4, 'image/png', ?5, ?6)",
        params![id, message, name, size, disk_path, uploaded],
    )
    .expect("an attachment");
}

/// The import as the tests run it: at [`T0`], with the cheapest password
/// parameters.
fn options<'a>() -> Options<'a> {
    Options {
        password_kdf: Some(kdf_params()),
        ..Options::new(T0)
    }
}

/// A 2.0 server over an imported data directory. No owner is configured:
/// the owner is the one the import recorded.
fn open(target: &Path) -> Harness {
    let mut storage = Storage::open(&target.join("parties.db")).expect("the imported database");
    assert_eq!(
        storage.pending_migrations().expect("readable").len(),
        0,
        "the import wrote the schema of this build"
    );
    storage.migrate().expect("nothing to do");
    Harness::over(storage, WorldConfig::new(public_key(200)))
}

fn channel_named(d: &Durable, kind: ChannelKind, name: &str) -> ChannelId {
    d.channels
        .values()
        .find(|channel| channel.kind == kind && channel.name == name)
        .unwrap_or_else(|| panic!("no {kind:?} channel {name}"))
        .id
}

fn search(harness: &mut Harness, client: Client, query: &str) -> Vec<v2::Message> {
    match harness.page(
        client,
        Body::SearchMessages(v2::SearchMessages {
            query: query.to_owned(),
            ..Default::default()
        }),
    ) {
        Payload::SearchMessages(page) => page.messages,
        other => panic!("not a search page: {other:?}"),
    }
}

/// The newest messages of a channel that members wrote, oldest first:
/// without the notices the server posts when someone joins.
fn written(harness: &mut Harness, client: Client, channel: ChannelId) -> Vec<v2::Message> {
    harness
        .history(client, channel)
        .into_iter()
        .filter(|message| message.system.is_none())
        .collect()
}

fn unix_ms(id: u64) -> u64 {
    TimeSortableId::from_raw(id).expect("not zero").unix_ms()
}

fn seconds(at: i64) -> u64 {
    u64::try_from(at).expect("positive") * 1000
}

// ----------------------------------------------------------------------
// The whole of it
// ----------------------------------------------------------------------

/// The members of the big test: their 1.x id, the seed of their key, their
/// name and their 1.x role.
const MEMBERS: [(i64, u8, &str, i64); 6] = [
    (1, 11, "Olga", v1::ROLE_OWNER),
    (2, 12, "Adam", v1::ROLE_ADMIN),
    (3, 13, "Mona", v1::ROLE_MODERATOR),
    (4, 14, "Uma", v1::ROLE_USER),
    (5, 15, "Otto", v1::ROLE_OWNER),
    (7, 17, "Nine", 9),
];

const PASSWORD: &str = "open sesame";

/// Fills a current 1.x server with everything the import has to deal with
/// and returns the contents of the two files that are to arrive.
fn fill(scratch: &Scratch) -> (Vec<u8>, Vec<u8>) {
    let db = scratch.create(&current_schema());
    for (id, seed, name, role) in MEMBERS {
        add_member(&db, id, seed, name, role);
    }
    // A key of the wrong length, and a name the 2.0 rules reject.
    add_user(
        &db,
        6,
        &public_key(16).as_bytes()[..31],
        "Shorty",
        v1::ROLE_USER,
    );
    add_member(
        &db,
        8,
        18,
        "An\u{202E} overly long display name for 2.0",
        v1::ROLE_USER,
    );

    // Voice channels: the one 1.x creates, and three with their own rules.
    db.execute_batch(
        "INSERT INTO channels (id, name, max_users, sort_order) VALUES
            (2, 'Staff', 5, 1), (3, 'Quiet', 0, 2), (4, 'No admins', 0, 3);
         INSERT INTO channel_permissions (channel_id, role, permission) VALUES
            (2, 3, 0),      -- Users may not join Staff
            (3, 2, 30),     -- Moderators may not join Quiet
            (4, 1, 0);      -- Admins may not join: 2.0 cannot say that
         INSERT INTO text_channels (id, name, sort_order) VALUES (2, 'news', 1);
         INSERT INTO server_meta (key, value) VALUES ('motd', 'a value of the meta table');
         -- `datetime('now')` of the day the test runs is after the import
         -- time of the tests.
         UPDATE channels SET created_at = '2026-02-10 12:00:00';
         UPDATE text_channels SET created_at = '2026-03-19 12:00:00';",
    )
    .expect("channels");

    add_message(&db, 1, 1, 4, "hello world", T);
    add_message(&db, 2, 1, 2, "a pinned note", T + 10);
    add_message(&db, 3, 1, 3, "this one was taken back", T + 20);
    add_message(&db, 4, 2, 1, "release notes about a zebra", T + 30);
    add_message(&db, 5, 1, 6, "written by someone without a key", T + 40);
    add_message(&db, 6, 1, 4, "", T + 50);
    add_message(&db, 7, 1, 4, "", T + 60);
    add_message(&db, 8, 1, 4, "after the clock was set back", T + 5);
    db.execute_batch(
        "UPDATE messages SET pinned = 1 WHERE id = 2;
         UPDATE messages SET deleted = 1 WHERE id = 3;",
    )
    .expect("flags");
    // A message in a channel that is gone: only possible with the foreign
    // keys off, as a tool other than the server would have them.
    db.pragma_update(None, "foreign_keys", false).expect("off");
    add_message(&db, 9, 99, 4, "in a channel that is gone", T + 70);
    db.pragma_update(None, "foreign_keys", true).expect("on");

    let picture: Vec<u8> = (0..200_000u32).map(|index| (index % 251) as u8).collect();
    let picture = scratch.upload("2026-05/4_0.png", &picture);
    let notes = scratch.upload("2026-05/6_0.txt", b"only an attachment");
    // A file next to the upload directory, which a path of the database
    // points at.
    std::fs::write(
        scratch.root.join("old").join("outside.txt"),
        b"not an upload",
    )
    .expect("it");
    add_attachment(&db, 1, 4, "zebra.png", 200_000, "2026-05/4_0.png", true);
    add_attachment(&db, 2, 4, "lost.png", 10, "2026-05/4_1.png", true);
    add_attachment(&db, 3, 4, "escape.txt", 13, "../outside.txt", true);
    add_attachment(&db, 4, 4, "never.png", 10, "2026-05/4_3.png", false);
    add_attachment(&db, 5, 6, "notes.txt", 999, "2026-05/6_0.txt", true);
    add_attachment(&db, 6, 3, "taken-back.png", 10, "2026-05/3_0.png", true);
    (picture, notes)
}

/// The configuration of the big test. Two users have the role Owner; the
/// root fingerprint names Olga, as a 1.x host named the key of its root.
fn config() -> v1::Config {
    v1::Config {
        server_name: "The Den".to_owned(),
        server_password: PASSWORD.to_owned(),
        max_clients: 40,
        root_fingerprints: vec![public_key(11).fingerprint().to_string()],
        ..v1::Config::default()
    }
}

#[test]
fn a_1x_server_becomes_a_2_0_server() {
    let scratch = Scratch::new("whole");
    let (picture, notes) = fill(&scratch);
    let source = scratch.source(config());
    let before = snapshot(&scratch.root.join("old"));

    let report = import_v1::run(&source, &scratch.target(), options()).expect("the import");
    assert!(!report.dry_run);
    assert_eq!(
        snapshot(&scratch.root.join("old")),
        before,
        "the 1.x data is as it was, and nothing was put next to it"
    );

    // --- The report, as data.
    let tally = report.tally(ItemKind::User);
    assert_eq!((tally.read, tally.imported, tally.repaired), (8, 7, 3));
    assert!(report.skipped(ItemKind::User, 6, Reason::KeyLength { bytes: 31 }));
    assert!(report.repaired(ItemKind::User, 5, Reason::SecondOwner));
    assert!(report.repaired(ItemKind::User, 7, Reason::UnknownRole { role: 9 }));
    assert!(report.repaired(ItemKind::User, 8, Reason::NameCleaned));
    assert!(report.repaired(ItemKind::User, 8, Reason::NameShortened));
    let tally = report.tally(ItemKind::VoiceChannel);
    assert_eq!((tally.read, tally.imported, tally.repaired), (4, 4, 0));
    let tally = report.tally(ItemKind::TextChannel);
    assert_eq!((tally.read, tally.imported), (2, 2));
    let tally = report.tally(ItemKind::ChannelPermission);
    assert_eq!((tally.read, tally.imported), (3, 2));
    assert!(report.skipped(ItemKind::ChannelPermission, 4, Reason::AdminCannotBeDenied));
    // The row of Staff clears `Speak` too, which 1.x never asked a channel
    // row for.
    assert!(report.repaired(ItemKind::ChannelPermission, 2, Reason::OtherBitsIgnored));
    assert!(
        report
            .notes_about(ItemKind::ChannelPermission, 3)
            .next()
            .is_none()
    );
    let tally = report.tally(ItemKind::Message);
    assert_eq!((tally.read, tally.imported, tally.repaired), (9, 6, 2));
    assert_eq!(tally.skipped[Reason::Deleted.label()], 1);
    assert!(report.skipped(ItemKind::Message, 7, Reason::Empty));
    assert!(report.skipped(ItemKind::Message, 9, Reason::UnknownChannel));
    assert!(report.repaired(ItemKind::Message, 5, Reason::AuthorUnknown));
    assert!(report.repaired(ItemKind::Message, 8, Reason::TimeOutOfOrder));
    assert!(report.notes_about(ItemKind::Message, 3).next().is_none());
    let tally = report.tally(ItemKind::Attachment);
    assert_eq!((tally.read, tally.imported, tally.repaired), (6, 2, 1));
    assert!(report.skipped(ItemKind::Attachment, 2, Reason::FileMissing));
    assert!(report.skipped(ItemKind::Attachment, 3, Reason::PathOutside));
    assert!(report.skipped(ItemKind::Attachment, 4, Reason::NotUploaded));
    assert!(report.repaired(ItemKind::Attachment, 5, Reason::SizeDiffers));
    assert_eq!(tally.skipped[Reason::MessageDeleted.label()], 1);
    assert_eq!(report.notes_not_listed, 0);
    assert!(
        report.shape.is_empty(),
        "the current shape: {:?}",
        report.shape
    );
    assert_eq!(
        report.owner.as_ref().map(|owner| owner.name.as_str()),
        Some("Olga")
    );
    let targets: Vec<(RoleTarget, u64)> = report
        .roles
        .iter()
        .map(|mapping| (mapping.target, mapping.members))
        .collect();
    assert_eq!(
        targets,
        [
            (RoleTarget::Owner, 1),
            (RoleTarget::Admin, 2),
            (RoleTarget::Moderator, 1),
            (RoleTarget::Member, 3),
        ]
    );
    assert_eq!(report.channels.len(), 6);
    assert!(
        report
            .not_imported
            .iter()
            .any(|line| line.contains("server_meta: 1 rows"))
    );

    // --- The report, as an operator reads it: it names users and channels
    // and holds no text of a message, no key, no password, no file.
    let text = report.to_string();
    for expected in [
        "Olga",
        "Staff",
        "The Den",
        "`address` under `[public]`",
        "join code",
        "identity key",
        "deny Connect",
    ] {
        assert!(
            text.contains(expected),
            "the report says {expected:?}:\n{text}"
        );
    }
    // The flows that are gone are not described any more.
    for gone in ["join link", "claim ownership", "claims ownership"] {
        assert!(
            !text.contains(gone),
            "the report does not say {gone:?}:\n{text}"
        );
    }
    for forbidden in [
        "hello world",
        "zebra",
        "pinned note",
        "taken back",
        PASSWORD,
        "sesame",
        "outside.txt",
        "4_0.png",
        "a value of the meta table",
        "a name of then",
    ] {
        assert!(!text.contains(forbidden), "the report holds {forbidden:?}");
    }
    for (_, seed, _, _) in MEMBERS {
        let hex: String = public_key(seed)
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert!(!text.contains(&hex[..12]));
    }

    // --- The target: the database, and the two files that exist.
    let files: Vec<PathBuf> = snapshot(&scratch.target())
        .into_iter()
        .filter(|(_, content)| content.is_some())
        .map(|(path, _)| path)
        .collect();
    assert_eq!(files.len(), 3, "{files:?}");
    assert!(files.contains(&PathBuf::from("parties.db")));

    // --- The server over it.
    let mut h = open(&scratch.target());
    let d = h.durable().clone();
    check_durable(&d);
    h.check();
    assert!(h.world.storage().is_consistent().expect("checks run"));
    h.world
        .storage()
        .check_search_index()
        .expect("the index agrees with the messages");

    // Settings.
    assert_eq!(d.settings.name, "The Den");
    assert_eq!(d.settings.join_policy, JoinPolicy::Password);
    assert!(d.settings.join_password.is_some());
    assert_eq!(d.settings.max_sessions, 40);

    // Members sign in with their old key and are who they were.
    let mut clients: BTreeMap<i64, Client> = BTreeMap::new();
    for (id, seed, name, _) in MEMBERS {
        let known = h
            .world
            .user_of_key(&public_key(seed))
            .expect("the key is known");
        // No credential: a member needs none, whatever the join policy.
        let client = h
            .login(seed, &Login::named(name))
            .unwrap_or_else(|refusal| panic!("{name} signs in, not {refusal:?}"));
        assert_eq!(client.user, known);
        assert_eq!(h.durable().members[&client.user].display_name, name);
        clients.insert(id, client);
    }
    assert_eq!(
        h.durable().members.len(),
        7,
        "nobody was added by signing in"
    );
    let renamed = h.world.user_of_key(&public_key(18)).expect("user 8");
    assert_eq!(
        d.members[&renamed].display_name,
        "An overly long display name for"
    );
    assert_eq!(
        h.world.user_of_key(&public_key(16)),
        None,
        "user 6 has no key"
    );
    // Times of the member.
    let uma = &d.members[&clients[&4].user];
    assert_eq!(
        uma.joined_at,
        Timestamp(1_772_618_400_000),
        "2026-03-04 10:00:00"
    );
    assert_eq!(uma.last_seen_at, Some(Timestamp(1_777_624_200_000)));

    // The owner is the owner, and nothing is left to claim.
    assert_eq!(d.owner, Some(clients[&1].user));
    assert_eq!(d.owner_code, None);
    assert_eq!(
        h.durable().owner,
        Some(clients[&1].user),
        "signing in changed nothing"
    );

    // A stranger needs the 1.x password.
    assert_eq!(
        h.login(50, &Login::named("Stranger")).err(),
        Some(Refusal::JoinRequired)
    );
    let wrong = PasswordKey::derive("open says me", &kdf_params()).expect("a key");
    let guessing = Login {
        password_proof: Some(wrong.proof(&exporter(50)).as_bytes().to_vec()),
        ..Login::named("Stranger")
    };
    assert!(h.login(50, &guessing).is_err());
    let key = PasswordKey::derive(PASSWORD, &kdf_params()).expect("a key");
    let stranger = Login {
        password_proof: Some(key.proof(&exporter(50)).as_bytes().to_vec()),
        ..Login::named("Stranger")
    };
    h.login(50, &stranger).expect("the 1.x password admits");

    // Roles: what each 1.x role could do, its member can do now. Decided
    // by the permission engine on the stored state.
    let d = h.durable().clone();
    let general = channel_named(&d, ChannelKind::Voice, "General");
    for (id, _, name, role) in MEMBERS {
        let held = viewable(&d, clients[&id].user, T0)[&general];
        for (bit, bit_name) in permission::ALL {
            let could = v1::has_permission(role, bit, None) || bit & permission::UNGATED != 0;
            if could {
                assert!(
                    held.contains(permissions_for(bit)),
                    "{name} had {bit_name} and holds {held}"
                );
            }
        }
    }
    let held = |id: i64, channel: ChannelId| viewable(&d, clients[&id].user, T0)[&channel];
    assert_eq!(held(1, general), Permissions::ALL);
    assert_eq!(held(2, general), Permissions::ALL);
    assert_eq!(
        held(5, general),
        Permissions::ALL,
        "the second Owner is an Admin"
    );
    let managing =
        Permissions::MANAGE_CHANNELS | Permissions::MANAGE_ROLES | Permissions::MANAGE_SERVER;
    assert!(!held(3, general).intersects(managing));
    assert!(!held(4, general).intersects(managing | Permissions::KICK_MEMBERS));
    assert_eq!(
        held(4, general),
        held(7, general),
        "role 9 is a plain member"
    );

    // Overwrites: who 1.x let into a voice channel may connect to it.
    let rows: [(&str, i64, Option<u32>); 4] = [
        ("General", 0, None),
        ("Staff", v1::ROLE_USER, Some(0)),
        ("Quiet", v1::ROLE_MODERATOR, Some(30)),
        ("No admins", v1::ROLE_ADMIN, Some(0)),
    ];
    for (channel_name, row_role, mask) in rows {
        let channel = channel_named(&d, ChannelKind::Voice, channel_name);
        for (id, _, name, role) in MEMBERS {
            // The role the member has now: the second Owner and the
            // unknown number are not what they were.
            let role = match id {
                5 => v1::ROLE_ADMIN,
                7 => v1::ROLE_USER,
                _ => role,
            };
            let row = if role == row_role { mask } else { None };
            let mut expected = v1::has_permission(role, permission::JOIN_CHANNEL, row);
            // The one thing 2.0 cannot say, as the report says.
            if channel_name == "No admins" && role == v1::ROLE_ADMIN {
                expected = true;
            }
            assert_eq!(
                held(id, channel).contains(Permissions::CONNECT),
                expected,
                "{name} in {channel_name}"
            );
            assert!(held(id, channel).contains(Permissions::VIEW_CHANNEL));
        }
    }
    let staff = &d.channels[&channel_named(&d, ChannelKind::Voice, "Staff")];
    assert_eq!(staff.user_limit, 5);
    assert_eq!(
        d.channels[&general].user_limit, 32,
        "the default of the 1.x server"
    );
    // Order and parents.
    let voice_category = d.channels[&general].parent.expect("a category");
    let children: Vec<&str> = d
        .children(Some(voice_category))
        .iter()
        .map(|channel| channel.name.as_str())
        .collect();
    assert_eq!(children, ["General", "Staff", "Quiet", "No admins"]);
    let top: Vec<&str> = d.children(None).iter().map(|c| c.name.as_str()).collect();
    assert_eq!(top, ["Text channels", "Voice channels"]);

    // History: in order, with the authors and the times of then.
    let text_general = channel_named(&d, ChannelKind::Text, "general");
    let news = channel_named(&d, ChannelKind::Text, "news");
    assert_eq!(d.settings.default_channel, Some(text_general));
    let uma = clients[&4];
    let history = written(&mut h, uma, text_general);
    let read: Vec<(&str, u64, bool, u64)> = history
        .iter()
        .map(|message| {
            (
                message.text.as_str(),
                message.author_id,
                message.pinned,
                unix_ms(message.id),
            )
        })
        .collect();
    assert_eq!(
        read,
        [
            ("hello world", uma.user.0, false, seconds(T)),
            ("a pinned note", clients[&2].user.0, true, seconds(T + 10)),
            // The sender has no account: no author, as after a member left.
            (
                "written by someone without a key",
                0,
                false,
                seconds(T + 40)
            ),
            ("", uma.user.0, false, seconds(T + 50)),
            // The clock was set back: the place is kept, the time is that
            // of the message before.
            (
                "after the clock was set back",
                uma.user.0,
                false,
                seconds(T + 50)
            ),
        ]
    );
    assert!(history.is_sorted_by_key(|message| message.id));
    let Payload::FetchPins(pins) = h.page(
        uma,
        Body::FetchPins(v2::FetchPins {
            channel_id: text_general.0,
        }),
    ) else {
        panic!("a page of pins");
    };
    let pinned: Vec<&str> = pins
        .messages
        .iter()
        .map(|message| message.text.as_str())
        .collect();
    assert_eq!(pinned, ["a pinned note"]);

    // Attachments: the name, the real size, the hash of the file.
    let attached = &history[3].attachments;
    assert_eq!(attached.len(), 1);
    assert_eq!(attached[0].name, "notes.txt");
    assert_eq!(
        attached[0].size, 18,
        "the file, not the 999 that 1.x recorded"
    );
    assert_eq!(
        attached[0].sha512.as_ref(),
        Sha512::digest(&notes).as_slice()
    );
    assert_eq!(attached[0].media_type, "image/png");
    let release = written(&mut h, uma, news);
    assert_eq!(release.len(), 1);
    assert_eq!(release[0].author_id, clients[&1].user.0);
    assert_eq!(unix_ms(release[0].id), seconds(T + 30));
    let attached = &release[0].attachments;
    assert_eq!(
        attached.len(),
        1,
        "the missing, the escaping and the unfinished are out"
    );
    assert_eq!(attached[0].name, "zebra.png");
    assert_eq!(attached[0].size, 200_000);
    assert_eq!(
        attached[0].sha512.as_ref(),
        Sha512::digest(&picture).as_slice()
    );
    // The files are where the layout says, byte for byte.
    for (attachment, content) in [
        (&release[0].attachments[0], &picture),
        (&history[3].attachments[0], &notes),
    ] {
        let path = scratch
            .target()
            .join(default_file_path(AttachmentId(attachment.id)));
        assert_eq!(&std::fs::read(&path).expect("the copied file"), content);
        // And the server hands them out.
        let (ticket, _) = h
            .world
            .download_ticket(uma.session, AttachmentId(attachment.id), T0);
        let ticket = ticket.expect("a member may download it");
        assert_eq!(ticket.size, attachment.size);
        assert_eq!(ticket.sha512.as_slice(), attachment.sha512.as_ref());
    }

    // Search finds imported messages, and not the deleted one.
    let found = search(&mut h, uma, "zebra");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, release[0].id);
    let found = search(&mut h, uma, "HELLO world");
    assert_eq!(
        found.iter().map(|m| m.id).collect::<Vec<_>>(),
        [history[0].id]
    );
    assert!(search(&mut h, uma, "taken").is_empty());

    // The server goes on from there: a new message sorts after the old.
    let sent = h.send(uma, text_general, "the first message of 2.0");
    assert!(sent.id > history.last().expect("history").id);
    h.check();
    h.check_chat();
}

// ----------------------------------------------------------------------
// The dry run
// ----------------------------------------------------------------------

#[test]
fn a_dry_run_gives_the_same_report_and_writes_nothing() {
    let scratch = Scratch::new("dry");
    fill(&scratch);
    let source = scratch.source(config());
    let before = snapshot(&scratch.root);

    let planned = import_v1::plan(&source, T0).expect("the dry run");
    assert!(planned.dry_run);
    assert_eq!(
        snapshot(&scratch.root),
        before,
        "byte for byte, and no file was added anywhere"
    );
    assert!(!scratch.target().exists());
    assert!(planned.to_string().contains("dry run, nothing was written"));

    let done = import_v1::run(&source, &scratch.target(), options()).expect("the import");
    assert_eq!(
        Report {
            dry_run: false,
            ..planned
        },
        done
    );
    assert!(done.to_string().contains("done"));
}

// ----------------------------------------------------------------------
// Older shapes
// ----------------------------------------------------------------------

#[test]
fn a_database_from_before_the_chat_is_imported() {
    let scratch = Scratch::new("before-chat");
    let db = scratch.create(&[SCHEMA_USERS, SCHEMA_CHANNELS].concat());
    add_member(&db, 1, 11, "Olga", v1::ROLE_OWNER);
    add_member(&db, 2, 14, "Uma", v1::ROLE_USER);
    db.execute(
        "INSERT INTO channels (name, max_users) VALUES ('Lounge', 4)",
        [],
    )
    .expect("a channel");
    drop(db);
    // Such a server had no upload directory either.
    std::fs::remove_dir(scratch.files()).expect("removed");

    let source = scratch.source(v1::Config::default());
    let before = snapshot(&scratch.root);
    let planned = import_v1::plan(&source, T0).expect("the dry run");
    assert_eq!(snapshot(&scratch.root), before);
    let report = import_v1::run(&source, &scratch.target(), options()).expect("the import");
    assert_eq!(
        Report {
            dry_run: false,
            ..planned
        },
        report
    );

    for table in ["messages", "file_attachments"] {
        assert!(report.shape.contains(&ShapeNote::MissingTable(table)));
    }
    assert!(report.shape.contains(&ShapeNote::GeneralCreated));
    assert!(report.shape.contains(&ShapeNote::NoUploadDirectory));
    assert_eq!(report.tally(ItemKind::Message).read, 0);
    assert_eq!(report.tally(ItemKind::User).imported, 2);

    let mut h = open(&scratch.target());
    let d = h.durable().clone();
    check_durable(&d);
    // No password in 1.x: anyone joins, as then.
    assert_eq!(d.settings.join_policy, JoinPolicy::Open);
    assert_eq!(d.settings.name, "Parties Server");
    let general = channel_named(&d, ChannelKind::Text, "general");
    assert_eq!(d.settings.default_channel, Some(general));
    channel_named(&d, ChannelKind::Voice, "General");
    let lounge = channel_named(&d, ChannelKind::Voice, "Lounge");
    assert_eq!(d.channels[&lounge].user_limit, 4);

    let olga = h.login(11, &Login::named("Olga")).expect("the owner");
    assert_eq!(h.durable().owner, Some(olga.user));
    let uma = h.login(14, &Login::named("Uma")).expect("a member");
    let stranger = h.login(60, &Login::named("New")).expect("open to anyone");
    assert_eq!(h.durable().members.len(), 3);
    assert!(
        h.history(uma, general).len() <= 1,
        "at most the notice that New joined"
    );
    h.send(stranger, general, "the chat works");
    assert_eq!(search(&mut h, olga, "works").len(), 1);
    h.check();
}

#[test]
fn accounts_with_passwords_have_no_key_to_be_known_by() {
    let scratch = Scratch::new("passwords");
    let db = scratch.create(&[SCHEMA_USERS_WITH_PASSWORDS, SCHEMA_CHANNELS].concat());
    db.execute_batch(
        "INSERT INTO users (username, password_hash, role) VALUES
            ('olga', '$argon2id$never-printed', 0), ('uma', '$argon2id$nor-this', 3);",
    )
    .expect("users");
    drop(db);

    let report = import_v1::run(
        &scratch.source(v1::Config::default()),
        &scratch.target(),
        options(),
    )
    .expect("the import");
    let tally = report.tally(ItemKind::User);
    assert_eq!((tally.read, tally.imported), (2, 0));
    for id in [1, 2] {
        assert!(report.skipped(ItemKind::User, id, Reason::NoPublicKey));
    }
    assert!(report.shape.contains(&ShapeNote::MissingColumn {
        table: "users",
        column: "public_key"
    }));
    assert!(report.shape.contains(&ShapeNote::UnknownColumn {
        table: "users",
        column: "password_hash".to_owned()
    }));
    assert_eq!(report.owner, None);
    let text = report.to_string();
    assert!(text.contains("No owner was imported"));
    assert!(!text.contains("argon2id") && !text.contains("olga"));

    let h = open(&scratch.target());
    assert!(h.durable().members.is_empty());
    assert_eq!(h.durable().owner, None);
    channel_named(h.durable(), ChannelKind::Voice, "General");
}

#[test]
fn the_bot_accounts_of_the_plugin_builds_are_left_out() {
    let scratch = Scratch::new("bots");
    let db = scratch.create(&[current_schema().as_str(), SCHEMA_BOT_COLUMNS].concat());
    add_member(&db, 1, 11, "Olga", v1::ROLE_OWNER);
    add_member(&db, 2, 30, "Jukebox", v1::ROLE_USER);
    db.execute(
        "UPDATE users SET is_bot = 1, bot_owner_plugin = 'music', bot_key = 'main' WHERE id = 2",
        [],
    )
    .expect("a bot");
    add_message(&db, 1, 1, 2, "now playing", T);
    drop(db);

    let report = import_v1::run(
        &scratch.source(v1::Config::default()),
        &scratch.target(),
        options(),
    )
    .expect("the import");
    assert!(report.skipped(ItemKind::User, 2, Reason::BotAccount));
    assert!(report.repaired(ItemKind::Message, 1, Reason::AuthorUnknown));
    assert!(report.shape.contains(&ShapeNote::UnknownColumn {
        table: "users",
        column: "is_bot".to_owned()
    }));
    let mut h = open(&scratch.target());
    assert_eq!(h.world.user_of_key(&public_key(30)), None);
    let olga = h.login(11, &Login::named("Olga")).expect("the owner");
    let general = channel_named(h.durable(), ChannelKind::Text, "general");
    let history = written(&mut h, olga, general);
    assert_eq!(
        (history[0].text.as_str(), history[0].author_id),
        ("now playing", 0)
    );
}

#[test]
fn what_is_not_a_1x_database_is_refused() {
    let scratch = Scratch::new("not-v1");
    // No file at all.
    let source = scratch.source(v1::Config::default());
    assert!(matches!(
        import_v1::plan(&source, T0),
        Err(ImportError::SourceOpen { .. })
    ));
    // A database of something else.
    let db = Connection::open(scratch.database()).expect("a database");
    db.execute_batch("CREATE TABLE recipes (id INTEGER PRIMARY KEY, name TEXT);")
        .expect("a table");
    drop(db);
    assert!(matches!(
        import_v1::plan(&source, T0),
        Err(ImportError::NotAV1Database(_))
    ));
    assert!(matches!(
        import_v1::run(&source, &scratch.target(), options()),
        Err(ImportError::NotAV1Database(_))
    ));
    assert!(!scratch.target().exists());
    // Not a database.
    std::fs::write(scratch.database(), b"just some text, not SQLite at all").expect("a file");
    assert!(import_v1::plan(&source, T0).is_err());
    assert!(!scratch.target().exists());
}

#[test]
fn rows_the_cpp_never_writes_are_reported_and_never_fatal() {
    let scratch = Scratch::new("odd-rows");
    let db = scratch.create(&current_schema());
    add_member(&db, 1, 11, "Olga", v1::ROLE_OWNER);
    add_member(&db, 2, 12, "Texty", v1::ROLE_USER);
    add_member(&db, 3, 13, "placeholder", v1::ROLE_USER);
    add_member(&db, 4, 14, "placeholder too", v1::ROLE_USER);
    db.execute_batch(
        "-- SQLite stores any type in any column.
         UPDATE users SET role = 'boss', created_at = 'whenever', last_login = 12 WHERE id = 2;
         -- A name that is not UTF-8.
         UPDATE users SET display_name = CAST(X'41FF42' AS TEXT) WHERE id = 3;
         -- A key stored as a text of 32 characters is still 32 bytes.
         UPDATE users SET public_key = 'abcdefghijklmnopqrstuvwxyz012345', role = 2.5
            WHERE id = 4;",
    )
    .expect("odd users");
    add_message(&db, 1, 1, 1, "placeholder", T);
    add_message(&db, 2, 1, 1, "at no time", T);
    add_message(&db, 3, 1, 1, "a real one", T + 5);
    db.execute_batch(
        "UPDATE messages SET text = CAST(X'6F6B20FF' AS TEXT) WHERE id = 1;
         UPDATE messages SET created_at = 'noon' WHERE id = 2;
         PRAGMA foreign_keys = OFF;
         INSERT INTO file_attachments (id, message_id, file_name, file_size, disk_path, uploaded)
            VALUES (1, 77, 'orphan.png', 1, 'x/1.png', 1),
                   (2, 3, 'odd.png', 'big', 'x/2.png', 'yes');",
    )
    .expect("odd messages");
    drop(db);

    let source = scratch.source(v1::Config::default());
    let planned = import_v1::plan(&source, T0).expect("the dry run");
    let report = import_v1::run(&source, &scratch.target(), options()).expect("the import");
    assert_eq!(
        Report {
            dry_run: false,
            ..planned
        },
        report
    );

    assert!(report.repaired(ItemKind::User, 2, Reason::NoRole));
    assert!(report.repaired(ItemKind::User, 2, Reason::CreatedAtUnreadable));
    assert!(report.repaired(ItemKind::User, 2, Reason::LastLoginUnreadable));
    assert!(report.repaired(ItemKind::User, 3, Reason::NotUtf8));
    // 32 bytes of text are 32 bytes: a key nobody has the secret of, or
    // not a key at all. Either way the row is dealt with.
    assert!(
        report.repaired(ItemKind::User, 4, Reason::NoRole)
            || report.skipped(ItemKind::User, 4, Reason::KeyInvalid)
    );
    assert!(report.repaired(ItemKind::Message, 1, Reason::NotUtf8));
    assert!(report.repaired(ItemKind::Message, 2, Reason::TimeBeforeEpoch));
    assert!(report.notes_about(ItemKind::Message, 3).next().is_none());
    assert!(report.skipped(ItemKind::Attachment, 1, Reason::MessageNotImported));
    // Neither an integer size nor an integer flag: not uploaded.
    assert!(report.skipped(ItemKind::Attachment, 2, Reason::NotUploaded));
    assert_eq!(report.tally(ItemKind::Attachment).read, 2);
    assert_eq!(report.tally(ItemKind::Message).imported, 3);

    let mut h = open(&scratch.target());
    check_durable(h.durable());
    let olga = h.login(11, &Login::named("Olga")).expect("the owner");
    let texty = h.world.user_of_key(&public_key(12)).expect("user 2");
    assert!(h.durable().members[&texty].roles.is_empty());
    assert_eq!(h.durable().members[&texty].joined_at, T0);
    assert_eq!(h.durable().members[&texty].last_seen_at, None);
    let replaced = h.world.user_of_key(&public_key(13)).expect("user 3");
    assert_eq!(h.durable().members[&replaced].display_name, "A\u{FFFD}B");
    let general = channel_named(h.durable(), ChannelKind::Text, "general");
    let history = written(&mut h, olga, general);
    let texts: Vec<&str> = history
        .iter()
        .map(|message| message.text.as_str())
        .collect();
    assert_eq!(texts, ["ok \u{FFFD}", "at no time", "a real one"]);
    // The message without a time keeps its place: it gets the time of the
    // one before it.
    assert_eq!(unix_ms(history[1].id), seconds(T));
    h.check();
}

/// A link inside the upload directory may point anywhere; what it points
/// at outside is not an upload.
#[cfg(unix)]
#[test]
fn a_link_out_of_the_upload_directory_is_not_followed() {
    let scratch = Scratch::new("link");
    let db = scratch.create(&current_schema());
    add_member(&db, 1, 11, "Olga", v1::ROLE_OWNER);
    add_message(&db, 1, 1, 1, "three links", T);
    add_attachment(&db, 1, 1, "out.txt", 13, "out.txt", true);
    add_attachment(&db, 2, 1, "in.txt", 6, "in.txt", true);
    add_attachment(&db, 3, 1, "deep.txt", 13, "dir/outside.txt", true);
    drop(db);
    let outside = scratch.root.join("old").join("outside.txt");
    std::fs::write(&outside, b"not an upload").expect("a file");
    scratch.upload("real.txt", b"inside");
    let link = |to: PathBuf, name: &str| {
        std::os::unix::fs::symlink(to, scratch.files().join(name)).expect("a link");
    };
    link(outside.clone(), "out.txt");
    link(scratch.files().join("real.txt"), "in.txt");
    link(scratch.root.join("old"), "dir");

    let report = import_v1::run(
        &scratch.source(v1::Config::default()),
        &scratch.target(),
        options(),
    )
    .expect("the import");
    assert!(report.skipped(ItemKind::Attachment, 1, Reason::PathOutside));
    assert!(report.skipped(ItemKind::Attachment, 3, Reason::PathOutside));
    // A link that stays inside is a file like any other.
    assert_eq!(report.tally(ItemKind::Attachment).imported, 1);
    let copied: Vec<Vec<u8>> = snapshot(&scratch.target().join("files"))
        .into_values()
        .flatten()
        .collect();
    assert_eq!(copied, [b"inside".to_vec()]);
}

#[test]
fn a_database_a_server_still_has_open_is_refused() {
    let scratch = Scratch::new("busy");
    let db = scratch.create(&current_schema());
    add_member(&db, 1, 11, "Olga", v1::ROLE_OWNER);
    // The server is running: what it wrote is in the write-ahead log.
    let source = scratch.source(v1::Config::default());
    let before = listing(&scratch.root);
    for result in [
        import_v1::plan(&source, T0),
        import_v1::run(&source, &scratch.target(), options()),
    ] {
        let Err(ImportError::SourceBusy { journal }) = result else {
            panic!("the log is not empty");
        };
        assert!(journal.to_string_lossy().ends_with("parties.db-wal"));
    }
    assert_eq!(listing(&scratch.root), before);
    assert!(!scratch.target().exists());
    // Once it has stopped, the import reads the database.
    drop(db);
    let report = import_v1::plan(&source, T0).expect("the dry run");
    assert_eq!(report.tally(ItemKind::User).imported, 1);
}

// ----------------------------------------------------------------------
// The target
// ----------------------------------------------------------------------

#[test]
fn a_target_that_is_not_empty_is_refused_and_untouched() {
    let scratch = Scratch::new("not-empty");
    fill(&scratch);
    let source = scratch.source(config());

    std::fs::create_dir(scratch.target()).expect("the target");
    std::fs::write(scratch.target().join("keep.txt"), b"someone's file").expect("a file");
    let before = snapshot(&scratch.root);
    let refused = import_v1::run(&source, &scratch.target(), options());
    assert!(matches!(refused, Err(ImportError::TargetNotEmpty(path)) if path == scratch.target()));
    assert_eq!(snapshot(&scratch.root), before);

    // A file where the directory should be.
    let file = scratch.root.join("a-file");
    std::fs::write(&file, b"not a directory").expect("a file");
    let before = snapshot(&scratch.root);
    assert!(matches!(
        import_v1::run(&source, &file, options()),
        Err(ImportError::TargetNotEmpty(_))
    ));
    assert_eq!(snapshot(&scratch.root), before);

    // An empty directory is taken.
    let empty = scratch.root.join("empty");
    std::fs::create_dir(&empty).expect("a directory");
    import_v1::run(&source, &empty, options()).expect("the import");
    assert!(empty.join("parties.db").is_file());
    // And is not empty afterwards.
    assert!(matches!(
        import_v1::run(&source, &empty, options()),
        Err(ImportError::TargetNotEmpty(_))
    ));
}

/// A layout that cannot be written for the second attachment: its file
/// would lie below the database file.
fn broken_layout(attachment: AttachmentId) -> PathBuf {
    static CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    if CALLS
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        .is_multiple_of(2)
    {
        default_file_path(attachment)
    } else {
        Path::new("parties.db").join("attachment")
    }
}

#[test]
fn an_import_that_fails_in_the_middle_leaves_nothing() {
    let scratch = Scratch::new("fails");
    fill(&scratch);
    let source = scratch.source(config());
    let before = snapshot(&scratch.root);

    // The first file is copied, the write of the second fails: members,
    // channels, messages and a file are written by then.
    let failing = || Options {
        file_path: broken_layout,
        ..options()
    };
    let failed = import_v1::run(&source, &scratch.target(), failing());
    let Err(ImportError::Io { path, .. }) = failed else {
        panic!("the copy fails: {failed:?}");
    };
    assert!(path.starts_with(scratch.target()));
    assert!(
        !scratch.target().exists(),
        "the import removes what it created"
    );
    assert_eq!(snapshot(&scratch.root), before);

    // A directory that was there and empty is there and empty again.
    std::fs::create_dir(scratch.target()).expect("the target");
    let before = snapshot(&scratch.root);
    assert!(matches!(
        import_v1::run(&source, &scratch.target(), failing()),
        Err(ImportError::Io { .. })
    ));
    assert_eq!(snapshot(&scratch.root), before);
    assert!(scratch.target().is_dir());

    // A layout that leaves the data directory is refused the same way.
    fn outside(_: AttachmentId) -> PathBuf {
        PathBuf::from("../elsewhere")
    }
    let escaping = Options {
        file_path: outside,
        ..options()
    };
    assert!(matches!(
        import_v1::run(&source, &scratch.target(), escaping),
        Err(ImportError::FilePath(_))
    ));
    assert_eq!(snapshot(&scratch.root), before);
    assert!(!scratch.root.join("elsewhere").exists());

    // Nothing of that is in the way of an import that works.
    import_v1::run(&source, &scratch.target(), options()).expect("the import");
    let mut h = open(&scratch.target());
    let uma = h.login(14, &Login::named("Uma")).expect("a member");
    assert_eq!(search(&mut h, uma, "zebra").len(), 1);
}

#[test]
fn a_file_that_is_there_and_is_no_file_is_reported_not_copied() {
    let scratch = Scratch::new("not-a-file");
    let db = scratch.create(&current_schema());
    add_member(&db, 1, 11, "Olga", v1::ROLE_OWNER);
    add_message(&db, 1, 1, 1, "a directory for a file", T);
    add_attachment(&db, 1, 1, "folder.png", 0, "2026-05", true);
    add_attachment(&db, 2, 1, "abs.png", 0, "/etc/passwd", true);
    add_attachment(&db, 3, 1, "drive.png", 0, "C:\\Windows\\win.ini", true);
    add_attachment(&db, 4, 1, "empty.png", 0, "", true);
    drop(db);
    std::fs::create_dir(scratch.files().join("2026-05")).expect("a directory");

    let report = import_v1::run(
        &scratch.source(v1::Config::default()),
        &scratch.target(),
        options(),
    )
    .expect("the import");
    assert!(report.skipped(ItemKind::Attachment, 1, Reason::NotAFile));
    for id in [2, 3, 4] {
        assert!(report.skipped(ItemKind::Attachment, id, Reason::PathOutside));
    }
    assert_eq!(report.tally(ItemKind::Attachment).imported, 0);
    assert_eq!(
        report.tally(ItemKind::Message).imported,
        1,
        "the text stays"
    );
    assert!(!scratch.target().join("files").exists());
}

// ----------------------------------------------------------------------
// Size
// ----------------------------------------------------------------------

#[test]
fn a_long_history_is_imported_in_batches() {
    const MESSAGES: i64 = 20_000;
    let scratch = Scratch::new("long");
    let mut db = scratch.create(&current_schema());
    add_member(&db, 1, 11, "Olga", v1::ROLE_OWNER);
    add_member(&db, 2, 14, "Uma", v1::ROLE_USER);
    db.execute(
        "INSERT INTO text_channels (id, name) VALUES (2, 'second')",
        [],
    )
    .expect("a channel");
    let content = scratch.upload("2026-05/shared.bin", &[7u8; 5000]);
    {
        let tx = db.transaction().expect("a transaction");
        {
            let mut insert = tx
                .prepare(
                    "INSERT INTO messages (id, channel_id, sender_id, sender_name, text, pinned, \
                     created_at, deleted) VALUES (?1, ?2, ?3, 'n', ?4, ?5, ?6, ?7)",
                )
                .expect("a statement");
            let mut attach = tx
                .prepare(
                    "INSERT INTO file_attachments (message_id, file_name, file_size, disk_path, \
                     uploaded) VALUES (?1, 'shared.bin', 5000, '2026-05/shared.bin', 1)",
                )
                .expect("a statement");
            for id in 1..=MESSAGES {
                // Every tenth message is deleted, every hundredth of the
                // first channel pinned, every thousandth has a file. Two
                // messages a second.
                insert
                    .execute(params![
                        id,
                        1 + id % 2,
                        1 + id % 2,
                        format!("message number{id} of the long history"),
                        id % 100 == 0,
                        T + id / 2,
                        id % 10 == 5,
                    ])
                    .expect("a message");
                if id % 1000 == 1 {
                    attach.execute([id]).expect("an attachment");
                }
            }
        }
        tx.commit().expect("committed");
    }
    drop(db);

    let mut batches: Vec<Progress> = Vec::new();
    let mut progress = |batch: Progress| batches.push(batch);
    let report = import_v1::run(
        &scratch.source(v1::Config::default()),
        &scratch.target(),
        Options {
            progress: Some(&mut progress),
            ..options()
        },
    )
    .expect("the import");

    // Bounded: no batch is larger than the bound, and there are as many
    // batches as the bound makes of the history.
    let total = usize::try_from(MESSAGES).expect("fits");
    assert_eq!(batches.len(), total.div_ceil(MESSAGE_BATCH));
    assert!(batches.iter().all(|batch| batch.read <= MESSAGE_BATCH));
    assert!(batches.iter().all(|batch| batch.messages <= batch.read));
    assert_eq!(batches.iter().map(|batch| batch.read).sum::<usize>(), total);
    let imported = total - total / 10;
    assert_eq!(
        batches.iter().map(|batch| batch.messages).sum::<usize>(),
        imported
    );
    assert_eq!(
        batches.iter().map(|batch| batch.attachments).sum::<usize>(),
        20
    );

    let tally = report.tally(ItemKind::Message);
    assert_eq!(tally.read, 20_000);
    assert_eq!(tally.imported, 18_000);
    assert_eq!(tally.skipped[Reason::Deleted.label()], 2000);
    // 200 pins in the first channel, where the even ids are: the newest
    // fifty stay.
    assert_eq!(tally.repaired, 150);
    assert!(report.repaired(ItemKind::Message, 100, Reason::PinDropped));
    assert!(report.repaired(ItemKind::Message, 15_000, Reason::PinDropped));
    assert!(!report.repaired(ItemKind::Message, 15_100, Reason::PinDropped));
    assert_eq!(report.tally(ItemKind::Attachment).imported, 20);

    let mut h = open(&scratch.target());
    h.world
        .storage()
        .check_search_index()
        .expect("the index agrees with the messages");
    let uma = h.login(14, &Login::named("Uma")).expect("a member");
    let d = h.durable().clone();
    let first = channel_named(&d, ChannelKind::Text, "general");
    let second = channel_named(&d, ChannelKind::Text, "second");
    // The newest page of each channel: the last messages, in order, with
    // their times.
    let newest = written(&mut h, uma, second);
    assert_eq!(newest.len(), 100);
    assert_eq!(
        newest.last().expect("a message").text,
        "message number19999 of the long history"
    );
    assert!(newest.is_sorted_by_key(|message| message.id));
    assert_eq!(
        unix_ms(newest.last().expect("a message").id),
        seconds(T + 9999)
    );
    let newest = written(&mut h, uma, first);
    assert_eq!(
        newest.last().expect("a message").text,
        "message number20000 of the long history"
    );
    // Authors alternate with the channels.
    assert_eq!(
        newest[0].author_id,
        h.world.user_of_key(&public_key(11)).expect("Olga").0
    );
    // A message from the middle and from the start are found.
    for needle in ["number12346", "number1", "number19999"] {
        let found = search(&mut h, uma, needle);
        assert_eq!(found.len(), 1, "{needle}");
        assert!(found[0].text.contains(needle));
    }
    assert!(search(&mut h, uma, "number15").is_empty(), "deleted");
    let Payload::FetchPins(pins) = h.page(
        uma,
        Body::FetchPins(v2::FetchPins {
            channel_id: first.0,
        }),
    ) else {
        panic!("a page of pins");
    };
    assert_eq!(pins.messages.len(), 50);
    // The same file under twenty attachments: twenty copies, one hash.
    let with_file = search(&mut h, uma, "number1001");
    let attachment = &with_file[0].attachments[0];
    assert_eq!(
        attachment.sha512.as_ref(),
        Sha512::digest(&content).as_slice()
    );
    let copies = snapshot(&scratch.target().join("files"))
        .into_values()
        .flatten()
        .filter(|bytes| bytes == &content)
        .count();
    assert_eq!(copies, 20);
    // The member ids did not move.
    assert_eq!(d.members[&UserId(uma.user.0)].display_name, "Uma");
}

// ----------------------------------------------------------------------
// What the host has to decide
// ----------------------------------------------------------------------

/// Two Owners and no root fingerprint that tells them apart: the import
/// does not pick the one with the lower id. It stops before it writes
/// anything, as the dry run does, and the host's answer decides.
#[test]
fn two_owners_without_a_root_key_stop_the_import_until_the_host_names_one() {
    let scratch = Scratch::new("owners");
    fill(&scratch);
    let unrooted = v1::Config {
        root_fingerprints: Vec::new(),
        ..config()
    };
    let source = scratch.source(unrooted);
    let before = snapshot(&scratch.root);

    for attempt in [
        import_v1::plan(&source, T0),
        import_v1::run(&source, &scratch.target(), options()),
    ] {
        let Err(ImportError::Owner(question)) = attempt else {
            panic!("the import asks: {attempt:?}");
        };
        let OwnerQuestion::Several {
            candidates,
            by_root_fingerprint: false,
        } = &question
        else {
            panic!("{question:?}");
        };
        assert_eq!(
            candidates
                .iter()
                .map(|candidate| (candidate.v1_id, candidate.name.as_str()))
                .collect::<Vec<_>>(),
            [(1, "Olga"), (5, "Otto")]
        );
        assert!(question.to_string().contains("--owner"));
    }
    assert!(!scratch.target().exists(), "nothing was written");
    assert_eq!(snapshot(&scratch.root), before);

    // The host names the one with the higher id.
    let named = Source {
        owner: Some(5),
        ..source.clone()
    };
    let report = import_v1::run(&named, &scratch.target(), options()).expect("the import");
    assert_eq!(
        report.owner.as_ref().map(|owner| owner.name.as_str()),
        Some("Otto")
    );
    assert!(report.repaired(ItemKind::User, 1, Reason::SecondOwner));
    let h = open(&scratch.target());
    let d = h.durable();
    let otto = d.owner.expect("an owner");
    assert_eq!(d.members[&otto].display_name, "Otto");
    let admin = d
        .roles
        .values()
        .find(|role| role.name == "Admin")
        .expect("the generated role")
        .role
        .id;
    let olga = d
        .members
        .values()
        .find(|member| member.display_name == "Olga")
        .expect("Olga");
    assert_eq!(olga.roles, [admin], "the other Owner is an Admin");

    // A name that is not imported is an error too, not a server without
    // an owner: user 6 has no usable key.
    let scratch = Scratch::new("owner-not-imported");
    fill(&scratch);
    let named = Source {
        owner: Some(6),
        ..scratch.source(config())
    };
    assert!(matches!(
        import_v1::run(&named, &scratch.target(), options()),
        Err(ImportError::Owner(OwnerQuestion::NotImported { v1_id: 6 }))
    ));
    assert!(!scratch.target().exists());
}

/// A server over the ceiling of its file store takes no upload, and no
/// file is ever removed for the ceiling: so an import that would make one
/// stops, before it copies a file, and says how the host goes on.
#[test]
fn an_import_over_the_ceiling_of_the_file_store_stops_before_anything_is_written() {
    let scratch = Scratch::new("ceiling");
    let (picture, notes) = fill(&scratch);
    let imported = u64::try_from(picture.len() + notes.len()).expect("small");
    let before = snapshot(&scratch.root);

    let tight = Source {
        max_file_storage: Some(imported - 1),
        ..scratch.source(config())
    };
    for attempt in [
        import_v1::plan(&tight, T0),
        import_v1::run(&tight, &scratch.target(), options()),
    ] {
        let Err(error) = attempt else {
            panic!("the files do not fit");
        };
        assert!(
            matches!(error, ImportError::FilesExceedCeiling { ceiling } if ceiling == imported - 1),
            "{error}"
        );
        let said = error.to_string();
        assert!(said.contains("--max-file-storage-gb"), "{said}");
        assert!(said.contains("max_file_storage_gb"), "{said}");
    }
    assert!(!scratch.target().exists(), "nothing was written");
    assert_eq!(snapshot(&scratch.root), before);

    // Exactly as much as the ceiling allows is imported, and so is
    // anything under no ceiling.
    let fits = Source {
        max_file_storage: Some(imported),
        ..scratch.source(config())
    };
    let report = import_v1::run(&fits, &scratch.target(), options()).expect("the import");
    assert_eq!(report.tally(ItemKind::Attachment).imported, 2);
}
