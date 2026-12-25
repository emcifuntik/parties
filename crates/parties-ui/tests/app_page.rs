//! Headless tests of the App and notifications page of Settings: where its
//! cards stand, what its two groups say of a sound and of a notification,
//! and that each of its switches is one of its own.

mod common;

use common::Harness;
use parties_ui::{
    fixtures::{self, Pictures, app::with_do_not_disturb, app::with_sound_off, app::with_updates},
    model::{AppSwitch, ListField, SettingsPage, ShellState},
};

/// The width of a window the design draws, and one as tall as the page.
const WHOLE_PAGE: (u32, u32) = (1440, 1200);

const SOUNDS: [&str; 3] = ["app-sound-mentions", "app-sound-room", "app-sound-streams"];
const NOTICES: [&str; 4] = [
    "app-notice-mentions",
    "app-notice-room",
    "app-notice-streams",
    "app-notice-own-stream",
];

/// The page of a new client.
fn page() -> ShellState {
    let mut state = fixtures::glass_settings(&Pictures::none(), SettingsPage::AppAndNotifications);
    // A shortcut that is being recorded takes every key.
    state.hotkeys.capturing = None;
    state
}

fn shell(state: ShellState, (width, height): (u32, u32)) -> Harness {
    let mut shell = Harness::with(state);
    shell.tree.resize(width, height);
    shell.pass();
    shell
}

#[test]
fn the_page_stands_in_two_columns_of_cards() {
    let mut shell = shell(page(), (1440, 900));
    assert_eq!(shell.text("settings-title"), "App and notifications");

    // Two columns of 564 px with 12 px between them; a card is as tall as
    // its settings. Sounds and Notifications begin on one line, and so do
    // the rows of an event in both of them.
    for (card, place) in [
        ("settings-sounds", (288.0, 160.0, 564.0, 432.0)),
        ("settings-notifications", (864.0, 160.0, 564.0, 356.0)),
        ("settings-start-up", (864.0, 528.0, 564.0, 267.0)),
    ] {
        assert_eq!(shell.bounds(card), place, "{card}");
    }
    let (x, y, _, _) = shell.bounds("settings-diagnostics");
    assert_eq!((x, y), (288.0, 604.0));
    for (sound, notice) in SOUNDS.into_iter().zip(NOTICES) {
        let (sound, notice) = (shell.bounds(sound), shell.bounds(notice));
        assert_eq!((sound.1, sound.3), (notice.1, notice.3));
        assert_eq!(sound.3, 36.0);
    }
    // No language to choose: the interface has one.
    assert!(!shell.exists("settings-language"));

    // A list is 200 x 44 at the end of its setting.
    let (x, _, width, height) = shell.bounds("app-sound");
    assert_eq!((x, width, height), (624.0, 200.0, 44.0));
    assert_eq!(shell.text("app-build"), "Parties 0.8.0 \u{b7} protocol 2.0");
    // The page scrolls. What it is opened for is on show whole.
    for card in ["settings-sounds", "settings-notifications"] {
        let (_, y, _, height) = shell.bounds(card);
        assert!(y + height <= 900.0, "{card}");
    }
    // A client without an updater says nothing about updates.
    for gone in ["settings-updates", "app-check-now", "app-channel-beta"] {
        assert!(!shell.exists(gone), "{gone}");
    }
}

const CARDS: [&str; 6] = [
    "settings-sounds",
    "settings-notifications",
    "settings-language",
    "settings-updates",
    "settings-start-up",
    "settings-diagnostics",
];

/// The cards from top to bottom in the column that begins at `x`.
fn column(shell: &mut Harness, x: f32) -> Vec<&'static str> {
    let mut cards = Vec::new();
    for card in CARDS {
        if !shell.exists(card) {
            continue;
        }
        let (left, top, _, _) = shell.bounds(card);
        if left == x {
            cards.push((top, card));
        }
    }
    cards.sort_by(|a, b| a.0.total_cmp(&b.0));
    cards.into_iter().map(|(_, card)| card).collect()
}

