//! Secrets stay in the keystore: they are not in the database file, not in
//! `Debug` output, and not in errors.
//!
//! `docs/rust-rewrite/04-connection-security.md` section 9: the identity key
//! and the recovery entropy are "never in the SQLite file", and "secret
//! types are zeroed on drop and cannot be formatted for logs".

mod common;

use std::fmt::{Debug, Display};

use common::{NOW, address, assert_absent, contains, database_files, dir, to_hex};
use parties_identity::{PhraseV2, SigningKey};
use parties_store::secret::entry_name;
use parties_store::settings::{AccountSettings, VoiceSettings};
use parties_store::{
    IdentitySecret, Keystore, KeystoreError, MemoryKeystore, NewKey, NewParty, SecretError, Store,
    StoreError,
};
use zeroize::ZeroizeOnDrop;

// ---------------------------------------------------------------------------
// Compile time: what the secret type does not implement
// ---------------------------------------------------------------------------

/// Fails to compile if the type implements the trait (the two blanket
/// implementations would both apply).
macro_rules! assert_not_impl {
    ($type:ty: $($trait:path),+ $(,)?) => {$(
        const _: fn() = || {
            trait AmbiguousIfImpl<Marker> {
                fn some_item() {}
            }
            impl<T: ?Sized> AmbiguousIfImpl<()> for T {}
            #[allow(dead_code)]
            struct Implemented;
            impl<T: ?Sized + $trait> AmbiguousIfImpl<Implemented> for T {}
            let _ = <$type as AmbiguousIfImpl<_>>::some_item;
        };
    )+};
}

/// Fails to compile unless the type implements the traits.
macro_rules! assert_impl {
    ($type:ty: $($trait:path),+ $(,)?) => {
        const _: fn() = || {
            fn requires<T: ?Sized $(+ $trait)+>() {}
            requires::<$type>();
        };
    };
}

