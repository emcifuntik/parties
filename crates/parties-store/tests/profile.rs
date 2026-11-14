//! The profile picture and the window state.

mod common;

use common::{NOW, dir, later, to_hex};
use parties_store::limits::{MAX_PICTURE_LEN, MAX_WINDOW_OFFSET, MAX_WINDOW_SIDE};
use parties_store::{PictureType, Store, StoreError, Window, WindowState};
use rusqlite::Connection;

const PNG_START: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// SHA-512 of [`PNG_START`], computed with another implementation (the
/// same value is in `tests/seeds/v1.sql`).
const PNG_START_SHA512: &str = "eb8b54891fd672eac48562b91e44b94204c0122580ba6f48fda9aa7ad8d96961\
                                8b34c5e1629aeddaf959f7bd382972218d077d33afb988f35a1447c4c7837de1";

fn store() -> Store {
    Store::open_in_memory().expect("a database in memory")
}

/// A file that starts like a JPEG and has `len` bytes.
fn jpeg(len: usize) -> Vec<u8> {
    let mut bytes = vec![0x5a; len];
    bytes[..3].copy_from_slice(&[0xFF, 0xD8, 0xFF]);
    bytes
}

#[test]
fn a_picture_is_stored_with_its_hash_its_size_and_its_type() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.profile_picture().unwrap(), None);
    assert_eq!(store.profile_picture_info().unwrap(), None);

    let info = store.set_profile_picture(&PNG_START, NOW).unwrap();
    assert_eq!(to_hex(&info.sha512), PNG_START_SHA512);
    assert_eq!(info.len, 8);
    assert_eq!(info.picture_type, PictureType::Png);
    assert_eq!(info.picture_type.media_type(), "image/png");
    assert_eq!(info.updated_at, NOW);
    drop(store);

    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.profile_picture_info().unwrap(), Some(info));
    let picture = store.profile_picture().unwrap().expect("the picture");
    assert_eq!(picture.info, info);
    assert_eq!(picture.bytes, PNG_START);

    // A new picture replaces the old one.
    let photo = jpeg(41 * 1024);
    let replaced = store.set_profile_picture(&photo, later(60)).unwrap();
    assert_eq!(replaced.picture_type, PictureType::Jpeg);
    assert_eq!(replaced.picture_type.media_type(), "image/jpeg");
    assert_eq!(replaced.len, 41 * 1024);
    assert_eq!(replaced.updated_at, later(60));
    assert_ne!(replaced.sha512, info.sha512);
    assert_eq!(store.profile_picture().unwrap().unwrap().bytes, photo);

    assert!(store.remove_profile_picture().unwrap());
    assert!(!store.remove_profile_picture().unwrap());
    assert_eq!(store.profile_picture_info().unwrap(), None);
}

#[test]
fn only_a_jpeg_or_a_png_within_the_size_limit_is_a_picture() {
    let mut store = store();
    let refused = |result: Result<_, StoreError>| {
        assert!(
            matches!(
                result,
                Err(StoreError::Value {
                    field: "profile picture"
                })
            ),
            "{result:?}"
        );
    };
    refused(store.set_profile_picture(&[], NOW));
    refused(store.set_profile_picture(b"GIF89a and so on", NOW));
    refused(store.set_profile_picture(&[0xFF, 0xD8], NOW));
    refused(store.set_profile_picture(&PNG_START[..7], NOW));
    refused(store.set_profile_picture(b"<svg xmlns='http://www.w3.org/2000/svg'/>", NOW));
    refused(store.set_profile_picture(&jpeg(MAX_PICTURE_LEN + 1), NOW));
    assert_eq!(store.profile_picture_info().unwrap(), None);

    // The largest picture that is allowed.
    let info = store
        .set_profile_picture(&jpeg(MAX_PICTURE_LEN), NOW)
        .unwrap();
    assert_eq!(info.len, 128 * 1024);

    assert_eq!(PictureType::sniff(&jpeg(3)), Some(PictureType::Jpeg));
    assert_eq!(PictureType::sniff(&PNG_START), Some(PictureType::Png));
    assert_eq!(PictureType::sniff(&[]), None);
}

