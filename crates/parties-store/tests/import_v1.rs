//! The import from the 1.x client, on a fixture of its database built from
//! the C++ schema (`tests/common/mod.rs`).

mod common;

use std::fs;

use common::{
    NOW, V1_FINGERPRINT, V1_PASSWORD, V1_PHRASE, V1_PUBLIC_KEY_HEX, V1_SEED_HEX, V1Database,
    address, assert_absent, contains, database_files, dir, hex, later, used_v1_database,
};
use parties_identity::{PhraseVersion, PublicKey, SigningKey};
use parties_store::secret::entry_name;
use parties_store::settings::{
    CameraResolution, Chord, CodecChoice, FrameRate, HotkeyAction, HotkeyBinding, InputMode, Key,
    Modifiers, ShareScale, VideoSettings,
};
use parties_store::v1::{self, ImportError, ImportItem, ImportOptions, ImportReport, Outcome};
use parties_store::{
    IdentitySecret, KeyHome, Keystore, KeystoreError, MemoryKeystore, NewKey, NewParty, PartyIcon,
    Settings, Store, StoreError,
};
use zeroize::Zeroizing;

const WINDOWS: ImportOptions = ImportOptions {
    windows_hotkeys: true,
};
const NOT_WINDOWS: ImportOptions = ImportOptions {
    windows_hotkeys: false,
};

fn store() -> Store {
    Store::open_in_memory().expect("a database in memory")
}

fn v1_public_key() -> PublicKey {
    PublicKey::from_slice(&hex(V1_PUBLIC_KEY_HEX)).expect("the public key of the vector")
}

fn outcome(report: &ImportReport, key: &str) -> Outcome {
    report
        .preference(key)
        .unwrap_or_else(|| panic!("no line about {key}"))
        .outcome
}

fn server_line<'a>(report: &'a ImportReport, name: &str) -> &'a v1::ReportEntry {
    report
        .entries()
        .iter()
        .find(
            |entry| matches!(&entry.item, ImportItem::Server { name: found, .. } if found == name),
        )
        .unwrap_or_else(|| panic!("no line about the server {name}"))
}

/// A chord of Windows key codes.
fn chord(modifiers: Modifiers, keys: &[Key]) -> HotkeyBinding {
    HotkeyBinding::Chord(Chord::new(modifiers, keys).expect("a valid chord"))
}

