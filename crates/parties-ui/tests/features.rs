//! Headless tests of the features of the Updates card: the button that is
//! drawn only while Ctrl (Command on a Mac) is held, and the dialog it opens,
//! by the mouse and by the keyboard, in each of its states.

mod common;

use common::{
    Harness,
    audit::{is_in, nodes},
    close,
};
use lurq::app::events::MouseButton;
use parties_ui::{
    Command, ON_A_MAC,
    fixtures::{self, Pictures},
    model::{
        FeatureList, HotkeyAction, KeyChord, KeyName, ListField, SettingsPage, ShellState,
        UpdateChannel, Updates,
    },
};

/// The key that shows the button, as the window names it.
const HELD: &str = if ON_A_MAC { "Super" } else { "Control" };

/// The App and notifications page of a client whose updater is in the state
/// of the fixtures that is called `what`.
fn page(what: &str) -> ShellState {
    let mut page = fixtures::glass_settings(&Pictures::none(), SettingsPage::AppAndNotifications);
    // The fixture captures a shortcut on another page of Settings, which is
    // a layer of its own.
    page.hotkeys.capturing = None;
    fixtures::app::with_updates(page, what).expect("a state of the updates")
}

fn updates(shell: &Harness) -> Updates {
    shell.model.snapshot().app.updates.expect("an updater")
}

fn followed(shell: &Harness) -> Option<String> {
    updates(shell).feature.map(|name| name.as_str().to_owned())
}

fn dialog_open(shell: &Harness) -> bool {
    updates(shell).features.is_some()
}

/// All the text in the element with `id`, a space between two pieces.
fn words(shell: &Harness, id: &str) -> String {
    let nodes = nodes(&shell.tree);
    let inside = nodes.iter().enumerate();
    let texts: Vec<&str> = inside
        .filter(|(index, _)| is_in(&nodes, *index, id))
        .filter_map(|(_, node)| node.text.as_deref())
        .collect();
    texts.join(" ")
}

/// The held key goes down or up. The system tells its state apart from the
/// press: the press of the key itself comes without its flag.
fn hold(shell: &mut Harness, down: bool) {
    let (key, code) = (HELD.to_owned(), format!("{HELD}Left"));
    if down {
        shell.tree.key_down(key, code, false, false, false);
    } else {
        shell.tree.key_up(key, code, false, false, false);
    }
    shell.pass();
}

/// A key pressed with the held one, and with Shift where `shift` says so.
fn with_held(shell: &mut Harness, key: &str, code: &str, shift: bool) {
    let (ctrl, meta) = (!ON_A_MAC, ON_A_MAC);
    let (key, code) = (key.to_owned(), code.to_owned());
    shell
        .tree
        .key_down_with_meta(key.clone(), code.clone(), shift, ctrl, false, meta);
    shell
        .tree
        .key_up_with_meta(key, code, shift, ctrl, false, meta);
    settle(shell);
}

/// What a key led to is drawn, and the keyboard is where it asked for.
fn settle(shell: &mut Harness) {
    shell.pass();
    shell.pass();
}

/// A click while the key is held.
fn click_with_held(shell: &mut Harness, id: &str) {
    let (x, y, width, height) = shell.bounds(id);
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    let (ctrl, meta, left) = (!ON_A_MAC, ON_A_MAC, MouseButton::Left);
    let tree = &mut shell.tree;
    tree.mouse_move_with_meta(x, y, false, ctrl, false, meta);
    tree.mouse_down_with_meta(x, y, left, false, ctrl, false, meta);
    tree.mouse_up_with_meta(x, y, left, false, ctrl, false, meta);
    settle(shell);
}

