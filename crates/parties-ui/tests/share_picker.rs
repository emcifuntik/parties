//! Headless tests of the "Share your screen" dialog. A camera is not in
//! it: `tests/camera_menu.rs` has the menu a camera is turned on from.

mod common;

use common::{Harness, close};
use parties_ui::{
    Command,
    fixtures::{self, Pictures},
    model::{ListField, ShareKind, StreamSource, VoiceBlockMenu},
};

fn share(shell: &Harness) -> Option<parties_ui::model::SharePicker> {
    shell.model.snapshot().share
}

#[test]
fn the_share_dialog_shows_the_windows_in_two_rows_of_three() {
    let mut shell = Harness::with(fixtures::glass_share(&Pictures::none()));
    assert_eq!(shell.bounds("share-dialog"), (360.0, 100.0, 720.0, 660.0));
    assert_eq!(shell.text("share-title"), "Share your screen");
    assert!(shell.has_class("share-tab-windows", "current"));
    assert_eq!(shell.text("share-count"), "6 windows open");

    let tiles: Vec<_> = (1..=6)
        .map(|id| shell.bounds(&format!("share-source-{id}")))
        .collect();
    for (index, tile) in tiles.iter().enumerate() {
        let (column, row) = ((index % 3) as f32, (index / 3) as f32);
        assert!(close(tile.0, 384.0 + column * 228.0));
        assert!(close(tile.1, tiles[0].1 + row * 184.0));
        assert_eq!((tile.2, tile.3), (216.0, 172.0));
    }
    // The window of the frame is chosen.
    assert!(shell.has_class("share-source-2", "current"));
    assert!(!shell.has_class("share-source-1", "current"));
    assert!(shell.has_class("share-audio", "on"));

    // The buttons end the dialog, 24 px above its edge.
    let dialog = shell.bounds("share-dialog");
    let start = shell.bounds("share-start");
    assert!(close(start.1 + start.3, dialog.1 + dialog.3 - 24.0));
    assert!(close(start.0 + start.2, dialog.0 + dialog.2 - 24.0));
    // Beside them, one line says who sees a still of the share.
    assert_eq!(
        shell.text("share-still"),
        "Members who can join General see a still of it until they open it."
    );
    let still = shell.bounds("share-still");
    let cancel = shell.bounds("share-cancel");
    assert!(close(still.0, dialog.0 + 24.0));
    assert!(still.0 + still.2 < cancel.0);
    assert!(close(still.1 + still.3 / 2.0, cancel.1 + cancel.3 / 2.0));
}

#[test]
fn every_source_is_listed_and_the_grid_scrolls_past_six() {
    let mut state = fixtures::glass_share(&Pictures::none());
    let picker = state.share.as_mut().expect("the dialog");
    let more: Vec<_> = picker
        .listed()
        .into_iter()
        .map(|source| parties_ui::model::ShareSource {
            id: source.id + 100,
            ..source.clone()
        })
        .collect();
    picker.sources.extend(more);
    let mut shell = Harness::with(state);
    assert_eq!(share(&shell).expect("the dialog").listed().len(), 12);
    // All twelve are there, in a grid as high as two rows, which scrolls.
    let grid = shell.bounds("share-grid");
    assert_eq!(grid.3, 172.0 * 2.0 + 12.0);
    assert!(shell.exists("share-grid-scroll"));
    for id in [1, 6, 101, 106] {
        assert!(shell.exists(&format!("share-source-{id}")), "{id}");
    }
    let last = shell.bounds("share-source-106");
    assert!(last.1 > grid.1 + grid.3, "below the fold until scrolled");
    shell.click("share-source-1");
    assert_eq!(share(&shell).expect("the dialog").selected, Some(1));

    // Six or fewer do not scroll.
    let mut shell = Harness::with(fixtures::glass_share(&Pictures::none()));
    assert!(!shell.exists("share-grid-scroll"));
}

#[test]
fn the_stream_menu_asks_what_to_share_before_a_screen_goes_out() {
    let mut shell = Harness::room();
    shell.click("stream-button");
    shell.click("stream-screen");
    let state = shell.model.snapshot();
    // The dialog takes the place of the menu, and nothing is shared yet.
    assert_eq!(state.open_menu, None);
    assert!(!state.me.streams.is_live(StreamSource::Screen));
    let picker = state.share.expect("the dialog is open");
    assert_eq!(picker.room, "General");
    // "Screen" opens on the screens, with the main one chosen; the windows
    // are one tab away.
    assert_eq!(picker.tab, ShareKind::Screen);
    assert!(shell.has_class("share-tab-screens", "current"));
    assert_eq!(picker.selected, Some(7));
    assert!(shell.has_class("share-source-7", "current"));
    assert!(!shell.exists("share-source-5"));

    shell.click("share-tab-windows");
    shell.click("share-source-5");
    assert!(shell.has_class("share-source-5", "current"));
    shell.click("share-start");
    let state = shell.model.snapshot();
    assert_eq!(state.share, None);
    assert!(state.me.streams.is_live(StreamSource::Screen));
    assert!(!shell.exists("share-dialog"));

    // The same row stops it, without asking.
    shell.click("stream-button");
    assert_eq!(
        shell.model.snapshot().open_menu,
        Some(VoiceBlockMenu::Stream)
    );
    assert!(shell.has_class("stream-screen", "live"));
    shell.click("stream-screen");
    let state = shell.model.snapshot();
    assert!(!state.me.streams.is_live(StreamSource::Screen));
    assert_eq!(state.share, None);
}

