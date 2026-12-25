//! The parties that hold a key, and those that may hold it: asked to take
//! it, with no answer on record.

mod common;

use common::{NOW, address, later};
use parties_identity::PhraseV2;
use parties_store::{
    IdentitySecret, KeyId, KeyLink, MemoryKeystore, NewKey, NewParty, PartyId, Store, StoreError,
};

fn add_key(store: &mut Store, keystore: &MemoryKeystore, seed: u8) -> KeyId {
    let phrase = PhraseV2::from_entropy(&[seed; 16]).expect("16 bytes of entropy");
    let new = NewKey::Device {
        secret: &IdentitySecret::from_phrase(phrase),
        label: "Spare",
    };
    store.add_key(keystore, new, NOW).expect("a key")
}

fn add_party(store: &mut Store, host: &str) -> PartyId {
    store
        .add_party(&NewParty::new(address(host, 7800), host), NOW)
        .expect("a party")
}

/// A party that was asked is told of a removal and asked again, and nobody
/// says of it that it holds the key.
#[test]
fn a_party_that_was_asked_may_hold_the_key_and_is_not_known_to() {
    let dir = common::dir();
    let path = dir.path().join("client.db");
    let mut store = Store::open(&path).expect("a new database");
    let keystore = MemoryKeystore::new();
    add_key(&mut store, &keystore, 1);
    let spare = add_key(&mut store, &keystore, 2);
    let (a, b) = (
        add_party(&mut store, "a.example"),
        add_party(&mut store, "b.example"),
    );
    assert!(store.set_key_asked(spare, a).unwrap(), "the first time");

    // The client ends before the answer comes.
    drop(store);
    let mut store = Store::open(&path).expect("the same database");
    assert_eq!(store.parties_that_may_hold(spare).unwrap(), [a]);
    assert!(store.key_links(spare).unwrap().is_empty());
    assert_eq!(store.parties_without_key(spare).unwrap(), [a, b]);
    assert!(!store.set_key_asked(spare, a).unwrap(), "asked before");

    // The answer: it took the key. Asking once more forgets nothing.
    store.set_key_linked(spare, a, later(10)).unwrap();
    assert!(!store.set_key_asked(spare, a).unwrap());
    let known = [KeyLink {
        party: a,
        linked_at: later(10),
    }];
    assert_eq!(store.key_links(spare).unwrap(), known);
    assert_eq!(store.parties_that_may_hold(spare).unwrap(), [a]);
    assert_eq!(store.parties_without_key(spare).unwrap(), [b]);

    // The other one refuses it.
    store.set_key_asked(spare, b).unwrap();
    assert_eq!(store.parties_that_may_hold(spare).unwrap(), [a, b]);
    assert!(store.set_key_unlinked(spare, b).unwrap());
    assert_eq!(store.parties_that_may_hold(spare).unwrap(), [a]);

    // Nobody is asked to take a key that is gone.
    store.remove_key(&keystore, spare).unwrap();
    assert!(matches!(
        store.set_key_asked(spare, a),
        Err(StoreError::UnknownKey)
    ));
}
