//! Headless tests of the menu of a party and of its small dialogs.

mod common;

use common::{Harness, close};
use lurq::app::events::MouseButton;
use parties_ui::{
    Command,
    commands::AdminCommand,
    fixtures::{
        self, CHANNEL_CLIPS, CHANNEL_GENERAL, NIGHT_SHIFT, Pictures, ROOM_GENERAL, ROOM_LATE_NIGHT,
    },
    model::{
        AdminChannel, AuditPart, CenterView, CodeEnds, ConfirmAction, NewJoinCode,
        PartySettingsPage, Prompt, UserId, View,
    },
};

/// The window on a party the user does not own.
fn as_a_member() -> Harness {
    let mut state = fixtures::glass_shell(&Pictures::none());
    state.party.owned = false;
    Harness::with(state)
}

fn typed(shell: &mut Harness, name: &str) {
    shell.model.prompt_name_signal().set(name.to_owned());
    shell.pass();
}

fn last_audit(shell: &Harness) -> Vec<AuditPart> {
    shell.model.snapshot().party_admin.audit.entries[0]
        .action
        .clone()
}

#[test]
fn the_party_menu_hangs_under_the_header() {
    let mut shell = Harness::new();
    assert!(!shell.exists("party-menu-list"));
    shell.click("party-menu");
    assert!(shell.model.snapshot().party_menu_open);

    let button = shell.bounds("party-menu");
    let menu = shell.bounds("party-menu-list");
    assert_eq!(menu.2, 262.0);
    assert!(close(menu.0, 28.0));
    assert!(close(menu.1, button.1 + button.3 + 16.0));
    for row in ["code", "settings", "address"] {
        assert!(shell.exists(&format!("party-menu-{row}")));
    }
    // The user owns this party, and an owner cannot leave.
    assert!(!shell.exists("party-menu-leave"));
    assert_eq!(menu.3, 12.0 + 3.0 * 34.0);

    // A press outside closes it.
    shell.tree.mouse_down(700.0, 500.0, MouseButton::Left);
    shell.tree.mouse_up(700.0, 500.0, MouseButton::Left);
    shell.pass();
    assert!(!shell.model.snapshot().party_menu_open);
    assert!(!shell.exists("party-menu-list"));
}

#[test]
fn the_party_menu_and_the_menus_of_the_voice_block_exclude_each_other() {
    let shell = Harness::new();
    shell.model.dispatch(Command::TogglePartyMenu);
    shell.model.dispatch(Command::ToggleStreamMenu);
    let state = shell.model.snapshot();
    assert!(!state.party_menu_open);
    assert!(state.open_menu.is_some());

    shell.model.dispatch(Command::TogglePartyMenu);
    let state = shell.model.snapshot();
    assert!(state.party_menu_open);
    assert_eq!(state.open_menu, None);
}

#[test]
fn the_menu_leads_to_the_settings() {
    let mut shell = Harness::new();
    shell.click("party-menu");
    shell.click("party-menu-settings");
    let state = shell.model.snapshot();
    assert_eq!(state.party_settings, Some(PartySettingsPage::Overview));
    assert!(!state.party_menu_open);
    assert!(shell.exists("party-settings-nav"));
}

#[test]
fn a_member_leaves_the_party_after_a_question() {
    let mut shell = as_a_member();
    shell.click("party-menu");
    assert_eq!(shell.bounds("party-menu-list").3, 12.0 + 4.0 * 34.0 + 9.0);
    shell.click("party-menu-leave");
    let state = shell.model.snapshot();
    assert!(!state.party_menu_open);
    assert!(matches!(
        &state.prompt,
        Some(Prompt::Confirm(confirm)) if confirm.action == ConfirmAction::LeaveParty
    ));
    assert_eq!(shell.text("prompt-title"), "Leave Night Shift?");

    // Cancel changes nothing.
    shell.click("prompt-cancel");
    assert!(!shell.exists("prompt"));
    assert_eq!(
        shell.model.snapshot().switcher.view,
        View::Party(NIGHT_SHIFT)
    );

    shell.click("party-menu");
    shell.click("party-menu-leave");
    shell.click("prompt-accept");
    let state = shell.model.snapshot();
    assert_eq!(state.switcher.view, View::Home);
    assert_eq!(state.switcher.connected, None);
    assert!(
        state
            .switcher
            .parties
            .iter()
            .all(|tab| tab.id != NIGHT_SHIFT)
    );
    assert!(state.home.parties.iter().all(|card| card.id != NIGHT_SHIFT));
    assert_eq!(state.me.room, None);

    // An owner is not even asked.
    let shell = Harness::new();
    shell.model.dispatch(Command::AskLeaveParty);
    assert_eq!(shell.model.snapshot().prompt, None);
}

