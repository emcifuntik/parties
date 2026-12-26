//! Headless tests of "Move to another room" in the card of a member: the
//! button, the list of the rooms under it, and the keys.

mod common;

use std::sync::{Arc, Mutex};

use common::Harness;
use parties_ui::{
    Command, ShellModel,
    commands::AdminCommand,
    fixtures::{self, FixtureCore, Pictures, ROOM_GENERAL, ROOM_LATE_NIGHT},
    model::{
        ListField, MemberActions, MoveRefusal, MoveUnderWay, RoomId, ShellState, UserId, VoiceRoom,
    },
    theme::metrics::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH},
};

const ICE_TROLL: UserId = UserId(2);
const ROW: &str = "room-1-member-2";
const BUTTON: &str = "profile-card-move";

/// The window with the card of IceTroll open.
fn on_card(state: ShellState) -> Harness {
    let mut shell = Harness::with(state);
    shell.right_click(ROW);
    shell
}

fn fixture() -> ShellState {
    fixtures::glass_shell(&Pictures::none())
}

fn many_rooms() -> ShellState {
    let mut state = fixture();
    state.voice_rooms.extend((10..22).map(|id| VoiceRoom {
        id: RoomId(id),
        name: format!("A room with a name that goes on and on {id}"),
        topic: String::new(),
        streams: Vec::new(),
        members: Vec::new(),
    }));
    state
}

fn room_of(shell: &Harness, user: UserId) -> Option<RoomId> {
    let state = shell.model.snapshot();
    let mut rooms = state.voice_rooms.iter();
    let room = rooms.find(|room| room.members.iter().any(|member| member.user == user));
    room.map(|room| room.id)
}

fn listed(shell: &Harness) -> Option<ListField> {
    shell.model.snapshot().open_list.map(|list| list.field)
}

#[test]
fn the_card_moves_a_member_to_the_room_picked_in_its_list_and_stays_open() {
    let mut shell = on_card(fixture());
    shell.click(BUTTON);
    assert_eq!(listed(&shell), Some(ListField::MoveTo));
    // Neither the room they are in nor a mark of a choice in use.
    assert_eq!(shell.text("list-option-0-label"), "Late night");
    assert_eq!(shell.text("list-option-1-label"), "Quiet focus");
    assert!(!shell.exists("list-option-2"));
    assert!(!shell.has_class("list-option-0", "selected"));

    shell.click("list-option-0");
    assert_eq!(room_of(&shell, ICE_TROLL), Some(ROOM_LATE_NIGHT));
    assert_eq!(listed(&shell), None);
    let card = shell.model.snapshot().profile_card.expect("it stays open");
    assert_eq!(card.user, ICE_TROLL);
    // The list starts anew from there.
    shell.click(BUTTON);
    assert_eq!(shell.text("list-option-0-label"), "General");
}

#[test]
fn a_row_of_the_list_stands_for_its_room_and_not_for_its_place() {
    let mut state = fixture();
    // Two rooms of one name.
    state.voice_rooms[2].name = "Late night".to_owned();
    let mut shell = on_card(state);
    shell.click(BUTTON);
    shell.click("list-option-1");
    assert_eq!(room_of(&shell, ICE_TROLL), Some(RoomId(3)));
}

#[test]
fn the_list_is_as_wide_as_its_button_and_scrolls_after_eight_rooms() {
    let mut shell = on_card(many_rooms());
    shell.click(BUTTON);
    let (button, list) = (shell.bounds(BUTTON), shell.bounds("list-popup"));
    assert_eq!((list.0, list.2), (button.0, button.2));
    assert_eq!(list.3, 8.0 * 32.0 + 12.0);
    let label = shell.bounds("list-option-5-label");
    assert!(
        label.0 + label.2 <= list.0 + list.2,
        "{label:?} in {list:?}"
    );
}

