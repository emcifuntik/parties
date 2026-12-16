//! The database when the disk or another program gets in the way: a write
//! that fails in the middle, a file another process holds locked, a file
//! that was damaged or cut short, a file removed while it is open.
//!
//! The promises: every failure is a typed error, nothing panics, and what
//! failed left nothing half-written, in memory or on disk.
//!
//! A write that fails in the middle is made with a trigger that a second
//! connection puts into the file: it raises the error SQLite reports for a
//! full disk at exactly the statement the test chooses. A full disk itself
//! cannot be made on every machine a test runs on.

mod common;

use std::fs;
use std::time::{Duration, Instant};

use common::{NOW, address, dir};
use parties_store::{NewParty, PartyId, Store, StoreError};
use rusqlite::Connection;

fn add(store: &mut Store, host: &str, name: &str) -> PartyId {
    store
        .add_party(&NewParty::new(address(host, 7800), name), NOW)
        .expect("a new party")
}

fn names(store: &Store) -> Vec<String> {
    store
        .parties()
        .expect("the list reads")
        .into_iter()
        .map(|party| party.name)
        .collect()
}

/// A store in a file with four parties: A, B, C, D.
fn four(path: &std::path::Path) -> (Store, Vec<PartyId>) {
    let mut store = Store::open(path).expect("a new database");
    let ids = ["a", "b", "c", "d"]
        .iter()
        .map(|name| {
            add(
                &mut store,
                &format!("{name}.example.org"),
                &name.to_uppercase(),
            )
        })
        .collect();
    (store, ids)
}

#[test]
fn a_write_that_fails_in_the_middle_changes_nothing_in_memory_or_on_disk() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    let (mut store, ids) = four(&path);

    // Moving A to the end rewrites the position of every party; the write
    // of D's fails, after A, B and C were written in the transaction.
    let other = Connection::open(&path).expect("a second connection");
    other
        .execute_batch(
            "CREATE TRIGGER fail_d BEFORE UPDATE OF position ON parties \
             WHEN NEW.id = (SELECT id FROM parties WHERE name = 'D') \
             BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END;",
        )
        .expect("the trigger");
    let error = store.move_party(ids[0], 3).expect_err("the write fails");
    assert!(matches!(error, StoreError::Database(_)), "{error:?}");
    assert!(error.to_string().contains("disk is full"), "{error}");
    assert_eq!(names(&store), ["A", "B", "C", "D"], "nothing moved");

    // Not on disk either: another connection reads the old order.
    let on_disk: Vec<String> = other
        .prepare("SELECT name FROM parties ORDER BY position, id")
        .expect("a query")
        .query_map([], |row| row.get(0))
        .expect("rows")
        .collect::<Result<_, _>>()
        .expect("names");
    assert_eq!(on_disk, ["A", "B", "C", "D"]);

    // Other writes go on, and once the disk has room again so does this
    // one.
    store
        .set_party_name(ids[1], "Bee")
        .expect("a write that does not touch the position");
    other
        .execute_batch("DROP TRIGGER fail_d;")
        .expect("the trigger goes");
    store.move_party(ids[0], 3).expect("the move");
    assert_eq!(names(&store), ["Bee", "C", "D", "A"]);
    drop((store, other));
    let store = Store::open(&path).expect("the file opens again");
    assert_eq!(names(&store), ["Bee", "C", "D", "A"]);
}

#[test]
fn a_new_party_that_cannot_be_written_is_not_in_the_list() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    let (mut store, _) = four(&path);
    let other = Connection::open(&path).expect("a second connection");
    other
        .execute_batch(
            "CREATE TRIGGER full BEFORE INSERT ON parties \
             BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END;",
        )
        .expect("the trigger");
    let error = store
        .add_party(&NewParty::new(address("e.example.org", 7800), "E"), NOW)
        .expect_err("the write fails");
    assert!(matches!(error, StoreError::Database(_)), "{error:?}");
    assert_eq!(names(&store), ["A", "B", "C", "D"]);
    // The address is free: nothing of the failed party is held.
    other.execute_batch("DROP TRIGGER full;").expect("dropped");
    add(&mut store, "e.example.org", "E");
    assert_eq!(names(&store), ["A", "B", "C", "D", "E"]);
}

