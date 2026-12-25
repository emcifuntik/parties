//! Headless tests of one press for one thing (`view_model::menus`): a press
//! beside an open menu, a list or the card of a member closes it and does
//! what it is on, with either button. Every press goes through hit testing.

mod common;

use common::Harness;
use lurq::app::events::MouseButton;
use parties_ui::{
    Command,
    fixtures::{self, CHANNEL_OFF_TOPIC, Pictures},
    model::{CenterView, Layer, Popup, SettingsPage, ShellState, UserId, View, VoiceBlockMenu},
};

fn state(shell: &Harness) -> ShellState {
    shell.model.snapshot()
}

/// Whether nothing is open that a press beside it closes.
fn nothing_open(shell: &Harness) -> bool {
    let state = state(shell);
    state.over_place().is_none() && shell.model.emoji_target().is_none()
}

/// What can be open over a party by name, and how a person opens it.
type Opening = (&'static str, fn(&mut Harness));

fn openings() -> Vec<Opening> {
    vec![
        ("message", |shell| shell.right_click("message-3")),
        ("channel", |shell| shell.right_click("channel-2")),
        ("room", |shell| shell.right_click("room-2")),
        ("stream", |shell| shell.click("stream-button")),
        ("presence", |shell| shell.click("profile-line")),
        ("party", |shell| shell.click("party-menu")),
        ("emoji", |shell| shell.click("composer-emoji")),
        ("reaction", |shell| {
            shell.model.open_reaction_picker(fixtures::MESSAGE_SARA);
            shell.pass();
        }),
        ("pinned", |shell| shell.click("chat-pinned")),
        ("search", |shell| shell.click("chat-search")),
        ("card", |shell| shell.right_click("member-3")),
        ("card by right", |shell| {
            shell.right_click("room-1-member-2")
        }),
    ]
}

/// A window on the chat with `open` open.
fn with_open((name, open): Opening) -> Harness {
    let mut shell = Harness::new();
    open(&mut shell);
    assert!(!nothing_open(&shell), "{name} opens");
    shell
}

#[test]
fn one_press_on_settings_closes_what_is_open_and_goes_there() {
    for opening in openings() {
        let mut shell = with_open(opening);
        shell.click("switch-settings");
        assert_eq!(state(&shell).switcher.view, View::Settings, "{}", opening.0);
        assert!(nothing_open(&shell), "{}", opening.0);
        assert!(!shell.exists("profile-card"), "{}", opening.0);
    }
}

#[test]
fn a_press_on_the_bare_title_bar_closes_what_is_open_with_either_button() {
    for button in [MouseButton::Left, MouseButton::Right] {
        for opening in openings() {
            let mut shell = with_open(opening);
            shell.press("title-bar", 0.7, button);
            assert!(nothing_open(&shell), "{} by {button:?}", opening.0);
        }
    }
}

#[test]
fn one_press_on_a_button_of_the_view_closes_what_is_open_and_presses_it() {
    for opening in openings() {
        let mut shell = with_open(opening);
        shell.click("chat-members");
        assert!(!state(&shell).members_panel_open, "{}", opening.0);
        assert!(nothing_open(&shell), "{}", opening.0);
    }
}

#[test]
fn one_press_on_a_text_field_closes_what_is_open_and_puts_the_caret_there() {
    for opening in openings() {
        for field in ["composer-input", "member-search-input"] {
            let mut shell = with_open(opening);
            shell.click(field);
            assert!(nothing_open(&shell), "{}", opening.0);
            assert_eq!(shell.focused().as_deref(), Some(field), "{}", opening.0);
        }
    }
}

#[test]
fn a_right_press_closes_what_is_open_and_opens_the_menu_of_what_it_is_on() {
    for opening in openings() {
        let mut shell = with_open(opening);
        shell.press("message-4", 0.1, MouseButton::Right);
        let now = state(&shell);
        assert!(now.chat.menu.is_some(), "{}", opening.0);
        assert_eq!(now.layers().len(), 1, "{}: {:?}", opening.0, now.layers());
        assert_eq!(shell.model.emoji_target(), None, "{}", opening.0);

        // On what has no menu it only closes.
        let mut shell = with_open(opening);
        shell.right_click("composer-input");
        assert!(nothing_open(&shell), "{}", opening.0);
    }
}

#[test]
fn a_press_on_the_message_a_menu_belongs_to_closes_the_menu() {
    let mut shell = Harness::new();
    shell.right_click("message-3");
    assert!(shell.exists("message-menu"));
    shell.press("message-3", 0.9, MouseButton::Left);
    assert!(!shell.exists("message-menu"));
    assert!(nothing_open(&shell));
    // The next one opens nothing either.
    shell.press("message-3", 0.9, MouseButton::Left);
    assert!(nothing_open(&shell));
}

#[test]
fn a_press_on_the_message_a_reaction_belongs_to_closes_the_picker() {
    let mut shell = Harness::new();
    shell.model.open_reaction_picker(fixtures::MESSAGE_SARA);
    shell.pass();
    assert!(shell.model.emoji_target().is_some());
    let message = format!("message-{}", fixtures::MESSAGE_SARA.0);
    shell.press(&message, 0.9, MouseButton::Left);
    assert_eq!(shell.model.emoji_target(), None);
}

#[test]
fn a_press_beside_a_list_of_the_chat_does_what_it_is_on() {
    for list in ["chat-pinned", "chat-search"] {
        let with_list = || {
            let mut shell = Harness::new();
            shell.click(list);
            assert!(state(&shell).chat.drawer.is_some(), "{list}");
            shell
        };
        let mut shell = with_list();
        shell.click("composer-emoji");
        assert!(shell.model.emoji_target().is_some(), "{list}");
        assert!(state(&shell).chat.drawer.is_none(), "{list}");

        let mut shell = with_list();
        shell.right_click("member-3");
        assert!(state(&shell).profile_card.is_some(), "{list}");
        assert!(state(&shell).chat.drawer.is_none(), "{list}");
    }
}

#[test]
fn a_press_inside_a_list_of_the_chat_stays_there() {
    let mut shell = Harness::new();
    shell.click("chat-pinned");
    for button in [MouseButton::Left, MouseButton::Right] {
        shell.press("chat-drawer-title", 0.5, button);
        assert!(shell.exists("chat-drawer"), "{button:?}");
    }
    shell.click("chat-search");
    shell.click("chat-search-input");
    assert!(shell.exists("chat-search-input"));
    assert_eq!(shell.focused().as_deref(), Some("chat-search-input"));
    // Beside the field, in the space around it.
    shell.press("chat-drawer", 0.01, MouseButton::Left);
    assert!(shell.exists("chat-search-input"));
    // What was inside is over: the next press beside it closes it.
    shell.press("message-4", 0.1, MouseButton::Left);
    assert!(!shell.exists("chat-drawer"));
}

#[test]
fn a_press_on_the_channel_a_menu_belongs_to_closes_the_menu_and_opens_the_channel() {
    let mut shell = Harness::new();
    shell.right_click("channel-3");
    assert!(shell.exists("channel-menu"));
    shell.click("channel-3");
    assert!(!shell.exists("channel-menu"));
    assert_eq!(state(&shell).selected_channel, CHANNEL_OFF_TOPIC);
}

#[test]
fn a_right_press_on_a_message_moves_the_menu_there_at_once() {
    let mut shell = Harness::new();
    for id in [3, 4, 4, 3] {
        shell.right_click(&format!("message-{id}"));
        assert!(shell.exists("message-menu"), "message {id}");
        let menu = state(&shell).chat.menu.map(|message| message.0);
        assert_eq!(menu, Some(id));
    }
}

#[test]
fn what_its_own_button_opens_it_closes_again_with_one_press() {
    let mut shell = Harness::new();
    for (button, menu) in [
        ("stream-button", VoiceBlockMenu::Stream),
        ("profile-line", VoiceBlockMenu::Presence),
    ] {
        shell.click(button);
        assert_eq!(state(&shell).open_menu, Some(menu));
        shell.click(button);
        assert_eq!(state(&shell).open_menu, None, "{button}");
    }
    shell.click("party-menu");
    assert!(state(&shell).party_menu_open);
    shell.click("party-menu");
    assert!(!state(&shell).party_menu_open);
    shell.click("composer-emoji");
    assert!(shell.model.emoji_target().is_some());
    shell.click("composer-emoji");
    assert_eq!(shell.model.emoji_target(), None);
    for list in ["chat-pinned", "chat-search"] {
        shell.click(list);
        assert!(state(&shell).chat.drawer.is_some(), "{list}");
        shell.click(list);
        assert!(state(&shell).chat.drawer.is_none(), "{list}");
    }

    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);
    shell.click("voice-input-device");
    assert!(state(&shell).open_list.is_some());
    shell.click("voice-input-device");
    assert_eq!(state(&shell).open_list, None);
}

