//! Headless tests of the one rule for Escape, Enter and a press beside a
//! dialog (`model::layer`): Escape closes the topmost layer and nothing
//! else, Enter goes through with the dialog on top, a dialog that must
//! not be lost stays, and a key that is for a layer never reaches a field
//! under it. Driven with the keys a person presses.

mod common;

use common::Harness;
use lurq::app::events::MouseButton;
use parties_ui::{
    Command,
    fixtures::{
        self, CHANNEL_CLIPS, MESSAGE_SARA, Pictures, ROOM_GENERAL, glass_camera_menu, glass_crop,
        glass_join, glass_key_changed, glass_key_dialog, glass_music_menu, glass_share,
        glass_shell, glass_stream, glass_trust,
    },
    model::{
        AdminChannel, ChatItem, Dialog, HotkeyAction, Layer, MessageId, Popup, Prompt,
        SettingsPage, ShellState, WayOut,
    },
    view_model::WindowButton,
};

fn key(shell: &mut Harness, name: &str, shift: bool) {
    shell
        .tree
        .key_down(name.to_owned(), name.to_owned(), shift, false, false);
    shell
        .tree
        .key_up(name.to_owned(), name.to_owned(), shift, false, false);
    shell.pass();
    // What the key led to is drawn, and what that asked for (the
    // keyboard somewhere else) is done.
    shell.pass();
}

fn escape(shell: &mut Harness) {
    key(shell, "Escape", false);
}

fn enter(shell: &mut Harness) {
    key(shell, "Enter", false);
}

fn state(shell: &Harness) -> ShellState {
    shell.model.snapshot()
}

fn layers(shell: &Harness) -> Vec<Layer> {
    state(shell).layers()
}

fn right_press(shell: &mut Harness, id: &str) {
    let (x, y, width, height) = shell.bounds(id);
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    shell.tree.mouse_move(x, y);
    shell.tree.mouse_down(x, y, MouseButton::Right);
    shell.tree.mouse_up(x, y, MouseButton::Right);
    shell.pass();
}

/// A message of the fixture that is the user's own.
fn own_message(shell: &Harness) -> MessageId {
    state(shell)
        .chat
        .items
        .iter()
        .find_map(|item| match item {
            ChatItem::Message(entry) if entry.mine => Some(entry.id),
            _ => None,
        })
        .expect("the user wrote a message")
}

fn messages(shell: &Harness) -> usize {
    state(shell)
        .chat
        .items
        .iter()
        .filter(|item| matches!(item, ChatItem::Message(_)))
        .count()
}

/// Every dialog of the dialog layer that Escape and a press beside it
/// close, as a state that shows it.
fn dialogs() -> Vec<(&'static str, Dialog, ShellState)> {
    let pictures = Pictures::none();
    let mut found = vec![
        ("the join dialog", Dialog::Join, glass_join(&pictures)),
        (
            "the check of a party's key",
            Dialog::Trust,
            glass_trust(&pictures),
        ),
        (
            "a key that changed",
            Dialog::Trust,
            glass_key_changed(&pictures),
        ),
        (
            "the picture being adjusted",
            Dialog::Crop,
            glass_crop(&pictures),
        ),
        ("the share dialog", Dialog::Share, glass_share(&pictures)),
        (
            "the camera menu",
            Dialog::CameraMenu,
            glass_camera_menu(&pictures),
        ),
        (
            "the music menu",
            Dialog::MusicMenu,
            glass_music_menu(&pictures),
        ),
        (
            "the features",
            Dialog::Features,
            fixtures::app::with_updates(glass_shell(&pictures), "list").expect("a list"),
        ),
    ];
    for name in [
        "unlock", "intro", "linked", "problem", "touch", "pin", "name", "no-key",
    ] {
        let state = glass_key_dialog(&pictures, name).expect("a dialog about a key");
        found.push(("a dialog about a key", Dialog::Key, state));
    }
    found
}

/// The small dialogs of a party, each opened the way a person opens it.
fn prompts() -> Vec<(&'static str, Command)> {
    vec![
        ("a new room", Command::AskCreateChannel { voice: true }),
        ("a new channel", Command::AskCreateChannel { voice: false }),
        (
            "deleting a channel",
            Command::AskDeleteChannel(AdminChannel::Text(CHANNEL_CLIPS)),
        ),
        (
            "deleting a message",
            Command::AskDeleteMessage(MESSAGE_SARA),
        ),
        ("a new join code", Command::CreatePartyJoinCode),
        (
            "the name in a party",
            Command::EditPartyName(fixtures::NIGHT_SHIFT),
        ),
    ]
}

