//! The identity: keys in the database, secrets in the keystore, links to
//! parties.

mod common;

use common::{NOW, address, later};
use parties_identity::{PhraseV2, PhraseVersion, SigningKey, passkey};
use parties_store::limits::{MAX_CREDENTIAL_ID_LEN, MAX_KEYS};
use parties_store::secret::entry_name;
use parties_store::{
    IdentitySecret, KeyAlgorithm, KeyHome, KeyId, KeyLink, Keystore, KeystoreError, MemoryKeystore,
    NewKey, NewParty, PartyId, Store, StoreError,
};
use zeroize::Zeroizing;

fn store() -> Store {
    Store::open_in_memory().expect("a database in memory")
}

/// A version 2 identity that depends on `seed` only.
fn phrase_secret(seed: u8) -> IdentitySecret {
    let phrase = PhraseV2::from_entropy(&[seed; 16]).expect("16 bytes of entropy");
    IdentitySecret::from_phrase(phrase)
}

fn add_device(store: &mut Store, keystore: &dyn Keystore, seed: u8) -> KeyId {
    store
        .add_key(
            keystore,
            NewKey::Device {
                secret: &phrase_secret(seed),
                label: "This device",
            },
            NOW,
        )
        .expect("a device key")
}

/// What a hardware key gives for a credential that depends on `seed` only:
/// the key of the passkey derivation, as the client makes it.
fn hardware_secret(seed: u8) -> IdentitySecret {
    let (phrase, _) = passkey::unlock(&[seed; 32], None).expect("no record");
    IdentitySecret::from_phrase(phrase)
}

fn add_hardware(store: &mut Store, keystore: &dyn Keystore, seed: u8) -> KeyId {
    store
        .add_key(
            keystore,
            NewKey::HardwareKey {
                secret: &hardware_secret(seed),
                credential_id: &[seed; 32],
                label: "YubiKey",
            },
            NOW,
        )
        .expect("a hardware key")
}

fn add_party(store: &mut Store, host: &str) -> PartyId {
    store
        .add_party(&NewParty::new(address(host, 7800), host), NOW)
        .expect("a party")
}

/// A keystore that refuses to do one thing.
#[derive(Default)]
struct BrokenKeystore {
    inner: MemoryKeystore,
    fail_put: bool,
    fail_remove: bool,
}

impl Keystore for BrokenKeystore {
    fn put(&self, entry: &str, secret: &[u8]) -> Result<(), KeystoreError> {
        if self.fail_put {
            return Err(KeystoreError::NoAccess("locked".to_owned()));
        }
        self.inner.put(entry, secret)
    }

    fn hold(&self, entry: &str, secret: &[u8]) -> Result<(), KeystoreError> {
        if self.fail_put {
            return Err(KeystoreError::NoAccess("locked".to_owned()));
        }
        self.inner.hold(entry, secret)
    }

    fn get(&self, entry: &str) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
        self.inner.get(entry)
    }

    fn remove(&self, entry: &str) -> Result<(), KeystoreError> {
        if self.fail_remove {
            return Err(KeystoreError::NoAccess("locked".to_owned()));
        }
        self.inner.remove(entry)
    }
}

#[test]
fn a_new_device_has_no_identity() {
    let store = store();
    assert_eq!(store.identity().unwrap(), None);
    assert!(store.keys().unwrap().is_empty());
}

