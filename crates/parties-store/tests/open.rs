//! Opening the database: a new file, a file of another version, a file of
//! another application.

mod common;

use std::fs;

use common::{NOW, address, dir};
use parties_identity::PhraseVersion;
use parties_store::settings::{HotkeyAction, HotkeyBinding, InputMode, Light};
use parties_store::{
    APPLICATION_ID, Heard, KeyAlgorithm, KeyHome, MemberAudio, NewParty, PartyIcon, PictureType,
    SCHEMA_VERSION, Store, StoreError, Window,
};
use rusqlite::Connection;

fn user_version(conn: &Connection) -> i64 {
    conn.pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("user_version")
}

#[test]
fn a_new_file_becomes_a_database_of_the_current_version() {
    let dir = dir();
    let path = dir.path().join(parties_store::DATABASE_FILE_NAME);

    let store = Store::open(&path).expect("a new database");
    assert_eq!(store.schema_version(), SCHEMA_VERSION);
    assert!(store.parties().unwrap().is_empty());
    assert_eq!(store.identity().unwrap(), None);
    drop(store);

    let conn = Connection::open(&path).unwrap();
    assert_eq!(user_version(&conn), i64::from(SCHEMA_VERSION));
    let application_id: i32 = conn
        .pragma_query_value(None, "application_id", |row| row.get(0))
        .unwrap();
    assert_eq!(application_id, APPLICATION_ID);
    let journal: String = conn
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap();
    assert_eq!(journal, "wal");
}

#[test]
fn what_was_written_is_there_when_the_file_is_opened_again() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");

    let mut store = Store::open(&path).unwrap();
    let id = store
        .add_party(
            &NewParty::new(address("voice.example.org", 7800), "Night Shift"),
            NOW,
        )
        .unwrap();
    drop(store);

    let store = Store::open(&path).unwrap();
    let party = store.party(id).unwrap().expect("the party");
    assert_eq!(party.name, "Night Shift");
    assert_eq!(party.added_at, NOW);
}

#[test]
fn a_database_of_a_newer_client_is_a_typed_error_and_is_not_changed() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    drop(Store::open(&path).unwrap());

    // What a later version of the client leaves behind.
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE of_a_later_version (id INTEGER PRIMARY KEY);")
        .unwrap();
    conn.pragma_update(None, "user_version", SCHEMA_VERSION + 3)
        .unwrap();
    conn.pragma_update_and_check(None, "journal_mode", "DELETE", |_| Ok(()))
        .unwrap();
    drop(conn);
    let before = fs::read(&path).unwrap();

    let error = Store::open(&path).expect_err("a newer database");
    match error {
        StoreError::NewerSchema { found, supported } => {
            assert_eq!(found, SCHEMA_VERSION + 3);
            assert_eq!(supported, SCHEMA_VERSION);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        error.to_string(),
        format!(
            "the database has schema version {}, and this client reads up to version {}",
            SCHEMA_VERSION + 3,
            SCHEMA_VERSION
        )
    );
    assert_eq!(fs::read(&path).unwrap(), before, "the file was changed");
}

#[test]
fn a_file_of_another_application_is_not_opened_as_a_store() {
    let dir = dir();

    // Another application's SQLite database, marked as such.
    let other = dir.path().join("other.sqlite");
    let conn = Connection::open(&other).unwrap();
    conn.pragma_update(None, "application_id", 0x1234_5678)
        .unwrap();
    drop(conn);
    assert!(matches!(Store::open(&other), Err(StoreError::NotAStore)));

    // An unmarked database with a version number but no tables.
    let versioned = dir.path().join("versioned.sqlite");
    let conn = Connection::open(&versioned).unwrap();
    conn.pragma_update(None, "user_version", 1).unwrap();
    drop(conn);
    assert!(matches!(
        Store::open(&versioned),
        Err(StoreError::NotAStore)
    ));

    // Not a database at all.
    let text = dir.path().join("notes.txt");
    fs::write(
        &text,
        "This is a text file, and a long enough one to have a header.\n".repeat(40),
    )
    .unwrap();
    assert!(matches!(Store::open(&text), Err(StoreError::NotAStore)));
    assert!(fs::read_to_string(&text).unwrap().starts_with("This is"));
}

#[test]
fn an_empty_file_is_a_new_database() {
    let dir = dir();
    let path = dir.path().join("empty.sqlite");
    fs::write(&path, b"").unwrap();
    let store = Store::open(&path).expect("an empty file");
    assert!(store.parties().unwrap().is_empty());
}

#[test]
fn a_path_that_cannot_be_a_file_is_an_error() {
    let dir = dir();
    let missing = dir.path().join("no-such-directory").join("client.sqlite");
    assert!(matches!(
        Store::open(&missing),
        Err(StoreError::Database(_))
    ));
    // A directory is not a database either.
    assert!(Store::open(dir.path()).is_err());
}

#[test]
fn a_database_in_memory_works_like_one_in_a_file() {
    let mut store = Store::open_in_memory().unwrap();
    let id = store
        .add_party(&NewParty::new(address("192.0.2.1", 7800), "Somewhere"), NOW)
        .unwrap();
    assert_eq!(store.parties().unwrap().len(), 1);
    assert!(store.remove_party(id).unwrap());
    assert_eq!(
        format!("{store:?}"),
        format!("Store {{ schema_version: {SCHEMA_VERSION}, .. }}")
    );
}