/// The busy timeout of the store is 5 s, and what happens after it is the
/// point: this test waits for it once.
#[test]
fn a_database_another_process_holds_is_waited_for_and_then_reported() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    let (mut store, ids) = four(&path);

    // Held for a moment: the write waits and goes through.
    let other = Connection::open(&path).expect("a second connection");
    other
        .execute_batch("BEGIN IMMEDIATE;")
        .expect("the write lock");
    let holder = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        other.execute_batch("COMMIT;").expect("released");
        other
    });
    store
        .set_party_name(ids[0], "Ay")
        .expect("the write waits for the lock");
    let other = holder.join().expect("the holder");

    // Held for good: the write gives up after the busy timeout, says why,
    // and changes nothing.
    other
        .execute_batch("BEGIN IMMEDIATE;")
        .expect("the write lock");
    let started = Instant::now();
    let error = store
        .set_party_name(ids[1], "Bee")
        .expect_err("the write gives up");
    let waited = started.elapsed();
    assert!(matches!(error, StoreError::Database(_)), "{error:?}");
    assert!(
        error.to_string().contains("locked") || error.to_string().contains("busy"),
        "{error}"
    );
    assert!(waited >= Duration::from_secs(4), "gave up after {waited:?}");
    // Reading is not blocked by a writer in this journal mode.
    assert_eq!(names(&store), ["Ay", "B", "C", "D"]);
    other.execute_batch("ROLLBACK;").expect("released");
    store.set_party_name(ids[1], "Bee").expect("now it goes");
    assert_eq!(names(&store), ["Ay", "Bee", "C", "D"]);
}

/// Opens `path` and reads the list: whatever the file holds, an error or a
/// list, never a panic.
fn open_and_read(path: &std::path::Path) -> Result<Vec<String>, StoreError> {
    let store = Store::open(path)?;
    Ok(store
        .parties()?
        .into_iter()
        .map(|party| party.name)
        .collect())
}

#[test]
fn a_damaged_or_cut_file_is_an_error_and_never_a_panic() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    let (store, _) = four(&path);
    drop(store);
    let whole = fs::read(&path).expect("the file");
    assert!(whole.len() >= 8 * 1024, "{} bytes", whole.len());

    let mut outcomes = Vec::new();
    // Garbage over each page after the first in turn, and the file cut at
    // several lengths.
    let page = 4096;
    for damaged_page in 1..whole.len() / page {
        let mut bytes = whole.clone();
        for (offset, byte) in bytes[damaged_page * page..(damaged_page + 1) * page]
            .iter_mut()
            .enumerate()
        {
            *byte = (offset as u8).wrapping_mul(151).wrapping_add(7);
        }
        fs::write(&path, &bytes).expect("written");
        outcomes.push((format!("page {damaged_page}"), open_and_read(&path)));
    }
    for cut in [100, page, page + 100, whole.len() / 2, whole.len() - 1] {
        fs::write(&path, &whole[..cut]).expect("written");
        outcomes.push((format!("cut at {cut}"), open_and_read(&path)));
    }
    let mut errors = 0;
    for (what, outcome) in &outcomes {
        match outcome {
            Ok(names) => println!("{what}: read {names:?}"),
            Err(error) => {
                println!("{what}: {error}");
                errors += 1;
            }
        }
    }
    // Damage is seen, not read as an empty list in silence.
    assert!(errors > 0, "no damage was noticed: {outcomes:?}");
    for (what, outcome) in &outcomes {
        if let Ok(names) = outcome {
            assert!(
                names.is_empty() || names.len() == 4,
                "{what}: a list that was not written: {names:?}"
            );
        }
    }
}

#[test]
fn a_file_removed_while_it_is_open_does_not_panic_the_store() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    let (mut store, ids) = four(&path);
    // Windows does not let an open database file go; other systems do, and
    // the store goes on with the file it has open.
    let removed = fs::remove_file(&path).is_ok();
    let renamed = store.set_party_name(ids[0], "Ay");
    let listed = store.parties();
    println!(
        "removed: {removed}, write: {renamed:?}, read: {}",
        listed.is_ok()
    );
    if !removed {
        renamed.expect("the file is still there");
        assert_eq!(names(&store), ["Ay", "B", "C", "D"]);
    }
}