#[test]
fn a_device_key_puts_its_secret_in_the_keystore_and_its_public_half_in_the_database() {
    let mut store = store();
    let keystore = MemoryKeystore::new();
    let secret = phrase_secret(1);
    let public_key = secret.public_key();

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

    let identity = store.identity().unwrap().expect("an identity");
    assert!(identity.linked.is_empty());
    let key = &identity.primary;
    assert_eq!(key.id, id);
    assert!(key.primary);
    assert_eq!(key.algorithm, KeyAlgorithm::Ed25519);
    assert_eq!(key.public_key, public_key.as_bytes());
    assert_eq!(key.ed25519(), Some(public_key));
    assert_eq!(key.fingerprint(), Some(public_key.fingerprint()));
    assert_eq!(key.home, KeyHome::Device);
    assert_eq!(key.derivation, Some(PhraseVersion::V2));
    assert_eq!(key.credential_id, None);
    assert_eq!(key.label, "This device");
    assert_eq!(key.added_at, NOW);
    assert_eq!(key.last_used_at, None);
    assert_eq!(store.key(id).unwrap().as_ref(), Some(key));
    assert_eq!(identity.keys().count(), 1);

    // One entry, named after the public key.
    assert_eq!(keystore.entry_names(), [entry_name(&public_key)]);
    assert_eq!(
        entry_name(&public_key),
        format!("identity-key.{public_key}")
    );

    // What comes back signs as the key and shows the same phrase.
    let signing_key = store.signing_key(&keystore, id).unwrap();
    assert_eq!(signing_key.public_key(), public_key);
    let signature = signing_key.sign(b"a message");
    assert!(public_key.verify(b"a message", &signature).is_ok());
    let phrase = store
        .recovery_phrase(&keystore, id)
        .unwrap()
        .expect("a phrase");
    assert_eq!(
        phrase.expose().as_str(),
        secret.recovery_phrase().unwrap().expose().as_str()
    );

    store.record_key_used(id, later(5)).unwrap();
    store.set_key_label(id, "Laptop").unwrap();
    let key = store.key(id).unwrap().unwrap();
    assert_eq!(key.last_used_at, Some(later(5)));
    assert_eq!(key.label, "Laptop");
}

#[test]
fn a_bare_key_has_no_phrase_and_can_gain_one() {
    let mut store = store();
    let keystore = MemoryKeystore::new();
    // The key of a phrase, imported without the phrase.
    let with_phrase = phrase_secret(3);
    let seed = with_phrase.signing_key().to_seed();
    let bare = IdentitySecret::from_key(SigningKey::from_seed(&seed));
    let id = store
        .add_key(
            &keystore,
            NewKey::Device {
                secret: &bare,
                label: "Imported key",
            },
            NOW,
        )
        .unwrap();
    assert_eq!(store.key(id).unwrap().unwrap().derivation, None);
    assert!(store.recovery_phrase(&keystore, id).unwrap().is_none());
    assert_eq!(
        store.signing_key(&keystore, id).unwrap().public_key(),
        bare.public_key()
    );

    // A phrase of another identity is not accepted for this record.
    assert!(matches!(
        store.restore_secret(&keystore, id, &phrase_secret(4)),
        Err(StoreError::KeyMismatch)
    ));
    assert!(store.recovery_phrase(&keystore, id).unwrap().is_none());

    // Its own phrase is, and the record says so from then on.
    store.restore_secret(&keystore, id, &with_phrase).unwrap();
    assert_eq!(
        store.key(id).unwrap().unwrap().derivation,
        Some(PhraseVersion::V2)
    );
    let phrase = store.recovery_phrase(&keystore, id).unwrap().unwrap();
    assert_eq!(
        phrase.expose().as_str(),
        with_phrase.recovery_phrase().unwrap().expose().as_str()
    );
    assert_eq!(keystore.len(), 1);
}

#[test]
fn a_secret_that_went_missing_is_reported_and_can_be_restored() {
    let mut store = store();
    let keystore = MemoryKeystore::new();
    let secret = phrase_secret(1);
    let id = add_device(&mut store, &keystore, 1);

    // The keystore lost the entry: a restored backup, a cleared profile.
    keystore.remove(&entry_name(&secret.public_key())).unwrap();
    assert!(matches!(
        store.signing_key(&keystore, id),
        Err(StoreError::SecretMissing)
    ));
    // The record is still there, with the fingerprint to check against.
    let key = store.key(id).unwrap().unwrap();
    assert_eq!(key.fingerprint(), Some(secret.public_key().fingerprint()));

    // Another identity's secret is refused and not written.
    assert!(matches!(
        store.restore_secret(&keystore, id, &phrase_secret(2)),
        Err(StoreError::KeyMismatch)
    ));
    assert!(keystore.is_empty());

    store.restore_secret(&keystore, id, &secret).unwrap();
    assert_eq!(
        store.signing_key(&keystore, id).unwrap().public_key(),
        secret.public_key()
    );
}

