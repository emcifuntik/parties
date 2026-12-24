//! How the user hears the members of a party: what is kept, what is not,
//! and what happens to rows that cannot be right.

mod common;

use std::path::Path;

use common::{NOW, address, dir};
use parties_store::limits::MAX_MEMBER_AUDIO_ROWS;
use parties_store::{Heard, MemberAudio, NewParty, PartyId, Store, StoreError};
use rusqlite::Connection;

const MILA: u64 = 7;
const JONAS: u64 = 8;

fn heard(volume: u16, muted: bool) -> Heard {
    Heard { volume, muted }
}

/// A member whose voice was set, and nothing else.
fn voice(volume: u16) -> MemberAudio {
    MemberAudio {
        voice: heard(volume, false),
        ..MemberAudio::default()
    }
}

fn party(store: &mut Store, host: &str) -> PartyId {
    store
        .add_party(&NewParty::new(address(host, 7800), "Night Shift"), NOW)
        .expect("a party")
}

/// How many rows the table has, whatever is in them.
fn rows(path: &Path) -> i64 {
    Connection::open(path)
        .and_then(|conn| conn.query_row("SELECT count(*) FROM member_audio", [], |row| row.get(0)))
        .expect("a count")
}

#[test]
fn every_value_is_there_when_the_file_is_opened_again() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    let mut store = Store::open(&path).unwrap();
    let night = party(&mut store, "night.example.org");
    let day = party(&mut store, "day.example.org");
    // A different value in every column, so that no two can be mistaken
    // for each other.
    let mila = MemberAudio {
        voice: heard(40, true),
        stream: heard(0, false),
        music: heard(200, true),
    };
    let jonas = MemberAudio {
        voice: heard(100, false),
        stream: heard(100, true),
        music: heard(25, false),
    };
    store
        .set_member_audio(night, &[(MILA, mila), (u64::MAX, jonas)])
        .unwrap();
    // The same member id in another party is another member.
    store.set_member_audio(day, &[(MILA, jonas)]).unwrap();
    drop(store);

    let store = Store::open(&path).unwrap();
    assert_eq!(
        store.member_audio(night).unwrap(),
        [(MILA, mila), (u64::MAX, jonas)].into()
    );
    assert_eq!(store.member_audio(day).unwrap(), [(MILA, jonas)].into());
}

#[test]
fn a_member_heard_as_by_default_has_no_row() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    let mut store = Store::open(&path).unwrap();
    let night = party(&mut store, "night.example.org");
    assert_eq!(MemberAudio::default(), voice(100));

    store
        .set_member_audio(night, &[(MILA, voice(100)), (JONAS, voice(50))])
        .unwrap();
    assert_eq!(rows(&path), 1);
    // Back at the default, the row goes.
    store
        .set_member_audio(night, &[(JONAS, MemberAudio::default())])
        .unwrap();
    assert_eq!(rows(&path), 0);
    assert!(store.member_audio(night).unwrap().is_empty());
}

#[test]
fn past_the_bound_the_one_changed_longest_ago_goes() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    let mut store = Store::open(&path).unwrap();
    let night = party(&mut store, "night.example.org");
    let day = party(&mut store, "day.example.org");
    store.set_member_audio(day, &[(MILA, voice(50))]).unwrap();
    // The ids fall while the changes go on: the order is that of the
    // changes.
    let most = MAX_MEMBER_AUDIO_ROWS as u64;
    let members: Vec<_> = (1..=most).rev().map(|id| (id, voice(50))).collect();
    store.set_member_audio(night, &members).unwrap();
    assert_eq!(store.member_audio(night).unwrap().len(), members.len());

    // The oldest is changed again, which makes the next one the oldest.
    store.set_member_audio(night, &[(most, voice(60))]).unwrap();
    store
        .set_member_audio(night, &[(most + 1, voice(70))])
        .unwrap();
    let kept = store.member_audio(night).unwrap();
    assert_eq!(kept.len(), MAX_MEMBER_AUDIO_ROWS);
    assert_eq!(kept[&most], voice(60));
    assert_eq!(kept[&(most + 1)], voice(70));
    assert!(!kept.contains_key(&(most - 1)));
    assert!(kept.contains_key(&(most - 2)));
    // The bound is that of one party: the other keeps its row.
    assert_eq!(rows(&path), MAX_MEMBER_AUDIO_ROWS as i64 + 1);
}