/// Where the dialog of a new join code stands when its code takes two
/// lines, and how much taller a line makes it.
const PROMPT_OF_TWO_LINES: (f32, f32, f32, f32) = (500.0, 266.0, 440.0, 328.0);
const CODE_LINE: f32 = 18.0;

/// The dialog of a new join code over the party, for `code`.
fn code_prompt(code: &str) -> Harness {
    let mut state = fixtures::glass_shell(&Pictures::none());
    state.prompt = Some(Prompt::JoinCode(NewJoinCode {
        id: 7,
        code: code.to_owned().into(),
        link: String::new().into(),
        role: fixtures::ROLE_MEMBER,
        expires: "24 hours".to_owned(),
        note: String::new(),
        validity: NewJoinCode::validity_text(1, CodeEnds::Until("11 Nov 2026 21:40")),
    }));
    Harness::with(state)
}

/// A code has no groups: the dialog lays it out in the code face on as
/// many lines as it needs, and is as tall as they make it. With the code
/// of an IPv4 address, and with the code of a host name of 63 characters.
#[test]
fn the_dialog_of_a_new_code_is_as_tall_as_its_code() {
    for (code, lines, longest) in [
        (
            // 192.0.2.7:7800 with a secret: 44 characters.
            "EcAAAgceeDzuKiegDrAcptcE_4CYxRkqnRqYeycAuyr-",
            2,
            22,
        ),
        (
            // A host name of 63 characters with a secret: 103 characters.
            "FT8CQs40aQ0AwSQ4WQCQ8BFNiQc5JOVYhMeRIhdNiRMdEQSQIcBEAJMRFKURcAw8sQeeDzuKiegDrAcptcE_4CYxRkqnRqYeycAsMRA",
            4,
            26,
        ),
    ] {
        let mut shell = code_prompt(code);
        let Some(Prompt::JoinCode(shown)) = shell.model.snapshot().prompt else {
            panic!("the dialog shows the code");
        };
        let text = shown.lines();
        assert_eq!(text.len(), lines);
        assert_eq!(text.iter().map(String::len).max(), Some(longest));
        assert_eq!(text.concat(), code);

        // The box is as tall as its lines, and the dialog as tall as the
        // box makes it, around the same middle.
        let more = (lines - 2) as f32 * CODE_LINE;
        let (x, y, width, height) = shell.bounds("prompt");
        assert_eq!((x, width), (PROMPT_OF_TWO_LINES.0, PROMPT_OF_TWO_LINES.2));
        assert!(close(height, PROMPT_OF_TWO_LINES.3 + more), "{height}");
        assert!(close(y, PROMPT_OF_TWO_LINES.1 - more / 2.0), "{y}");
        let (box_x, box_y, box_width, box_height) = shell.bounds("prompt-code");
        assert!(close(box_height, lines as f32 * CODE_LINE + 28.0));
        // Every line is in the box, whole, and under the one before it.
        let mut bottom = box_y;
        for (index, line) in text.iter().enumerate() {
            let id = format!("prompt-code-line-{index}");
            assert_eq!(&shell.text(&id), line);
            let (line_x, line_y, line_width, line_height) = shell.bounds(&id);
            assert!(
                line_x >= box_x + 12.0 && line_x + line_width <= box_x + box_width - 12.0,
                "line {index} of {lines} is {line_width} wide in a box of {box_width}"
            );
            assert!(line_y >= bottom, "line {index} starts at {line_y}");
            bottom = line_y + line_height;
        }
        assert!(bottom <= box_y + box_height);
        // What follows the box is still in the dialog.
        let (_, validity_y, _, validity_height) = shell.bounds("prompt-code-validity");
        assert!(validity_y + validity_height <= y + height - 24.0 + 0.5);
    }
}