#[test]
fn an_entry_that_holds_another_key_or_nonsense_is_refused() {
    let mut store = store();
    let keystore = MemoryKeystore::new();
    let id = add_device(&mut store, &keystore, 1);
    let entry = entry_name(&phrase_secret(1).public_key());

    // The entry of another identity under this key's name.
    let other_keystore = MemoryKeystore::new();
    add_device(&mut self::store(), &other_keystore, 2);
    let other = other_keystore
        .get(&entry_name(&phrase_secret(2).public_key()))
        .unwrap()
        .expect("the other entry");
    keystore.put(&entry, &other).unwrap();
    assert!(matches!(
        store.signing_key(&keystore, id),
        Err(StoreError::KeyMismatch)
    ));

    // Bytes that are not an entry.
    keystore.put(&entry, b"garbage bytes in the entry").unwrap();
    let error = store.secret(&keystore, id).expect_err("nonsense");
    assert!(matches!(error, StoreError::Secret(_)), "{error:?}");
    assert!(!format!("{error:?} {error}").contains("garbage"));
}

#[test]
fn a_passkey_key_records_its_credential_and_its_expected_fingerprint() {
    let mut store = store();
    let keystore = MemoryKeystore::new();
    // What the passkey gave when it was created.
    let prf_output = [0x42; 32];
    let (phrase, key) = passkey::unlock(&prf_output, None).unwrap();
    let secret = IdentitySecret::from_phrase(phrase);
    assert_eq!(secret.public_key(), key.public_key());

    let id = store
        .add_key(
            &keystore,
            NewKey::Passkey {
                secret: &secret,
                credential_id: b"credential-id-of-the-passkey",
                label: "Passkey",
            },
            NOW,
        )
        .unwrap();

    let record = store.key(id).unwrap().unwrap();
    assert_eq!(record.home, KeyHome::Passkey);
    assert!(record.home.has_secret_on_device());
    assert_eq!(record.derivation, Some(PhraseVersion::V2));
    assert_eq!(
        record.credential_id.as_deref(),
        Some(b"credential-id-of-the-passkey".as_slice())
    );

    // A later unlock is checked against the fingerprint on record: the
    // same passkey passes, another one is refused.
    let expected = record.fingerprint().expect("a software key");
    assert!(passkey::unlock(&prf_output, Some(&expected)).is_ok());
    assert!(passkey::unlock(&[0x43; 32], Some(&expected)).is_err());

    // After the first unlock the key is used like a device key.
    assert_eq!(
        store.signing_key(&keystore, id).unwrap().public_key(),
        key.public_key()
    );
}