#[test]
fn a_used_database_is_read_into_an_identity_parties_and_settings() {
    let dir = dir();
    let path = dir.path().join(v1::WINDOWS_DATABASE_NAME);
    used_v1_database(&path);

    let import = v1::read_with(&path, WINDOWS).expect("a 1.x database");

    // The identity: the same key, with its phrase, as derivation version 1.
    let identity = import.identity().expect("an identity");
    assert_eq!(identity.public_key(), v1_public_key());
    assert_eq!(
        identity.public_key().fingerprint().to_string(),
        V1_FINGERPRINT
    );
    assert_eq!(identity.derivation(), Some(PhraseVersion::V1));
    assert_eq!(
        identity.signing_key().to_seed().as_slice(),
        hex(V1_SEED_HEX)
    );
    assert_eq!(
        identity.recovery_phrase().unwrap().expose().as_str(),
        V1_PHRASE
    );

    // The servers, in the order of the 1.x list (by name), without pins.
    let parties: Vec<&NewParty> = import.parties().collect();
    let shown: Vec<(String, String)> = parties
        .iter()
        .map(|party| (party.name.clone(), party.address.to_string()))
        .collect();
    assert_eq!(
        shown,
        [
            ("Attic".to_owned(), "[2001:db8::7]:7800".to_owned()),
            ("Film Club".to_owned(), "192.0.2.7:7801".to_owned()),
            (
                "Night Shift".to_owned(),
                "voice.example.org:7800".to_owned()
            ),
        ]
    );
    assert!(parties.iter().all(|party| party.server_key.is_none()));
    assert!(parties.iter().all(|party| party.icon == PartyIcon::Server));
    // The last user name is the nickname where it differs from the
    // display name ("Sam").
    let nicknames: Vec<Option<&str>> = parties
        .iter()
        .map(|party| party.nickname.as_deref())
        .collect();
    assert_eq!(nicknames, [None, None, Some("sam@night")]);

    // The settings, over the defaults.
    let settings = import.settings(Settings::default());
    assert_eq!(settings.account.display_name, "Sam");
    let voice = &settings.voice;
    assert_eq!(
        voice.input_device.as_deref(),
        Some("Microphone (USB Audio)")
    );
    assert_eq!(voice.output_device.as_deref(), Some("Speakers (USB Audio)"));
    assert_eq!(voice.input_mode, InputMode::PushToTalk);
    // 0.4 on a meter from -60 dB to 0 dB.
    assert_eq!(voice.sensitivity_db, -36);
    assert!(!voice.noise_suppression);
    assert!(voice.echo_cancellation);
    assert!(voice.automatic_gain);
    assert_eq!(voice.output_volume, 80);
    assert_eq!(voice.push_to_talk_release_ms, 250);
    assert_eq!(voice.stream_volume, 150);
    assert_eq!(voice.auxiliary_volume, 25);
    assert_eq!(voice.auxiliary_send_volume, 200);
    let video = &settings.video;
    assert_eq!(video.camera_device.as_deref(), Some("USB Camera"));
    assert_eq!(video.camera_resolution, CameraResolution::P1080);
    assert_eq!(video.codec, CodecChoice::H264);
    assert_eq!(video.share_scale, ShareScale::Quarter);
    assert_eq!(video.share_frame_rate, FrameRate::Fps30);
    assert_eq!(video.share_bitrate_kbps, 8000);
    assert_eq!(settings.app.notification_volume, 0);
    assert!(!settings.app.close_to_tray);
    assert!(settings.app.diagnostics_overlay);

    // Shortcuts: virtual-key 5 is the fourth mouse button; modifiers 3 are
    // Ctrl and Shift; a second key comes before the main one.
    let hotkeys = &settings.hotkeys;
    assert_eq!(
        hotkeys.binding(HotkeyAction::PushToTalk),
        &chord(Modifiers::NONE, &[Key::Mouse(4)])
    );
    assert_eq!(
        hotkeys.binding(HotkeyAction::ToggleMute),
        &chord(Modifiers::CTRL.with(Modifiers::SHIFT), &[Key::Code(77)])
    );
    assert_eq!(
        hotkeys.binding(HotkeyAction::ToggleDeafen),
        &chord(Modifiers::ALT, &[Key::Code(71), Key::Code(68)])
    );
    assert_eq!(
        hotkeys.binding(HotkeyAction::ToggleCamera),
        &HotkeyBinding::Default
    );

    // What 1.x does not have stays at the default.
    let default = Settings::default();
    assert_eq!(video.share_audio, default.video.share_audio);
    assert_eq!(video.camera_frame_rate, default.video.camera_frame_rate);
    assert_eq!(settings.appearance, default.appearance);
    assert_eq!(settings.app.update_channel, default.app.update_channel);

    // Reading changed nothing in the 1.x file.
    let again = v1::read_with(&path, WINDOWS).unwrap();
    assert_eq!(again.report(), import.report());
}

#[test]
fn the_report_says_what_was_and_was_not_carried_over() {
    let dir = dir();
    let path = dir.path().join(v1::WINDOWS_DATABASE_NAME);
    used_v1_database(&path);
    let import = v1::read_with(&path, WINDOWS).unwrap();
    let report = import.report();

    let identity = report
        .entry(&ImportItem::Identity)
        .expect("the identity line");
    assert_eq!(identity.outcome, Outcome::Carried);
    assert!(identity.note.contains("derivation version 1"));
    assert!(identity.note.contains(V1_FINGERPRINT));

    for name in ["Attic", "Film Club", "Night Shift"] {
        let line = server_line(report, name);
        assert_eq!(line.outcome, Outcome::Carried);
        assert!(line.note.contains("without a pinned key"));
    }

    // Server trust is not migrated, and the report says so in words.
    let trust = report
        .entry(&ImportItem::ServerTrust)
        .expect("the trust line");
    assert_eq!(trust.outcome, Outcome::Dropped);
    assert!(trust.note.starts_with("server trust is not migrated"));
    assert!(trust.note.contains("4 pinned certificate fingerprints"));
    assert!(trust.note.contains("new identity key"));
    assert!(trust.note.contains("join link"));

    let passwords = report
        .entry(&ImportItem::SavedPasswords)
        .expect("the password line");
    assert_eq!(passwords.outcome, Outcome::Dropped);
    assert!(passwords.note.starts_with("1 saved passwords"));
    let tickets = report
        .entry(&ImportItem::ResumptionTickets)
        .expect("the ticket line");
    assert_eq!(tickets.outcome, Outcome::Dropped);
    let per_user = report
        .entry(&ImportItem::PerUserAudio)
        .expect("the per-user line");
    assert_eq!(per_user.outcome, Outcome::Dropped);
    assert!(per_user.note.starts_with("5 values"));
    let old_file = report
        .entry(&ImportItem::OldDatabase)
        .expect("the line about the old file");
    assert_eq!(old_file.outcome, Outcome::Remains);
    assert!(old_file.note.contains("plain text"));

    for key in [
        "audio.denoise",
        "audio.normalize",
        "audio.aec",
        "audio.ptt",
        "audio.vad",
        "audio.ptt_delay",
        "audio.capture_device",
        "audio.playback_device",
        "audio.voice_volume",
        "audio.stream_volume",
        "audio.secondary_volume",
        "audio.music_send_volume",
        "audio.notification_volume",
        "audio.ptt_key",
        "audio.mute_key",
        "audio.deafen_key",
        "video.share_bitrate",
        "video.share_fps",
        "video.share_codec",
        "video.share_scale",
        "video.camera_device",
        "video.camera_quality",
        "window.tray_mode",
        "diag.overlay",
        "profile.global_name",
    ] {
        assert_eq!(outcome(report, key), Outcome::Carried, "{key}");
    }
    assert_eq!(outcome(report, "audio.vad_threshold"), Outcome::Changed);
    for key in [
        "audio.normalize_target",
        "net.compatibility_mode",
        "security.ticket_trust_epoch",
    ] {
        assert_eq!(outcome(report, key), Outcome::Dropped, "{key}");
    }

    // Every preference of the fixture is accounted for: its own line, a
    // line for its shortcut, or the line about per-user values.
    let in_shortcut = |key: &str| key.ends_with("_key2") || key.ends_with("_mods");
    let conn = rusqlite::Connection::open(&path).unwrap();
    let mut statement = conn.prepare("SELECT key FROM preferences").unwrap();
    let keys: Vec<String> = statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(keys.len(), 40);
    for key in keys {
        assert!(
            report.preference(&key).is_some() || in_shortcut(&key) || key.starts_with("user."),
            "{key} is not in the report"
        );
    }

    // The text form has one line per entry and names the outcomes.
    let text = report.to_string();
    assert_eq!(text.lines().count(), report.entries().len());
    assert!(text.contains("carried identity: "));
    assert!(text.contains("dropped server trust: server trust is not migrated"));
    assert!(text.contains("changed preference audio.vad_threshold: "));
    assert!(text.contains("remains the 1.x database: "));
    assert_eq!(
        report.with_outcome(Outcome::Remains).count(),
        1,
        "only the old file remains"
    );
}

