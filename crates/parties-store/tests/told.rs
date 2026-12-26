//! What a client tells its user, by a sound and through the system: the
//! settings a new one has, and that each switch is kept by itself.

mod common;

use common::dir;
use parties_store::Store;
use parties_store::settings::AppSettings;

/// One switch of the settings.
type Switch = fn(&mut AppSettings) -> &mut bool;

const SOUNDS: [Switch; 3] = [
    |app| &mut app.sound_mentions,
    |app| &mut app.sound_room,
    |app| &mut app.sound_streams,
];

const NOTICES: [Switch; 4] = [
    |app| &mut app.notice_mentions,
    |app| &mut app.notice_room,
    |app| &mut app.notice_streams,
    |app| &mut app.notice_own_stream,
];

#[test]
fn a_new_client_plays_every_sound_and_shows_no_notification() {
    let dir = dir();
    let store = Store::open(dir.path().join("client.sqlite")).expect("a new database");
    let mut app = store.app_settings().expect("its settings");
    assert!(SOUNDS.iter().all(|switch| *switch(&mut app)));
    assert!(NOTICES.iter().all(|switch| !*switch(&mut app)));
}

#[test]
fn each_switch_is_kept_by_itself_until_the_next_start() {
    for turned in SOUNDS.into_iter().chain(NOTICES) {
        let dir = dir();
        let path = dir.path().join("client.sqlite");
        let mut wanted = AppSettings::default();
        let switch = turned(&mut wanted);
        *switch = !*switch;

        let mut store = Store::open(&path).expect("a new database");
        store.set_app_settings(&wanted).expect("written");
        drop(store);

        let store = Store::open(&path).expect("the database of the run before");
        let kept = store.app_settings().expect("its settings");
        assert_eq!(kept, wanted);
        assert_ne!(kept, AppSettings::default());
    }
}