#[test]
fn the_key_of_a_hardware_key_is_held_for_the_run_and_never_stored() {
    let mut store = store();
    let keystore = MemoryKeystore::new();
    add_device(&mut store, &keystore, 1);
    let id = add_hardware(&mut store, &keystore, 9);
    let secret = hardware_secret(9);

    let key = store.key(id).unwrap().unwrap();
    assert!(!key.primary);
    assert_eq!(key.home, KeyHome::HardwareKey);
    assert!(!key.home.has_secret_on_device());
    assert_eq!(key.algorithm, KeyAlgorithm::Ed25519);
    assert_eq!(key.ed25519(), Some(secret.public_key()));
    assert_eq!(key.credential_id.as_deref(), Some([9; 32].as_slice()));
    // No phrase is on record for it, though the derivation has one.
    assert_eq!(key.derivation, None);
    assert!(secret.recovery_phrase().is_some());

    // Held, not stored: a real keystore keeps nothing of it.
    let entry = entry_name(&secret.public_key());
    assert_eq!(keystore.len(), 1, "only the device key is stored");
    assert!(!keystore.entry_names().contains(&entry));
    assert_eq!(keystore.held_names(), core::slice::from_ref(&entry));

    // While the client runs it signs like any key, and shows no phrase.
    assert_eq!(
        store.signing_key(&keystore, id).unwrap().public_key(),
        secret.public_key()
    );
    assert!(store.recovery_phrase(&keystore, id).unwrap().is_none());

    // The next run: the hardware key has to be asked again.
    keystore.forget_held();
    assert!(matches!(
        store.signing_key(&keystore, id),
        Err(StoreError::KeyLocked)
    ));
    assert!(matches!(
        store.recovery_phrase(&keystore, id),
        Err(StoreError::KeyLocked)
    ));

    // Another hardware key is not this key.
    assert!(matches!(
        store.restore_secret(&keystore, id, &hardware_secret(8)),
        Err(StoreError::KeyMismatch)
    ));
    assert!(keystore.held_names().is_empty());

    // The same one brings the key back, held again and still not stored.
    store.restore_secret(&keystore, id, &secret).unwrap();
    assert_eq!(
        store.signing_key(&keystore, id).unwrap().public_key(),
        secret.public_key()
    );
    assert_eq!(keystore.len(), 1);
    assert_eq!(keystore.held_names(), [entry]);
    assert_eq!(store.key(id).unwrap().unwrap().derivation, None);
    assert!(store.recovery_phrase(&keystore, id).unwrap().is_none());

    // Removing the key lets go of what is held.
    store.remove_key(&keystore, id).unwrap();
    assert!(keystore.held_names().is_empty());
    assert_eq!(keystore.len(), 1);
}

#[test]
fn a_hardware_key_can_be_the_only_key_of_an_identity() {
    let mut store = store();
    let keystore = MemoryKeystore::new();
    let id = add_hardware(&mut store, &keystore, 9);

    let identity = store.identity().unwrap().unwrap();
    assert_eq!(identity.primary.id, id);
    assert_eq!(identity.primary.home, KeyHome::HardwareKey);
    assert_eq!(
        identity.primary.fingerprint(),
        Some(hardware_secret(9).signing_key().fingerprint())
    );
    assert!(keystore.is_empty(), "nothing of it is stored");
    assert!(store.signing_key(&keystore, id).is_ok());

    // Removing the identity lets go of the held key too.
    store.remove_identity(&keystore).unwrap();
    assert!(keystore.held_names().is_empty());
    assert_eq!(store.identity().unwrap(), None);
}

#[test]
fn a_key_that_cannot_be_held_is_not_recorded() {
    let mut store = store();
    let keystore = BrokenKeystore {
        fail_put: true,
        ..BrokenKeystore::default()
    };
    let added = store.add_key(
        &keystore,
        NewKey::HardwareKey {
            secret: &hardware_secret(9),
            credential_id: &[9; 32],
            label: "YubiKey",
        },
        NOW,
    );
    assert!(matches!(added, Err(StoreError::Keystore(_))));
    assert!(store.keys().unwrap().is_empty());
}

#[test]
fn the_first_key_is_primary_and_the_primary_key_can_be_changed() {
    let mut store = store();
    let keystore = MemoryKeystore::new();
    let first = add_device(&mut store, &keystore, 1);
    let second = add_device(&mut store, &keystore, 2);
    let third = add_hardware(&mut store, &keystore, 3);

    let identity = store.identity().unwrap().unwrap();
    assert_eq!(identity.primary.id, first);
    let linked: Vec<KeyId> = identity.linked.iter().map(|key| key.id).collect();
    assert_eq!(linked, [second, third]);

    store.set_primary_key(second).unwrap();
    let identity = store.identity().unwrap().unwrap();
    assert_eq!(identity.primary.id, second);
    let linked: Vec<KeyId> = identity.linked.iter().map(|key| key.id).collect();
    assert_eq!(linked, [first, third]);
    let primaries = store
        .keys()
        .unwrap()
        .iter()
        .filter(|key| key.primary)
        .count();
    assert_eq!(primaries, 1);

    store.set_primary_key(first).unwrap();
    store.remove_key(&keystore, second).unwrap();
    assert!(matches!(
        store.set_primary_key(second),
        Err(StoreError::UnknownKey)
    ));
    // A failed change leaves the primary key where it was.
    assert_eq!(store.identity().unwrap().unwrap().primary.id, first);
}