#[test]
fn one_press_goes_from_one_menu_to_the_next() {
    let mut shell = Harness::new();
    shell.click("profile-line");
    shell.click("stream-button");
    assert_eq!(state(&shell).open_menu, Some(VoiceBlockMenu::Stream));
    shell.click("party-menu");
    let now = state(&shell);
    assert!(now.party_menu_open);
    assert_eq!(now.open_menu, None);
}

#[test]
fn the_row_of_a_member_closes_their_card_and_opens_that_of_another() {
    let mut shell = Harness::new();
    let card = |shell: &Harness| state(shell).profile_card.map(|card| card.user);
    // The left button opens no card from the members panel.
    shell.click("room-1-member-3");
    assert_eq!(card(&shell), Some(UserId(3)));
    shell.click("room-1-member-3");
    assert_eq!(card(&shell), None);
    for row in ["member-3", "room-1-member-3"] {
        shell.right_click(row);
        assert_eq!(card(&shell), Some(UserId(3)), "{row}");
        shell.right_click(row);
        assert_eq!(card(&shell), None, "{row}");
    }
    shell.right_click("member-3");
    shell.right_click("member-2");
    assert_eq!(card(&shell), Some(UserId(2)));
    // The other row of the same member is as good as the first.
    shell.click("room-1-member-2");
    assert_eq!(card(&shell), None);
}