#[test]
fn the_button_is_there_only_where_somebody_can_be_moved() {
    // They are in no voice room.
    let mut shell = Harness::with(fixture());
    shell.right_click("member-8");
    assert!(shell.exists("profile-card") && !shell.exists(BUTTON));
    // One's own card.
    shell.right_click("own-room-row");
    assert!(shell.exists("profile-card") && !shell.exists(BUTTON));
}

/// Whoever may only move members sees the group with this one line.
#[test]
fn the_button_stands_between_the_mute_and_what_sends_a_member_away() {
    let mut shell = on_card(fixture());
    let (mute, button, kick) = (
        shell.bounds("profile-card-server-mute"),
        shell.bounds(BUTTON),
        shell.bounds("profile-card-kick"),
    );
    assert_eq!((button.0, button.2, button.3), (mute.0, mute.2, 36.0));
    assert!(mute.1 < button.1 && button.1 < kick.1);

    let mut state = shell.model.snapshot();
    let card = state.profile_card.as_mut().expect("the card");
    card.actions = MemberActions {
        moves: true,
        ..MemberActions::default()
    };
    shell.model.apply(state);
    shell.pass();
    assert!(shell.exists(BUTTON) && !shell.exists("profile-card-kick"));
}

#[test]
fn the_caret_stands_inside_the_button_and_the_words_in_its_middle() {
    let mut shell = on_card(fixture());
    let (x, y, width, height) = shell.bounds(BUTTON);
    let caret = shell.bounds("profile-card-move-caret");
    assert_eq!(caret, (x + width - 24.0, y + 12.0, 12.0, 12.0));
    assert_eq!(height, 36.0);
    // The words and the arrow before them, 14 wide and 8 away.
    let label = shell.bounds("profile-card-move-label");
    let middle = (label.0 - 22.0 + label.0 + label.2) / 2.0;
    assert!((middle - (x + width / 2.0)).abs() <= 1.0, "{label:?}");
}

#[test]
fn a_member_on_the_way_says_where_to_and_takes_no_press() {
    let mut shell = on_card(fixture());
    let mut state = shell.model.snapshot();
    state.moves.under_way = vec![MoveUnderWay {
        user: ICE_TROLL,
        to: ROOM_LATE_NIGHT,
        said: false,
    }];
    shell.model.apply(state);
    shell.pass();
    assert!(shell.has_class(BUTTON, "inert"));
    let label = shell.text("profile-card-move-label");
    assert_eq!(label, "Moving to Late night");
    shell.click(BUTTON);
    assert_eq!(listed(&shell), None);
    assert_eq!(room_of(&shell, ICE_TROLL), Some(ROOM_GENERAL));
}

/// The card opened with a key, and the keyboard on the button.
fn on_button_by_key() -> Harness {
    on_button_of(Harness::with(fixture()))
}

fn on_button_of(mut shell: Harness) -> Harness {
    for id in [ROW, BUTTON] {
        if id == BUTTON {
            shell.key("Enter");
        }
        let mut element = shell.tree.get_element_by_id_mut(id).expect("it is there");
        element.focus();
        shell.pass();
    }
    shell
}

#[test]
fn the_keyboard_opens_the_list_picks_a_room_and_comes_back_to_the_button() {
    let mut shell = on_button_by_key();
    shell.key("Enter");
    assert_eq!(shell.focused().as_deref(), Some("list-option-0"));
    shell.key("ArrowDown");
    assert_eq!(shell.focused().as_deref(), Some("list-option-1"));
    shell.key("Enter");
    assert_eq!(room_of(&shell, ICE_TROLL), Some(RoomId(3)));
    assert_eq!(listed(&shell), None);
    assert_eq!(shell.focused().as_deref(), Some(BUTTON));
}

/// A party that takes its time: a move is under way until it says more.
fn slow_party() -> Harness {
    let core = Mutex::new(FixtureCore::new());
    let handler = move |model: &ShellModel, command: Command| {
        let mut state = model.snapshot();
        if let Command::Admin(AdminCommand::MoveMember { user, room }) = command {
            state.open_list = None;
            state.moves.under_way = vec![MoveUnderWay {
                user,
                to: room,
                said: false,
            }];
        } else {
            core.lock().unwrap().handle(&mut state, command);
        }
        model.apply(state);
    };
    let model = ShellModel::with_handler(fixture(), Arc::new(handler));
    Harness::on_model(model, false)
}

