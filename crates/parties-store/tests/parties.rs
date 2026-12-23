//! The list of parties: adding, ordering, pins, and where the user was.

mod common;

use common::{NOW, address, later, server_key};
use parties_store::limits::{MAX_PARTIES, MAX_PARTY_NAME_CHARS};
use parties_store::{
    NewParty, PartyAddress, PartyIcon, PartyId, Pin, Store, StoreError, TextProblem,
};

fn store() -> Store {
    Store::open_in_memory().expect("a database in memory")
}

fn add(store: &mut Store, host: &str, name: &str) -> PartyId {
    store
        .add_party(&NewParty::new(address(host, 7800), name), NOW)
        .expect("a new party")
}

fn names(store: &Store) -> Vec<String> {
    store
        .parties()
        .unwrap()
        .into_iter()
        .map(|party| party.name)
        .collect()
}

#[test]
fn a_party_is_stored_with_everything_it_was_added_with() {
    let mut store = store();
    let new = NewParty {
        address: address("Voice.Example.org", 7801),
        name: "Night Shift".to_owned(),
        icon: PartyIcon::Moon,
        server_key: Some(server_key(1)),
        nickname: Some("sam@night".to_owned()),
    };
    let id = store.add_party(&new, NOW).unwrap();

    let party = store.party(id).unwrap().expect("the party");
    assert_eq!(party.id, id);
    // A host name is kept in lowercase.
    assert_eq!(party.address.to_string(), "voice.example.org:7801");
    assert_eq!(party.address.port(), 7801);
    assert_eq!(party.name, "Night Shift");
    assert_eq!(party.icon, PartyIcon::Moon);
    assert_eq!(
        party.pin,
        Some(Pin {
            key: server_key(1),
            pinned_at: NOW
        })
    );
    assert_eq!(party.nickname.as_deref(), Some("sam@night"));
    assert_eq!(party.added_at, NOW);
    assert_eq!(party.last_connected_at, None);
    assert_eq!(party.last_channel, None);
    assert_eq!(party.last_voice_room, None);

    assert_eq!(store.parties().unwrap(), std::slice::from_ref(&party));
    assert_eq!(
        store.party_by_address(&new.address).unwrap(),
        Some(party.clone())
    );
    assert_eq!(
        store.party_by_server_key(&server_key(1)).unwrap(),
        Some(party)
    );
    assert_eq!(store.party_by_server_key(&server_key(2)).unwrap(), None);
}

#[test]
fn every_kind_of_host_is_stored_and_read_back() {
    let mut store = store();
    for (host, shown) in [
        ("voice.example.org", "voice.example.org:7800"),
        ("192.0.2.7", "192.0.2.7:7800"),
        ("[2001:db8::7]", "[2001:db8::7]:7800"),
        ("localhost", "localhost:7800"),
    ] {
        let id = add(&mut store, host, host);
        assert_eq!(store.party(id).unwrap().unwrap().address.to_string(), shown);
    }
    assert!(PartyAddress::new("example.org".parse().unwrap(), 0).is_err());
}

#[test]
fn every_icon_has_a_name_that_reads_back() {
    let mut store = store();
    for (index, icon) in PartyIcon::ALL.into_iter().enumerate() {
        assert_eq!(PartyIcon::from_name(icon.name()), icon);
        let id = add(&mut store, &format!("host{index}.example"), "Party");
        store.set_party_icon(id, icon).unwrap();
        assert_eq!(store.party(id).unwrap().unwrap().icon, icon);
    }
    assert_eq!(PartyIcon::from_name("nonsense"), PartyIcon::Server);
}

#[test]
fn parties_keep_the_order_the_user_gave_them() {
    let mut store = store();
    let a = add(&mut store, "a.example", "A");
    let b = add(&mut store, "b.example", "B");
    let c = add(&mut store, "c.example", "C");
    let d = add(&mut store, "d.example", "D");
    assert_eq!(names(&store), ["A", "B", "C", "D"]);

    store.move_party(d, 0).unwrap();
    assert_eq!(names(&store), ["D", "A", "B", "C"]);
    store.move_party(a, 2).unwrap();
    assert_eq!(names(&store), ["D", "B", "A", "C"]);
    // Past the end is the end; moving to where it is changes nothing.
    store.move_party(b, 99).unwrap();
    assert_eq!(names(&store), ["D", "A", "C", "B"]);
    store.move_party(c, 2).unwrap();
    assert_eq!(names(&store), ["D", "A", "C", "B"]);

    // A removed party leaves the order of the others, and a new one goes
    // to the end.
    assert!(store.remove_party(a).unwrap());
    assert!(!store.remove_party(a).unwrap());
    let e = add(&mut store, "e.example", "E");
    assert_eq!(names(&store), ["D", "C", "B", "E"]);
    assert!(e.get() > d.get(), "ids are not reused");

    assert!(matches!(
        store.move_party(a, 0),
        Err(StoreError::UnknownParty)
    ));
}

