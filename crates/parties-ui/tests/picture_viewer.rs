//! Headless tests of the viewer of a picture and of the menu of a picture:
//! how they open and close, who has the keyboard, what the keys and the
//! right button do, and where the picture stands. Driven with the pointer
//! and the keys a person uses.

mod common;

use std::time::{Duration, Instant};

use common::{HEIGHT, Harness, WIDTH, close};
use lurq::{app::events::MouseButton, images::ImageData};
use parties_ui::{
    Command,
    fixtures::{self, ATTACHMENT_SCOREBOARD, CHANNEL_GENERAL, Pictures},
    model::{Attachment, ChatItem, FullPicture, Layer, Popup, ShellState, Transfer, View},
    view_model::FullPixels,
};

const PICTURE: &str = "attachment-2";
const VIEWER: &str = "picture-viewer";
/// The pictures of the message besides the one of the fixture.
const SECOND: u64 = 701;
const THIRD: u64 = 702;

fn image(id: u64) -> Attachment {
    Attachment::Image {
        id,
        name: format!("shot-{id}.png"),
        size: "900 KB".to_owned(),
        picture: None,
        download: Transfer::Idle,
    }
}

/// The window on a chat whose message with a picture has two more.
fn three_pictures() -> Harness {
    let mut state = fixtures::glass_shell(&Pictures::none());
    let mut message = state
        .chat
        .message_of_picture(ATTACHMENT_SCOREBOARD)
        .expect("a message with a picture")
        .clone();
    message.attachments = vec![image(ATTACHMENT_SCOREBOARD), image(SECOND), image(THIRD)];
    state.chat.items = vec![
        ChatItem::DayDivider("Today".to_owned()),
        ChatItem::from(message),
    ];
    Harness::with(state)
}

fn state(shell: &Harness) -> ShellState {
    shell.model.snapshot()
}

/// The attachment in the viewer.
fn looked_at(shell: &Harness) -> Option<u64> {
    state(shell).chat.viewer.map(|viewer| viewer.attachment)
}

fn saved(shell: &Harness) -> Transfer {
    let state = state(shell);
    let picture = state.chat.picture(ATTACHMENT_SCOREBOARD);
    picture.expect("the picture").download()
}

fn key(shell: &mut Harness, name: &str) {
    keys(shell, name, false);
}

fn keys(shell: &mut Harness, name: &str, shift: bool) {
    shell.keys(name, shift);
    // What the key led to is drawn, and what that asked for (the keyboard
    // somewhere else) is done.
    shell.pass();
}

fn click(shell: &mut Harness, id: &str) {
    shell.click(id);
    shell.pass();
}

fn right_press_at(shell: &mut Harness, x: f32, y: f32) {
    shell.tree.mouse_move(x, y);
    shell.tree.mouse_down(x, y, MouseButton::Right);
    shell.tree.mouse_up(x, y, MouseButton::Right);
    shell.pass();
    shell.pass();
}

fn right_press(shell: &mut Harness, id: &str) {
    let (x, y, width, height) = shell.bounds(id);
    right_press_at(shell, x + width / 2.0, y + height / 2.0);
}

fn press_at(shell: &mut Harness, x: f32, y: f32) {
    shell.tree.mouse_move(x, y);
    shell.tree.mouse_down(x, y, MouseButton::Left);
    shell.tree.mouse_up(x, y, MouseButton::Left);
    shell.pass();
    shell.pass();
}

/// Puts the keyboard on the picture in the chat.
fn focus_picture(shell: &mut Harness) {
    let picture = shell.tree.get_element_by_id_mut(PICTURE);
    picture.expect("the picture").focus();
    shell.pass();
    assert_eq!(shell.focused().as_deref(), Some(PICTURE));
}

fn change(shell: &mut Harness, change: impl FnOnce(&mut ShellState)) {
    let mut state = state(shell);
    change(&mut state);
    shell.model.apply(state);
    shell.pass();
    shell.pass();
}

fn set_full(shell: &mut Harness, full: FullPicture) {
    change(shell, |state| {
        state.chat.viewer.as_mut().expect("the viewer").full = full;
    });
}

