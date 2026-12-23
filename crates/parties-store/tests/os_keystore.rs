//! The operating system's credential store, for real.
//!
//! The test that touches it is ignored by default: it writes to the
//! credential store of whoever runs it (under a service name of its own,
//! which it removes again), and a build machine may have none. Run it with
//!
//! ```text
//! cargo test -p parties-store --test os_keystore -- --ignored
//! ```

mod common;

use common::NOW;
use parties_identity::PhraseV2;
use parties_store::secret::entry_name;
use parties_store::{
    IdentitySecret, Keystore, KeystoreError, NewKey, OsKeystore, Store, StoreError,
};

/// A service name no other run and no client uses.
fn test_service() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!("parties-store-test-{}-{nanos}", std::process::id())
}

#[test]
#[ignore = "writes to the operating system's credential store of the user who runs it"]
fn the_os_keystore_keeps_an_identity_secret() {
    let service = test_service();
    let keystore = OsKeystore::open(&service).expect("the credential store of this system");
    assert_eq!(
        format!("{keystore:?}"),
        format!("OsKeystore {{ service: {service:?} }}")
    );

    // The plain interface: put, get, replace, remove.
    let entry = "plain-entry.with_every-kind.of-character";
    assert_eq!(keystore.get(entry).expect("reading a missing entry"), None);
    keystore.remove(entry).expect("removing a missing entry");
    let binary: Vec<u8> = (0..=255).collect();
    keystore.put(entry, &binary).expect("storing bytes");
    assert_eq!(keystore.get(entry).unwrap().unwrap().as_slice(), binary);
    keystore.put(entry, b"replaced").expect("replacing");
    assert_eq!(
        keystore.get(entry).unwrap().unwrap().as_slice(),
        b"replaced"
    );
    // The largest secret this crate stores.
    let largest = vec![0x5a; parties_store::limits::MAX_SECRET_LEN];
    keystore.put(entry, &largest).expect("the largest secret");
    assert_eq!(keystore.get(entry).unwrap().unwrap().as_slice(), largest);
    keystore.remove(entry).expect("removing");
    assert_eq!(keystore.get(entry).unwrap(), None);

    // Another service does not see the entries of this one.
    let other = OsKeystore::open(&format!("{service}-other")).unwrap();
    keystore.put(entry, b"mine").unwrap();
    assert_eq!(other.get(entry).unwrap(), None);
    keystore.remove(entry).unwrap();

    // An identity, through the store: the secret survives a new keystore
    // handle, as it survives a restart of the client.
    let mut store = Store::open_in_memory().unwrap();
    let secret = IdentitySecret::from_phrase(PhraseV2::from_entropy(&[0x11; 16]).unwrap());
    let id = store
        .add_key(
            &keystore,
            NewKey::Device {
                secret: &secret,
                label: "This device",
            },
            NOW,
        )
        .expect("adding a key");

    let keystore = OsKeystore::open(&service).expect("a second handle");
    let signing_key = store
        .signing_key(&keystore, id)
        .expect("the key, read back");
    assert_eq!(signing_key.public_key(), secret.public_key());
    let phrase = store.recovery_phrase(&keystore, id).unwrap().unwrap();
    assert_eq!(
        phrase.expose().as_str(),
        secret.recovery_phrase().unwrap().expose().as_str()
    );

    // Removing the identity leaves nothing in the credential store.
    store
        .remove_identity(&keystore)
        .expect("removing the identity");
    assert_eq!(
        keystore.get(&entry_name(&secret.public_key())).unwrap(),
        None
    );
    assert!(matches!(
        store.signing_key(&keystore, id),
        Err(StoreError::UnknownKey)
    ));
}

#[test]
fn a_service_name_must_be_a_valid_name() {
    for name in ["", "two words", "a:b", "a/b"] {
        assert_eq!(
            OsKeystore::open(name).err(),
            Some(KeystoreError::EntryName),
            "{name:?}"
        );
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "ios", target_os = "android")))]
#[test]
fn a_platform_without_a_keystore_says_so() {
    assert_eq!(
        OsKeystore::open("parties-store-test").err(),
        Some(KeystoreError::Unsupported)
    );
}