#[test]
fn the_report_holds_no_secret_and_no_value() {
    let dir = dir();
    let path = dir.path().join(v1::WINDOWS_DATABASE_NAME);
    used_v1_database(&path);
    let import = v1::read_with(&path, WINDOWS).unwrap();

    let printed = format!(
        "{}\n{:?}\n{:?}\n{:?}",
        import.report(),
        import.report(),
        import,
        import.identity()
    );
    for secret in [
        V1_PHRASE,
        "abandon",
        V1_SEED_HEX,
        V1_PASSWORD,
        "ticket-bytes",
        // Values of preferences, and the pinned fingerprints.
        "Microphone (USB Audio)",
        "USB Camera",
        "AA:BB:CC",
    ] {
        assert!(!printed.contains(secret), "the report shows {secret:?}");
    }
    // The fingerprint is public and is what the user checks.
    assert!(printed.contains(V1_FINGERPRINT));
}

#[test]
fn applying_writes_the_key_to_the_keystore_and_the_rest_to_the_database() {
    let dir = dir();
    let old = dir.path().join(v1::WINDOWS_DATABASE_NAME);
    let new = dir.path().join(parties_store::DATABASE_FILE_NAME);
    used_v1_database(&old);
    let old_before = fs::read(&old).unwrap();

    let mut store = Store::open(&new).unwrap();
    let keystore = MemoryKeystore::new();
    assert_eq!(store.v1_import_time().unwrap(), None);

    let import = v1::read_with(&old, WINDOWS).unwrap();
    let planned = import.report().clone();
    let expected_settings = import.settings(Settings::default());
    let report = import.apply(&mut store, &keystore, NOW).unwrap();
    assert_eq!(
        report, planned,
        "on a new database the dry run is what happens"
    );
    drop(store);

    // The 1.x file is as it was.
    assert_eq!(fs::read(&old).unwrap(), old_before);

    let store = Store::open(&new).unwrap();
    assert_eq!(store.v1_import_time().unwrap(), Some(NOW));

    let identity = store.identity().unwrap().expect("the imported identity");
    assert!(identity.linked.is_empty());
    let key = &identity.primary;
    assert_eq!(key.ed25519(), Some(v1_public_key()));
    assert_eq!(key.home, KeyHome::Device);
    assert_eq!(key.derivation, Some(PhraseVersion::V1));
    assert_eq!(key.label, v1::IMPORTED_KEY_LABEL);
    assert_eq!(key.added_at, NOW);

    // The keystore has the one entry, and it gives back key and phrase.
    assert_eq!(keystore.entry_names(), [entry_name(&v1_public_key())]);
    let signing_key = store.signing_key(&keystore, key.id).unwrap();
    assert_eq!(signing_key.to_seed().as_slice(), hex(V1_SEED_HEX));
    let phrase = store.recovery_phrase(&keystore, key.id).unwrap().unwrap();
    assert_eq!(phrase.expose().as_str(), V1_PHRASE);

    let parties = store.parties().unwrap();
    let names: Vec<&str> = parties.iter().map(|party| party.name.as_str()).collect();
    assert_eq!(names, ["Attic", "Film Club", "Night Shift"]);
    for party in &parties {
        assert_eq!(party.pin, None, "server trust is not migrated");
        assert_eq!(party.added_at, NOW);
        assert_eq!(party.last_connected_at, None);
        // Whether the 2.0 server knows the key is not known yet.
        assert_eq!(store.parties_without_key(key.id).unwrap().len(), 3);
    }
    assert_eq!(parties[2].nickname.as_deref(), Some("sam@night"));

    assert_eq!(store.settings().unwrap(), expected_settings);
    drop(store);

    // Neither the key nor the phrase nor the password is in the new
    // database files.
    let seed = hex(V1_SEED_HEX);
    assert_absent(
        &new,
        &[
            ("the seed", &seed),
            ("the seed in hex", V1_SEED_HEX.as_bytes()),
            ("the phrase", V1_PHRASE.as_bytes()),
            ("the start of the phrase", b"abandon abandon"),
            ("the saved password", V1_PASSWORD.as_bytes()),
            ("the resumption ticket", b"ticket-bytes-of-a-session"),
            ("a pinned certificate", b"AA:BB:CC"),
        ],
    );
    // The scan can find things: the public key is there.
    let files = database_files(&new);
    assert!(
        files
            .iter()
            .any(|(_, bytes)| contains(bytes, &hex(V1_PUBLIC_KEY_HEX)))
    );
}