#[test]
fn the_rows_go_with_the_party_and_stay_with_its_new_address() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    let mut store = Store::open(&path).unwrap();
    let night = party(&mut store, "night.example.org");
    let day = party(&mut store, "day.example.org");
    store.set_member_audio(night, &[(MILA, voice(50))]).unwrap();
    store.set_member_audio(day, &[(MILA, voice(60))]).unwrap();

    store
        .set_party_address(night, &address("moved.example.org", 7801))
        .unwrap();
    assert_eq!(store.member_audio(night).unwrap()[&MILA], voice(50));

    assert!(store.remove_party(night).unwrap());
    assert_eq!(rows(&path), 1);
    assert!(store.member_audio(night).unwrap().is_empty());
    assert_eq!(store.member_audio(day).unwrap()[&MILA], voice(60));
    // A party that is gone takes nothing any more.
    assert!(matches!(
        store.set_member_audio(night, &[(MILA, voice(50))]),
        Err(StoreError::UnknownParty)
    ));
    assert_eq!(rows(&path), 1);
}

#[test]
fn a_volume_out_of_range_is_written_as_the_nearest_bound() {
    let mut store = Store::open_in_memory().unwrap();
    let night = party(&mut store, "night.example.org");
    store
        .set_member_audio(night, &[(MILA, voice(u16::MAX))])
        .unwrap();
    assert_eq!(store.member_audio(night).unwrap()[&MILA], voice(200));
}

/// Rows of another hand: numbers out of range, texts, nothing at all, more
/// rows than there may be.
#[test]
fn damaged_values_read_as_the_default_and_too_many_rows_are_not_read() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    let mut store = Store::open(&path).unwrap();
    let night = party(&mut store, "night.example.org");
    let day = party(&mut store, "day.example.org");
    drop(store);
    let conn = Connection::open(&path).unwrap();
    // The table as this client makes it takes no text: this one does.
    conn.execute_batch(
        "DROP TABLE member_audio;
         CREATE TABLE member_audio (party_id, user_id, voice_volume, voice_muted, stream_volume,
             stream_muted, music_volume, music_muted, changed);",
    )
    .unwrap();
    let insert = |party: PartyId, values: &str| {
        conn.execute_batch(&format!(
            "INSERT INTO member_audio VALUES ({}, {values})",
            party.get()
        ))
        .unwrap();
    };
    insert(night, "1, 201, 0, 30, 0, 100, 0, 1");
    insert(night, "2, -1, 1, 100, 0, 100, 0, 2");
    insert(night, "3, 'loud', 'yes', NULL, NULL, 12.5, 1, 3");
    insert(night, "4, 9223372036854775807, 7, x'00', -1, 100, 0, 4");
    insert(night, "'mila', 50, 1, 50, 1, 50, 1, 'yesterday'");
    for user in 0..MAX_MEMBER_AUDIO_ROWS + 10 {
        insert(day, &format!("{user}, 50, 0, 100, 0, 100, 0, {user}"));
    }
    drop(conn);

    let mut store = Store::open(&path).unwrap();
    let stream = MemberAudio {
        stream: heard(30, false),
        ..MemberAudio::default()
    };
    let muted = MemberAudio {
        voice: heard(100, true),
        ..MemberAudio::default()
    };
    let music = MemberAudio {
        music: heard(100, true),
        ..MemberAudio::default()
    };
    assert_eq!(
        store.member_audio(night).unwrap(),
        [(1, stream), (2, muted), (3, music)].into()
    );
    let kept = store.member_audio(day).unwrap();
    assert_eq!(kept.len(), MAX_MEMBER_AUDIO_ROWS);
    assert!(!kept.contains_key(&9) && kept.contains_key(&10));

    // Writing goes on, and brings the rows back under the bound.
    store.set_member_audio(day, &[(5_000, voice(60))]).unwrap();
    let kept = store.member_audio(day).unwrap();
    assert_eq!(kept.len(), MAX_MEMBER_AUDIO_ROWS);
    assert_eq!(kept[&5_000], voice(60));
}

/// The count of the changes at its very end: writing goes on.
#[test]
fn a_change_number_at_its_end_does_not_stop_the_writing() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    let mut store = Store::open(&path).unwrap();
    let night = party(&mut store, "night.example.org");
    store.set_member_audio(night, &[(MILA, voice(50))]).unwrap();
    let conn = Connection::open(&path).unwrap();
    conn.execute("UPDATE member_audio SET changed = ?1", [i64::MAX])
        .unwrap();
    drop(conn);
    store
        .set_member_audio(night, &[(JONAS, voice(60))])
        .unwrap();
    assert_eq!(store.member_audio(night).unwrap().len(), 2);
}