#[test]
fn no_card_parts_the_sounds_from_the_notifications() {
    // Everything the page can have: several languages, and an updater.
    let mut state = with_updates(page(), "none").expect("a client with an updater");
    state.app.language = Some("English".to_owned());

    let mut wide = shell(state.clone(), (1440, 900));
    assert_eq!(
        column(&mut wide, 288.0),
        [
            "settings-sounds",
            "settings-language",
            "settings-diagnostics"
        ]
    );
    assert_eq!(
        column(&mut wide, 864.0),
        [
            "settings-notifications",
            "settings-updates",
            "settings-start-up"
        ]
    );

    let (_, y, _, height) = wide.bounds("settings-updates");
    assert!(y + height <= 900.0, "Updates is on show without scrolling");

    let mut narrow = shell(state, (1020, 640));
    assert_eq!(
        column(&mut narrow, 288.0),
        [
            "settings-sounds",
            "settings-notifications",
            "settings-language",
            "settings-updates",
            "settings-start-up",
            "settings-diagnostics"
        ]
    );
    // Sounds is whole on show, and the title of the next card looks out at
    // the edge of the window.
    assert_eq!(
        narrow.bounds("settings-sounds"),
        (288.0, 160.0, 720.0, 432.0)
    );
    assert_eq!(narrow.bounds("settings-notifications").1, 604.0);
}

#[test]
fn the_sounds_have_a_volume() {
    let mut shell = shell(page(), WHOLE_PAGE);
    // A slider at the end of its setting, under the list of sounds, with
    // the value beside it.
    let (x, y, width, _) = shell.bounds("app-sound-volume-row");
    let (list_x, list_y, list_width, list_height) = shell.bounds("app-sound");
    assert_eq!((x, width), (316.0, 508.0));
    assert_eq!(y, list_y + list_height + 32.0);
    let (slider_x, _, slider_width, _) = shell.bounds("app-sound-volume");
    assert!(slider_x >= list_x && slider_x + slider_width <= list_x + list_width);
    assert_eq!(shell.text("app-sound-volume-value"), "100%");
    shell.model.sound_volume_signal().set(40);
    shell.pass();
    assert_eq!(shell.model.app().sound_volume, 40);
    // At 0 nothing plays, and the number says so: the rows stay as they
    // are under a drag.
    shell.model.sound_volume_signal().set(0);
    shell.pass();
    assert_eq!(shell.text("app-sound-volume-value"), "0%");
    assert!(!shell.has_class("app-sound-volume-row", "inert"));
}

#[test]
fn a_line_under_the_title_says_what_silences_a_card() {
    let hints = |state| {
        let mut shell = shell(state, WHOLE_PAGE);
        ["settings-sounds-hint", "settings-notifications-hint"].map(|hint| shell.text(hint))
    };
    let sounds = "What you hear when others do something.";
    let off = "The sound is off, so nothing plays. Choose one below.";
    let notices = "Your system shows these while Parties is in the background.";
    let quiet = "Do not disturb is on: no notifications are shown.";
    assert_eq!(hints(page()), [sounds, notices]);
    assert_eq!(hints(with_sound_off(page())), [off, notices]);
    assert_eq!(
        hints(with_do_not_disturb(page())),
        [
            "Do not disturb is on: you hear only what you do yourself.",
            quiet
        ]
    );
    // "Off" is the stronger of the two.
    assert_eq!(
        hints(with_do_not_disturb(with_sound_off(page()))),
        [off, quiet]
    );
}

#[test]
fn with_the_sound_off_only_the_choice_of_a_sound_works_in_its_card() {
    let mut state = with_sound_off(page());
    state.app.set(AppSwitch::SoundRoom, false);
    let mut shell = shell(state, WHOLE_PAGE);
    let before = shell.model.app();
    for row in SOUNDS.into_iter().chain(["app-sound-volume-row"]) {
        assert!(shell.has_class(row, "inert"), "{row}");
        shell.click(row);
    }
    shell.click("app-sound-volume");
    assert_eq!(shell.model.app(), before, "no press does anything");
    // They go on showing what they are set to.
    assert!(shell.has_class("app-sound-mentions", "on"));
    assert!(!shell.has_class("app-sound-room", "on"));
    // The other card has nothing to do with it.
    for row in NOTICES {
        assert!(!shell.has_class(row, "inert"), "{row}");
        shell.click(row);
        assert!(shell.has_class(row, "on"), "{row}");
    }

    // The list is the way back, and all of it is as it was.
    shell.click("app-sound");
    shell.pass();
    let list = shell.model.snapshot().open_list.expect("the list opens");
    assert_eq!(list.field, ListField::NotificationSound);
    assert_eq!(list.options.len(), 2, "a sound and \"Off\"");
    shell
        .model
        .dispatch(parties_ui::Command::ChooseListOption(0));
    shell.pass();
    assert!(shell.model.app().sounds);
    for row in SOUNDS.into_iter().chain(["app-sound-volume-row"]) {
        assert!(!shell.has_class(row, "inert"), "{row}");
    }
    assert!(!shell.has_class("app-sound-room", "on"));
}