#[test]
fn the_menu_creates_a_join_code_and_shows_it_once() {
    let mut shell = Harness::new();
    shell.click("party-menu");
    shell.click("party-menu-code");

    // The dialog asks first: who the code is for, how long it lives, and
    // a note. Nothing is made yet, so there is no code to show.
    let Some(Prompt::JoinCode(asked)) = shell.model.snapshot().prompt else {
        panic!("the dialog asks about the new code");
    };
    assert!(!asked.is_made());
    assert_eq!(shell.model.snapshot().party_admin.join_codes.codes.len(), 7);
    assert!(!shell.exists("prompt-code-line-0") && !shell.exists("prompt-copy-code"));
    assert_eq!(
        shell.text("prompt-code-hint"),
        "Choose who it is for. It is made when you press Create code."
    );
    let dialog = shell.bounds("prompt");
    for id in [
        "prompt-code-hint",
        "prompt-code-role",
        "prompt-code-expires",
        "prompt-name",
        "prompt-accept",
    ] {
        let (x, y, width, height) = shell.bounds(id);
        assert!(
            x >= dialog.0 && x + width <= dialog.0 + dialog.2 + 0.5,
            "{id} is inside the dialog"
        );
        assert!(
            y >= dialog.1 && y + height <= dialog.1 + dialog.3 + 0.5,
            "{id} is inside the dialog"
        );
    }
    // "Create code" makes it, with one request.
    shell.click("prompt-accept");

    // The dialog sits in the middle of the window, a little above it.
    assert_eq!(shell.bounds("prompt"), PROMPT_OF_TWO_LINES);
    let state = shell.model.snapshot();
    let Some(Prompt::JoinCode(code)) = &state.prompt else {
        panic!("the dialog shows the new code");
    };
    let lines = code.lines();
    assert_eq!(lines.len(), 2, "a code for a host name of 17 characters");
    assert_eq!(
        lines.concat(),
        *code.code,
        "the code in one piece, no groups"
    );
    for (index, line) in lines.iter().enumerate() {
        assert_eq!(&shell.text(&format!("prompt-code-line-{index}")), line);
    }
    assert_eq!(
        shell.text("prompt-code-hint"),
        "Shown once. It names the party's address and key."
    );
    // The line is whole: it ends where the box of the code under it ends,
    // or before.
    let (hint_x, _, hint_width, _) = shell.bounds("prompt-code-hint");
    let (box_x, _, box_width, _) = shell.bounds("prompt-code");
    assert!(hint_x + hint_width <= box_x + box_width + 0.5);
    // One button copies the code: there is no link to copy beside it.
    assert!(shell.exists("prompt-copy-code"));
    assert!(!shell.exists("prompt-copy-link"));
    // How often the code works is a line of plain text, not a chip.
    assert_eq!(shell.text("prompt-code-validity"), code.validity);
    assert!(code.validity.starts_with("Works once"));
    // The code is in the list of the Join codes page, but its full text is
    // only here.
    let codes = &state.party_admin.join_codes;
    assert_eq!(codes.codes.len(), 8);
    assert!(code.link.contains(&format!("/j/{}", codes.codes[0].prefix)));
    assert_eq!(codes.created, None);

    shell.click("prompt-close");
    assert_eq!(shell.model.snapshot().prompt, None);
    assert!(!shell.exists("prompt"));
}

#[test]
fn a_voice_room_is_created_with_the_name_typed_into_the_dialog() {
    let mut shell = Harness::new();
    shell.click("add-room");
    assert_eq!(shell.bounds("prompt"), (500.0, 288.0, 440.0, 284.0));
    assert_eq!(shell.text("prompt-title"), "Create a voice room");
    assert!(shell.exists("prompt-user-limit"));
    assert!(!shell.exists("prompt-private"));

    // Without a name the dialog stays.
    shell.click("prompt-accept");
    assert!(shell.exists("prompt"));
    assert_eq!(shell.model.snapshot().voice_rooms.len(), 3);

    typed(&mut shell, "  Strategy ");
    shell.click("prompt-accept");
    assert!(!shell.exists("prompt"));
    let state = shell.model.snapshot();
    let room = state.voice_rooms.last().unwrap();
    assert_eq!(room.name, "Strategy");
    assert!(shell.exists(&format!("room-{}", room.id.0)));
    assert_eq!(
        state.party_admin.channels.selected,
        AdminChannel::Voice(room.id)
    );
    assert_eq!(
        last_audit(&shell),
        vec![AuditPart::Text("created a voice room".to_owned())]
    );
}