#[test]
fn escape_closes_every_dialog() {
    for (what, dialog, shown) in dialogs() {
        let mut shell = Harness::with(shown);
        assert_eq!(
            layers(&shell).first(),
            Some(&Layer::Dialog(dialog)),
            "{what}"
        );
        assert!(shell.exists("dialog-layer"), "{what}");
        escape(&mut shell);
        assert_eq!(state_dialog(&shell), None, "{what}: Escape closes it");
        // And nothing else went with it.
        assert_eq!(state(&shell).switcher.view, shell.model.switcher().view);
    }
}

fn state_dialog(shell: &Harness) -> Option<Dialog> {
    state(shell).dialog()
}

#[test]
fn a_press_beside_a_dialog_closes_it_as_escape_does() {
    for (what, _, shown) in dialogs() {
        let mut shell = Harness::with(shown);
        // The scrim, away from the edge of the window, which resizes it.
        let (_, y, _, _) = shell.bounds("dialog-scrim");
        let (x, y) = (40.0, y + 40.0);
        shell.tree.mouse_move(x, y);
        shell.tree.mouse_down(x, y, MouseButton::Left);
        shell.tree.mouse_up(x, y, MouseButton::Left);
        shell.pass();
        assert_eq!(state_dialog(&shell), None, "{what}");
    }
}

#[test]
fn escape_closes_every_prompt_of_a_party() {
    for (what, command) in prompts() {
        let mut shell = Harness::new();
        shell.model.dispatch(command);
        shell.pass();
        assert_eq!(
            state_dialog(&shell),
            Some(Dialog::Prompt),
            "{what} opens a dialog"
        );
        escape(&mut shell);
        assert_eq!(state(&shell).prompt, None, "{what}: Escape closes it");
    }
}

#[test]
fn the_join_code_that_is_shown_once_stays_and_says_why() {
    let mut shell = Harness::new();
    shell.model.dispatch(Command::CreatePartyJoinCode);
    shell.pass();
    // Enter on the draft is its button: the code is made.
    enter(&mut shell);
    let made = |shell: &Harness| match state(shell).prompt {
        Some(Prompt::JoinCode(code)) => code.is_made(),
        _ => false,
    };
    assert!(made(&shell), "Enter makes the code");
    // The rule: it stays, and the dialog itself says why.
    let now = state(&shell);
    let WayOut::Stays { why } = now.way_out(Layer::Dialog(Dialog::Prompt)) else {
        panic!("the made code is not closed by a key");
    };
    assert_eq!(shell.text("prompt-code-hint"), why, "the dialog says why");

    // Neither Escape nor Enter nor a press beside it closes it, and
    // nothing under it is touched.
    let before = messages(&shell);
    shell.model.draft_signal().set("typed before".to_owned());
    escape(&mut shell);
    assert!(made(&shell), "Escape leaves the code on show");
    enter(&mut shell);
    assert!(made(&shell), "Enter leaves the code on show");
    assert_eq!(
        messages(&shell),
        before,
        "Enter did not send the draft under it"
    );
    let (_, y, _, _) = shell.bounds("dialog-scrim");
    let (x, y) = (40.0, y + 40.0);
    shell.tree.mouse_down(x, y, MouseButton::Left);
    shell.tree.mouse_up(x, y, MouseButton::Left);
    shell.pass();
    assert!(made(&shell), "a press beside it leaves the code on show");

    // Its own button closes it.
    shell.click("prompt-close");
    assert_eq!(state(&shell).prompt, None);
}

#[test]
fn escape_closes_one_layer_at_a_time_topmost_first() {
    let mut shell = Harness::new();
    // An answer being written, the pinned messages open, the card of a
    // member over them, and the menu of a message over everything.
    shell.model.dispatch(Command::ReplyTo(MESSAGE_SARA));
    shell.model.dispatch(Command::TogglePinned);
    shell.pass();
    let someone = state(&shell)
        .members
        .groups
        .iter()
        .flat_map(|group| &group.members)
        .map(|member| member.user)
        .find(|user| *user != fixtures::USER_TUXICK)
        .expect("somebody else is a member");
    shell.model.dispatch(Command::ToggleProfileCard(someone));
    shell.pass();
    assert_eq!(
        layers(&shell),
        [
            Layer::ProfileCard(someone),
            Layer::ChatDrawer,
            Layer::Replying
        ]
    );

    escape(&mut shell);
    assert_eq!(layers(&shell), [Layer::ChatDrawer, Layer::Replying]);
    escape(&mut shell);
    assert_eq!(layers(&shell), [Layer::Replying]);
    escape(&mut shell);
    assert_eq!(layers(&shell), []);
    // Nothing is left to close: the key does nothing more.
    let before = state(&shell);
    escape(&mut shell);
    assert_eq!(state(&shell), before);
}