#[test]
fn do_not_disturb_takes_no_switch_away() {
    let mut shell = shell(with_do_not_disturb(page()), WHOLE_PAGE);
    for row in SOUNDS.into_iter().chain(NOTICES) {
        assert!(!shell.has_class(row, "inert"), "{row}");
        let was = shell.has_class(row, "on");
        shell.click(row);
        assert_eq!(shell.has_class(row, "on"), !was, "{row}");
    }
}

#[test]
fn every_switch_follows_a_click_on_its_row_and_turns_no_other() {
    let mut shell = shell(page(), WHOLE_PAGE);
    for switch in AppSwitch::ALL {
        let id = format!("app-{}", switch.slug());
        let mut wanted = shell.model.app();
        let was = wanted.is_on(switch);
        assert_eq!(shell.has_class(&id, "on"), was, "{id} before the click");

        shell.click(&id);

        wanted.set(switch, !was);
        let now = shell.model.app();
        for other in AppSwitch::ALL {
            assert_eq!(now.is_on(other), wanted.is_on(other), "{id}: {other:?}");
        }
        assert_eq!(shell.has_class(&id, "on"), !was, "{id} after the click");
    }
}

/// Where Tab goes from the first card on, as far as the last switch of the
/// notifications.
fn stops(shell: &mut Harness) -> Vec<String> {
    let mut stops = Vec::new();
    for _ in 0..60 {
        shell.key("Tab");
        if let Some(id) = shell.focused().filter(|id| id.starts_with("app-")) {
            let last = id == NOTICES[3];
            stops.push(id);
            if last {
                return stops;
            }
        }
    }
    panic!("the keyboard never got to the last switch: {stops:?}");
}

#[test]
fn the_keyboard_goes_down_the_cards_and_turns_a_switch() {
    // One column, so that the notifications follow the sounds.
    let narrow = (1020, 1950);
    let mut on = shell(page(), narrow);
    let mut expected: Vec<&str> = SOUNDS.to_vec();
    expected.extend(["app-sound", "app-sound-volume-slider"]);
    expected.extend(NOTICES);
    let found = stops(&mut on);
    assert_eq!(found, expected);
    // Space and Enter turn the switch the keyboard is on.
    let turned = |shell: &mut Harness| shell.model.app().is_on(AppSwitch::NoticeOwnStream);
    assert!(!turned(&mut on));
    on.key(" ");
    assert!(turned(&mut on));
    on.key("Enter");
    assert!(!turned(&mut on));

    // With the sound "Off" the list is all there is in its card.
    let mut off = shell(with_sound_off(page()), narrow);
    let mut expected = vec!["app-sound"];
    expected.extend(NOTICES);
    assert_eq!(stops(&mut off), expected);
}

/// What is said about a control only a build with the tools of the toolkit
/// can read.
#[cfg(feature = "mcp")]
#[test]
fn a_screen_reader_tells_the_two_switches_of_an_event_apart() {
    let mut shell = shell(page(), WHOLE_PAGE);
    let mut called = |id: &str| {
        shell
            .tree
            .get_element_by_id_mut(id)
            .and_then(|row| row.description("a11y_name"))
            .unwrap_or_else(|| panic!("{id} has a name"))
    };
    assert_eq!(
        SOUNDS.map(&mut called),
        [
            "Mentions, sound",
            "Someone joins or leaves your room, sound",
            "A stream started, sound"
        ]
    );
    assert_eq!(
        NOTICES.map(&mut called),
        [
            "Mentions, notification",
            "Someone joins your room, notification",
            "A stream started, notification",
            "Your own stream lags, notification"
        ]
    );
}