#[test]
fn the_button_is_there_only_while_the_key_is_held_and_moves_nothing() {
    let mut shell = Harness::with(page("none"));
    let rest = [
        "settings-updates",
        "app-update-channel",
        "app-channel-stable",
        "app-updates",
        "app-check-now",
        "settings-diagnostics",
    ];
    let places = |shell: &mut Harness| rest.map(|id| shell.bounds(id));
    assert!(!shell.exists("app-features"));
    let before = places(&mut shell);

    hold(&mut shell, true);
    assert_eq!(words(&shell, "app-features"), "Features");
    assert_eq!(places(&mut shell), before);
    // In the end of the title line, clear of the row under it.
    let (x, y, width, height) = shell.bounds("app-features");
    let (card_x, card_y, card_width, _) = shell.bounds("settings-updates");
    assert!(close(y - card_y, 21.0) && close(height, 34.0));
    assert!(close(x + width, card_x + card_width - 28.0));
    assert!(y + height < shell.bounds("app-channel-stable").1);

    // Another key beside it changes nothing.
    with_held(&mut shell, "x", "KeyX", false);
    assert!(shell.exists("app-features"));
    hold(&mut shell, false);
    assert!(!shell.exists("app-features"));
    assert_eq!(places(&mut shell), before);
}

#[test]
fn a_release_the_window_did_not_hear_shows_in_what_comes_next() {
    let mut shell = Harness::with(page("none"));
    hold(&mut shell, true);
    shell.tree.mouse_move(400.0, 300.0);
    shell.pass();
    assert!(!shell.exists("app-features"), "the mouse says it is up");
    hold(&mut shell, true);
    shell.key("a");
    assert!(!shell.exists("app-features"), "so does another key");
}

/// What the shell of the window says at every render, said here: a window
/// without a system has the keyboard all the time.
#[test]
fn a_window_that_loses_the_keyboard_lets_go_of_the_key() {
    let mut shell = Harness::with(page("none"));
    hold(&mut shell, true);
    shell.model.window_has_keyboard(true);
    shell.pass();
    assert!(shell.exists("app-features"), "it has it still");
    shell.model.window_has_keyboard(false);
    shell.pass();
    assert!(!shell.exists("app-features"));
    // Back again: the key is not down by that.
    shell.model.window_has_keyboard(true);
    shell.pass();
    assert!(!shell.exists("app-features"));
    hold(&mut shell, true);
    assert!(shell.exists("app-features"));
}

#[test]
fn a_shortcut_with_the_key_in_it_does_not_hide_the_button() {
    let mut state = page("none");
    let with = if ON_A_MAC {
        KeyName::Meta
    } else {
        KeyName::Ctrl
    };
    let chord = KeyChord::new([with, KeyName::Printed('K')]);
    state.hotkeys.set(HotkeyAction::ToggleMute, Some(chord));
    let mut shell = Harness::with(state);
    with_held(&mut shell, "k", "KeyK", false);
    assert!(shell.exists("app-features"));
}

#[test]
fn without_an_updater_the_key_does_nothing() {
    let mut shell = Harness::settings(SettingsPage::AppAndNotifications);
    hold(&mut shell, true);
    assert!(!shell.exists("app-features"));
    with_held(&mut shell, "f", "KeyF", false);
    assert!(!shell.exists("features-dialog"));
}

#[test]
fn the_dialog_stays_when_the_key_is_let_go_and_a_row_is_followed() {
    let mut shell = Harness::with(page("none"));
    hold(&mut shell, true);
    click_with_held(&mut shell, "app-features");
    assert!(shell.exists("features-dialog"));
    hold(&mut shell, false);
    assert!(shell.exists("features-dialog"));
    // The mouse opened it: no ring, and the first Tab brings it to the list.
    assert!(!shell.ringed());

    shell.click("feature-video");
    assert!(!dialog_open(&shell));
    assert_eq!(followed(&shell).as_deref(), Some("video"));
    // Neither of the two is what the client gets now.
    for id in ["app-channel-stable", "app-channel-beta"] {
        assert!(!shell.has_class(id, "current"), "{id}");
    }
    // The way back is either of them, also the one that is kept underneath.
    assert_eq!(updates(&shell).channel, UpdateChannel::Stable);
    shell.click("app-channel-stable");
    assert_eq!(followed(&shell), None);
    assert!(shell.has_class("app-channel-stable", "current"));
}