#[test]
fn removing_a_key_removes_its_secret_first() {
    let mut store = store();
    let keystore = MemoryKeystore::new();
    let first = add_device(&mut store, &keystore, 1);
    let second = add_device(&mut store, &keystore, 2);
    assert_eq!(keystore.len(), 2);

    // The primary key stays while there are others.
    assert!(matches!(
        store.remove_key(&keystore, first),
        Err(StoreError::PrimaryKey)
    ));
    assert_eq!(keystore.len(), 2);

    store.remove_key(&keystore, second).unwrap();
    assert_eq!(
        keystore.entry_names(),
        [entry_name(&phrase_secret(1).public_key())]
    );
    assert_eq!(store.keys().unwrap().len(), 1);
    assert_eq!(store.key(second).unwrap(), None);

    // The last key is not removed one by one.
    assert!(matches!(
        store.remove_key(&keystore, first),
        Err(StoreError::LastKey)
    ));
    assert!(matches!(
        store.remove_key(&keystore, second),
        Err(StoreError::UnknownKey)
    ));
    assert_eq!(keystore.len(), 1);
}

#[test]
fn the_identity_can_be_removed_as_a_whole() {
    let mut store = store();
    let keystore = MemoryKeystore::new();
    add_device(&mut store, &keystore, 1);
    add_device(&mut store, &keystore, 2);
    add_hardware(&mut store, &keystore, 3);
    let party = add_party(&mut store, "a.example");
    let first = store.identity().unwrap().unwrap().primary.id;
    store.set_key_linked(first, party, NOW).unwrap();

    store.remove_identity(&keystore).unwrap();

    assert_eq!(store.identity().unwrap(), None);
    assert!(keystore.is_empty());
    assert!(store.key_links(first).unwrap().is_empty());
    // The parties are not part of the identity.
    assert_eq!(store.parties().unwrap().len(), 1);
    // Removing nothing is fine, and a new identity can follow.
    store.remove_identity(&keystore).unwrap();
    let again = add_device(&mut store, &keystore, 1);
    assert!(again.get() > first.get(), "ids are not reused");
    assert!(store.key(again).unwrap().unwrap().primary);
}

#[test]
fn a_keystore_that_fails_leaves_the_database_as_it_was() {
    let mut store = store();

    // Adding: no record without its secret.
    let locked = BrokenKeystore {
        fail_put: true,
        ..BrokenKeystore::default()
    };
    let error = store
        .add_key(
            &locked,
            NewKey::Device {
                secret: &phrase_secret(1),
                label: "This device",
            },
            NOW,
        )
        .expect_err("the keystore is locked");
    assert!(matches!(
        error,
        StoreError::Keystore(KeystoreError::NoAccess(_))
    ));
    assert_eq!(store.identity().unwrap(), None);

    // Removing: no record gone while its secret is still there.
    let sticky = BrokenKeystore {
        fail_remove: true,
        ..BrokenKeystore::default()
    };
    add_device(&mut store, &sticky, 1);
    let second = add_device(&mut store, &sticky, 2);
    assert!(matches!(
        store.remove_key(&sticky, second),
        Err(StoreError::Keystore(_))
    ));
    assert!(store.key(second).unwrap().is_some());
    assert!(matches!(
        store.remove_identity(&sticky),
        Err(StoreError::Keystore(_))
    ));
    assert_eq!(store.keys().unwrap().len(), 2);
    assert_eq!(sticky.inner.len(), 2);
}