#[test]
fn an_import_into_a_database_with_content_adds_and_never_replaces() {
    let dir = dir();
    let old = dir.path().join(v1::WINDOWS_DATABASE_NAME);
    used_v1_database(&old);

    let mut store = store();
    let keystore = MemoryKeystore::new();
    // The device already has an identity, one of the servers, and settings.
    let own = IdentitySecret::from_key(SigningKey::from_seed(&[9; 32]));
    let own_id = store
        .add_key(
            &keystore,
            NewKey::Device {
                secret: &own,
                label: "Mine",
            },
            NOW,
        )
        .unwrap();
    let mut existing = NewParty::new(address("voice.example.org", 7800), "My name for it");
    existing.server_key = Some(common::server_key(4));
    let existing = store.add_party(&existing, NOW).unwrap();
    let mut settings = Settings::default();
    settings.appearance.backdrop_blur = false;
    settings.app.start_with_system = true;
    settings.voice.output_volume = 55;
    store.set_settings(&settings).unwrap();

    let report = v1::read_with(&old, WINDOWS)
        .unwrap()
        .apply(&mut store, &keystore, later(60))
        .unwrap();

    // The identity stays; the imported one is dropped and says why.
    let identity = store.identity().unwrap().unwrap();
    assert_eq!(identity.primary.id, own_id);
    assert!(identity.linked.is_empty());
    assert_eq!(keystore.entry_names(), [entry_name(&own.public_key())]);
    let line = report.entry(&ImportItem::Identity).unwrap();
    assert_eq!(line.outcome, Outcome::Dropped);
    assert!(line.note.contains("already has an identity"));

    // The party that was there keeps its name and its pin.
    let parties = store.parties().unwrap();
    let names: Vec<&str> = parties.iter().map(|party| party.name.as_str()).collect();
    assert_eq!(names, ["My name for it", "Attic", "Film Club"]);
    assert_eq!(
        store.party(existing).unwrap().unwrap().pin.unwrap().key,
        common::server_key(4)
    );
    let line = server_line(&report, "Night Shift");
    assert_eq!(line.outcome, Outcome::Dropped);
    assert_eq!(line.note, "already in the list of parties");
    assert_eq!(server_line(&report, "Attic").outcome, Outcome::Carried);

    // Settings 1.x had replace the value; the others stay.
    let read = store.settings().unwrap();
    assert_eq!(read.voice.output_volume, 80);
    assert!(!read.appearance.backdrop_blur);
    assert!(read.app.start_with_system);
    assert_eq!(store.v1_import_time().unwrap(), Some(later(60)));
}