#[test]
fn close_and_a_press_beside_the_dialog_change_nothing() {
    for close_it in [
        (|shell: &mut Harness| shell.click("features-close")) as fn(&mut Harness),
        |shell| {
            shell.tree.mouse_move(20.0, 300.0);
            shell.tree.mouse_down(20.0, 300.0, MouseButton::Left);
            shell.tree.mouse_up(20.0, 300.0, MouseButton::Left);
            shell.pass();
        },
        |shell| shell.key("Escape"),
    ] {
        let mut shell = Harness::with(page("list"));
        assert_eq!(followed(&shell).as_deref(), Some("new-mixer"));
        close_it(&mut shell);
        assert!(!dialog_open(&shell));
        assert_eq!(followed(&shell).as_deref(), Some("new-mixer"));
    }
}

#[test]
fn a_shortcut_opens_it_on_its_page_and_nowhere_else() {
    let mut shell = Harness::with(page("none"));
    with_held(&mut shell, "f", "KeyF", false);
    assert!(dialog_open(&shell));
    // By the place of the key, in a layout that is not Latin.
    let mut shell = Harness::with(page("none"));
    with_held(&mut shell, "\u{430}", "KeyF", false);
    assert!(dialog_open(&shell));

    let refused = |mut state: ShellState, shift: bool, change: fn(&mut ShellState)| {
        change(&mut state);
        let mut shell = Harness::with(state);
        with_held(&mut shell, "f", "KeyF", shift);
        !dialog_open(&shell)
    };
    let nothing: fn(&mut ShellState) = |_| {};
    assert!(refused(page("none"), true, nothing), "with Shift too");
    // Alone it types.
    let mut shell = Harness::with(page("none"));
    shell.key("f");
    assert!(!dialog_open(&shell));
    // Another page, and another view.
    assert!(refused(page("none"), false, |state| {
        state.settings_page = SettingsPage::Profile;
    }));
    assert!(refused(page("none"), false, |state| {
        state.switcher.view = fixtures::glass_home(&Pictures::none()).switcher.view;
    }));
    // Under a dialog, and under an open list.
    assert!(refused(page("none"), false, |state| {
        state.share = fixtures::glass_share(&Pictures::none()).share;
    }));
    let mut shell = Harness::with(page("none"));
    let sounds = ListField::NotificationSound;
    shell.model.dispatch(Command::OpenList(sounds));
    shell.pass();
    with_held(&mut shell, "f", "KeyF", false);
    assert!(!dialog_open(&shell));
    // A global shortcut on the same keys goes first.
    assert!(refused(page("none"), false, |state| {
        let with = if ON_A_MAC {
            KeyName::Meta
        } else {
            KeyName::Ctrl
        };
        let chord = KeyChord::new([with, KeyName::Printed('F')]);
        state.hotkeys.set(HotkeyAction::ToggleMute, Some(chord));
    }));
}

#[test]
fn the_keyboard_goes_through_the_dialog_and_comes_back() {
    let mut shell = Harness::with(page("none"));
    with_held(&mut shell, "f", "KeyF", false);
    hold(&mut shell, false);
    // On the first row, as none is followed.
    assert_eq!(shell.focused().as_deref(), Some("feature-video"));
    shell.key("ArrowDown");
    assert_eq!(shell.focused().as_deref(), Some("feature-new-mixer"));
    shell.key("End");
    assert_eq!(shell.focused().as_deref(), Some("feature-vertical-tabs"));
    // The list is one stop, then "Close", and round.
    shell.key("Tab");
    assert_eq!(shell.focused().as_deref(), Some("features-close"));
    shell.key("Tab");
    let back = shell.focused().expect("the list");
    assert!(back.starts_with("feature-"), "{back}");
    shell.key("Home");
    shell.key("ArrowDown");
    shell.key("Enter");
    settle(&mut shell);
    assert_eq!(followed(&shell).as_deref(), Some("new-mixer"));
    assert!(!dialog_open(&shell));
    // The key is up and "Features" is gone: the button that is there.
    assert_eq!(shell.focused().as_deref(), Some("app-check-now"));

    // Again: it opens on the row that is followed, and with the key still
    // down Escape gives the keyboard to "Features".
    hold(&mut shell, true);
    with_held(&mut shell, "f", "KeyF", false);
    assert_eq!(shell.focused().as_deref(), Some("feature-new-mixer"));
    with_held(&mut shell, "Escape", "Escape", false);
    assert!(!dialog_open(&shell));
    assert_eq!(shell.focused().as_deref(), Some("app-features"));
    // The key goes up while the button has the keyboard.
    hold(&mut shell, false);
    settle(&mut shell);
    assert_eq!(shell.focused().as_deref(), Some("app-check-now"));
}