/// The rows the migration tests start from are rows the API understands:
/// the seed of the current version, read back through the typed interface.
#[test]
fn the_seed_of_the_current_version_reads_through_the_api() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    drop(Store::open(&path).unwrap());
    let seed = format!("tests/seeds/v{SCHEMA_VERSION}.sql");
    let seed = fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(seed))
        .expect("the seed of the current version");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(&seed).expect("the seed");
    drop(conn);

    let store = Store::open(&path).unwrap();
    assert_reads_as_the_seed(&store);

    // Whom the user hears differently, party by party.
    let parties = store.parties().unwrap();
    let night_shift = store.member_audio(parties[0].id).unwrap();
    assert_eq!(night_shift.len(), 2);
    assert_eq!(night_shift[&7].voice.volume, 40);
    assert!(night_shift[&7].stream.muted);
    assert_eq!(night_shift[&7].music.volume, 25);
    // A user id above the signed range is stored as a negative number.
    assert!(night_shift[&(u64::MAX - 1)].voice.muted);
    let film_club = store.member_audio(parties[1].id).unwrap();
    assert_eq!(film_club[&7].voice.volume, 200);
    assert!(store.member_audio(parties[2].id).unwrap().is_empty());
}

/// A database of the client that was released with schema version 1, with
/// rows in every table: this client opens it, and everything is there.
#[test]
fn a_database_of_version_1_opens_with_everything_that_was_in_it() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(include_str!("../migrations/0001_initial.sql"))
        .expect("the schema of version 1");
    conn.pragma_update(None, "application_id", APPLICATION_ID)
        .unwrap();
    conn.pragma_update(None, "user_version", 1).unwrap();
    conn.execute_batch(include_str!("seeds/v1.sql"))
        .expect("the rows of version 1");
    drop(conn);

    let mut store = Store::open(&path).expect("a database of version 1");
    assert_reads_as_the_seed(&store);

    // Nobody was turned down in it, and from now on somebody can be.
    let parties = store.parties().unwrap();
    for party in &parties {
        assert!(store.member_audio(party.id).unwrap().is_empty());
    }
    let quiet = MemberAudio {
        voice: Heard {
            volume: 30,
            muted: false,
        },
        ..MemberAudio::default()
    };
    store
        .set_member_audio(parties[0].id, &[(7, quiet)])
        .unwrap();
    drop(store);

    let conn = Connection::open(&path).unwrap();
    assert_eq!(user_version(&conn), i64::from(SCHEMA_VERSION));
    drop(conn);
    let store = Store::open(&path).expect("a database of this version");
    assert_reads_as_the_seed(&store);
    assert_eq!(store.member_audio(parties[0].id).unwrap()[&7], quiet);
}

/// What the seeds of the versions have in common, read through the typed
/// interface.
fn assert_reads_as_the_seed(store: &Store) {
    let parties = store.parties().unwrap();
    assert_eq!(parties.len(), 3);
    assert_eq!(parties[0].address.to_string(), "voice.example.org:7800");
    assert_eq!(parties[0].icon, PartyIcon::Moon);
    assert_eq!(parties[0].pin.unwrap().key, common::server_key(7));
    assert_eq!(parties[0].last_channel, Some(0x0123_4567_89AB_CDEF));
    // An identifier above the signed range is stored as a negative number.
    assert_eq!(parties[0].last_voice_room, Some(u64::MAX - 1));
    assert_eq!(parties[0].nickname.as_deref(), Some("sam@night"));
    assert_eq!(parties[1].address.to_string(), "[2001:db8::7]:7801");
    assert_eq!(parties[1].pin, None);
    // A picture this version does not know shows as the default one.
    assert_eq!(parties[2].icon, PartyIcon::Server);
    assert_eq!(parties[2].address.port(), 65535);

    let identity = store.identity().unwrap().expect("an identity");
    assert_eq!(identity.primary.home, KeyHome::Device);
    assert_eq!(identity.primary.derivation, Some(PhraseVersion::V2));
    assert_eq!(
        identity.primary.fingerprint().unwrap().to_string(),
        common::SEED_KEY_FINGERPRINT
    );
    assert_eq!(identity.linked.len(), 2);
    assert_eq!(identity.linked[0].home, KeyHome::Passkey);
    assert_eq!(identity.linked[0].derivation, Some(PhraseVersion::V2));
    assert_eq!(identity.linked[1].home, KeyHome::HardwareKey);
    assert_eq!(identity.linked[1].algorithm, KeyAlgorithm::WebauthnEs256);
    assert_eq!(identity.linked[1].public_key.len(), 65);
    assert_eq!(store.key_links(identity.primary.id).unwrap().len(), 2);
    assert_eq!(
        store.parties_without_key(identity.linked[0].id).unwrap(),
        [parties[1].id, parties[2].id]
    );

    let settings = store.settings().unwrap();
    assert_eq!(settings.account.display_name, "sam");
    assert_eq!(settings.voice.input_mode, InputMode::PushToTalk);
    assert_eq!(settings.voice.output_volume, 80);
    assert!(settings.voice.echo_cancellation);
    assert_eq!(settings.video.share_bitrate_kbps, 9000);
    assert!(matches!(
        settings.hotkeys.binding(HotkeyAction::PushToTalk),
        HotkeyBinding::Chord(_)
    ));
    assert_eq!(
        settings.hotkeys.binding(HotkeyAction::ToggleCamera),
        &HotkeyBinding::Unset
    );
    assert!(!settings.app.close_to_tray);
    assert_eq!(settings.appearance.light, Light::Ember);

    let picture = store.profile_picture().unwrap().expect("a picture");
    assert_eq!(picture.info.picture_type, PictureType::Png);
    assert_eq!(picture.bytes.len(), 8);

    let main = store.window_state(Window::Main).unwrap().expect("main");
    assert_eq!(
        (main.position, main.width, main.height),
        (Some((120, 80)), 1280, 800)
    );
    let stream = store.window_state(Window::Stream).unwrap().expect("stream");
    assert_eq!(stream.position, None);
    assert!(stream.maximised);
}
