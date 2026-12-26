//! Headless tests of the Storage page of Settings, on the fixture: the
//! card of the picture cache, its list of limits, "Clear", and that the
//! page fits the window at both sizes that matter.

mod common;

use common::Harness;
use lurq::layout::quad::QuadContent;
use parties_ui::Command;
use parties_ui::model::{ListField, SettingsPage, StorageSettings};
use parties_ui::theme::metrics::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH};

/// The texts the tree paints, with the box of each and whether all of its
/// width shows.
fn painted_texts(shell: &Harness) -> Vec<(String, bool)> {
    shell
        .tree
        .painted_quads()
        .into_iter()
        .filter_map(|quad| {
            let QuadContent::Text { text, .. } = &quad.content else {
                return None;
            };
            let clip = &quad.clip;
            let whole = !clip.active
                || (quad.x >= clip.x - 0.01 && quad.x + quad.width <= clip.x + clip.width + 0.01);
            Some((text.clone(), whole))
        })
        .collect()
}

#[test]
fn the_storage_page_is_the_last_page_of_the_app_group() {
    let mut shell = Harness::settings(SettingsPage::Appearance);
    assert_eq!(SettingsPage::ALL.last(), Some(&SettingsPage::Storage));
    assert_eq!(SettingsPage::Storage.label(), "Storage");
    // Its row of the navigation stands under Appearance, and above the
    // voice block, in the smallest window too.
    shell.tree.resize(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT);
    shell.pass();
    let (appearance, storage) = (
        shell.bounds("settings-appearance"),
        shell.bounds("settings-storage"),
    );
    assert_eq!(storage.1, appearance.1 + appearance.3 + 2.0);
    let voice = shell.bounds("voice-block");
    assert!(
        storage.1 + storage.3 <= voice.1,
        "{storage:?} over {voice:?}"
    );

    shell.click("settings-storage");
    assert_eq!(shell.model.snapshot().settings_page, SettingsPage::Storage);
    assert!(shell.has_class("settings-storage", "current"));
    assert_eq!(shell.text("settings-title"), "Storage");
}

#[test]
fn the_card_says_what_is_kept_and_what_keeping_means() {
    for size in [
        (common::WIDTH, common::HEIGHT),
        (WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT),
    ] {
        let mut shell = Harness::settings(SettingsPage::Storage);
        shell.tree.resize(size.0, size.1);
        shell.pass();
        let what = format!("{size:?}");

        // The page fits the window: nothing scrolls.
        let page = shell.bounds("settings-page");
        assert!(page.1 + page.3 <= size.1 as f32, "{what}: {page:?}");
        // One card: two settings and a line under them.
        let card = shell.bounds("settings-picture-cache");
        assert_eq!(card.3, 284.0, "{what}");
        let limit = shell.bounds("storage-picture-limit");
        let clear = shell.bounds("storage-clear-pictures");
        assert_eq!((limit.2, limit.3), (148.0, 44.0), "{what}");
        assert_eq!(clear.3, 34.0, "{what}");
        // Both controls end where the card's padding begins.
        let inner_end = card.0 + card.2 - 28.0;
        assert_eq!(limit.0 + limit.2, inner_end, "{what}");
        assert!((clear.0 + clear.2 - inner_end).abs() < 0.01, "{what}");
        assert!(clear.1 > limit.1 + limit.3, "{what}");

        // Every word of the card, and none of it cut off.
        let texts = painted_texts(&shell);
        for copy in [
            "Storage",
            "What Parties keeps on this computer, and how much room it may take.",
            "Picture cache",
            "Profile pictures and chat images you have seen, kept so they show at once next time.",
            "Keep up to",
            "When full, the pictures you have not seen for the longest go first.",
            "256 MB",
            "In use",
            "38.2 MB in 412 pictures",
            "Clear",
            "Encrypted with a key each party gives when you enter. Without the party they cannot be read.",
        ] {
            assert!(
                texts.iter().any(|(text, whole)| text == copy && *whole),
                "{what}: {copy:?} is shown whole"
            );
        }
    }
}