#[test]
fn a_press_opens_the_picture_and_escape_closes_it() {
    let mut shell = Harness::new();
    assert!(!shell.exists(VIEWER));
    // The composer was being written in: its text stays.
    shell.model.draft_signal().set("half a sentence".to_owned());
    click(&mut shell, PICTURE);
    assert!(shell.exists(VIEWER));
    assert_eq!(state(&shell).layers(), [Layer::PictureViewer]);
    assert_eq!(saved(&shell), Transfer::Idle, "a press no longer saves");
    // The viewer has the keyboard and shows no ring for the mouse.
    assert_eq!(shell.focused().as_deref(), Some(VIEWER));
    assert!(!shell.ringed());
    key(&mut shell, "Escape");
    assert!(!shell.exists(VIEWER));
    assert_eq!(shell.focused().as_deref(), Some(PICTURE));
    assert_eq!(state(&shell).draft, "half a sentence");
}

#[test]
fn the_picture_of_a_message_shows_how_far_its_file_is() {
    let mut shell = Harness::new();
    let detail = format!("{PICTURE}-detail");
    // The frame of the design: 248 by 140.
    let bounds = shell.bounds(PICTURE);
    assert_eq!((bounds.2, bounds.3), (248.0, 140.0));
    assert_eq!(shell.text(&detail), "1.4 MB");
    change(&mut shell, |state| {
        set_download(state, Transfer::Running(34));
    });
    assert_eq!(shell.text(&detail), "1.4 MB \u{b7} 34%");
    change(&mut shell, |state| set_download(state, Transfer::Done));
    assert_eq!(shell.text(&detail), "1.4 MB \u{b7} on this device");
    assert!(shell.has_class(PICTURE, "done"));
}

#[test]
fn a_picture_that_takes_a_while_says_how_far_it_is() {
    let mut shell = Harness::new();
    let before = Instant::now();
    click(&mut shell, PICTURE);
    let after = Instant::now();
    let at = |shell: &mut Harness, now: Instant| {
        shell.tree.tick_timers_at(now);
        shell.pass();
        shell.exists("viewer-loading")
    };
    // One that is there at once shows no flash of a card.
    assert!(!at(&mut shell, before + Duration::from_millis(190)));
    assert!(at(&mut shell, after + Duration::from_millis(210)));
    assert_eq!(shell.text("viewer-percent"), "42%");
    set_full(&mut shell, FullPicture::Coming(77));
    assert_eq!(shell.text("viewer-percent"), "77%");
    set_full(&mut shell, FullPicture::Ready);
    assert!(!shell.exists("viewer-loading"));
}

#[test]
fn a_picture_opens_whatever_became_of_saving_it() {
    for download in [Transfer::Running(34), Transfer::Done, Transfer::Failed] {
        let mut shell = Harness::new();
        change(&mut shell, |state| {
            set_download(state, download);
        });
        click(&mut shell, PICTURE);
        assert!(shell.exists(VIEWER), "{download:?}");
        assert_eq!(saved(&shell), download);
    }
}

fn set_download(state: &mut ShellState, now: Transfer) {
    for item in &mut state.chat.items {
        let ChatItem::Message(entry) = item else {
            continue;
        };
        let mut message = (**entry).clone();
        for file in &mut message.attachments {
            if let Attachment::Image { id, download, .. } = file
                && *id == ATTACHMENT_SCOREBOARD
            {
                *download = now;
            }
        }
        *item = ChatItem::from(message);
    }
    if let Some(viewer) = &mut state.chat.viewer {
        viewer.download = now;
    }
}

#[test]
fn the_cross_and_a_press_beside_the_picture_close_it() {
    let mut shell = Harness::new();
    click(&mut shell, PICTURE);
    click(&mut shell, "viewer-close");
    assert_eq!(looked_at(&shell), None);
    assert_eq!(shell.focused().as_deref(), Some(PICTURE));

    click(&mut shell, PICTURE);
    // On the picture, and on the bar: nothing.
    click(&mut shell, "viewer-picture");
    click(&mut shell, "viewer-sent");
    assert_eq!(looked_at(&shell), Some(ATTACHMENT_SCOREBOARD));
    // Beside it, in the margin of the stage.
    press_at(&mut shell, 30.0, 80.0);
    assert_eq!(looked_at(&shell), None);
    assert_eq!(shell.focused().as_deref(), Some(PICTURE));
}