#[test]
fn a_keystore_that_fails_leaves_nothing_of_the_import_behind() {
    struct Locked;
    impl Keystore for Locked {
        fn put(&self, _: &str, _: &[u8]) -> Result<(), KeystoreError> {
            Err(KeystoreError::NoAccess("locked".to_owned()))
        }
        fn get(&self, _: &str) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
            Ok(None)
        }
        fn remove(&self, _: &str) -> Result<(), KeystoreError> {
            Ok(())
        }
    }

    let dir = dir();
    let old = dir.path().join(v1::WINDOWS_DATABASE_NAME);
    used_v1_database(&old);
    let mut store = store();

    let error = v1::read_with(&old, WINDOWS)
        .unwrap()
        .apply(&mut store, &Locked, NOW)
        .expect_err("the keystore is locked");
    assert!(matches!(error, StoreError::Keystore(_)), "{error:?}");

    assert_eq!(store.identity().unwrap(), None);
    assert!(store.parties().unwrap().is_empty());
    assert_eq!(store.settings().unwrap(), Settings::default());
    assert_eq!(store.v1_import_time().unwrap(), None);

    // The import can be tried again.
    let keystore = MemoryKeystore::new();
    v1::read_with(&old, WINDOWS)
        .unwrap()
        .apply(&mut store, &keystore, NOW)
        .unwrap();
    assert_eq!(store.parties().unwrap().len(), 3);
    assert_eq!(keystore.len(), 1);
}

#[test]
fn shortcuts_are_carried_only_where_their_key_codes_mean_something() {
    let dir = dir();
    let path = dir.path().join(v1::WINDOWS_DATABASE_NAME);
    used_v1_database(&path);

    let import = v1::read_with(&path, NOT_WINDOWS).unwrap();
    let settings = import.settings(Settings::default());
    for &action in HotkeyAction::ALL {
        assert_eq!(settings.hotkeys.binding(action), &HotkeyBinding::Default);
    }
    for key in ["audio.ptt_key", "audio.mute_key", "audio.deafen_key"] {
        let line = import.report().preference(key).unwrap();
        assert_eq!(line.outcome, Outcome::Dropped);
        assert!(line.note.contains("Windows key codes"));
    }
    // The input mode is not a shortcut and is carried everywhere.
    assert_eq!(settings.voice.input_mode, InputMode::PushToTalk);

    // The default follows the platform the test runs on.
    assert_eq!(ImportOptions::default().windows_hotkeys, cfg!(windows));
    let by_default = v1::read(&path).unwrap();
    let carried = by_default
        .settings(Settings::default())
        .hotkeys
        .binding(HotkeyAction::PushToTalk)
        != &HotkeyBinding::Default;
    assert_eq!(carried, cfg!(windows));
}

#[test]
fn every_form_of_a_1_x_identity_keeps_its_public_key() {
    let dir = dir();
    let seed = hex(V1_SEED_HEX);
    let public_key = hex(V1_PUBLIC_KEY_HEX);
    let read = |name: &str, phrase: &str, public_key: &[u8], secret_key: &[u8]| {
        let path = dir.path().join(name);
        let database = V1Database::create(&path);
        database.identity(phrase, public_key, secret_key);
        database.close();
        v1::read_with(&path, WINDOWS).unwrap()
    };
    let line = |import: &v1::V1Import| {
        import
            .report()
            .entry(&ImportItem::Identity)
            .unwrap()
            .clone()
    };

    // A key imported as 64 hex digits: no phrase (`on_import_key`).
    let import = read("bare.db", "", &public_key, &seed);
    let identity = import.identity().expect("the bare key");
    assert_eq!(identity.public_key(), v1_public_key());
    assert_eq!(identity.derivation(), None);
    assert_eq!(line(&import).outcome, Outcome::Carried);
    assert!(line(&import).note.contains("no recovery phrase"));

    // A phrase typed with extra white space: the key 1.x derived from the
    // text as typed, and that text.
    let typed = V1_PHRASE.replacen(' ', "  ", 1);
    let typed_key = parties_identity::PhraseV1::parse(&typed)
        .unwrap()
        .signing_key();
    let import = read(
        "typed.db",
        &typed,
        typed_key.public_key().as_bytes(),
        typed_key.to_seed().as_slice(),
    );
    let identity = import.identity().unwrap();
    assert_eq!(identity.public_key(), typed_key.public_key());
    assert_ne!(identity.public_key(), v1_public_key());
    assert_eq!(identity.recovery_phrase().unwrap().expose().as_str(), typed);
    assert_eq!(line(&import).outcome, Outcome::Carried);

    // A phrase that does not give the stored key: the key wins, because
    // it is what the servers know.
    let import = read(
        "mismatch.db",
        V1_PHRASE,
        common::server_key(9).as_bytes(),
        &[7; 32],
    );
    let identity = import.identity().unwrap();
    assert_eq!(identity.public_key(), common::server_key(7));
    assert_eq!(identity.derivation(), None);
    assert_eq!(line(&import).outcome, Outcome::Changed);
    assert!(line(&import).note.contains("phrase is not kept"));
    assert!(
        line(&import)
            .note
            .contains("stored public key did not belong")
    );

    // Text in the phrase column that is not a phrase.
    let import = read(
        "not-a-phrase.db",
        "twelve words but not from the list",
        &public_key,
        &seed,
    );
    assert_eq!(import.identity().unwrap().public_key(), v1_public_key());
    assert_eq!(import.identity().unwrap().derivation(), None);
    assert_eq!(line(&import).outcome, Outcome::Changed);

    // A phrase longer than the store keeps: the key without the phrase.
    let long = V1_PHRASE.replacen(' ', &" ".repeat(2000), 1);
    let long_key = parties_identity::PhraseV1::parse(&long)
        .unwrap()
        .signing_key();
    let import = read(
        "long.db",
        &long,
        long_key.public_key().as_bytes(),
        long_key.to_seed().as_slice(),
    );
    assert_eq!(
        import.identity().unwrap().public_key(),
        long_key.public_key()
    );
    assert_eq!(import.identity().unwrap().derivation(), None);
    assert_eq!(line(&import).outcome, Outcome::Changed);

    // No usable key, a good phrase: the key comes from the phrase.
    let import = read("phrase-only.db", V1_PHRASE, &public_key, b"short");
    let identity = import.identity().unwrap();
    assert_eq!(identity.public_key(), v1_public_key());
    assert_eq!(identity.derivation(), Some(PhraseVersion::V1));
    assert_eq!(line(&import).outcome, Outcome::Changed);

    // Nothing usable at all.
    let import = read("nothing.db", "", &public_key, b"");
    assert!(import.identity().is_none());
    assert_eq!(line(&import).outcome, Outcome::Dropped);
    assert!(import.report().entry(&ImportItem::OldDatabase).is_none());
}