#[test]
fn the_keyboard_stays_on_the_button_while_the_member_is_on_the_way() {
    let mut shell = on_button_of(slow_party());
    shell.key("Enter");
    shell.key("Enter");
    let label = shell.text("profile-card-move-label");
    assert_eq!(label, "Moving to Late night");
    assert_eq!(shell.focused().as_deref(), Some(BUTTON));
    assert!(shell.ringed());
    // Another Enter does nothing.
    shell.key("Enter");
    assert_eq!(listed(&shell), None);
    assert_eq!(shell.focused().as_deref(), Some(BUTTON));

    // They are there: the button is itself again, and still has the keyboard.
    let mut state = shell.model.snapshot();
    let general = &mut state.voice_rooms[0].members;
    let from = general.iter().position(|member| member.user == ICE_TROLL);
    let member = general.remove(from.expect("in the first room"));
    state.voice_rooms[1].members.push(member);
    state.moves.under_way.clear();
    let mut movable = state.moves.movable.iter_mut();
    let movable = movable.find(|one| one.user == ICE_TROLL).expect("movable");
    movable.rooms = vec![ROOM_LATE_NIGHT];
    shell.model.apply(state);
    shell.pass();
    assert!(!shell.has_class(BUTTON, "inert"));
    assert_eq!(shell.focused().as_deref(), Some(BUTTON));
    shell.key("Enter");
    assert_eq!(listed(&shell), Some(ListField::MoveTo));
}

#[test]
fn escape_closes_the_list_and_leaves_the_card() {
    let mut shell = on_button_by_key();
    shell.key("Enter");
    shell.key("Escape");
    assert_eq!(listed(&shell), None);
    assert!(shell.model.snapshot().profile_card.is_some());
    assert_eq!(shell.focused().as_deref(), Some(BUTTON));
}

#[test]
fn a_room_that_refuses_is_not_in_the_list() {
    let mut shell = on_card(fixture());
    let mut state = shell.model.snapshot();
    for movable in &mut state.moves.movable {
        let refused = (ROOM_LATE_NIGHT, MoveRefusal::MemberMayNotEnter);
        movable.refused.push(refused);
    }
    // The fixture makes the list from the same answer.
    shell.model.apply(state);
    shell.pass();
    shell.click(BUTTON);
    assert_eq!(shell.text("list-option-0-label"), "Quiet focus");
}

/// The arrows go through the list and not into the card behind it, whether
/// the mouse opened them or a key.
#[test]
fn the_arrows_stay_in_the_open_list() {
    let mut shell = on_card(many_rooms());
    shell.click(BUTTON);
    for index in 0..3 {
        shell.key("ArrowDown");
        let on = format!("list-option-{index}");
        assert_eq!(shell.focused(), Some(on));
    }
}

/// The card as a party tells of a member: nothing of their key and of how
/// they joined.
#[test]
fn the_card_with_the_button_fits_the_smallest_window() {
    for (state, wanted) in [
        (fixture(), 439.0),
        (fixtures::glass_music(&Pictures::none()), 508.0),
    ] {
        let mut shell = Harness::with(state);
        shell.tree.resize(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT);
        shell.pass();
        shell.right_click(ROW);
        let mut state = shell.model.snapshot();
        let card = state.profile_card.as_mut().expect("the card");
        card.fingerprint = String::new();
        card.joined_with = String::new();
        shell.model.apply(state);
        shell.pass();
        assert!(shell.exists(BUTTON));
        let (_, y, _, height) = shell.bounds("profile-card");
        assert_eq!(height, wanted);
        assert!(y >= 0.0 && y + height <= WINDOW_MIN_HEIGHT as f32);
    }
}