#[test]
fn a_picture_that_was_damaged_in_the_file_is_an_error() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    let mut store = Store::open(&path).unwrap();
    store.set_profile_picture(&jpeg(100), NOW).unwrap();
    drop(store);

    let damage = |sql: &str| {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(sql).unwrap();
    };
    let is_corrupt = |result: Result<_, StoreError>| {
        assert!(
            matches!(result, Err(StoreError::Corrupt { .. })),
            "{result:?}"
        );
    };

    // The file changed: the hash no longer fits.
    damage("UPDATE profile_picture SET bytes = x'ffd8ff00'");
    let store = Store::open(&path).unwrap();
    is_corrupt(store.profile_picture().map(drop));
    drop(store);

    // A type that is not one.
    damage("UPDATE profile_picture SET media_type = 9");
    let store = Store::open(&path).unwrap();
    is_corrupt(store.profile_picture_info().map(drop));
    is_corrupt(store.profile_picture().map(drop));
    drop(store);

    // The file says PNG, the content is a JPEG.
    damage("DELETE FROM profile_picture");
    let mut store = Store::open(&path).unwrap();
    store.set_profile_picture(&jpeg(100), NOW).unwrap();
    drop(store);
    damage("UPDATE profile_picture SET media_type = 2");
    let store = Store::open(&path).unwrap();
    is_corrupt(store.profile_picture().map(drop));
}

#[test]
fn the_window_state_is_kept_per_window() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.window_state(Window::Main).unwrap(), None);

    let main = WindowState {
        position: Some((-1920, 40)),
        width: 1280,
        height: 800,
        maximised: false,
    };
    let stream = WindowState {
        position: None,
        width: 960,
        height: 540,
        maximised: true,
    };
    store.set_window_state(Window::Main, &main).unwrap();
    store.set_window_state(Window::Stream, &stream).unwrap();
    drop(store);

    let mut store = Store::open(&path).unwrap();
    assert_eq!(store.window_state(Window::Main).unwrap(), Some(main));
    assert_eq!(store.window_state(Window::Stream).unwrap(), Some(stream));

    // The next close replaces what was remembered.
    let moved = WindowState {
        position: None,
        maximised: true,
        ..main
    };
    store.set_window_state(Window::Main, &moved).unwrap();
    assert_eq!(store.window_state(Window::Main).unwrap(), Some(moved));
    assert_eq!(store.window_state(Window::Stream).unwrap(), Some(stream));
    assert_eq!(Window::Main.name(), "main");
    assert_eq!(Window::Stream.name(), "stream");
}

#[test]
fn a_window_state_out_of_bounds_is_refused_when_written_and_ignored_when_read() {
    let dir = dir();
    let path = dir.path().join("client.sqlite");
    let mut store = Store::open(&path).unwrap();
    let good = WindowState {
        position: Some((MAX_WINDOW_OFFSET, -MAX_WINDOW_OFFSET)),
        width: MAX_WINDOW_SIDE,
        height: 1,
        maximised: false,
    };
    assert!(good.is_valid());
    store.set_window_state(Window::Main, &good).unwrap();

    for bad in [
        WindowState { width: 0, ..good },
        WindowState { height: 0, ..good },
        WindowState {
            width: MAX_WINDOW_SIDE + 1,
            ..good
        },
        WindowState {
            position: Some((MAX_WINDOW_OFFSET + 1, 0)),
            ..good
        },
        WindowState {
            position: Some((0, i32::MIN)),
            ..good
        },
    ] {
        assert!(!bad.is_valid());
        assert!(matches!(
            store.set_window_state(Window::Main, &bad),
            Err(StoreError::Value {
                field: "window state"
            })
        ));
    }
    assert_eq!(store.window_state(Window::Main).unwrap(), Some(good));
    drop(store);

    // Rows another program wrote.
    for sql in [
        "UPDATE window_state SET width = -5",
        "UPDATE window_state SET width = 800, height = 99999999999",
        "UPDATE window_state SET height = 600, x = 99999999999, y = 0",
        "UPDATE window_state SET x = 2000000, y = 0",
    ] {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(sql).unwrap();
        drop(conn);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.window_state(Window::Main).unwrap(), None, "{sql}");
    }
}