#[test]
fn a_key_is_added_once_and_within_the_bounds() {
    let mut store = store();
    let keystore = MemoryKeystore::new();
    add_device(&mut store, &keystore, 1);

    let again = store.add_key(
        &keystore,
        NewKey::Device {
            secret: &phrase_secret(1),
            label: "Again",
        },
        NOW,
    );
    assert!(matches!(again, Err(StoreError::KeyExists)));

    let hardware = |credential_id: &[u8], label: &str| {
        let mut store = self::store();
        store.add_key(
            &MemoryKeystore::new(),
            NewKey::HardwareKey {
                secret: &hardware_secret(4),
                credential_id,
                label,
            },
            NOW,
        )
    };
    assert!(hardware(&[1; MAX_CREDENTIAL_ID_LEN], "Key").is_ok());
    assert!(matches!(
        hardware(&[1; MAX_CREDENTIAL_ID_LEN + 1], "Key"),
        Err(StoreError::Value {
            field: "credential id"
        })
    ));
    assert!(matches!(
        hardware(&[], "Key"),
        Err(StoreError::Value {
            field: "credential id"
        })
    ));
    assert!(matches!(
        hardware(&[1], ""),
        Err(StoreError::Text {
            field: "key label",
            ..
        })
    ));
    let first = store.keys().unwrap()[0].id;
    assert!(matches!(
        store.set_key_label(first, &"x".repeat(65)),
        Err(StoreError::Text { .. })
    ));

    for seed in 2..=u8::try_from(MAX_KEYS).unwrap() {
        add_hardware(&mut store, &keystore, seed);
    }
    assert_eq!(store.keys().unwrap().len(), MAX_KEYS);
    let one_more = store.add_key(
        &keystore,
        NewKey::Device {
            secret: &phrase_secret(200),
            label: "One more",
        },
        NOW,
    );
    assert!(matches!(
        one_more,
        Err(StoreError::Full {
            what: "keys",
            limit: MAX_KEYS
        })
    ));
    // The key that did not fit left no entry behind.
    assert_eq!(keystore.len(), 1);
}

#[test]
fn links_say_which_parties_hold_which_key() {
    let mut store = store();
    let keystore = MemoryKeystore::new();
    let device = add_device(&mut store, &keystore, 1);
    let passkey = add_device(&mut store, &keystore, 2);
    let a = add_party(&mut store, "a.example");
    let b = add_party(&mut store, "b.example");
    let c = add_party(&mut store, "c.example");

    // The device key joined everywhere; the passkey is linked party by
    // party as the client connects.
    for party in [a, b, c] {
        store.set_key_linked(device, party, NOW).unwrap();
    }
    store.set_key_linked(passkey, b, later(10)).unwrap();
    assert!(store.parties_without_key(device).unwrap().is_empty());
    assert_eq!(store.parties_without_key(passkey).unwrap(), [a, c]);
    assert_eq!(
        store.key_links(passkey).unwrap(),
        [KeyLink {
            party: b,
            linked_at: later(10)
        }]
    );

    // Recording a link again keeps the first time.
    store.set_key_linked(passkey, b, later(99)).unwrap();
    assert_eq!(store.key_links(passkey).unwrap()[0].linked_at, later(10));

    // Links follow the order of the list.
    store.set_key_linked(passkey, a, later(20)).unwrap();
    store.move_party(b, 0).unwrap();
    let order: Vec<PartyId> = store
        .key_links(passkey)
        .unwrap()
        .iter()
        .map(|link| link.party)
        .collect();
    assert_eq!(order, [b, a]);

    assert!(store.set_key_unlinked(passkey, a).unwrap());
    assert!(!store.set_key_unlinked(passkey, a).unwrap());
    assert_eq!(store.parties_without_key(passkey).unwrap(), [a, c]);

    // A link goes with its party and with its key.
    store.remove_party(b).unwrap();
    assert!(store.key_links(passkey).unwrap().is_empty());
    assert_eq!(store.key_links(device).unwrap().len(), 2);
    store.remove_key(&keystore, passkey).unwrap();
    assert!(store.key_links(passkey).unwrap().is_empty());

    assert!(matches!(
        store.set_key_linked(passkey, a, NOW),
        Err(StoreError::UnknownKey)
    ));
    assert!(matches!(
        store.set_key_linked(device, b, NOW),
        Err(StoreError::UnknownParty)
    ));
}