#[test]
fn servers_that_cannot_be_parties_are_dropped_with_a_reason() {
    let dir = dir();
    let path = dir.path().join("servers.db");
    let database = V1Database::create(&path);
    database
        .server("Good", "example.org", 7800, "", "", "")
        .server("Same again", "EXAMPLE.org", 7800, "", "", "")
        .server("Bad host", "not a host!", 7800, "", "", "")
        .server("Nowhere", "0.0.0.0", 7800, "", "", "")
        .server("Port zero", "a.example", 0, "", "", "")
        .server("Port too high", "b.example", 70000, "", "", "")
        .server("", "c.example", 7800, "", "", "")
        .server(
            &"n".repeat(200),
            "d.example",
            7800,
            "",
            &"u".repeat(200),
            "",
        )
        .server("Evil\u{202E}name\n", "e.example", 7800, "", "", "");
    database.close();

    let import = v1::read_with(&path, WINDOWS).unwrap();
    let report = import.report();
    let parties: Vec<(String, String)> = import
        .parties()
        .map(|party| (party.name.clone(), party.address.to_string()))
        .collect();
    assert_eq!(
        parties,
        [
            // An empty name sorts first; the party is named after its host.
            ("c.example".to_owned(), "c.example:7800".to_owned()),
            ("Evilname".to_owned(), "e.example:7800".to_owned()),
            ("Good".to_owned(), "example.org:7800".to_owned()),
            ("n".repeat(64), "d.example:7800".to_owned()),
        ]
    );
    let long = import
        .parties()
        .find(|party| party.name.len() == 64)
        .unwrap();
    assert_eq!(long.nickname.as_deref(), Some("u".repeat(32).as_str()));

    assert_eq!(server_line(report, "c.example").outcome, Outcome::Changed);
    for (name, reason) in [
        ("Same again", "same address"),
        ("Bad host", "not a host name or address"),
        ("Nowhere", "not a host name or address"),
        ("Port zero", "port from 1 to 65535"),
        ("Port too high", "port from 1 to 65535"),
    ] {
        let line = server_line(report, name);
        assert_eq!(line.outcome, Outcome::Dropped, "{name}");
        assert!(line.note.contains(reason), "{name}: {}", line.note);
    }
    // No identity: nothing to say about the old file.
    assert!(report.entry(&ImportItem::Identity).is_none());
    // Trust is reported even when there was none.
    assert!(report.entry(&ImportItem::ServerTrust).is_some());

    // All of it applies to a database.
    let mut store = store();
    import
        .apply(&mut store, &MemoryKeystore::new(), NOW)
        .unwrap();
    assert_eq!(store.parties().unwrap().len(), 4);
    assert_eq!(store.identity().unwrap(), None);
}