#[test]
fn the_tabs_list_one_kind_and_the_choice_follows_them() {
    let mut shell = Harness::with(fixtures::glass_share(&Pictures::none()));
    shell.click("share-tab-screens");
    assert!(shell.has_class("share-tab-screens", "current"));
    assert_eq!(shell.text("share-count"), "2 screens");
    assert!(shell.exists("share-source-7") && shell.exists("share-source-8"));
    assert!(!shell.exists("share-source-2"));
    assert_eq!(share(&shell).unwrap().selected, Some(7));

    // A screen is listed by its number, with its size, and the main one is
    // marked: no name of a device. Both lines stand inside the tile.
    assert_eq!(shell.text("share-source-7-title"), "Screen 1");
    assert_eq!(
        shell.text("share-source-7-detail"),
        "2560 \u{d7} 1440, main"
    );
    assert_eq!(shell.text("share-source-8-title"), "Screen 2");
    assert_eq!(shell.text("share-source-8-detail"), "1920 \u{d7} 1080");
    // The main one comes first.
    let first = shell.bounds("share-source-7");
    let second = shell.bounds("share-source-8");
    assert!(first.0 < second.0 && close(first.1, second.1));
    for line in ["share-source-7-title", "share-source-7-detail"] {
        let (x, y, width, height) = shell.bounds(line);
        assert!(x >= first.0 + 12.0 && x + width <= first.0 + first.2 - 12.0);
        assert!(y >= first.1 && y + height <= first.1 + first.3);
    }

    // A source of another kind cannot be chosen from here.
    shell.model.dispatch(Command::SelectShareSource(2));
    assert_eq!(share(&shell).unwrap().selected, Some(7));

    // What goes out from here is the screen, and never the camera.
    shell.click("share-start");
    let streams = shell.model.snapshot().me.streams;
    assert!(streams.is_live(StreamSource::Screen));
    assert!(!streams.is_live(StreamSource::Camera));
}

#[test]
fn the_dialog_has_two_tabs_and_no_camera_anywhere() {
    let mut shell = Harness::with(fixtures::glass_share(&Pictures::none()));
    // Two kinds of thing to share, and two tabs for them.
    assert_eq!(ShareKind::ALL, [ShareKind::Screen, ShareKind::Window]);
    let tabs = shell.bounds("share-tabs");
    let (screens, windows) = (
        shell.bounds("share-tab-screens"),
        shell.bounds("share-tab-windows"),
    );
    assert!(!shell.exists("share-tab-camera"));
    // The two tabs fill the control: nothing stands behind the second.
    assert!(close(screens.0, tabs.0 + 3.0));
    assert!(close(windows.0, screens.0 + screens.2 + 2.0));
    assert!(close(windows.0 + windows.2, tabs.0 + tabs.2 - 3.0));
    assert_eq!(ShareKind::ALL.map(ShareKind::label), ["Screens", "Windows"]);

    // Nothing the dialog lists on either tab is a camera, by its kind or by
    // what it says.
    let picker = share(&shell).expect("the dialog");
    assert_eq!(picker.sources.len(), 8);
    for tab in ShareKind::ALL {
        shell.model.dispatch(Command::SetShareKind(tab));
        shell.pass();
        let picker = share(&shell).expect("the dialog");
        assert!(!picker.listed().is_empty());
        for source in picker.listed() {
            assert_eq!(source.kind, tab);
            for said in [&source.title, &source.detail] {
                assert!(!said.to_lowercase().contains("camera"), "{said}");
            }
        }
        assert!(!shell.text("share-count").contains("camera"));
    }
}

#[test]
fn the_screen_row_opens_the_dialog_and_cancel_shares_nothing() {
    let mut shell = Harness::room();
    shell
        .model
        .dispatch(Command::ChooseShare(StreamSource::Screen));
    shell.pass();
    assert!(shell.has_class("share-tab-screens", "current"));

    shell.click("share-audio");
    assert!(!shell.has_class("share-audio", "on"));
    assert!(!share(&shell).unwrap().share_audio);

    shell.click("share-cancel");
    let state = shell.model.snapshot();
    assert_eq!(state.share, None);
    assert_eq!(state.me.streams.live_count(), 0);

    // Outside a voice room there is nothing to share into.
    shell.model.dispatch(Command::LeaveRoom);
    shell
        .model
        .dispatch(Command::ChooseShare(StreamSource::Screen));
    assert_eq!(shell.model.snapshot().share, None);
}

