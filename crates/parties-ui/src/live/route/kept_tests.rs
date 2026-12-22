//! The pictures kept on disk, on sources made by hand: what the Storage
//! page says of them, what its list offers, where a limit goes, and when
//! "Clear" asks for anything.

use parties_core::CacheUsage;

use super::super::lists::{choose, listed};
use super::super::project::project;
use super::super::testing::{NOW, sources};
use super::*;
use crate::model::{ListField, SettingsPage, StorageSettings};

const MIB: u64 = 1024 * 1024;

fn go(view: &mut ViewState, sources: &Sources, command: Command) -> Vec<Effect> {
    route(view, sources, command, NOW)
}

/// A client whose engine keeps `files` files of `bytes` bytes on disk.
fn keeping(files: usize, bytes: u64) -> Sources {
    let mut sources = sources(vec![]);
    sources.kept = Some(CacheUsage {
        files,
        bytes,
        limit: 256 * MIB,
    });
    sources
}

fn page(sources: &Sources) -> StorageSettings {
    project(sources, &ViewState::new(true, "Mila"), NOW).storage
}

#[test]
fn the_page_says_what_is_kept() {
    assert_eq!(
        page(&keeping(412, 40_055_603)),
        StorageSettings {
            picture_limit: "256 MB".to_owned(),
            pictures_kept: "38.1 MB in 412 pictures".to_owned(),
            can_clear: true,
            keeps_pictures: true,
        }
    );
    // One is one.
    assert_eq!(
        page(&keeping(1, 2_048)).pictures_kept,
        "2.0 KB in 1 picture"
    );
    // Nothing kept: nothing to clear.
    let empty = page(&keeping(0, 0));
    assert_eq!(empty.pictures_kept, StorageSettings::nothing_kept());
    assert!(!empty.can_clear && empty.keeps_pictures);
    // An engine without a folder keeps none, and the page says so.
    let none = page(&sources(vec![]));
    assert_eq!(none.pictures_kept, StorageSettings::not_kept());
    assert!(!none.can_clear && !none.keeps_pictures);
    // The limit is the row of the database, whatever the engine says.
    let mut sources = keeping(0, 0);
    sources.client.settings.storage.picture_cache_mib = 2048;
    assert_eq!(page(&sources).picture_limit, "2 GB");
}

#[test]
fn a_limit_is_taken_from_the_list_and_written_at_once() {
    let mut sources = keeping(3, 5 * MIB);
    let mut view = ViewState::new(true, "Mila");
    let offered = listed(ListField::PictureCacheLimit, &sources, &view).expect("a list");
    assert_eq!(
        offered.options,
        [
            "64 MB", "128 MB", "256 MB", "512 MB", "1 GB", "2 GB", "4 GB"
        ]
    );
    assert_eq!(offered.current, "256 MB");
    // What the list offers is what the database takes: from the floor of
    // the setting to its ceiling.
    let range = parties_store::settings::PICTURE_CACHE_RANGE_MIB;
    assert_eq!(StorageSettings::LIMITS_MIB[0], *range.start());
    assert_eq!(StorageSettings::LIMITS_MIB[6], *range.end());
    assert!(
        StorageSettings::LIMITS_MIB.contains(&parties_store::settings::defaults::PICTURE_CACHE_MIB)
    );

    assert!(
        go(
            &mut view,
            &sources,
            Command::OpenList(ListField::PictureCacheLimit)
        )
        .is_empty()
    );
    assert_eq!(view.open_list, Some(ListField::PictureCacheLimit));
    let effects = go(&mut view, &sources, Command::ChooseListOption(1));
    let [Effect::SaveSettings(saved)] = &effects[..] else {
        panic!("the settings are saved: {effects:?}");
    };
    assert_eq!(saved.storage.picture_cache_mib, 128);
    assert_eq!(view.open_list, None);
    // The page shows the limit before the database answered.
    write_through(&mut sources, &effects);
    assert_eq!(
        project(&sources, &view, NOW).storage.picture_limit,
        "128 MB"
    );
    // The same limit again writes nothing; a place the list does not
    // have chooses nothing.
    view.open_list = Some(ListField::PictureCacheLimit);
    assert!(choose(&mut view, &sources, 1).is_empty());
    view.open_list = Some(ListField::PictureCacheLimit);
    assert!(choose(&mut view, &sources, 7).is_empty());
    // A limit that is on no list (a database written by hand) is shown as
    // it is, and marks nothing.
    sources.client.settings.storage.picture_cache_mib = 300;
    let offered = listed(ListField::PictureCacheLimit, &sources, &view).expect("a list");
    assert_eq!(offered.current, "300 MB");
    assert!(!offered.options.contains(&offered.current));
}

#[test]
fn a_client_that_keeps_nothing_has_no_limit_to_choose_and_nothing_to_clear() {
    let sources = sources(vec![]);
    let mut view = ViewState::new(true, "Mila");
    assert_eq!(listed(ListField::PictureCacheLimit, &sources, &view), None);
    go(
        &mut view,
        &sources,
        Command::OpenList(ListField::PictureCacheLimit),
    );
    assert_eq!(view.open_list, None);
    assert!(go(&mut view, &sources, Command::ClearPictureCache).is_empty());
}

#[test]
fn clear_asks_the_engine_only_while_something_is_kept() {
    let mut view = ViewState::new(true, "Mila");
    assert_eq!(
        go(&mut view, &keeping(2, 4_096), Command::ClearPictureCache),
        [Effect::ClearPictures]
    );
    assert!(go(&mut view, &keeping(0, 0), Command::ClearPictureCache).is_empty());
    // It waits its turn among the writes of the settings: a limit that
    // was set before it is in force when it runs.
    assert!(Effect::ClearPictures.in_order());
    assert!(!Effect::ClearPictures.sets_audio());
}

#[test]
fn what_is_kept_is_in_view_on_the_storage_page_only() {
    let sources = keeping(0, 0);
    let mut view = ViewState::new(true, "Mila");
    assert!(!kept_in_view(&view));
    go(&mut view, &sources, Command::ShowView(View::Settings));
    assert!(!kept_in_view(&view));
    go(
        &mut view,
        &sources,
        Command::ShowSettingsPage(SettingsPage::Storage),
    );
    assert_eq!(view.settings_page, SettingsPage::Storage);
    assert!(kept_in_view(&view));
    go(
        &mut view,
        &sources,
        Command::ShowSettingsPage(SettingsPage::Appearance),
    );
    assert!(!kept_in_view(&view));
    // Nor during the first run, whatever page the view state holds.
    let mut first_run = ViewState::new(false, "");
    first_run.view = View::Settings;
    first_run.settings_page = SettingsPage::Storage;
    assert!(!kept_in_view(&first_run));
}