#[test]
fn an_address_and_a_server_key_belong_to_one_party() {
    let mut store = store();
    let first = store
        .add_party(
            &NewParty {
                server_key: Some(server_key(1)),
                ..NewParty::new(address("a.example", 7800), "A")
            },
            NOW,
        )
        .unwrap();
    let second = add(&mut store, "b.example", "B");

    // The same address, also written differently.
    let again = NewParty::new(address("A.EXAMPLE", 7800), "A again");
    assert!(matches!(
        store.add_party(&again, NOW),
        Err(StoreError::AddressInUse)
    ));
    // Another port is another address.
    store
        .add_party(&NewParty::new(address("a.example", 7801), "A2"), NOW)
        .unwrap();

    // The same server key at another address.
    let moved = NewParty {
        server_key: Some(server_key(1)),
        ..NewParty::new(address("c.example", 7800), "C")
    };
    assert!(matches!(
        store.add_party(&moved, NOW),
        Err(StoreError::ServerKeyInUse)
    ));
    assert!(matches!(
        store.pin_party(second, &server_key(1), NOW),
        Err(StoreError::ServerKeyInUse)
    ));
    assert!(matches!(
        store.repin_party(second, &server_key(1), NOW),
        Err(StoreError::ServerKeyInUse)
    ));
    assert!(matches!(
        store.set_party_address(second, &address("a.example", 7800)),
        Err(StoreError::AddressInUse)
    ));
    assert_eq!(names(&store), ["A", "B", "A2"]);

    // A server that moves keeps its record and its pin.
    store
        .set_party_address(first, &address("new.example", 7900))
        .unwrap();
    let party = store.party(first).unwrap().unwrap();
    assert_eq!(party.address.to_string(), "new.example:7900");
    assert_eq!(party.pin.unwrap().key, server_key(1));
    // Setting the address a party already has is not a conflict.
    store
        .set_party_address(first, &address("new.example", 7900))
        .unwrap();
    // The old address is free again.
    add(&mut store, "a.example", "A3");
}

#[test]
fn a_pin_is_set_once_and_replaced_only_deliberately() {
    let mut store = store();
    let id = add(&mut store, "a.example", "A");
    assert_eq!(store.party(id).unwrap().unwrap().pin, None);

    store.pin_party(id, &server_key(1), NOW).unwrap();
    let pinned = Pin {
        key: server_key(1),
        pinned_at: NOW,
    };
    assert_eq!(store.party(id).unwrap().unwrap().pin, Some(pinned));

    // Pinning the same key again keeps "trusted since".
    store.pin_party(id, &server_key(1), later(60)).unwrap();
    assert_eq!(store.party(id).unwrap().unwrap().pin, Some(pinned));
    store.repin_party(id, &server_key(1), later(60)).unwrap();
    assert_eq!(store.party(id).unwrap().unwrap().pin, Some(pinned));

    // Another key is refused by the call the connect path uses ...
    assert!(matches!(
        store.pin_party(id, &server_key(2), later(60)),
        Err(StoreError::PinnedToAnotherKey)
    ));
    assert_eq!(store.party(id).unwrap().unwrap().pin, Some(pinned));

    // ... and accepted by the deliberate one, with a new time.
    store.repin_party(id, &server_key(2), later(120)).unwrap();
    assert_eq!(
        store.party(id).unwrap().unwrap().pin,
        Some(Pin {
            key: server_key(2),
            pinned_at: later(120)
        })
    );
    // The old key names no party any more.
    assert_eq!(store.party_by_server_key(&server_key(1)).unwrap(), None);
    assert_eq!(
        store
            .party_by_server_key(&server_key(2))
            .unwrap()
            .unwrap()
            .id,
        id
    );
}