#[test]
fn the_title_bar_keeps_its_presses_and_leaving_the_chat_closes_the_viewer() {
    let mut shell = Harness::new();
    click(&mut shell, PICTURE);
    click(&mut shell, "switch-home");
    assert_eq!(state(&shell).switcher.view, View::Home);
    assert_eq!(looked_at(&shell), None);

    let mut shell = Harness::new();
    click(&mut shell, PICTURE);
    shell
        .model
        .dispatch(Command::SelectChannel(CHANNEL_GENERAL));
    shell.pass();
    assert!(!shell.exists(VIEWER));
}

#[test]
fn the_right_button_opens_the_menu_of_the_picture_and_not_of_its_message() {
    let mut shell = Harness::new();
    right_press(&mut shell, PICTURE);
    let now = state(&shell);
    assert_eq!(now.chat.picture_menu, Some(ATTACHMENT_SCOREBOARD));
    assert_eq!(now.chat.menu, None);
    assert!(!shell.exists("message-menu"));
    assert_eq!(now.layers(), [Layer::Popup(Popup::PictureMenu)]);
    let menu = shell.bounds("picture-menu");
    assert_eq!((menu.2, menu.3), (200.0, 80.0));

    // It saves, and closes.
    click(&mut shell, "picture-menu-save");
    assert_eq!(saved(&shell), Transfer::Done);
    assert_eq!(state(&shell).chat.picture_menu, None);
    let detail = format!("{PICTURE}-detail");
    assert_eq!(shell.text(&detail), "1.4 MB \u{b7} on this device");

    // It opens.
    right_press(&mut shell, PICTURE);
    click(&mut shell, "picture-menu-open");
    assert_eq!(looked_at(&shell), Some(ATTACHMENT_SCOREBOARD));
    assert_eq!(state(&shell).chat.picture_menu, None);
    assert_eq!(shell.focused().as_deref(), Some(VIEWER));
    key(&mut shell, "Escape");

    // The line under the picture is the message's.
    right_press(&mut shell, &detail);
    let now = state(&shell);
    assert_eq!(now.chat.picture_menu, None);
    assert!(now.chat.menu.is_some());
}

#[test]
fn the_menu_stops_a_save_that_runs() {
    let mut shell = Harness::new();
    change(&mut shell, |state| {
        set_download(state, Transfer::Running(34));
    });
    right_press(&mut shell, PICTURE);
    assert!(!shell.exists("picture-menu-save"));
    click(&mut shell, "picture-menu-stop");
    assert_eq!(saved(&shell), Transfer::Idle);
}

#[test]
fn the_menu_of_a_picture_stands_at_the_pointer_and_inside_the_window() {
    let mut shell = Harness::new();
    let (x, y, _, _) = shell.bounds(PICTURE);
    right_press_at(&mut shell, x + 40.0, y + 30.0);
    let menu = shell.bounds("picture-menu");
    assert!(close(menu.0, x + 40.0), "{menu:?}");
    assert!((menu.1 - (y + 30.0)).abs() <= 1.0, "{menu:?}");
    // A press beside it closes it.
    click(&mut shell, "chat-title");
    assert_eq!(state(&shell).chat.picture_menu, None);
    assert_eq!(looked_at(&shell), None);
    // One on the picture it hangs from does so too, and opens the picture
    // as it always does.
    right_press(&mut shell, PICTURE);
    press_at(&mut shell, x + 5.0, y + 5.0);
    assert_eq!(state(&shell).chat.picture_menu, None);
    assert_eq!(looked_at(&shell), Some(ATTACHMENT_SCOREBOARD));

    // In the viewer a picture reaches near the edges of the window.
    change(&mut shell, |state| {
        state.chat.viewer.as_mut().expect("the viewer").pixels = Some((5000, 3000));
    });
    let (x, y, width, height) = shell.bounds("viewer-picture");
    right_press_at(&mut shell, x + width - 3.0, y + height - 3.0);
    let menu = shell.bounds("picture-menu");
    assert_eq!((menu.2, menu.3), (200.0, 46.0));
    assert!(menu.0 + menu.2 <= WIDTH as f32, "{menu:?}");
    assert!(menu.1 + menu.3 <= HEIGHT as f32, "{menu:?}");
}