// The secret of an identity: wiped on drop, no copies, no `Display`; its
// `Debug` is checked at run time below.
assert_impl!(IdentitySecret: ZeroizeOnDrop, Send, Sync);
assert_not_impl!(IdentitySecret: Display, Clone, Copy);
// What holds one cannot be copied or displayed either.
assert_not_impl!(NewKey<'static>: Display, Clone);
// The store and the keystores are shared between threads as documented.
assert_impl!(Store: Send, Debug);
assert_not_impl!(Store: Sync, Clone);
assert_impl!(MemoryKeystore: Send, Sync, Debug);
assert_impl!(parties_store::OsKeystore: Send, Sync, Debug);
assert_impl!(dyn Keystore: Send, Sync);
// Errors can be logged and sent across threads.
assert_impl!(StoreError: Send, Sync, Debug, Display, std::error::Error);
assert_impl!(KeystoreError: Send, Sync, Debug, Display, std::error::Error, Clone);

// ---------------------------------------------------------------------------
// Run time
// ---------------------------------------------------------------------------

const ENTROPY_FIRST: [u8; 16] = [
    0x5a, 0x17, 0xc3, 0x08, 0x91, 0xee, 0x42, 0x6d, 0xb0, 0x3f, 0x7c, 0x25, 0xd9, 0x84, 0x1e, 0x63,
];
const ENTROPY_V2: [u8; 16] = [
    0x9e, 0x88, 0x5d, 0x95, 0x2a, 0xd3, 0x62, 0xca, 0xeb, 0x4e, 0xfe, 0x34, 0xa8, 0xe9, 0x1b, 0xd2,
];
const BARE_SEED: [u8; 32] = [
    0x3b, 0x6a, 0x27, 0xbc, 0xce, 0xb6, 0xa4, 0x2d, 0x62, 0xa3, 0xa8, 0xd0, 0x2a, 0x6f, 0x0d, 0x73,
    0x65, 0x32, 0x15, 0x77, 0x1d, 0xe2, 0x43, 0xa6, 0x3a, 0xc0, 0x48, 0xa1, 0x8b, 0x59, 0xda, 0x29,
];

fn secrets() -> [IdentitySecret; 3] {
    [
        IdentitySecret::from_phrase(PhraseV2::from_entropy(&ENTROPY_FIRST).unwrap()),
        IdentitySecret::from_phrase(PhraseV2::from_entropy(&ENTROPY_V2).unwrap()),
        IdentitySecret::from_key(SigningKey::from_seed(&BARE_SEED)),
    ]
}

/// Every form in which a secret of `secret` could show up in text or in a
/// file: the seed, the phrase, the entropy, raw and in hex.
fn needles(secret: &IdentitySecret) -> Vec<(String, Vec<u8>)> {
    let seed = secret.signing_key().to_seed();
    let mut needles = vec![
        ("the seed".to_owned(), seed.to_vec()),
        (
            "the seed in hex".to_owned(),
            to_hex(seed.as_slice()).into_bytes(),
        ),
        (
            "the seed in upper-case hex".to_owned(),
            to_hex(seed.as_slice()).to_uppercase().into_bytes(),
        ),
        // What `Debug` of a byte slice would print.
        (
            "the seed as a list of numbers".to_owned(),
            format!("{:?}", seed.as_slice()).into_bytes(),
        ),
    ];
    if let Some(phrase) = secret.recovery_phrase() {
        let text = phrase.expose();
        needles.push(("the phrase".to_owned(), text.as_bytes().to_vec()));
        // Any three words in a row give the phrase away.
        let words: Vec<&str> = text.split(' ').collect();
        for window in words.windows(3) {
            needles.push((
                "three words of the phrase".to_owned(),
                window.join(" ").into_bytes(),
            ));
        }
        needles.push(("its entropy".to_owned(), phrase.entropy().to_vec()));
        needles.push((
            "its entropy in hex".to_owned(),
            to_hex(phrase.entropy()).into_bytes(),
        ));
    }
    needles.push(("the entropy".to_owned(), ENTROPY_V2.to_vec()));
    needles.push((
        "the entropy in hex".to_owned(),
        to_hex(&ENTROPY_V2).into_bytes(),
    ));
    needles
}

fn assert_clean(what: &str, text: &str, secret: &IdentitySecret) {
    for (name, needle) in needles(secret) {
        assert!(
            !contains(text.as_bytes(), &needle),
            "{what} shows {name}: {text}"
        );
    }
}

#[test]
fn debug_output_shows_no_secret() {
    for secret in secrets() {
        let keystore = MemoryKeystore::new();
        let mut store = Store::open_in_memory().unwrap();
        let id = store
            .add_key(
                &keystore,
                NewKey::Device {
                    secret: &secret,
                    label: "This device",
                },
                NOW,
            )
            .unwrap();

        assert_clean("the secret", &format!("{secret:?} {secret:#?}"), &secret);
        let new_key = NewKey::Device {
            secret: &secret,
            label: "This device",
        };
        assert_clean("a new key", &format!("{new_key:?}"), &secret);
        // A keystore prints the names of its entries, which hold the
        // public key, and nothing of their content.
        let printed = format!("{keystore:?} {keystore:#?}");
        assert_clean("the keystore", &printed, &secret);
        assert!(printed.contains(&entry_name(&secret.public_key())));
        assert_clean("the store", &format!("{store:?}"), &secret);
        let identity = store.identity().unwrap().unwrap();
        assert_clean(
            "the identity",
            &format!("{identity:?} {identity:#?}"),
            &secret,
        );
        // What comes back from the keystore is a secret type again.
        let read = store.secret(&keystore, id).unwrap();
        assert_clean("the secret read back", &format!("{read:?}"), &secret);
        // The fingerprint is what `Debug` identifies a secret by.
        assert!(format!("{secret:?}").contains(&secret.public_key().fingerprint().to_string()));
    }
}

#[test]
fn errors_show_no_secret() {
    let [first_secret, v2_secret, bare] = secrets();
    let keystore = MemoryKeystore::new();
    let mut store = Store::open_in_memory().unwrap();
    let id = store
        .add_key(
            &keystore,
            NewKey::Device {
                secret: &first_secret,
                label: "This device",
            },
            NOW,
        )
        .unwrap();
    let entry = entry_name(&first_secret.public_key());
    let good = keystore.get(&entry).unwrap().unwrap();

    // The entry of another identity, a damaged entry, and no entry: each
    // error is printed both ways and searched for every secret involved.
    let other_keystore = MemoryKeystore::new();
    Store::open_in_memory()
        .unwrap()
        .add_key(
            &other_keystore,
            NewKey::Device {
                secret: &v2_secret,
                label: "Other",
            },
            NOW,
        )
        .unwrap();
    let other = other_keystore
        .get(&entry_name(&v2_secret.public_key()))
        .unwrap()
        .unwrap();
    let mut damaged = good.to_vec();
    damaged[1] = 7;
    let mut mismatched = good.to_vec();
    mismatched[2..34].copy_from_slice(&BARE_SEED);

    let mut seen = Vec::new();
    for bytes in [other.to_vec(), damaged, mismatched, good[..40].to_vec()] {
        keystore.put(&entry, &bytes).unwrap();
        let error = store.secret(&keystore, id).expect_err("a bad entry");
        let printed = format!("{error} | {error:?}");
        for secret in [&first_secret, &v2_secret, &bare] {
            assert_clean("an error", &printed, secret);
        }
        seen.push(std::mem::discriminant(&error));
    }
    keystore.remove(&entry).unwrap();
    let error = store.secret(&keystore, id).expect_err("no entry");
    assert!(matches!(error, StoreError::SecretMissing));
    assert_clean("an error", &format!("{error} | {error:?}"), &first_secret);
    // The cases above are not all the same error.
    seen.dedup();
    assert!(seen.len() >= 2);

    // The errors of the secret type itself carry no data at all.
    for error in [SecretError::Format, SecretError::PhraseMismatch] {
        assert!(format!("{error} {error:?}").len() < 100);
    }
    // A keystore refuses by length and name, without quoting the secret.
    let too_long = vec![0xAB; parties_store::limits::MAX_SECRET_LEN + 1];
    let error = keystore.put("entry", &too_long).expect_err("too long");
    assert_eq!(
        error,
        KeystoreError::SecretLength {
            len: too_long.len()
        }
    );
    assert!(!format!("{error:?} {error}").contains("171"));
    assert!(!format!("{error:?} {error}").to_lowercase().contains("ab, "));
}

#[test]
fn the_database_files_hold_no_secret() {
    let dir = dir();
    let path = dir.path().join(parties_store::DATABASE_FILE_NAME);
    let keystore = MemoryKeystore::new();
    let [first_secret, v2_secret, bare] = secrets();

    let mut store = Store::open(&path).unwrap();
    // Everything the store does with a secret: add keys of every kind,
    // read them back, restore one, remove one, and the rest of a client's
    // life around it.
    let first = store
        .add_key(
            &keystore,
            NewKey::Device {
                secret: &first_secret,
                label: "This device",
            },
            NOW,
        )
        .unwrap();
    let second = store
        .add_key(
            &keystore,
            NewKey::Passkey {
                secret: &v2_secret,
                credential_id: b"credential-id",
                label: "Passkey",
            },
            NOW,
        )
        .unwrap();
    let third = store
        .add_key(
            &keystore,
            NewKey::Device {
                secret: &bare,
                label: "Imported key",
            },
            NOW,
        )
        .unwrap();
    // The key a hardware key gives: held for the run, with a phrase the
    // derivation has and the record does not.
    let (hardware_phrase, _) = parties_identity::passkey::unlock(&[0x77; 32], None).unwrap();
    let hardware_secret = IdentitySecret::from_phrase(hardware_phrase);
    let fourth = store
        .add_key(
            &keystore,
            NewKey::HardwareKey {
                secret: &hardware_secret,
                credential_id: b"credential-id-of-the-hardware-key",
                label: "YubiKey",
            },
            NOW,
        )
        .unwrap();
    for id in [first, second, third, fourth] {
        store.signing_key(&keystore, id).unwrap();
        store.recovery_phrase(&keystore, id).unwrap();
    }
    store.restore_secret(&keystore, second, &v2_secret).unwrap();
    store
        .restore_secret(&keystore, fourth, &hardware_secret)
        .unwrap();
    // What is held has no phrase in it, and nothing of it is stored.
    let held = keystore
        .get(&entry_name(&hardware_secret.public_key()))
        .unwrap()
        .unwrap();
    assert!(!contains(
        &held,
        hardware_secret.recovery_phrase().unwrap().entropy()
    ));
    assert!(
        !keystore
            .entry_names()
            .contains(&entry_name(&hardware_secret.public_key()))
    );
    let printed = format!("{keystore:?} {keystore:#?}");
    assert_clean("the keystore", &printed, &hardware_secret);
    store.set_primary_key(second).unwrap();
    store.remove_key(&keystore, third).unwrap();
    let party = store
        .add_party(
            &NewParty::new(address("voice.example.org", 7800), "Night Shift"),
            NOW,
        )
        .unwrap();
    store.set_key_linked(first, party, NOW).unwrap();
    store
        .set_account_settings(&AccountSettings {
            display_name: "Sam".to_owned(),
            hardware_key_only: false,
        })
        .unwrap();
    store
        .set_voice_settings(&VoiceSettings {
            output_volume: 70,
            ..VoiceSettings::default()
        })
        .unwrap();

    // While the database is open: the file, its write-ahead log and the
    // index of the log.
    let all: Vec<(String, Vec<u8>)> = [&first_secret, &v2_secret, &bare, &hardware_secret]
        .into_iter()
        .flat_map(needles)
        .collect();
    let borrowed: Vec<(&str, &[u8])> = all
        .iter()
        .map(|(name, needle)| (name.as_str(), needle.as_slice()))
        .collect();
    let open_files = database_files(&path);
    assert!(
        open_files
            .iter()
            .any(|(file, _)| file.to_string_lossy().ends_with("-wal")),
        "the scan covers the write-ahead log"
    );
    assert_absent(&path, &borrowed);

    // And after it is closed, when the log has been folded into the file.
    drop(store);
    assert_absent(&path, &borrowed);

    // The scan would find them: the keystore holds exactly these bytes,
    // and the public halves are in the file.
    let entry = keystore
        .get(&entry_name(&first_secret.public_key()))
        .unwrap()
        .unwrap();
    assert!(contains(&entry, &ENTROPY_FIRST));
    assert!(contains(
        &entry,
        first_secret.signing_key().to_seed().as_slice()
    ));
    let entry = keystore
        .get(&entry_name(&v2_secret.public_key()))
        .unwrap()
        .unwrap();
    assert!(contains(&entry, &ENTROPY_V2));
    let files = database_files(&path);
    for secret in [&first_secret, &v2_secret] {
        assert!(
            files
                .iter()
                .any(|(_, bytes)| contains(bytes, secret.public_key().as_bytes())),
            "the public key is in the database"
        );
    }
    assert!(
        files
            .iter()
            .any(|(_, bytes)| contains(bytes, b"credential-id"))
    );
    // The entry of the key that was removed is gone as well.
    assert_eq!(keystore.len(), 2);
}

#[test]
fn a_keystore_takes_only_valid_names_and_bounded_secrets() {
    let keystore = MemoryKeystore::new();
    assert!(keystore.is_empty());
    keystore.put("identity-key.Ab_9-z", &[1]).unwrap();
    keystore
        .put(
            &"n".repeat(128),
            &vec![2; parties_store::limits::MAX_SECRET_LEN],
        )
        .unwrap();
    assert_eq!(keystore.len(), 2);

    for name in ["", "a b", "a/b", "a:b", "\u{444}", &"n".repeat(129), "a\0"] {
        assert_eq!(
            keystore.put(name, &[1]),
            Err(KeystoreError::EntryName),
            "{name:?}"
        );
        assert_eq!(keystore.get(name).err(), Some(KeystoreError::EntryName));
        assert_eq!(keystore.remove(name), Err(KeystoreError::EntryName));
    }
    assert_eq!(
        keystore.put("entry", &[]),
        Err(KeystoreError::SecretLength { len: 0 })
    );

    // Putting again replaces; removing what is not there is fine.
    keystore.put("identity-key.Ab_9-z", &[3, 4]).unwrap();
    assert_eq!(
        keystore
            .get("identity-key.Ab_9-z")
            .unwrap()
            .unwrap()
            .as_slice(),
        [3, 4]
    );
    assert_eq!(keystore.get("no-such-entry").unwrap(), None);
    keystore.remove("no-such-entry").unwrap();
    keystore.remove("identity-key.Ab_9-z").unwrap();
    assert_eq!(keystore.entry_names(), ["n".repeat(128)]);
}