#[test]
fn the_last_place_and_the_last_connection_are_remembered() {
    let mut store = store();
    let id = add(&mut store, "a.example", "A");

    store.record_connected(id, later(10)).unwrap();
    store.set_last_channel(id, Some(42)).unwrap();
    // Identifiers are unsigned 64-bit numbers, the largest included.
    store.set_last_voice_room(id, Some(u64::MAX)).unwrap();
    let party = store.party(id).unwrap().unwrap();
    assert_eq!(party.last_connected_at, Some(later(10)));
    assert_eq!(party.last_channel, Some(42));
    assert_eq!(party.last_voice_room, Some(u64::MAX));

    store.set_last_channel(id, Some(0)).unwrap();
    store.set_last_voice_room(id, None).unwrap();
    let party = store.party(id).unwrap().unwrap();
    assert_eq!(party.last_channel, Some(0));
    assert_eq!(party.last_voice_room, None);
}

#[test]
fn the_name_and_the_nickname_can_be_changed_within_their_bounds() {
    let mut store = store();
    let id = add(&mut store, "a.example", "A");

    store.set_party_name(id, "Night Shift").unwrap();
    store.set_party_nickname(id, Some("sam")).unwrap();
    let party = store.party(id).unwrap().unwrap();
    assert_eq!(party.name, "Night Shift");
    assert_eq!(party.nickname.as_deref(), Some("sam"));
    store.set_party_nickname(id, None).unwrap();
    assert_eq!(store.party(id).unwrap().unwrap().nickname, None);

    let long = "x".repeat(MAX_PARTY_NAME_CHARS + 1);
    assert!(matches!(
        store.set_party_name(id, &long),
        Err(StoreError::Text {
            field: "party name",
            problem: TextProblem::TooLong { max_chars: 64 }
        })
    ));
    assert!(matches!(
        store.set_party_name(id, "  "),
        Err(StoreError::Text {
            problem: TextProblem::Empty,
            ..
        })
    ));
    assert!(matches!(
        store.set_party_nickname(id, Some(&"n".repeat(33))),
        Err(StoreError::Text {
            field: "nickname",
            problem: TextProblem::TooLong { max_chars: 32 }
        })
    ));
    assert!(matches!(
        store.set_party_nickname(id, Some("evil\u{202E}name")),
        Err(StoreError::Text {
            problem: TextProblem::Character,
            ..
        })
    ));
    assert!(matches!(
        store.add_party(&NewParty::new(address("b.example", 7800), ""), NOW),
        Err(StoreError::Text { .. })
    ));
    // Nothing of the refused values was stored.
    let party = store.party(id).unwrap().unwrap();
    assert_eq!((party.name.as_str(), party.nickname), ("Night Shift", None));
    assert_eq!(store.parties().unwrap().len(), 1);
}

#[test]
fn a_party_that_does_not_exist_is_an_error_not_a_silent_success() {
    let mut store = store();
    let id = add(&mut store, "a.example", "A");
    store.remove_party(id).unwrap();

    assert_eq!(store.party(id).unwrap(), None);
    let unknown = |result: Result<(), StoreError>| {
        assert!(
            matches!(result, Err(StoreError::UnknownParty)),
            "{result:?}"
        );
    };
    unknown(store.set_party_name(id, "A"));
    unknown(store.set_party_icon(id, PartyIcon::Film));
    unknown(store.set_party_nickname(id, None));
    unknown(store.set_party_address(id, &address("z.example", 1)));
    unknown(store.pin_party(id, &server_key(1), NOW));
    unknown(store.repin_party(id, &server_key(1), NOW));
    unknown(store.record_connected(id, NOW));
    unknown(store.set_last_channel(id, Some(1)));
    unknown(store.set_last_voice_room(id, None));
}

#[test]
fn the_list_has_a_bound() {
    let mut store = store();
    for index in 0..MAX_PARTIES {
        add(&mut store, &format!("host{index}.example"), "Party");
    }
    let one_more = NewParty::new(address("one-more.example", 7800), "Party");
    assert!(matches!(
        store.add_party(&one_more, NOW),
        Err(StoreError::Full {
            what: "parties",
            limit: MAX_PARTIES
        })
    ));
    assert_eq!(store.parties().unwrap().len(), MAX_PARTIES);
}
