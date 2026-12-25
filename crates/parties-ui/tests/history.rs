//! Headless tests of going back and forward, with the side buttons of the
//! mouse and the keys of the system: what lies over a place closes first, a
//! button that is a shortcut goes nowhere, and the first run has no way
//! back. Where the way leads is `model::history`, `live::route::history`.

mod common;

use common::Harness;
use lurq::app::events::{MouseButton, NavigationCommand};
use parties_ui::{
    Command,
    fixtures::{self, CHANNEL_OFF_TOPIC, Pictures},
    model::{
        ChannelId, HotkeyAction, InputMode, KeyChord, KeyName, PartyPlace, PartySettingsPage,
        Place, SettingsPage, ShellState, View,
    },
};

const BACK: MouseButton = MouseButton::Back;
const FORWARD: MouseButton = MouseButton::Forward;

fn state(shell: &Harness) -> ShellState {
    shell.model.snapshot()
}

fn place(shell: &Harness) -> Place {
    Place::of(&state(shell)).expect("a place")
}

fn chat_of(place: Place) -> Option<ChannelId> {
    match place {
        Place::Party(_, PartyPlace::Chat(channel)) => Some(channel),
        _ => None,
    }
}

/// `state` in the voice mode in which Mouse 4 is no shortcut, and with no
/// shortcut asked for.
fn by_voice(mut state: ShellState) -> ShellState {
    state.hotkeys.capturing = None;
    state.voice.input_mode = InputMode::VoiceActivity;
    state
}

/// The chat, come to from another channel.
fn on_off_topic() -> Harness {
    let mut shell = Harness::with(by_voice(fixtures::glass_shell(&Pictures::none())));
    shell.click("channel-3");
    assert_eq!(chat_of(place(&shell)), Some(CHANNEL_OFF_TOPIC));
    shell
}

/// The keys of the system that go back, or forward.
fn keys(shell: &mut Harness, forward: bool) {
    let (key, alt, meta) = match (cfg!(target_os = "macos"), forward) {
        (true, false) => ("[", false, true),
        (true, true) => ("]", false, true),
        (false, false) => ("ArrowLeft", true, false),
        (false, true) => ("ArrowRight", true, false),
    };
    let name = || key.to_owned();
    shell
        .tree
        .key_down_with_meta(name(), name(), false, false, alt, meta);
    shell
        .tree
        .key_up_with_meta(name(), name(), false, false, alt, meta);
    shell.pass();
}

#[test]
fn the_side_buttons_go_back_and_forward_from_wherever_the_pointer_is() {
    for over in [
        "composer-input",
        "members-panel",
        "title-bar",
        "switch-home",
    ] {
        let mut shell = on_off_topic();
        let other = place(&shell);
        shell.press(over, 0.6, BACK);
        assert_ne!(place(&shell), other, "{over}");
        shell.press(over, 0.6, FORWARD);
        assert_eq!(place(&shell), other, "{over}");
    }
}

#[test]
fn the_keys_go_back_and_forward_in_a_text_field_as_well() {
    let mut shell = on_off_topic();
    let other = place(&shell);
    shell.click("composer-input");
    keys(&mut shell, false);
    assert_ne!(place(&shell), other);
    keys(&mut shell, true);
    assert_eq!(place(&shell), other);
}

#[test]
fn a_command_of_the_toolkit_goes_the_same_way() {
    // What the MCP interface sends, and a gesture of the system.
    let mut shell = on_off_topic();
    let other = place(&shell);
    shell.tree.run_navigation(NavigationCommand::Back);
    shell.pass();
    assert_ne!(place(&shell), other);
    shell.tree.run_navigation(NavigationCommand::Forward);
    shell.pass();
    assert_eq!(place(&shell), other);
}

#[test]
fn every_kind_of_place_is_come_back_to() {
    let mut shell = on_off_topic();
    let mut been = vec![place(&shell)];
    for step in [
        Command::ShowRoom,
        Command::ShowPartySettings(PartySettingsPage::Roles),
        Command::ShowPartySettings(PartySettingsPage::Members),
        Command::ShowView(View::Settings),
        Command::ShowSettingsPage(SettingsPage::Keys),
        Command::ShowView(View::Home),
    ] {
        shell.model.dispatch(step);
        shell.pass();
        been.push(place(&shell));
    }
    for expected in been.iter().rev().skip(1) {
        shell.press("title-bar", 0.7, BACK);
        assert_eq!(place(&shell), *expected);
    }
    for expected in been.iter().skip(1) {
        shell.press("title-bar", 0.7, FORWARD);
        assert_eq!(place(&shell), *expected);
    }
}