#[test]
fn a_text_channel_takes_a_tidy_name_and_can_be_private() {
    let mut shell = Harness::new();
    shell.click("add-channel");
    assert_eq!(shell.bounds("prompt"), (500.0, 301.0, 440.0, 258.0));
    assert_eq!(shell.text("prompt-title"), "Create a text channel");
    assert!(!shell.has_class("prompt-private", "on"));
    shell.click("prompt-private");
    assert!(shell.has_class("prompt-private", "on"));

    typed(&mut shell, "Strategy  Notes");
    shell.click("prompt-accept");
    let state = shell.model.snapshot();
    assert_eq!(state.text_channels.len(), 4);
    assert_eq!(state.text_channels[3].name, "strategy-notes");

    // The scrim is the way out of a dialog.
    shell.click("add-channel");
    typed(&mut shell, "dropped");
    shell.tree.mouse_down(200.0, 700.0, MouseButton::Left);
    shell.tree.mouse_up(200.0, 700.0, MouseButton::Left);
    shell.pass();
    assert!(!shell.exists("prompt"));
    assert_eq!(shell.model.snapshot().text_channels.len(), 4);
}

#[test]
fn a_channel_is_renamed_everywhere() {
    let mut shell = Harness::new();
    shell
        .model
        .dispatch(Command::AskRenameChannel(AdminChannel::Voice(ROOM_GENERAL)));
    shell.pass();
    assert_eq!(shell.bounds("prompt"), (500.0, 316.0, 440.0, 228.0));
    assert_eq!(shell.model.prompt_name_signal().get_untracked(), "General");

    typed(&mut shell, "Lobby");
    shell.click("prompt-accept");
    let state = shell.model.snapshot();
    assert_eq!(state.voice_rooms[0].name, "Lobby");
    assert_eq!(state.me.room.as_ref().unwrap().name, "Lobby");
    // The Channels page had this room in its editor.
    assert_eq!(state.party_admin.channels.name, "Lobby");
    assert_eq!(
        last_audit(&shell),
        vec![AuditPart::Text("renamed room General to Lobby".to_owned())]
    );

    shell
        .model
        .dispatch(Command::AskRenameChannel(AdminChannel::Text(CHANNEL_CLIPS)));
    shell.pass();
    typed(&mut shell, "Clips Only");
    shell.click("prompt-accept");
    let state = shell.model.snapshot();
    assert_eq!(state.text_channels[1].name, "clips-only");
    assert_eq!(state.chat.name, "clips-only");
    assert_eq!(shell.text("chat-title"), "clips-only");
}

#[test]
fn a_channel_is_deleted_after_a_question() {
    let mut shell = Harness::new();
    // The open channel: the chat moves to the first one that is left.
    shell
        .model
        .dispatch(Command::AskDeleteChannel(AdminChannel::Text(CHANNEL_CLIPS)));
    shell.pass();
    assert_eq!(shell.bounds("prompt"), (500.0, 341.0, 440.0, 178.0));
    assert_eq!(shell.text("prompt-title"), "Delete #clips-and-links?");
    shell.click("prompt-accept");
    let state = shell.model.snapshot();
    assert_eq!(state.text_channels.len(), 2);
    assert_eq!(state.selected_channel, CHANNEL_GENERAL);
    assert_eq!(state.chat.channel, CHANNEL_GENERAL);
    assert_eq!(state.party_admin.stats.text_channels, 2);

    // The room the user is in: they leave it.
    shell
        .model
        .dispatch(Command::AskDeleteChannel(AdminChannel::Voice(ROOM_GENERAL)));
    shell.model.dispatch(Command::AcceptPrompt);
    shell.pass();
    let state = shell.model.snapshot();
    assert_eq!(state.voice_rooms.len(), 2);
    assert_eq!(state.me.room, None);
    assert_eq!(state.center, CenterView::Chat);
    // The Channels page had it in its editor, which moves on.
    assert_eq!(
        state.party_admin.channels.selected,
        AdminChannel::Voice(ROOM_LATE_NIGHT)
    );
    assert_eq!(
        last_audit(&shell),
        vec![AuditPart::Text("deleted General".to_owned())]
    );

    // A party keeps one text channel.
    for _ in 0..2 {
        let first = shell.model.snapshot().text_channels[0].id;
        shell
            .model
            .dispatch(Command::AskDeleteChannel(AdminChannel::Text(first)));
        shell.model.dispatch(Command::AcceptPrompt);
    }
    assert_eq!(shell.model.snapshot().text_channels.len(), 1);
}