#[test]
fn preferences_with_unusable_values_are_dropped_and_do_not_stop_the_import() {
    let dir = dir();
    let path = dir.path().join("prefs.db");
    let database = V1Database::create(&path);
    database
        .pref("audio.voice_volume", "loud")
        .pref("audio.stream_volume", "7.5")
        .pref("audio.secondary_volume", "-3")
        .pref("audio.notification_volume", "NaN")
        .pref("audio.vad_threshold", "inf")
        .pref("audio.ptt_delay", "99999")
        .pref("audio.vad", "0")
        .pref("video.share_bitrate", "1000")
        .pref("video.share_fps", "9")
        .pref("video.share_codec", "-1")
        .pref("video.share_scale", "1.5")
        .pref("video.camera_quality", "three")
        .pref("audio.capture_device", " \t ")
        .pref("audio.mute_key", "0")
        .pref("audio.deafen_key", "300")
        .pref("audio.ptt_key", "65")
        .pref("audio.ptt_mods", "64")
        .pref("profile.global_name", &"n".repeat(100))
        .pref("something.else", "value")
        .pref(&"k".repeat(300), "value")
        // A value 1.x could not have written: not text.
        .execute("INSERT INTO preferences (key, value) VALUES ('audio.denoise', x'00ff')");
    database.close();

    let import = v1::read_with(&path, WINDOWS).unwrap();
    let report = import.report();
    let settings = import.settings(Settings::default());
    let default = Settings::default();

    assert_eq!(outcome(report, "audio.voice_volume"), Outcome::Dropped);
    assert_eq!(settings.voice.output_volume, default.voice.output_volume);
    // Volumes are brought into the range.
    assert_eq!(settings.voice.stream_volume, 200);
    assert_eq!(settings.voice.auxiliary_volume, 0);
    assert_eq!(
        outcome(report, "audio.notification_volume"),
        Outcome::Dropped
    );
    assert_eq!(outcome(report, "audio.vad_threshold"), Outcome::Dropped);
    assert_eq!(settings.voice.push_to_talk_release_ms, 1000);
    // Voice detection off, without push to talk: the lowest threshold.
    assert_eq!(outcome(report, "audio.vad"), Outcome::Changed);
    assert_eq!(settings.voice.input_mode, InputMode::VoiceActivity);
    assert_eq!(settings.voice.sensitivity_db, -60);
    assert_eq!(settings.video.share_bitrate_kbps, 20_000);
    for key in [
        "video.share_fps",
        "video.share_codec",
        "video.share_scale",
        "video.camera_quality",
        "audio.capture_device",
        "audio.mute_key",
        "audio.deafen_key",
        "audio.ptt_key",
        "something.else",
    ] {
        assert_eq!(outcome(report, key), Outcome::Dropped, "{key}");
    }
    assert_eq!(
        settings.video,
        VideoSettings {
            share_bitrate_kbps: 20_000,
            ..VideoSettings::default()
        }
    );
    assert_eq!(settings.hotkeys, default.hotkeys);
    assert_eq!(settings.voice.input_device, None);
    // A name that is too long is cut, and the report says so.
    assert_eq!(outcome(report, "profile.global_name"), Outcome::Changed);
    assert_eq!(settings.account.display_name, "n".repeat(32));
    // A key of any length is shown bounded.
    assert!(report.preference(&"k".repeat(80)).is_some());
    // The row that is not text is as if it were not there.
    assert!(report.preference("audio.denoise").is_none());
    assert_eq!(
        settings.voice.noise_suppression,
        default.voice.noise_suppression
    );

    let mut store = store();
    import
        .apply(&mut store, &MemoryKeystore::new(), NOW)
        .unwrap();
    assert_eq!(store.settings().unwrap(), settings);
}

#[test]
fn push_to_talk_and_voice_detection_become_one_input_mode() {
    let dir = dir();
    let read = |name: &str, ptt: Option<&str>, vad: Option<&str>| {
        let path = dir.path().join(name);
        let database = V1Database::create(&path);
        if let Some(ptt) = ptt {
            database.pref("audio.ptt", ptt);
        }
        if let Some(vad) = vad {
            database.pref("audio.vad", vad);
        }
        database.pref("audio.vad_threshold", "0.500000");
        database.close();
        let voice = v1::read_with(&path, WINDOWS)
            .unwrap()
            .settings(Settings::default())
            .voice;
        (voice.input_mode, voice.sensitivity_db)
    };

    assert_eq!(read("a.db", None, None), (InputMode::VoiceActivity, -30));
    assert_eq!(
        read("b.db", Some("0"), Some("1")),
        (InputMode::VoiceActivity, -30)
    );
    assert_eq!(
        read("c.db", Some("1"), Some("1")),
        (InputMode::PushToTalk, -30)
    );
    // Push to talk with voice detection off is still push to talk, and the
    // threshold is kept for when the user switches back.
    assert_eq!(
        read("d.db", Some("1"), Some("0")),
        (InputMode::PushToTalk, -30)
    );
    // Everything was sent: voice activity at the floor.
    assert_eq!(
        read("e.db", Some("0"), Some("0")),
        (InputMode::VoiceActivity, -60)
    );
    assert_eq!(
        read("f.db", None, Some("0")),
        (InputMode::VoiceActivity, -60)
    );
}