#[test]
fn a_watched_stream_is_a_place_until_the_room_is_left() {
    let mut shell = Harness::with(by_voice(fixtures::glass_stream(&Pictures::none())));
    let stream = place(&shell);
    assert!(matches!(stream, Place::Party(_, PartyPlace::Stream(..))));
    shell.click("channel-3");
    shell.press("title-bar", 0.7, BACK);
    assert_eq!(place(&shell), stream);

    // Its room is left: the way back passes it, and joins nothing.
    shell.click("channel-3");
    shell.model.dispatch(Command::LeaveRoom);
    shell.pass();
    shell.press("title-bar", 0.7, BACK);
    assert_eq!(chat_of(place(&shell)), Some(CHANNEL_OFF_TOPIC));
    assert_eq!(state(&shell).me.room, None);
}

#[test]
fn back_first_closes_what_lies_over_the_place() {
    type Opening = (&'static str, fn(&mut Harness));
    let openings: [Opening; 5] = [
        ("menu", |shell| shell.right_click("message-3")),
        ("card", |shell| shell.right_click("member-3")),
        ("picker", |shell| shell.click("composer-emoji")),
        ("dialog", |shell| {
            shell.model.dispatch(Command::JoinWithCode);
            shell.pass();
        }),
        ("search", |shell| shell.click("chat-search")),
    ];
    for (name, open) in openings {
        // With the mouse beside it, and with the keys.
        for by_key in [false, true] {
            let mut shell = Harness::with(by_voice(fixtures::glass_shell(&Pictures::none())));
            shell.model.dispatch(Command::ShowView(View::Home));
            let party = state(&shell).switcher.parties[0].id;
            shell.model.dispatch(Command::ShowView(View::Party(party)));
            shell.pass();
            let here = place(&shell);
            open(&mut shell);
            let covered = |shell: &Harness| {
                state(shell).over_place().is_some() || shell.model.emoji_target().is_some()
            };
            assert!(covered(&shell), "{name}");
            let mut go = |forward: bool| {
                if by_key {
                    keys(&mut shell, forward);
                } else {
                    let button = if forward { FORWARD } else { BACK };
                    shell.press("title-bar", 0.7, button);
                }
                (place(&shell), covered(&shell))
            };
            // Forward does nothing under it.
            assert_eq!(go(true), (here, true), "{name}");
            assert_eq!(go(false), (here, false), "{name}");
            assert_eq!(go(false), (Place::Home, false), "{name}");
        }
    }
}

#[test]
fn back_leaves_the_whole_screen_and_stays_on_the_stream() {
    let mut shell = Harness::with(by_voice(fixtures::glass_stream(&Pictures::none())));
    shell.model.dispatch(Command::SetStreamFullscreen(true));
    shell.pass();
    let here = place(&shell);
    shell.press("backdrop", 0.5, BACK);
    assert_eq!(place(&shell), here);
    assert!(
        state(&shell)
            .stream_view
            .is_some_and(|view| !view.fullscreen)
    );
}

#[test]
fn push_to_talk_on_mouse_4_goes_nowhere_and_the_keys_still_do() {
    // The default of a new installation: Mouse 4 in push to talk.
    let mut shell = on_off_topic();
    let other = place(&shell);
    let mut talking = state(&shell);
    talking.voice.input_mode = InputMode::PushToTalk;
    shell.model.apply(talking);
    shell.pass();
    for over in ["composer-input", "title-bar", "members-panel"] {
        shell.press(over, 0.6, BACK);
        assert_eq!(place(&shell), other, "{over}");
    }
    // Also where a menu is under the pointer.
    shell.right_click("channel-2");
    shell.press("channel-menu", 0.5, BACK);
    assert!(shell.exists("channel-menu"));
    shell.key("Escape");
    keys(&mut shell, false);
    assert_ne!(place(&shell), other);

    // By voice the same button goes back.
    let mut shell = on_off_topic();
    shell.press("composer-input", 0.6, BACK);
    assert_ne!(place(&shell), other);
}

#[test]
fn another_shortcut_has_its_side_button_only_with_its_own_modifiers() {
    let mut shell = on_off_topic();
    let other = place(&shell);
    let mut state = state(&shell);
    let chord = KeyChord::new([KeyName::Ctrl, KeyName::Mouse(4)]);
    state.hotkeys.set(HotkeyAction::ToggleMute, Some(chord));
    shell.model.apply(state);
    shell.pass();
    let (x, y, width, height) = shell.bounds("chat-panel");
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    shell.tree.mouse_move(x, y);
    shell
        .tree
        .mouse_down_with_modifiers(x, y, BACK, false, true, false);
    // Ctrl may come up first: what the press was is decided.
    shell.tree.mouse_up(x, y, BACK);
    shell.pass();
    assert_eq!(place(&shell), other);
    shell.press("chat-panel", 0.5, BACK);
    assert_ne!(place(&shell), other);
}

#[test]
fn a_shortcut_with_modifiers_is_one_over_whatever_is_open_too() {
    type Opening = (&'static str, fn(&mut Harness));
    let openings: [Opening; 6] = [
        ("stream-menu", |shell| shell.click("stream-button")),
        ("channel-menu", |shell| shell.right_click("channel-2")),
        ("emoji-picker", |shell| shell.click("composer-emoji")),
        ("chat-drawer", |shell| shell.click("chat-pinned")),
        ("profile-card", |shell| shell.right_click("member-3")),
        ("join-dialog", |shell| {
            shell.model.dispatch(Command::JoinWithCode);
            shell.pass();
        }),
    ];
    for (over, open) in openings {
        let mut shell = on_off_topic();
        let mut state = state(&shell);
        let chord = KeyChord::new([KeyName::Ctrl, KeyName::Mouse(4)]);
        state.hotkeys.set(HotkeyAction::ToggleMute, Some(chord));
        shell.model.apply(state);
        shell.pass();
        let here = place(&shell);
        open(&mut shell);
        assert!(shell.exists(over), "{over} opens");
        let (x, y, width, height) = shell.bounds(over);
        let (x, y) = (x + width / 2.0, y + height / 2.0);
        shell.tree.mouse_move(x, y);
        shell
            .tree
            .mouse_down_with_modifiers(x, y, BACK, false, true, false);
        shell
            .tree
            .mouse_up_with_modifiers(x, y, BACK, false, true, false);
        shell.pass();
        assert!(shell.exists(over), "{over} stays");
        assert_eq!(place(&shell), here, "{over}");
        // Without its modifiers the button closes it, and stays.
        shell.press(over, 0.5, BACK);
        assert!(!shell.exists(over), "{over} closes");
        assert_eq!(place(&shell), here, "{over}");
    }
}

#[test]
fn a_side_button_that_is_given_to_a_shortcut_does_not_leave_the_page() {
    let mut shell = Harness::with(by_voice(fixtures::glass_home(&Pictures::none())));
    shell
        .model
        .dispatch(Command::ShowSettingsPage(SettingsPage::Hotkeys));
    shell.model.dispatch(Command::ShowView(View::Settings));
    shell
        .model
        .dispatch(Command::CaptureHotkey(HotkeyAction::ToggleMute));
    shell.pass();
    let page = place(&shell);
    let (x, y, ..) = shell.bounds("title-bar");
    let (x, y) = (x + 900.0, y + 200.0);
    shell.tree.mouse_move(x, y);
    shell.tree.mouse_down(x, y, BACK);
    // The platform has read the button by the time it comes up.
    let button = KeyChord::new([KeyName::Mouse(4)]);
    shell
        .model
        .dispatch(Command::SetHotkey(HotkeyAction::ToggleMute, Some(button)));
    shell
        .model
        .dispatch(Command::SetHotkey(HotkeyAction::ToggleMute, None));
    shell.pass();
    shell.tree.mouse_up(x, y, BACK);
    shell.pass();
    assert_eq!(place(&shell), page);
    shell.press("title-bar", 0.7, BACK);
    assert_eq!(place(&shell), Place::Home);
}

#[test]
fn the_first_run_has_no_way_back() {
    let mut shell = Harness::with(by_voice(fixtures::glass_restore(&Pictures::none())));
    let before = state(&shell);
    shell.press("title-bar", 0.7, BACK);
    keys(&mut shell, false);
    let after = state(&shell);
    assert_eq!(after.onboarding, before.onboarding);
    assert_eq!(after.switcher.view, before.switcher.view);
}