#[test]
fn the_limit_is_chosen_from_its_list() {
    let mut shell = Harness::settings(SettingsPage::Storage);
    shell.click("storage-picture-limit");
    let list = shell.model.snapshot().open_list.expect("the list is open");
    assert_eq!(list.field, ListField::PictureCacheLimit);
    assert_eq!(list.options.len(), StorageSettings::LIMITS_MIB.len());
    assert_eq!(shell.text("list-option-0-label"), "64 MB");
    assert_eq!(shell.text("list-option-6-label"), "4 GB");
    assert!(shell.has_class("list-option-2", "selected"));
    // The list hangs under its field and is as wide.
    let (field, popup) = (
        shell.bounds("storage-picture-limit"),
        shell.bounds("list-popup"),
    );
    assert_eq!((popup.0, popup.2), (field.0, field.2));
    assert_eq!(popup.1, field.1 + field.3 + 4.0);

    shell.click("list-option-4");
    let state = shell.model.snapshot();
    assert_eq!(state.open_list, None);
    assert_eq!(state.storage.picture_limit, "1 GB");
    shell.click("storage-picture-limit");
    assert!(shell.has_class("list-option-4", "selected"));
}

#[test]
fn clear_empties_the_cache_and_then_has_nothing_to_do() {
    let mut shell = Harness::settings(SettingsPage::Storage);
    assert!(!shell.has_class("storage-clear-pictures", "inert"));
    shell.click("storage-clear-pictures");
    let storage = shell.model.snapshot().storage;
    assert_eq!(storage.pictures_kept, StorageSettings::nothing_kept());
    assert!(!storage.can_clear);
    assert!(
        painted_texts(&shell)
            .iter()
            .any(|(text, _)| text == "Nothing kept right now")
    );
    // The button is dimmed and deaf; the limit is still to be chosen.
    assert!(shell.has_class("storage-clear-pictures", "inert"));
    shell.click("storage-clear-pictures");
    assert_eq!(shell.model.snapshot().storage, storage);
    assert!(!shell.has_class("storage-picture-limit", "inert"));
}

#[test]
fn a_client_that_keeps_no_pictures_says_so_and_offers_neither_control() {
    let mut state = parties_ui::fixtures::glass_settings(
        &parties_ui::fixtures::Pictures::none(),
        SettingsPage::Storage,
    );
    state.storage = StorageSettings {
        picture_limit: "256 MB".to_owned(),
        pictures_kept: StorageSettings::not_kept().to_owned(),
        can_clear: false,
        keeps_pictures: false,
    };
    let mut shell = Harness::with(state);
    assert!(
        painted_texts(&shell)
            .iter()
            .any(|(text, whole)| text == "Pictures are not kept on this computer" && *whole)
    );
    assert!(shell.has_class("storage-picture-limit", "inert"));
    assert!(shell.has_class("storage-clear-pictures", "inert"));
    shell.click("storage-picture-limit");
    assert_eq!(shell.model.snapshot().open_list, None);
    shell.model.dispatch(Command::ClearPictureCache);
    shell.pass();
    assert!(shell.has_class("storage-clear-pictures", "inert"));
}

#[test]
fn no_page_of_settings_scrolls_at_the_height_the_design_is_drawn_at() {
    // Each page ends above the bottom edge of the window: the one more
    // setting did not make Appearance scroll, because it is on a page of
    // its own. App and notifications has more cards than fit; which of them
    // are on show is in `app_page.rs`.
    let fits = |page: &SettingsPage| *page != SettingsPage::AppAndNotifications;
    for page in SettingsPage::ALL.into_iter().filter(fits) {
        let mut shell = Harness::settings(page);
        let bounds = shell.bounds("settings-page");
        assert!(
            bounds.1 + bounds.3 <= common::HEIGHT as f32,
            "{page:?}: {bounds:?}"
        );
    }
}