#[test]
fn nothing_is_shared_while_nothing_is_chosen() {
    let mut state = fixtures::glass_share(&Pictures::none());
    if let Some(picker) = &mut state.share {
        picker.selected = None;
    }
    let mut shell = Harness::with(state);
    assert!(shell.has_class("share-start", "inert"));
    shell.model.dispatch(Command::StartSharing);
    shell.pass();
    assert!(shell.exists("share-dialog"), "the dialog stays");
    assert_eq!(shell.model.snapshot().me.streams.live_count(), 0);

    shell.click("share-source-3");
    assert!(!shell.has_class("share-start", "inert"));
}

#[test]
fn a_screen_that_may_not_be_recorded_is_said_in_place_of_the_sources() {
    let mut state = fixtures::glass_share(&Pictures::none());
    let picker = state.share.as_mut().expect("the dialog is open");
    picker.sources.clear();
    picker.selected = None;
    picker.withheld = true;
    let mut shell = Harness::with(state);
    assert!(!shell.exists("share-empty"));
    assert_eq!(shell.text("share-count"), "");
    assert!(shell.has_class("share-start", "inert"));
    // The sentence takes more than a line, inside the place of the grid.
    let (place, notice) = (shell.bounds("share-grid"), shell.bounds("share-withheld"));
    assert_eq!(place, notice);
    let line = shell.text("share-withheld-text");
    assert!(line.contains("Privacy & Security"), "{line}");
    let line = shell.bounds("share-withheld-text");
    assert!(line.3 > 24.0, "{line:?}");
    assert!(close(line.0 + line.2 / 2.0, place.0 + place.2 / 2.0));
    assert!(close(line.1 + line.3 / 2.0, place.1 + place.3 / 2.0));
}

/// What the element with `id` is made of: its kind, and how many parts it
/// has.
fn made_of(shell: &mut Harness, id: &str) -> (String, usize) {
    let element = shell
        .tree
        .get_element_by_id(id)
        .unwrap_or_else(|| panic!("no element with id {id}"));
    (element.tag_name().to_owned(), element.children().len())
}

#[test]
fn a_scope_of_the_sound_that_can_be_chosen_is_a_list() {
    // A dialog whose scope is a choice. Neither the live window nor the
    // fixture has one: the sound follows from what is shared. The list is
    // kept for a platform that can offer the choice.
    let mut state = fixtures::glass_share(&Pictures::none());
    state
        .share
        .as_mut()
        .expect("the share dialog")
        .audio_scope_fixed = false;
    let mut shell = Harness::with(state);
    assert!(share(&shell).is_some_and(|picker| !picker.audio_scope_fixed));
    // The closed field of a list, as high as the fields beside it: a
    // speaker, the value, and the caret at its end. Its fourth child is
    // not drawn: the list the field declares while it is closed. There is
    // no fifth, which would lie over the window and take the presses.
    let field = shell.bounds("share-audio-scope");
    let codec = shell.bounds("share-codec");
    assert_eq!((field.1, field.3), (codec.1, 40.0));
    assert_eq!(
        made_of(&mut shell, "share-audio-scope"),
        ("Button".to_owned(), 4)
    );
    assert!(!shell.has_class("share-audio-scope", "fixed"));
    // It opens its list.
    shell.click("share-audio-scope");
    assert_eq!(
        shell.model.snapshot().open_list.map(|list| list.field),
        Some(ListField::PickerAudioScope)
    );
}

