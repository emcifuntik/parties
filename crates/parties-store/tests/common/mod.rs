//! Helpers shared by the integration tests: fixed times, keys, a scan of
//! the database files for bytes that must not be there, and a fixture of
//! the 1.x client's database.
//!
//! The 1.x fixture is built from the schema of `client/src/settings.cpp`,
//! copied below, and filled the way that client fills it. Its identity is a
//! vector of `crates/parties-identity/tests/vectors/cpp_v1.json`, which was
//! recorded from the C++ client's own functions, so the fixture does not
//! depend on the code under test for its key.

// Every test binary uses a different part of this module.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use parties_identity::{Host, PublicKey, SigningKey};
use parties_store::{PartyAddress, Timestamp};
use rusqlite::{Connection, params};

/// A fixed "now".
pub const NOW: Timestamp = Timestamp::from_unix_millis(1_760_000_000_000);

/// `NOW` plus that many seconds.
pub fn later(seconds: i64) -> Timestamp {
    Timestamp::from_unix_millis(NOW.unix_millis() + seconds * 1000)
}

/// A directory that is removed when the value is dropped.
pub fn dir() -> tempfile::TempDir {
    tempfile::tempdir().expect("a temporary directory")
}

/// A party address.
pub fn address(host: &str, port: u16) -> PartyAddress {
    PartyAddress::new(Host::parse(host).expect("a valid host"), port).expect("a valid port")
}

/// A signing key that depends on `seed` only.
pub fn signing_key(seed: u8) -> SigningKey {
    SigningKey::from_seed(&[seed; 32])
}

/// A public key that depends on `seed` only: the key of some server.
pub fn server_key(seed: u8) -> PublicKey {
    signing_key(seed).public_key()
}

/// Bytes of a hex string.
pub fn hex(text: &str) -> Vec<u8> {
    assert_eq!(text.len() % 2, 0, "an even number of hex digits");
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).expect("a hex digit pair"))
        .collect()
}

/// Lowercase hex of bytes.
pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Whether `needle` occurs in `haystack`.
pub fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

/// The database file and the files SQLite keeps next to it, with their
/// content. Files that do not exist are left out.
pub fn database_files(path: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    ["", "-wal", "-shm", "-journal"]
        .into_iter()
        .filter_map(|suffix| {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            let file = PathBuf::from(name);
            fs::read(&file).ok().map(|bytes| (file, bytes))
        })
        .collect()
}

/// Fails if any of the database files holds any of the needles.
pub fn assert_absent(path: &Path, needles: &[(&str, &[u8])]) {
    let files = database_files(path);
    assert!(!files.is_empty(), "{} does not exist", path.display());
    for (file, bytes) in &files {
        for (what, needle) in needles {
            assert!(!contains(bytes, needle), "{} holds {what}", file.display());
        }
    }
}

// ---------------------------------------------------------------------------
// The 1.x client
// ---------------------------------------------------------------------------

/// A seed phrase the C++ client accepts, and what it derives from it
/// (`cpp_v1.json`, first vector).
pub const V1_PHRASE: &str = "abandon abandon abandon abandon abandon abandon \
                             abandon abandon abandon abandon abandon about";
/// `derive_keypair(V1_PHRASE)`: the secret key.
pub const V1_SEED_HEX: &str = "c557eec878dfd852ba3f88087c4f350f09c55537ab5e549c3cd14320ec3cef38";
/// `derive_keypair(V1_PHRASE)`: the public key.
pub const V1_PUBLIC_KEY_HEX: &str =
    "93a5f261984931e0df5c7434b16d468efb1953098d3cad4fa1506b9e052e7fc7";
/// `public_key_fingerprint` of that key.
pub const V1_FINGERPRINT: &str = "6f:d1:45:bc:c8:f8:07:1a:72:39:61:9b:6a:1a:68:cb:\
                                  8c:8b:2d:ea:2b:48:85:fb:c8:dd:c7:ff:f1:63:f2:c9";

/// A server password as 1.x saved it. It must appear nowhere after the
/// import.
pub const V1_PASSWORD: &str = "correct-horse-battery-staple";