#[test]
fn a_press_inside_a_menu_or_the_card_stays_there() {
    let mut shell = Harness::new();
    shell.right_click("member-3");
    for button in [MouseButton::Left, MouseButton::Right] {
        shell.press("profile-card-name", 0.5, button);
        assert!(shell.exists("profile-card"), "{button:?}");
    }
    shell.click("profile-card-mute");
    assert!(shell.has_class("profile-card-mute", "on"));
    assert!(shell.exists("profile-card"));

    shell.click("composer-emoji");
    shell.click("emoji-search-input");
    assert!(shell.model.emoji_target().is_some());
    assert_eq!(shell.focused().as_deref(), Some("emoji-search-input"));
}

#[test]
fn a_press_that_closed_a_menu_is_over_with_its_release_and_drags_on() {
    // The release after it acts once: the mute goes on and stays on.
    let mut shell = Harness::new();
    shell.right_click("message-3");
    let muted = state(&shell).me.muted;
    shell.click("mic-button");
    assert_ne!(state(&shell).me.muted, muted);

    // A double click on one's own name renames once, its first press
    // having closed the card.
    let mut shell = Harness::new();
    shell.right_click("member-3");
    shell.click("own-room-row");
    assert!(nothing_open(&shell));
    assert_eq!(state(&shell).renaming, None);
    shell.click("own-room-row");
    assert!(state(&shell).renaming.is_some());

    // A slider under the press follows it to where it is let go.
    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);
    shell.click("voice-input-device");
    let (x, y, width, height) = shell.bounds("voice-output-volume-slider");
    let (start, end, y) = (x + width * 0.2, x + width * 0.8, y + height / 2.0);
    shell.tree.mouse_move(start, y);
    shell.tree.mouse_down(start, y, MouseButton::Left);
    shell.pass();
    assert_eq!(state(&shell).open_list, None);
    let pressed = state(&shell).voice.output_volume;
    shell.tree.mouse_move(end, y);
    shell.pass();
    shell.tree.mouse_up(end, y, MouseButton::Left);
    shell.pass();
    assert!(state(&shell).voice.output_volume > pressed);
}

#[test]
fn a_picture_opens_with_the_press_that_closes_its_menu() {
    let picture = || {
        let mut shell = Harness::new();
        let id = fixtures::ATTACHMENT_SCOREBOARD;
        shell.right_click(&format!("attachment-{id}"));
        assert!(shell.exists("picture-menu"));
        (shell, id)
    };
    let (mut shell, id) = picture();
    shell.press(&format!("attachment-{id}"), 0.1, MouseButton::Left);
    assert!(!shell.exists("picture-menu"));
    assert!(state(&shell).chat.viewer.is_some());

    // The menu goes to where the right button is pressed next.
    let (mut shell, id) = picture();
    let before = shell.bounds("picture-menu");
    shell.press(&format!("attachment-{id}"), 0.1, MouseButton::Right);
    assert!(shell.exists("picture-menu"));
    assert_ne!(shell.bounds("picture-menu").0, before.0);
}