#[test]
fn kicking_asks_first() {
    let mut shell = Harness::party_settings(PartySettingsPage::Members);
    shell.click("member-menu-kick");
    assert!(!shell.exists("member-menu"));
    assert_eq!(shell.text("prompt-title"), "Kick Maks?");
    shell.click("prompt-cancel");
    assert!(shell.exists("member-row-5"));
    assert_eq!(shell.model.snapshot().party_admin.members.rows.len(), 10);

    shell
        .model
        .dispatch(Command::Admin(AdminCommand::BanMember(UserId(5))));
    shell.pass();
    assert_eq!(shell.text("prompt-title"), "Ban Maks?");
    shell.click("prompt-accept");
    assert!(!shell.exists("member-row-5"));
    assert_eq!(
        last_audit(&shell),
        vec![AuditPart::Text("banned Maks".to_owned())]
    );
}

// --- The menu of a channel ---

/// A press of the right button in the middle of the element.
fn right_press(shell: &mut Harness, id: &str) {
    let (x, y, width, height) = shell.bounds(id);
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    shell.tree.mouse_move(x, y);
    shell.tree.mouse_down(x, y, MouseButton::Right);
    shell.tree.mouse_up(x, y, MouseButton::Right);
    shell.pass();
}

#[test]
fn a_right_press_opens_the_menu_of_a_channel_under_its_row() {
    let mut shell = Harness::new();
    assert!(!shell.exists("channel-menu"));
    right_press(&mut shell, "room-2");
    assert_eq!(
        shell.model.snapshot().channel_menu,
        Some(AdminChannel::Voice(ROOM_LATE_NIGHT))
    );
    let row = shell.bounds("room-2");
    let menu = shell.bounds("channel-menu");
    assert!(close(menu.0, row.0));
    assert!(close(menu.1, row.1 + row.3 + 4.0));
    assert_eq!((menu.2, menu.3), (212.0, 12.0 + 6.0 * 34.0 + 9.0));
    // A right press is not a click: the room was not joined.
    assert_eq!(
        shell.model.snapshot().me.room.map(|room| room.id),
        Some(ROOM_GENERAL)
    );

    // The first row goes to the channel.
    shell.click("channel-menu-go");
    let state = shell.model.snapshot();
    assert_eq!(state.channel_menu, None);
    assert_eq!(state.me.room.map(|room| room.id), Some(ROOM_LATE_NIGHT));
    assert!(!shell.exists("channel-menu"));
}

#[test]
fn the_menu_of_a_channel_renames_opens_its_settings_and_deletes() {
    let mut shell = Harness::new();
    right_press(&mut shell, "channel-3");
    shell.click("channel-menu-rename");
    assert_eq!(shell.text("prompt-title"), "Rename channel");
    assert_eq!(
        shell.model.prompt_name_signal().get_untracked(),
        "off-topic"
    );
    shell.click("prompt-cancel");

    right_press(&mut shell, "channel-3");
    shell.click("channel-menu-delete");
    assert_eq!(shell.text("prompt-title"), "Delete #off-topic?");
    shell.click("prompt-accept");
    assert!(!shell.exists("channel-3"));

    right_press(&mut shell, "room-3");
    shell.click("channel-menu-settings");
    let state = shell.model.snapshot();
    assert_eq!(state.party_settings, Some(PartySettingsPage::Channels));
    assert_eq!(shell.text("admin-channel-title"), "Quiet focus");
    assert!(shell.has_class("admin-room-3", "current"));
}

#[test]
fn only_one_menu_is_open_at_a_time() {
    let mut shell = Harness::new();
    shell.model.dispatch(Command::TogglePartyMenu);
    shell
        .model
        .dispatch(Command::OpenChannelMenu(AdminChannel::Text(
            CHANNEL_GENERAL,
        )));
    let state = shell.model.snapshot();
    assert!(!state.party_menu_open);
    assert_eq!(
        state.channel_menu,
        Some(AdminChannel::Text(CHANNEL_GENERAL))
    );

    shell.model.dispatch(Command::TogglePresenceMenu);
    let state = shell.model.snapshot();
    assert_eq!(state.channel_menu, None);
    assert!(state.open_menu.is_some());
    shell.pass();
    assert!(!shell.exists("channel-menu"));
}

// --- Notices ---