/// `Settings::create_schema` of `client/src/settings.cpp`, verbatim.
const V1_SCHEMA: &str = r"
        CREATE TABLE IF NOT EXISTS identity (
            id          INTEGER PRIMARY KEY CHECK (id = 1),
            seed_phrase TEXT NOT NULL,
            public_key  BLOB NOT NULL,
            secret_key  BLOB NOT NULL
        );

        CREATE TABLE IF NOT EXISTS tofu_certs (
            host        TEXT NOT NULL,
            port        INTEGER NOT NULL,
            fingerprint TEXT NOT NULL,
            first_seen  TEXT NOT NULL DEFAULT (datetime('now')),
            PRIMARY KEY (host, port)
        );

        CREATE TABLE IF NOT EXISTS saved_servers (
            id            INTEGER PRIMARY KEY AUTOINCREMENT,
            name          TEXT NOT NULL,
            host          TEXT NOT NULL,
            port          INTEGER NOT NULL DEFAULT 7800,
            fingerprint   TEXT NOT NULL DEFAULT '',
            last_username TEXT NOT NULL DEFAULT '',
            password      TEXT NOT NULL DEFAULT '',
            UNIQUE(host, port)
        );

        CREATE TABLE IF NOT EXISTS preferences (
            key   TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS resumption_tickets (
            host     TEXT NOT NULL,
            port     INTEGER NOT NULL,
            ticket   BLOB NOT NULL,
            saved_at TEXT NOT NULL DEFAULT (datetime('now')),
            PRIMARY KEY (host, port)
        );
";

/// A database of the 1.x client, filled with the statements that client
/// uses.
pub struct V1Database {
    conn: Connection,
}

impl V1Database {
    /// What `Settings::open` does to a new file.
    pub fn create(path: &Path) -> Self {
        let conn = Connection::open(path).expect("a new 1.x database");
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))
            .expect("WAL");
        conn.pragma_update(None, "foreign_keys", true)
            .expect("foreign keys");
        conn.execute_batch(V1_SCHEMA).expect("the 1.x schema");
        Self { conn }
    }

    /// `Settings::save_identity`.
    pub fn identity(&self, seed_phrase: &str, public_key: &[u8], secret_key: &[u8]) -> &Self {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO identity (id, seed_phrase, public_key, secret_key) \
                 VALUES (1, ?, ?, ?)",
                params![seed_phrase, public_key, secret_key],
            )
            .expect("save_identity");
        self
    }

    /// The identity of [`V1_PHRASE`], as `generate_identity` saves it.
    pub fn standard_identity(&self) -> &Self {
        self.identity(V1_PHRASE, &hex(V1_PUBLIC_KEY_HEX), &hex(V1_SEED_HEX))
    }

    /// `Settings::save_server`.
    pub fn server(
        &self,
        name: &str,
        host: &str,
        port: i64,
        fingerprint: &str,
        last_username: &str,
        password: &str,
    ) -> &Self {
        self.conn
            .execute(
                "INSERT INTO saved_servers (name, host, port, fingerprint, last_username, password) \
                 VALUES (?, ?, ?, ?, ?, ?) \
                 ON CONFLICT(host, port) DO UPDATE SET \
                 name=excluded.name, fingerprint=excluded.fingerprint, \
                 last_username=excluded.last_username, password=excluded.password",
                params![name, host, port, fingerprint, last_username, password],
            )
            .expect("save_server");
        self
    }

    /// `Settings::trust_fingerprint`.
    pub fn trust(&self, host: &str, port: i64, fingerprint: &str) -> &Self {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO tofu_certs (host, port, fingerprint) VALUES (?, ?, ?)",
                params![host, port, fingerprint],
            )
            .expect("trust_fingerprint");
        self
    }

    /// `Settings::save_resumption_ticket`.
    pub fn ticket(&self, host: &str, port: i64, ticket: &[u8]) -> &Self {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO resumption_tickets (host, port, ticket) VALUES (?, ?, ?)",
                params![host, port, ticket],
            )
            .expect("save_resumption_ticket");
        self
    }

    /// `Settings::set_pref`.
    pub fn pref(&self, key: &str, value: &str) -> &Self {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO preferences (key, value) VALUES (?, ?)",
                params![key, value],
            )
            .expect("set_pref");
        self
    }

    /// Any other statement, for databases the client would not write.
    pub fn execute(&self, sql: &str) -> &Self {
        self.conn.execute_batch(sql).expect("a statement");
        self
    }

    /// Closes the database, as the client does when it exits.
    pub fn close(self) {
        self.conn.close().expect("closing the 1.x database");
    }
}

/// A 1.x database of someone who used the client for a while: an identity,
/// three servers, one with a saved password, pinned certificates, a ticket,
/// and preferences as the Windows client writes them.
pub fn used_v1_database(path: &Path) {
    let database = V1Database::create(path);
    database
        .standard_identity()
        .server(
            "Night Shift",
            "voice.example.org",
            7800,
            "AA:BB:CC",
            "sam@night",
            V1_PASSWORD,
        )
        .server("Film Club", "192.0.2.7", 7801, "", "Sam", "")
        .server("Attic", "2001:db8::7", 7800, "DD:EE", "", "")
        .trust("voice.example.org", 7800, "AA:BB:CC")
        .trust("2001:db8::7", 7800, "DD:EE")
        .ticket("voice.example.org", 7800, b"ticket-bytes-of-a-session")
        .pref("security.ticket_trust_epoch", "1")
        .pref("profile.global_name", "Sam")
        .pref("audio.capture_device", "Microphone (USB Audio)")
        .pref("audio.playback_device", "Speakers (USB Audio)")
        .pref("audio.denoise", "0")
        .pref("audio.normalize", "1")
        .pref("audio.normalize_target", "0.500000")
        .pref("audio.aec", "1")
        .pref("audio.vad", "1")
        .pref("audio.vad_threshold", "0.400000")
        .pref("audio.ptt", "1")
        .pref("audio.ptt_delay", "250")
        .pref("audio.ptt_key", "5")
        .pref("audio.ptt_key2", "0")
        .pref("audio.ptt_mods", "0")
        .pref("audio.mute_key", "77")
        .pref("audio.mute_key2", "0")
        .pref("audio.mute_mods", "3")
        .pref("audio.deafen_key", "68")
        .pref("audio.deafen_key2", "71")
        .pref("audio.deafen_mods", "4")
        .pref("audio.voice_volume", "0.800000")
        .pref("audio.stream_volume", "1.500000")
        .pref("audio.secondary_volume", "0.250000")
        .pref("audio.music_send_volume", "2.000000")
        .pref("audio.notification_volume", "0.000000")
        .pref("video.share_bitrate", "8.000000")
        .pref("video.share_fps", "1")
        .pref("video.share_codec", "2")
        .pref("video.share_scale", "3")
        .pref("video.camera_device", "USB Camera")
        .pref("video.camera_quality", "2")
        .pref("window.tray_mode", "0")
        .pref("diag.overlay", "1")
        .pref("net.compatibility_mode", "1")
        .pref("user.7.volume", "1.300000")
        .pref("user.7.music_volume", "0.500000")
        .pref("user.7.compress", "1")
        .pref("user.7.compress_target", "0.400000")
        .pref("user.12.volume", "0.700000");
    database.close();
}