#[test]
fn a_dialog_keeps_the_presses_under_its_scrim() {
    let mut shell = Harness::new();
    let channel = state(&shell).selected_channel;
    shell.model.dispatch(Command::JoinWithCode);
    shell.pass();
    shell.click("channel-3");
    assert_eq!(state(&shell).selected_channel, channel);
    assert!(state(&shell).join.is_none(), "the scrim was pressed");
}

/// A scrim is there to leave what lies on it: one press, one layer.
#[test]
fn a_press_on_the_scrim_closes_a_list_before_the_dialog() {
    let mut shell = Harness::with(fixtures::glass_share(&Pictures::none()));
    shell.click("share-resolution");
    assert!(state(&shell).open_list.is_some());
    let on_scrim = |shell: &mut Harness| {
        let (_, y, _, _) = shell.bounds("dialog-scrim");
        shell.tree.mouse_move(30.0, y + 40.0);
        shell.tree.mouse_down(30.0, y + 40.0, MouseButton::Left);
        shell.tree.mouse_up(30.0, y + 40.0, MouseButton::Left);
        shell.pass();
    };
    on_scrim(&mut shell);
    assert_eq!(state(&shell).open_list, None);
    assert!(state(&shell).share.is_some(), "the dialog stays");
    on_scrim(&mut shell);
    assert!(state(&shell).share.is_none(), "with nothing open it leaves");
}

/// The viewer of a picture lies over the list of the chat and the card, and
/// is part of the view: what is under it waits until it is gone.
#[test]
fn a_press_in_the_viewer_closes_nothing_under_it() {
    let picture = Command::OpenPicture(fixtures::ATTACHMENT_SCOREBOARD);
    let under_viewer = |command: Command| {
        let mut shell = Harness::new();
        shell.model.dispatch(picture.clone());
        shell.model.dispatch(command.clone());
        shell.pass();
        let layers = state(&shell).layers();
        assert_eq!(layers.len(), 2, "{command:?}: {layers:?}");
        assert_eq!(layers[0], Layer::PictureViewer);
        (shell, layers[1])
    };
    for command in [
        Command::TogglePinned,
        Command::ToggleSearch,
        Command::ToggleProfileCard(UserId(3)),
    ] {
        for (place, along) in [("viewer-scrim", 0.01), ("viewer-close", 0.5)] {
            let (mut shell, under) = under_viewer(command.clone());
            shell.press(place, along, MouseButton::Left);
            assert_eq!(state(&shell).layers(), [under], "{place}");
            // With the viewer gone a press beside it closes it as ever.
            shell.press("message-4", 0.1, MouseButton::Left);
            assert!(nothing_open(&shell), "{under:?}");
        }
        for (place, button) in [
            ("viewer-picture", MouseButton::Left),
            ("viewer-bar", MouseButton::Left),
            ("viewer-bar", MouseButton::Right),
            ("title-bar", MouseButton::Left),
        ] {
            let (mut shell, under) = under_viewer(command.clone());
            shell.press(place, 0.7, button);
            let expected = [Layer::PictureViewer, under];
            assert_eq!(state(&shell).layers(), expected, "{place} {button:?}");
        }
    }
    // The menu of the picture opens over both.
    let (mut shell, under) = under_viewer(Command::TogglePinned);
    shell.right_click("viewer-picture");
    let menu = Layer::Popup(Popup::PictureMenu);
    assert_eq!(state(&shell).layers(), [menu, Layer::PictureViewer, under]);
}

#[test]
fn a_right_press_in_a_dialog_closes_a_list_and_no_more() {
    for place in ["share-codec", "share-cancel"] {
        let mut shell = Harness::with(fixtures::glass_share(&Pictures::none()));
        shell.click("share-resolution");
        assert!(state(&shell).open_list.is_some());
        shell.right_click(place);
        assert_eq!(state(&shell).open_list, None, "{place}");
        assert!(state(&shell).share.is_some(), "{place}");
    }
}

#[test]
fn the_room_is_pressed_through_a_card_as_the_chat_is() {
    let mut shell = Harness::room();
    shell.right_click("stage-person-3");
    assert!(shell.exists("profile-card"));
    shell.click("channel-3");
    let now = state(&shell);
    assert_eq!(
        (now.center, now.selected_channel),
        (CenterView::Chat, CHANNEL_OFF_TOPIC)
    );
    assert!(now.profile_card.is_none());
    // No menu is forgotten by the rule for all of them.
    assert_eq!(Popup::ALL.len(), 9);
}
