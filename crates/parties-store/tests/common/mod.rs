//! Helpers shared by the integration tests: fixed times, keys, a scan of
//! the database files for bytes that must not be there, and a version 1
//! recovery phrase with what it derives.
//!
//! The phrase and its key are a vector of
//! `crates/parties-identity/tests/vectors/cpp_v1.json`, which was recorded
//! from the C++ client's own functions, so the tests do not depend on the
//! code under test for its key.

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
// A version 1 recovery phrase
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