#[test]
fn tab_reaches_the_button_as_the_last_stop_of_the_card() {
    let mut shell = Harness::with(page("none"));
    shell.model.dispatch(Command::OpenFeatures);
    settle(&mut shell);
    shell.key("Escape");
    settle(&mut shell);
    hold(&mut shell, true);
    for _ in 0..60 {
        if shell.focused().as_deref() == Some("app-check-now") {
            break;
        }
        with_held(&mut shell, "Tab", "Tab", false);
    }
    assert_eq!(shell.focused().as_deref(), Some("app-check-now"));
    with_held(&mut shell, "Tab", "Tab", false);
    assert_eq!(shell.focused().as_deref(), Some("app-features"));
    with_held(&mut shell, "Enter", "Enter", false);
    assert!(dialog_open(&shell));
}

#[test]
fn each_state_of_the_list_has_its_words_and_its_buttons() {
    for (what, line, hint, again) in [
        ("looking", "Looking for features", None, false),
        (
            "list-0",
            "There are no features to try right now.",
            Some("When there is one, you find it here."),
            false,
        ),
        (
            "failed",
            "The features could not be loaded.",
            Some("Check your connection and try again."),
            true,
        ),
    ] {
        let mut shell = Harness::with(page(what));
        assert_eq!(shell.text("features-line"), line);
        assert_eq!(shell.exists("features-line-hint"), hint.is_some());
        if let Some(hint) = hint {
            assert_eq!(shell.text("features-line-hint"), hint);
        }
        assert!(shell.exists("features-close"));
        assert_eq!(shell.exists("features-try-again"), again, "{what}");
        assert!(close(shell.bounds("features-dialog").3, 276.0), "{what}");
        // Enter is "Try again" after a failure and nothing otherwise. The
        // feed of the fixture answers at once.
        shell.key("Enter");
        let listed =
            matches!(updates(&shell).features, Some(FeatureList::Listed(rows)) if !rows.is_empty());
        assert_eq!(listed, again, "{what}");
    }
}

#[test]
fn a_failure_that_comes_brings_the_keyboard_to_try_again() {
    let mut shell = Harness::with(page("none"));
    with_held(&mut shell, "f", "KeyF", false);
    let show = |shell: &mut Harness, list: FeatureList| {
        let mut state = shell.model.snapshot();
        state.app.updates.as_mut().expect("an updater").features = Some(list);
        shell.model.apply(state);
        settle(shell);
    };
    show(&mut shell, FeatureList::Looking);
    assert_eq!(shell.focused().as_deref(), Some("features-close"));
    show(&mut shell, FeatureList::Failed);
    assert_eq!(shell.focused().as_deref(), Some("features-try-again"));
    let features = fixtures::app::features();
    show(&mut shell, FeatureList::Listed(features));
    assert_eq!(shell.focused().as_deref(), Some("feature-video"));
}