#[test]
fn an_older_1_x_database_without_the_password_column_is_read() {
    let dir = dir();
    let path = dir.path().join("old.db");
    let conn = rusqlite::Connection::open(&path).unwrap();
    // The schema before `password` and `resumption_tickets` existed.
    conn.execute_batch(
        "CREATE TABLE identity (id INTEGER PRIMARY KEY CHECK (id = 1), seed_phrase TEXT NOT NULL,
                                public_key BLOB NOT NULL, secret_key BLOB NOT NULL);
         CREATE TABLE tofu_certs (host TEXT NOT NULL, port INTEGER NOT NULL,
                                  fingerprint TEXT NOT NULL, PRIMARY KEY (host, port));
         CREATE TABLE saved_servers (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL,
                                     host TEXT NOT NULL, port INTEGER NOT NULL DEFAULT 7800,
                                     fingerprint TEXT NOT NULL DEFAULT '',
                                     last_username TEXT NOT NULL DEFAULT '', UNIQUE(host, port));
         CREATE TABLE preferences (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         INSERT INTO saved_servers (name, host, port) VALUES ('Old', 'old.example', 7800);",
    )
    .unwrap();
    drop(conn);

    let import = v1::read_with(&path, WINDOWS).unwrap();
    assert_eq!(import.parties().count(), 1);
    assert!(import.report().entry(&ImportItem::SavedPasswords).is_none());
    assert!(
        import
            .report()
            .entry(&ImportItem::ResumptionTickets)
            .is_none()
    );
    v1::erase_secrets(&path).expect("erasing what is not there");
}

#[test]
fn a_file_that_is_not_a_1_x_database_is_refused() {
    let dir = dir();

    // The database of the 2.0 client.
    let new = dir.path().join("client.sqlite");
    drop(Store::open(&new).unwrap());
    assert!(matches!(v1::read(&new), Err(ImportError::NotV1)));
    assert!(matches!(v1::erase_secrets(&new), Err(ImportError::NotV1)));

    // Some other database, and something that is not one.
    let other = dir.path().join("other.db");
    rusqlite::Connection::open(&other)
        .unwrap()
        .execute_batch("CREATE TABLE preferences (key TEXT, value TEXT);")
        .unwrap();
    assert!(matches!(v1::read(&other), Err(ImportError::NotV1)));
    let text = dir.path().join("notes.txt");
    fs::write(
        &text,
        "not a database, and long enough to be read as a header\n".repeat(40),
    )
    .unwrap();
    assert!(matches!(v1::read(&text), Err(ImportError::NotV1)));
    // A file that does not exist is not created.
    let missing = dir.path().join("missing.db");
    assert!(matches!(v1::read(&missing), Err(ImportError::Database(_))));
    assert!(matches!(
        v1::erase_secrets(&missing),
        Err(ImportError::Database(_))
    ));
    assert!(!missing.exists());
}

#[test]
fn erasing_takes_the_secrets_out_of_the_1_x_file_and_leaves_the_rest() {
    let dir = dir();
    let path = dir.path().join(v1::WINDOWS_DATABASE_NAME);
    used_v1_database(&path);
    let seed = hex(V1_SEED_HEX);
    let needles: [(&str, &[u8]); 4] = [
        ("the phrase", V1_PHRASE.as_bytes()),
        ("the secret key", &seed),
        ("the saved password", V1_PASSWORD.as_bytes()),
        ("the resumption ticket", b"ticket-bytes-of-a-session"),
    ];
    // Before: the 1.x file holds all of them in plain text (finding F11).
    let before: Vec<u8> = database_files(&path)
        .into_iter()
        .flat_map(|(_, bytes)| bytes)
        .collect();
    for (what, needle) in needles {
        assert!(contains(&before, needle), "the fixture lacks {what}");
    }

    v1::erase_secrets(&path).expect("erasing");

    assert_absent(&path, &needles);
    // What is not secret is still there, and the file is still a 1.x
    // database: servers and preferences can be imported again.
    let import = v1::read_with(&path, WINDOWS).unwrap();
    assert!(import.identity().is_none());
    assert_eq!(import.parties().count(), 3);
    assert_eq!(import.settings(Settings::default()).voice.output_volume, 80);
    assert!(import.report().entry(&ImportItem::SavedPasswords).is_none());
    assert!(
        import
            .report()
            .entry(&ImportItem::ResumptionTickets)
            .is_none()
    );
    // Erasing twice is fine.
    v1::erase_secrets(&path).unwrap();
}