#[test]
fn the_viewer_has_a_menu_that_only_saves() {
    let mut shell = Harness::new();
    click(&mut shell, PICTURE);
    // Not on the scrim, not on the bar.
    right_press_at(&mut shell, 30.0, 80.0);
    right_press(&mut shell, "viewer-bar");
    assert_eq!(state(&shell).chat.picture_menu, None);
    assert_eq!(state(&shell).chat.menu, None);
    right_press(&mut shell, "viewer-picture");
    assert!(shell.exists("picture-menu-save"));
    assert!(!shell.exists("picture-menu-open"));
    assert_eq!(
        state(&shell).layers(),
        [Layer::Popup(Popup::PictureMenu), Layer::PictureViewer]
    );
    // Escape closes one layer at a time, and so does a press beside.
    key(&mut shell, "Escape");
    assert_eq!(state(&shell).layers(), [Layer::PictureViewer]);
    right_press(&mut shell, "viewer-picture");
    press_at(&mut shell, 30.0, 80.0);
    assert_eq!(state(&shell).layers(), [Layer::PictureViewer]);
    // With the keyboard it stands inside the corner of the picture.
    key(&mut shell, "ContextMenu");
    let (menu, picture) = (shell.bounds("picture-menu"), shell.bounds("viewer-picture"));
    assert!(close(menu.0, picture.0 + 12.0), "{menu:?} {picture:?}");
    assert!(
        (menu.1 - (picture.1 + 12.0)).abs() <= 1.0,
        "{menu:?} {picture:?}"
    );
    key(&mut shell, "Enter");
    assert_eq!(saved(&shell), Transfer::Done);
    assert_eq!(state(&shell).layers(), [Layer::PictureViewer]);
}

#[test]
fn the_button_in_the_bar_saves_stops_and_saves_again() {
    let mut shell = Harness::new();
    click(&mut shell, PICTURE);
    assert_eq!(shell.text("viewer-detail"), "1.4 MB");
    let width = shell.bounds("viewer-save").2;
    click(&mut shell, "viewer-save");
    assert_eq!(saved(&shell), Transfer::Done);
    assert_eq!(shell.text("viewer-detail"), "1.4 MB \u{b7} on this device");
    change(&mut shell, |state| {
        set_download(state, Transfer::Running(34));
    });
    assert_eq!(shell.text("viewer-detail"), "1.4 MB \u{b7} 34%");
    assert_eq!(shell.bounds("viewer-save").2, width, "it stays as it is");
    click(&mut shell, "viewer-save");
    assert_eq!(saved(&shell), Transfer::Idle);
    // The keys are still the viewer's after a click on the button.
    assert_eq!(shell.focused().as_deref(), Some(VIEWER));
}

#[test]
fn the_keys_of_the_picture_in_the_chat() {
    let mut shell = Harness::new();
    for opens in ["Enter", " "] {
        focus_picture(&mut shell);
        key(&mut shell, opens);
        assert_eq!(looked_at(&shell), Some(ATTACHMENT_SCOREBOARD), "{opens:?}");
        // Opened by a key: the keyboard is seen on the cross.
        assert_eq!(shell.focused().as_deref(), Some("viewer-close"));
        assert!(shell.ringed());
        // Which that key closes.
        key(&mut shell, "Enter");
        assert_eq!(looked_at(&shell), None);
        assert_eq!(shell.focused().as_deref(), Some(PICTURE));
        assert!(shell.ringed());
    }
    // The menu key: under the picture, from its left edge.
    keys(&mut shell, "F10", true);
    let (menu, picture) = (shell.bounds("picture-menu"), shell.bounds(PICTURE));
    assert!(close(menu.0, picture.0), "{menu:?} {picture:?}");
    assert!(
        close(menu.1, picture.1 + picture.3 + 4.0),
        "{menu:?} {picture:?}"
    );
    assert_eq!(shell.focused().as_deref(), Some("picture-menu-open"));
    key(&mut shell, "Escape");
    assert_eq!(shell.focused().as_deref(), Some(PICTURE));
    // Through the menu the keyboard ends in the viewer, not under it.
    keys(&mut shell, "F10", true);
    key(&mut shell, "Enter");
    assert_eq!(looked_at(&shell), Some(ATTACHMENT_SCOREBOARD));
    assert_eq!(shell.focused().as_deref(), Some("viewer-close"));
}