#[test]
fn the_dialog_grows_to_six_rows_and_then_scrolls() {
    for (what, height) in [
        ("list-1", 236.0),
        ("list-6", 526.0),
        ("list-7", 526.0),
        ("list-100", 526.0),
    ] {
        let mut shell = Harness::with(page(what));
        shell.tree.resize(1020, 640);
        shell.pass();
        let (_, y, _, found) = shell.bounds("features-dialog");
        assert!(close(found, height), "{what}: {found}");
        assert!(y >= 52.0 && y + found <= 640.0, "{what}: {y}");
        // The way out is in reach whatever the list has.
        let (_, close_y, _, close_height) = shell.bounds("features-close");
        assert!(close_y + close_height <= y + found);
    }
    // A row that gets the keyboard comes into view.
    let mut shell = Harness::with(page("none"));
    with_held(&mut shell, "f", "KeyF", false);
    let mut state = shell.model.snapshot();
    let many = FeatureList::Listed(fixtures::app::many_features(100));
    state.app.updates.as_mut().expect("an updater").features = Some(many);
    shell.model.apply(state);
    settle(&mut shell);
    shell.key("End");
    settle(&mut shell);
    assert_eq!(shell.focused().as_deref(), Some("feature-try-100"));
    let (_, y, _, height) = shell.bounds("feature-try-100");
    let (_, list_y, _, list_height) = shell.bounds("features-list");
    assert!(y >= list_y && y + height <= list_y + list_height + 0.01);
}

#[test]
fn a_row_says_what_it_is_and_which_one_is_followed() {
    let mut shell = Harness::with(page("list"));
    assert_eq!(shell.text("feature-video-name"), "video");
    assert_eq!(shell.text("feature-video-version"), "2.1.0-video.3");
    let when = "feature-video-when";
    assert_eq!(shell.text(when), " \u{b7} 3 hours ago");
    assert!(shell.has_class("feature-new-mixer", "current"));
    assert!(!shell.has_class("feature-video", "current"));
}

#[test]
fn the_card_says_what_is_followed_what_is_gone_and_what_cannot_be_had() {
    let hint = |what: &str| {
        let shell = Harness::with(page(what));
        (
            words(&shell, "app-update-channel"),
            words(&shell, "app-updates"),
        )
    };
    let (channel, _) = hint("none");
    assert!(channel.contains("Beta gets features earlier."), "{channel}");
    let (channel, version) = hint("feature");
    let feature = "You get the feature video instead of Stable or Beta. Choose either of them \
                   to go back.";
    assert!(channel.contains(feature), "{channel}");
    assert!(version.contains("Downloading version 2.1.0-video.3."));
    let (channel, _) = hint("removed");
    let removed = "The feature video was removed. You get Stable again.";
    assert!(channel.contains(removed), "{channel}");
    let (_, version) = hint("data");
    let data = "Version 2.0.9 cannot open your data, because a newer version has changed it. It \
                is not installed, and Parties stays as it is.";
    assert!(version.contains(data), "{version}");
    // It is not offered anywhere.
    let mut shell = Harness::with(page("data"));
    assert!(shell.exists("app-check-now") && !shell.exists("app-restart-to-update"));
    assert!(!shell.exists("update-chip"));
}

#[test]
fn a_long_version_pushes_nothing_out() {
    for (width, height) in [(1020, 640), (1360, 768)] {
        let mut shell = Harness::with(page("long"));
        shell.tree.resize(width, height);
        shell.pass();
        let (chip_x, _, chip_width, _) = shell.bounds("update-chip");
        let (button_x, _, button_width, _) = shell.bounds("update-restart");
        let (switcher_x, _, switcher_width, _) = shell.bounds("switcher");
        assert!(switcher_x + switcher_width < chip_x, "{width}");
        assert!(button_x + button_width < chip_x + chip_width, "{width}");
        assert!(chip_x + chip_width < width as f32);
        assert!(button_width > 100.0, "the button is whole: {button_width}");
        // The build is quoted whole in a bug report: it wraps.
        let build = shell.text("app-build");
        assert!(build.ends_with(".11 \u{b7} protocol 2.0"), "{build}");
        let (x, _, build_width, _) = shell.bounds("app-build");
        let (card_x, _, card_width, _) = shell.bounds("settings-diagnostics");
        assert!(x > card_x + 28.0 + 100.0, "its label has room: {x}");
        assert!(x + build_width <= card_x + card_width - 27.0);
    }
}