#[test]
fn escape_closes_a_menu_before_what_lies_under_it() {
    let mut shell = Harness::new();
    shell.model.draft_signal().set("mine".to_owned());
    shell.model.dispatch(Command::SendDraft);
    shell.pass();
    shell
        .model
        .dispatch(Command::EditMessage(own_message(&shell)));
    shell.pass();
    right_press(&mut shell, "message-3");
    assert_eq!(
        layers(&shell).first(),
        Some(&Layer::Popup(Popup::MessageMenu))
    );
    assert!(shell.exists("message-menu"));
    escape(&mut shell);
    assert!(!layers(&shell).contains(&Layer::Popup(Popup::MessageMenu)));
    assert!(state(&shell).chat.menu.is_none());
}

#[test]
fn escape_leaves_the_hotkey_that_is_being_captured() {
    let mut shell = Harness::settings(SettingsPage::Hotkeys);
    shell
        .model
        .dispatch(Command::CaptureHotkey(HotkeyAction::ToggleMute));
    shell.pass();
    assert_eq!(layers(&shell), [Layer::HotkeyCapture]);
    escape(&mut shell);
    assert_eq!(state(&shell).hotkeys.capturing, None);
}

#[test]
fn a_watched_stream_is_left_by_its_button_and_by_escape() {
    let pictures = Pictures::none();
    // The button of the bar.
    let mut shell = Harness::with(glass_stream(&pictures));
    assert!(shell.exists("stream-view"));
    assert!(shell.exists("stream-back"));
    shell.click("stream-back");
    assert_eq!(state(&shell).stream_view, None);
    assert!(shell.exists("room"), "the tiles of the room are back");

    // Escape: out of the whole screen first, then out of the stream.
    let mut shell = Harness::with(glass_stream(&pictures));
    shell.model.dispatch(Command::SetStreamFullscreen(true));
    shell.pass();
    // The card of the numbers is no layer: its button shows and hides
    // it, and Escape leaves it alone.
    assert_eq!(layers(&shell), [Layer::Fullscreen, Layer::Stream]);
    let numbers = state(&shell)
        .stream_view
        .is_some_and(|view| view.diagnostics_open);
    escape(&mut shell);
    let view = state(&shell)
        .stream_view
        .expect("the stream is still watched");
    assert!(!view.fullscreen);
    assert_eq!(view.diagnostics_open, numbers);
    escape(&mut shell);
    assert_eq!(state(&shell).stream_view, None);
    // The user is still in the room.
    assert_eq!(
        state(&shell).me.room.map(|room| room.id),
        Some(ROOM_GENERAL)
    );
}

#[test]
fn enter_goes_through_with_the_dialog_on_top_and_with_nothing_under_it() {
    // The draft under the dialog is not sent by the dialog's Enter.
    let mut shell = Harness::new();
    shell.model.draft_signal().set("not yet".to_owned());
    let before = messages(&shell);
    shell
        .model
        .dispatch(Command::AskCreateChannel { voice: false });
    shell.pass();
    shell.model.prompt_name_signal().set("strategy".to_owned());
    enter(&mut shell);
    let now = state(&shell);
    assert_eq!(now.prompt, None, "Enter is the dialog's button");
    assert!(
        now.text_channels
            .iter()
            .any(|channel| channel.name == "strategy"),
        "the channel was made"
    );
    assert_eq!(messages(&shell), before, "and the draft was not sent");
    assert_eq!(now.draft, "not yet");
}

#[test]
fn enter_never_answers_a_question_that_cannot_be_taken_back() {
    let pictures = Pictures::none();
    // Deleting a message, leaving a party.
    for command in [
        Command::AskDeleteMessage(MESSAGE_SARA),
        Command::AskDeleteChannel(AdminChannel::Text(CHANNEL_CLIPS)),
    ] {
        let mut shell = Harness::new();
        shell.model.dispatch(command);
        shell.pass();
        shell.pass();
        let before = state(&shell);
        enter(&mut shell);
        assert!(state(&shell) == before, "Enter answered the question");
    }
    // Trusting a key.
    let mut shell = Harness::with(glass_trust(&pictures));
    let before = state(&shell);
    enter(&mut shell);
    assert_eq!(state(&shell), before);
}