#[test]
fn the_arrows_go_through_the_pictures_of_the_message() {
    let mut shell = three_pictures();
    click(&mut shell, PICTURE);
    assert_eq!(shell.text("viewer-count"), "1 of 3");
    assert!(shell.has_class("viewer-previous", "inert"));
    key(&mut shell, "ArrowLeft");
    assert_eq!(looked_at(&shell), Some(ATTACHMENT_SCOREBOARD));
    key(&mut shell, "ArrowRight");
    assert_eq!(looked_at(&shell), Some(SECOND));
    assert_eq!(shell.text("viewer-name"), "shot-701.png");
    click(&mut shell, "viewer-next");
    assert_eq!(looked_at(&shell), Some(THIRD));
    assert_eq!(shell.text("viewer-count"), "3 of 3");
    // The last: nothing beyond it, and its button is off and in place.
    assert!(shell.has_class("viewer-next", "inert"));
    key(&mut shell, "ArrowRight");
    click(&mut shell, "viewer-next");
    assert_eq!(looked_at(&shell), Some(THIRD));
    click(&mut shell, "viewer-previous");
    assert_eq!(looked_at(&shell), Some(SECOND));
    // The keyboard goes back to where it was opened from.
    key(&mut shell, "Escape");
    assert_eq!(shell.focused().as_deref(), Some(PICTURE));
}

#[test]
fn one_picture_has_no_arrows_and_no_count() {
    let mut shell = Harness::new();
    click(&mut shell, PICTURE);
    for id in ["viewer-previous", "viewer-next", "viewer-count"] {
        assert!(!shell.exists(id), "{id}");
    }
}

#[test]
fn tab_goes_round_in_the_viewer_and_does_not_leave_it() {
    let mut shell = three_pictures();
    click(&mut shell, PICTURE);
    key(&mut shell, "ArrowRight");
    let round = [
        "viewer-close",
        "viewer-previous",
        "viewer-next",
        "viewer-save",
    ];
    for stop in round.iter().chain(&round[..1]) {
        key(&mut shell, "Tab");
        assert_eq!(shell.focused().as_deref(), Some(*stop));
        assert!(shell.ringed());
    }
    for stop in round.iter().rev() {
        keys(&mut shell, "Tab", true);
        assert_eq!(shell.focused().as_deref(), Some(*stop));
    }
    // The arrows step also while the keyboard is on a button, and the
    // button that has no more to do hands the keyboard to the other.
    key(&mut shell, "Tab");
    key(&mut shell, "Tab");
    assert_eq!(shell.focused().as_deref(), Some("viewer-next"));
    key(&mut shell, "Enter");
    assert_eq!(looked_at(&shell), Some(THIRD));
    assert_eq!(shell.focused().as_deref(), Some("viewer-previous"));
    // What is off is no stop.
    key(&mut shell, "Tab");
    assert_eq!(shell.focused().as_deref(), Some("viewer-save"));
}

#[test]
fn a_picture_that_did_not_come_is_asked_for_again() {
    let mut shell = Harness::new();
    click(&mut shell, PICTURE);
    assert!(!shell.exists("viewer-problem"));
    set_full(&mut shell, FullPicture::Failed);
    assert!(shell.exists("viewer-problem") && !shell.exists("viewer-loading"));
    // The keyboard reaches the button, between the cross and the save.
    key(&mut shell, "Tab");
    key(&mut shell, "Tab");
    assert_eq!(shell.focused().as_deref(), Some("viewer-retry"));
    key(&mut shell, "Enter");
    let viewer = state(&shell).chat.viewer.expect("the viewer");
    assert_eq!(viewer.full, FullPicture::Coming(0));
    assert!(!shell.exists("viewer-retry"));
    // The button went; the keyboard stays in the viewer.
    assert_eq!(shell.focused().as_deref(), Some(VIEWER));

    // What is no picture is not asked for again: it can be saved.
    set_full(&mut shell, FullPicture::NotShown);
    assert!(!shell.exists("viewer-retry"));
    click(&mut shell, "viewer-save-instead");
    assert_eq!(saved(&shell), Transfer::Done);
}