#[test]
fn the_reconnect_banner_and_the_notices_stand_in_a_column_at_the_top() {
    use parties_ui::theme::metrics::TITLE_BAR_HEIGHT;

    let mut shell = Harness::with(fixtures::glass_notices(&Pictures::none()));
    let top = TITLE_BAR_HEIGHT + 8.0;
    assert_eq!(shell.bounds("reconnecting"), (512.0, top, 416.0, 56.0));
    assert_eq!(
        shell.text("reconnecting-title"),
        "Reconnecting to Night Shift, attempt 2"
    );
    assert_eq!(
        shell.text("reconnecting-detail"),
        "Next try in 4 s. You will rejoin General."
    );
    // Three notices under it, 8 px apart, each in the middle of the column.
    for (index, id) in ["toast-1", "toast-2", "toast-3"].into_iter().enumerate() {
        let toast = shell.bounds(id);
        assert_eq!(toast.1, top + 64.0 + 52.0 * index as f32);
        assert_eq!(toast.3, 44.0);
        assert!(close(toast.0 + toast.2 / 2.0, 720.0));
    }
    assert_eq!(shell.text("toast-1-text"), "Join code copied");

    // The column is only as large as what it holds: the panels under the
    // rest of the window still take presses.
    let column = shell.bounds("notices");
    assert_eq!(column.3, 56.0 + 3.0 * 52.0);
    shell.click("channel-3");
    assert_eq!(shell.text("chat-title"), "off-topic");

    // A click sends a notice away; Cancel gives the reconnect up.
    shell.click("toast-2");
    assert!(!shell.exists("toast-2"));
    assert_eq!(shell.bounds("toast-3").1, top + 64.0 + 52.0);
    shell.click("reconnecting-cancel");
    assert!(!shell.exists("reconnecting"));
    assert_eq!(shell.bounds("toast-1").1, top);
    shell.click("toast-1");
    shell.click("toast-3");
    assert!(!shell.exists("notices"));
}

#[test]
fn a_notice_longer_than_the_column_wraps_inside_it() {
    use parties_ui::theme::metrics::TITLE_BAR_HEIGHT;

    let mut state = fixtures::glass_notices(&Pictures::none());
    state.reconnecting = None;
    // A sentence of the kind the engine's refusals are: about ninety
    // characters, twice what a line of the column holds.
    let long = "Your share runs, but its picture is on the graphics card, which this version cannot show yet.";
    state.toasts[1].text = long.to_owned();
    let mut shell = Harness::with(state);
    let top = TITLE_BAR_HEIGHT + 8.0;

    // The short notices keep the size of the design.
    assert_eq!(shell.bounds("toast-1").1, top);
    assert_eq!(shell.bounds("toast-1").3, 44.0);
    // The long one is as wide as the column and three lines tall, with
    // its whole sentence inside the notice.
    let wrapped = shell.bounds("toast-2");
    assert_eq!((wrapped.0, wrapped.1), (512.0, top + 52.0));
    assert_eq!((wrapped.2, wrapped.3), (416.0, 80.0));
    assert_eq!(shell.text("toast-2-text"), long);
    let words = shell.bounds("toast-2-text");
    assert!(words.0 >= wrapped.0 && words.0 + words.2 <= wrapped.0 + wrapped.2);
    assert!(words.1 >= wrapped.1 && words.1 + words.3 <= wrapped.1 + wrapped.3);
    assert!(words.3 > 20.0, "more than one line: {words:?}");
    // The next notice stands under it, and the column is as tall as what
    // it holds.
    assert_eq!(shell.bounds("toast-3").1, top + 52.0 + 88.0);
    assert_eq!(shell.bounds("notices").3, 44.0 + 8.0 + 80.0 + 8.0 + 44.0);
}

#[test]
fn copying_says_so_and_old_notices_give_way() {
    let mut shell = Harness::new();
    assert!(!shell.exists("notices"));
    shell.click("party-menu");
    shell.click("party-menu-address");
    let state = shell.model.snapshot();
    assert_eq!(state.toasts.len(), 1);
    assert_eq!(state.toasts[0].text, "Address copied");
    assert!(shell.exists("toast-1"));

    for _ in 0..3 {
        shell.model.dispatch(Command::CopyPartyKey);
    }
    let toasts = shell.model.snapshot().toasts;
    assert_eq!(toasts.len(), 3);
    assert!(toasts.iter().all(|toast| toast.text == "Party key copied"));
    let ids: Vec<u32> = toasts.iter().map(|toast| toast.id).collect();
    assert_eq!(ids, [2, 3, 4]);
}