#[test]
fn enter_in_one_field_is_not_enter_in_another() {
    // The search of the chat has the keyboard: Enter searches, and does
    // not send the draft of the composer, whose handler is in the same
    // window.
    let mut shell = Harness::new();
    shell.model.draft_signal().set("a draft".to_owned());
    let before = messages(&shell);
    shell.model.dispatch(Command::ToggleSearch);
    shell.pass();
    shell.click("chat-search-input");
    shell.model.chat_search_signal().set("capture".to_owned());
    enter(&mut shell);
    assert_eq!(messages(&shell), before, "the draft stays a draft");
    assert_eq!(state(&shell).draft, "a draft");

    // The composer has the keyboard: Enter sends, and does not rename the
    // user, whose field is open in the room list.
    let mut shell = Harness::new();
    shell.model.dispatch(Command::StartRename);
    shell.pass();
    shell.model.rename_signal().set("Somebody".to_owned());
    shell.click("composer-input");
    shell.model.draft_signal().set("hello".to_owned());
    let before = messages(&shell);
    enter(&mut shell);
    assert_eq!(messages(&shell), before + 1, "the composer sent");
    assert_eq!(state(&shell).me.name, "tuxick", "and nobody was renamed");
    assert!(state(&shell).renaming.is_some());
}

#[test]
fn the_keyboard_is_the_dialogs_while_one_is_open() {
    let mut shell = Harness::new();
    shell.click("composer-input");
    assert_eq!(focused(&shell).as_deref(), Some("composer-input"));
    // A dialog with a field takes the keyboard into it.
    shell
        .model
        .dispatch(Command::AskCreateChannel { voice: false });
    shell.pass();
    shell.pass();
    assert_eq!(focused(&shell).as_deref(), Some("prompt-name-input"));
    escape(&mut shell);
    // And gives it back to where the user goes on typing.
    assert_eq!(focused(&shell).as_deref(), Some("composer-input"));

    // A dialog without a field that the mouse opened takes it away:
    // nothing typed lands under the scrim.
    shell.click("composer-input");
    shell
        .model
        .dispatch(Command::AskDeleteMessage(MESSAGE_SARA));
    shell.pass();
    shell.pass();
    assert_eq!(focused(&shell), None);
    let draft = state(&shell).draft;
    for letter in ["o", "o", "p", "s"] {
        key(&mut shell, letter, false);
    }
    assert_eq!(state(&shell).draft, draft);
    escape(&mut shell);
    assert_eq!(focused(&shell).as_deref(), Some("composer-input"));
}

#[test]
fn a_window_button_is_pressed_whatever_is_open_in_the_window() {
    // A list is open: a press beside it only closes it, and is not a
    // press on what it landed on. The buttons of the window are not
    // "beside": one press closes the window.
    for button in [
        (WindowButton::Close, "window-close"),
        (WindowButton::Minimise, "window-minimise"),
        (WindowButton::Maximise, "window-maximise"),
    ] {
        let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);
        shell.click("voice-input-device");
        assert!(shell.exists("list-popup"));
        let (x, y, width, height) = shell.bounds(button.1);
        let (x, y) = (x + width / 2.0, y + height / 2.0);
        shell.tree.mouse_move(x, y);
        shell.tree.mouse_down(x, y, MouseButton::Left);
        assert!(
            shell.model.window_button(button.0).active(),
            "{}: the press is the button's",
            button.1
        );
        shell.tree.mouse_up(x, y, MouseButton::Left);
        shell.pass();
        assert!(!shell.exists("list-popup"), "and the list is closed");
    }

    // The same with a menu of the chat open, and with the emoji picker.
    let mut shell = Harness::new();
    right_press(&mut shell, "message-3");
    assert!(shell.exists("message-menu"));
    let (x, y, width, height) = shell.bounds("window-close");
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    shell.tree.mouse_move(x, y);
    shell.tree.mouse_down(x, y, MouseButton::Left);
    assert!(shell.model.window_button(WindowButton::Close).active());
    shell.tree.mouse_up(x, y, MouseButton::Left);

    // Under a dialog the title bar stays in reach: the scrim over it
    // takes no press.
    let mut shell = Harness::join();
    let (x, y, width, height) = shell.bounds("window-close");
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    shell.tree.mouse_move(x, y);
    shell.tree.mouse_down(x, y, MouseButton::Left);
    assert!(shell.model.window_button(WindowButton::Close).active());
    shell.tree.mouse_up(x, y, MouseButton::Left);
}

fn focused(shell: &Harness) -> Option<String> {
    shell
        .tree
        .focused_element()
        .and_then(|element| element.id().map(str::to_owned))
}