#[test]
fn a_picture_has_the_room_of_the_design_at_every_scale() {
    let mut shell = Harness::new();
    click(&mut shell, PICTURE);
    let size = |shell: &mut Harness, window: (u32, u32), scale: f32, pixels: (u32, u32)| {
        let device = |length: u32| (length as f32 * scale).round() as u32;
        shell.tree.set_scale_factor(scale);
        shell.tree.resize(device(window.0), device(window.1));
        change(shell, |state| {
            state.chat.viewer.as_mut().expect("the viewer").pixels = Some(pixels);
        });
        let (x, y, width, height) = shell.bounds("viewer-picture");
        assert!(x >= 57.0 && y >= 63.0, "{x} {y}");
        assert!(x + width <= window.0 as f32 - 57.0);
        assert!(y + height <= window.1 as f32 - 69.0);
        (width, height)
    };
    let (usual, smallest) = ((1280, 800), (1020, 640));
    assert_eq!(size(&mut shell, usual, 1.0, (1376, 768)), (1164.0, 650.0));
    assert_eq!(size(&mut shell, usual, 1.0, (1472, 3149)), (311.0, 666.0));
    assert_eq!(size(&mut shell, smallest, 1.0, (1376, 768)), (904.0, 505.0));
    assert_eq!(size(&mut shell, usual, 1.0, (96, 96)), (96.0, 96.0));
    // One pixel of the picture is one of the screen.
    assert_eq!(size(&mut shell, usual, 2.0, (96, 96)), (48.0, 48.0));
}

#[test]
fn the_size_a_picture_turned_out_to_have_wins() {
    let mut shell = Harness::new();
    click(&mut shell, PICTURE);
    let stated = shell.bounds("viewer-picture");
    assert!(shell.has_class("viewer-picture", "preview"));
    let pixels = ImageData::from_rgba(vec![200; 40 * 30 * 4], 40, 30);
    let full = FullPixels::new(ATTACHMENT_SCOREBOARD, vec![pixels]);
    shell.model.set_full_picture(full);
    set_full(&mut shell, FullPicture::Ready);
    let found = shell.bounds("viewer-picture");
    assert!(shell.has_class("viewer-picture", "full"));
    assert_ne!((stated.2, stated.3), (40.0, 30.0));
    assert_eq!((found.2, found.3), (40.0, 30.0));
}

#[test]
fn a_dialog_lies_over_the_viewer_and_takes_its_keys() {
    let mut shell = three_pictures();
    click(&mut shell, PICTURE);
    shell
        .model
        .dispatch(Command::AskCreateChannel { voice: true });
    shell.pass();
    shell.pass();
    let layers = state(&shell).layers();
    assert!(matches!(
        layers[..],
        [Layer::Dialog(_), Layer::PictureViewer]
    ));
    key(&mut shell, "ArrowRight");
    assert_eq!(looked_at(&shell), Some(ATTACHMENT_SCOREBOARD));
    key(&mut shell, "Escape");
    assert_eq!(state(&shell).layers(), [Layer::PictureViewer]);
    // The viewer goes on with the keys.
    key(&mut shell, "ArrowRight");
    assert_eq!(looked_at(&shell), Some(SECOND));
}

#[test]
fn a_message_that_is_deleted_takes_the_viewer_with_it() {
    let mut shell = Harness::new();
    click(&mut shell, PICTURE);
    let message = state(&shell)
        .chat
        .message_of_picture(ATTACHMENT_SCOREBOARD)
        .expect("its message")
        .id;
    shell.model.dispatch(Command::AskDeleteMessage(message));
    shell.model.dispatch(Command::AcceptPrompt);
    shell.pass();
    assert!(!shell.exists(VIEWER));
}