#[test]
fn a_scope_of_the_sound_that_follows_from_the_share_is_a_line_of_text() {
    // The dialog as the live window gives it: a window carries the sound
    // of its application, and there is nothing to choose.
    let mut state = fixtures::glass_share(&Pictures::none());
    let picker = state.share.as_mut().expect("the dialog is open");
    picker.audio_scope_fixed = true;
    picker.audio_scope = "This window only".to_owned();
    let mut shell = Harness::with(state.clone());

    // One line of text: no frame, no speaker, no caret.
    assert_eq!(shell.text("share-audio-scope"), "This window only");
    assert_eq!(
        made_of(&mut shell, "share-audio-scope"),
        ("Text".to_owned(), 0)
    );
    assert!(shell.has_class("share-audio-scope", "fixed"));
    assert!(!shell.has_class("share-audio-scope", "inert"));
    // It stands beside the switch, 12 px behind it and level with its
    // middle, as high as a line and not as a field.
    let (switch, line) = (
        shell.bounds("share-audio"),
        shell.bounds("share-audio-scope"),
    );
    assert!(close(line.0, switch.0 + switch.2 + 12.0));
    assert!(close(line.1 + line.3 / 2.0, switch.1 + switch.3 / 2.0));
    assert!(line.3 < 24.0, "a line of text: {} px high", line.3);
    // It ends inside the dialog.
    let dialog = shell.bounds("share-dialog");
    assert!(line.0 + line.2 <= dialog.0 + dialog.2 - 24.0);
    // A press opens nothing.
    shell.click("share-audio-scope");
    assert_eq!(shell.model.snapshot().open_list, None);
    assert!(!shell.exists("list-popup"));

    // The scope of a screen is said the same way.
    let picker = state.share.as_mut().expect("the dialog is open");
    picker.audio_scope = "Everything on this computer".to_owned();
    let mut shell = Harness::with(state);
    assert_eq!(
        shell.text("share-audio-scope"),
        "Everything on this computer"
    );
    let wide = shell.bounds("share-audio-scope");
    assert!(wide.0 + wide.2 <= dialog.0 + dialog.2 - 24.0);

    // Without the sound the line is dimmed and says what it said.
    shell.click("share-audio");
    assert!(!shell.has_class("share-audio", "on"));
    assert!(shell.has_class("share-audio-scope", "inert"));
    assert!(shell.has_class("share-audio-scope", "fixed"));
    assert_eq!(
        shell.text("share-audio-scope"),
        "Everything on this computer"
    );
    shell.click("share-audio-scope");
    assert_eq!(shell.model.snapshot().open_list, None);
}

#[test]
fn a_tile_draws_the_small_picture_of_its_source_and_the_icon_of_its_application() {
    use lurq::images::ImageData;
    use parties_ui::view_model::ShareThumbnail;

    let mut shell = Harness::with(fixtures::glass_share(&Pictures::none()));
    // Nothing was pictured yet: the outline of a window, and no icon.
    for id in [1, 2, 3] {
        assert!(!shell.exists(&format!("share-source-{id}-picture")));
        assert!(!shell.exists(&format!("share-source-{id}-icon")));
        assert!(!shell.exists(&format!("share-source-{id}-icon-alone")));
    }
    let title = shell.bounds("share-source-1-title");

    let picture = || ImageData::from_rgba([40, 80, 120, 255].repeat(300 * 200), 300, 200);
    let icon = || ImageData::from_rgba([200, 200, 200, 255].repeat(48 * 48), 48, 48);
    shell.model.set_share_thumbnails(vec![
        // A window that draws: its picture, and its icon before its name.
        ShareThumbnail {
            id: 1,
            picture: Some(picture()),
            icon: Some(icon()),
        },
        // A minimised window that was not seen yet: the icon stands where
        // the picture would be, and before the name.
        ShareThumbnail {
            id: 2,
            picture: None,
            icon: Some(icon()),
        },
    ]);
    shell.pass();
    // The picture fills the place of the picture: 204 by 112 inside the
    // tile's padding.
    let tile = shell.bounds("share-source-1");
    let drawn = shell.bounds("share-source-1-picture");
    assert!(close(drawn.0, tile.0 + 6.0) && close(drawn.1, tile.1 + 6.0));
    assert_eq!((drawn.2, drawn.3), (204.0, 112.0));
    // The icon is 16 px, before the name, which moved to make room and
    // still says what it said.
    let small = shell.bounds("share-source-1-icon");
    assert_eq!((small.2, small.3), (16.0, 16.0));
    let moved = shell.bounds("share-source-1-title");
    assert!(close(small.0, title.0));
    assert!(close(moved.0, title.0 + 16.0 + 6.0));
    assert!(!shell.exists("share-source-1-icon-alone"));

    let alone = shell.bounds("share-source-2-icon-alone");
    let tile = shell.bounds("share-source-2");
    assert!(close(alone.0, tile.0 + 6.0));
    assert_eq!((alone.2, alone.3), (204.0, 112.0));
    assert!(!shell.exists("share-source-2-picture"));
    assert!(shell.exists("share-source-2-icon"));
    // A source nothing is known of keeps the outline.
    assert!(!shell.exists("share-source-3-picture"));
    assert!(!shell.exists("share-source-3-icon-alone"));
    // The tiles are where they were, and choose as before.
    assert_eq!((tile.2, tile.3), (216.0, 172.0));
    shell.click("share-source-1");
    assert_eq!(share(&shell).expect("the dialog").selected, Some(1));

    // The pictures are let go: the outline is back.
    shell.model.set_share_thumbnails(Vec::new());
    shell.pass();
    assert!(!shell.exists("share-source-1-picture"));
    assert!(!shell.exists("share-source-2-icon-alone"));
    assert!(close(shell.bounds("share-source-1-title").0, title.0));
}
