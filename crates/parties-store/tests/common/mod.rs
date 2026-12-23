//! Helpers shared by the integration tests: fixed times, keys, and a scan of
//! the database files for bytes that must not be there.

// Every test binary uses a different part of this module.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use parties_identity::{Host, PublicKey, SigningKey};
use parties_store::{PartyAddress, Timestamp};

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
// The primary key of `seeds/v1.sql`
// ---------------------------------------------------------------------------

/// Its fingerprint, computed outside of the code under test.
pub const SEED_KEY_FINGERPRINT: &str = "6f:d1:45:bc:c8:f8:07:1a:72:39:61:9b:6a:1a:68:cb:\
                                  8c:8b:2d:ea:2b:48:85:fb:c8:dd:c7:ff:f1:63:f2:c9";
