//! Headless tests of a member who is held with the left button and let go
//! over a voice room: from the rows of both panels, with the pointer a
//! person has.

mod common;
#[path = "move_members/looks.rs"]
mod looks;
#[path = "move_members/presses.rs"]
mod presses;
#[path = "move_members/window.rs"]
mod window;

use common::Harness;
use lurq::app::events::MouseButton;
use parties_ui::{
    Command,
    fixtures::{
        self, ATTACHMENT_SCOREBOARD, Pictures, ROOM_GENERAL, ROOM_LATE_NIGHT, ROOM_QUIET_FOCUS,
    },
    model::{CenterView, MoveRefusal, MoveUnderWay, PartyId, PartySettingsPage, ShellState, View},
    theme::metrics::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH},
};
use window::*;

#[test]
fn the_left_button_does_nothing_on_a_row_of_the_members_panel() {
    for row in [ON_THE_RIGHT, "member-1", NADIA] {
        let mut window = Window::new();
        window.shell.click(row);
        window.shell.click(row);
        assert_eq!(window.asked(), [], "{row}");
        assert_eq!(window.card(), None, "{row}");
    }
}

#[test]
fn the_right_button_enter_and_the_menu_key_open_the_card_from_the_members_panel() {
    let mut window = Window::new();
    window.shell.right_click(ON_THE_RIGHT);
    assert_eq!(window.card(), Some(ICE_TROLL));
    for key in ["Enter", "ContextMenu"] {
        let mut window = Window::new();
        let mut row = window.shell.tree.get_element_by_id_mut(ON_THE_RIGHT);
        row.as_mut().expect("the row").focus();
        window.shell.pass();
        window.shell.key(key);
        assert_eq!(window.card(), Some(ICE_TROLL), "{key}");
    }
}

#[test]
fn a_member_let_go_over_a_room_is_one_move_from_either_panel() {
    for row in ROWS {
        let mut window = Window::new();
        window.takes(row);
        assert!(window.holds(), "{row}");
        assert_eq!(window.shell.text("held-member-name"), "IceTroll");
        assert_eq!(window.asked(), [], "nothing is sent before it is let go");
        window.goes_over("room-3");
        assert_eq!(window.shell.text("room-3-takes"), "Move here");
        window.lets_go_over("room-3");
        assert_eq!(window.asked(), moves(ICE_TROLL, ROOM_QUIET_FOCUS), "{row}");
        assert!(!window.holds());
        assert_eq!(window.room_of(ICE_TROLL), Some(ROOM_QUIET_FOCUS));
        assert_eq!(window.card(), None, "a hold is no click");
    }
}

#[test]
fn the_whole_block_of_a_room_takes_a_member() {
    let mut window = Window::new();
    window.takes(ON_THE_LEFT);
    window.lets_go_over("room-2-member-7");
    assert_eq!(window.asked(), moves(ICE_TROLL, ROOM_LATE_NIGHT));

    // The 2 px between two rows are the block's too.
    let mut window = Window::new();
    let (x, y, width, _) = window.shell.bounds("room-2-member-7");
    window.takes(ON_THE_LEFT);
    window.goes_to((x + width / 2.0, y - 1.0));
    assert_eq!(window.classed("chosen"), 1);
}

#[test]
fn ones_own_row_let_go_over_a_room_joins_it_like_a_click() {
    for row in OWN_ROWS {
        let mut window = Window::new();
        window.takes(row);
        window.goes_over("room-2");
        assert_eq!(window.shell.text("room-2-takes"), "Join");
        window.lets_go_over("room-2");
        assert_eq!(
            window.asked(),
            [Command::JoinRoom(ROOM_LATE_NIGHT)],
            "{row}"
        );
    }
}

#[test]
fn a_press_that_hardly_moves_is_a_click_and_two_of_them_still_rename() {
    let mut window = Window::new();
    let (x, y) = window.middle(ON_THE_LEFT);
    window.shell.tree.mouse_move(x, y);
    window.shell.tree.mouse_down(x, y, MouseButton::Left);
    window.goes_to((x + 2.0, y));
    assert!(!window.holds());
    window.shell.tree.mouse_up(x + 2.0, y, MouseButton::Left);
    window.shell.pass();
    assert_eq!(window.card(), Some(ICE_TROLL));

    let mut window = Window::new();
    window.shell.click("own-room-row");
    window.shell.click("own-room-row");
    assert!(window.shell.model.snapshot().renaming.is_some());
}

/// The toolkit makes a click of a press that ends where it began, whatever
/// was between.
#[test]
fn a_member_who_is_brought_back_opens_no_card() {
    let mut window = Window::new();
    let (x, y) = window.middle(ON_THE_LEFT);
    window.takes(ON_THE_LEFT);
    window.goes_over("room-3");
    window.goes_to((x, y));
    window.shell.tree.mouse_up(x, y, MouseButton::Left);
    window.shell.pass();
    assert_eq!(window.asked(), []);
    assert_eq!(window.card(), None);
    // The next click is one.
    window.shell.click(ON_THE_LEFT);
    assert_eq!(window.card(), Some(ICE_TROLL));
}

#[test]
fn what_takes_nobody_shows_it_and_does_nothing() {
    for (over, why) in [
        ("room-1", Some("Already in this room")),
        ("own-room-row", Some("Already in this room")),
        ("channel-3", Some("Not a voice room")),
        ("text-channels", Some("Not a voice room")),
        ("chat-panel", None),
        ("members-panel", None),
        ("party-header", None),
    ] {
        for row in ROWS {
            let mut window = Window::new();
            window.takes(row);
            window.goes_over(over);
            assert!(window.classed("chosen") == 0);
            let said = window.shell.exists("held-member-why");
            assert_eq!(said, why.is_some(), "{over}");
            if let Some(why) = why {
                assert_eq!(window.shell.text("held-member-why"), why, "{over}");
            }
            window.lets_go_over(over);
            assert_eq!(window.asked(), [], "{row} over {over}");
            assert!(!window.holds());
        }
    }
}

#[test]
fn a_room_that_refuses_says_why_and_is_not_lit() {
    for (refusal, why) in [
        (
            MoveRefusal::MemberMayNotEnter,
            "They cannot enter this room",
        ),
        (MoveRefusal::ActorMayNotEnter, "You cannot enter this room"),
        (MoveRefusal::Full, "This room is full"),
    ] {
        let mut window = Window::with(refusing(ROOM_QUIET_FOCUS, refusal));
        window.takes(ON_THE_LEFT);
        assert_eq!(window.classed("takes"), 1);
        assert_eq!(window.classed("refuses"), 2);
        window.goes_over("room-3");
        assert_eq!(window.shell.text("held-member-why"), why);
        assert!(!window.shell.exists("room-3-takes"));
        // The core answers whoever lets go here with a notice.
        window.lets_go_over("room-3");
        assert_eq!(window.asked(), moves(ICE_TROLL, ROOM_QUIET_FOCUS));
        assert_eq!(window.room_of(ICE_TROLL), Some(ROOM_GENERAL));
    }
}

#[test]
fn whoever_cannot_be_moved_is_not_held() {
    let mut window = Window::new();
    window.takes(NADIA);
    assert!(!window.holds(), "she is in no voice room");
    window.lets_go_over("room-3");
    assert_eq!(window.asked(), []);

    // Without the permission only the user themself is left.
    let mut state = fixtures::glass_shell(&Pictures::none());
    state.moves.movable.retain(|movable| movable.is_self);
    for row in ROWS {
        let mut window = Window::with(state.clone());
        window.takes(row);
        assert!(!window.holds(), "{row}");
        window.lets_go_over("room-3");
        assert_eq!(window.asked(), [], "{row}");
    }
}

/// Each way a hold ends without a move: nothing that comes after it, until
/// the button is up, does anything.
#[test]
fn a_hold_that_ended_moves_nobody() {
    type Ends = fn(&mut Window);
    let ends: [(&str, Ends); 14] = [
        ("Escape", |window| window.shell.key("Escape")),
        ("the right button", |window| {
            let (x, y) = window.middle("room-2");
            window.shell.tree.mouse_down(x, y, MouseButton::Right);
            window.shell.tree.mouse_up(x, y, MouseButton::Right);
            window.shell.pass();
        }),
        ("the window loses the focus", |window| {
            window.shell.model.window_has_keyboard(true);
            window.shell.model.window_has_keyboard(false);
            window.shell.pass();
        }),
        ("they leave voice", |window| {
            window.changes(|state| {
                state.voice_rooms[0]
                    .members
                    .retain(|member| member.user != ICE_TROLL);
                state
                    .moves
                    .movable
                    .retain(|movable| movable.user != ICE_TROLL);
            });
        }),
        ("they go to another room", |window| {
            window.changes(|state| {
                let of = |movable: &&mut parties_ui::model::Movable| movable.user == ICE_TROLL;
                let movable = state.moves.movable.iter_mut().find(of).unwrap();
                movable.rooms = vec![ROOM_LATE_NIGHT];
            });
        }),
        ("they leave the party", |window| {
            window.changes(|state| {
                for room in &mut state.voice_rooms {
                    room.members.retain(|member| member.user != ICE_TROLL);
                }
                for group in &mut state.members.groups {
                    group.members.retain(|member| member.user != ICE_TROLL);
                }
                state
                    .moves
                    .movable
                    .retain(|movable| movable.user != ICE_TROLL);
            });
        }),
        ("the connection is lost", |window| {
            window.changes(|state| state.moves = Default::default());
        }),
        ("the settings of the party", |window| {
            let settings = Command::ShowPartySettings(PartySettingsPage::Overview);
            window.shell.model.dispatch(settings);
            window.shell.pass();
        }),
        ("Home", |window| window.shows(View::Home)),
        ("Settings", |window| window.shows(View::Settings)),
        ("another party", |window| {
            window.shows(View::Party(PartyId(2)));
        }),
        ("the stream fills the window", |window| {
            window.changes(|state| {
                state.center = CenterView::Room;
                state.stream_view = fixtures::glass_stream(&Pictures::none()).stream_view;
            });
            // A stream in the window, or in one of its own, leaves the rooms.
            window.shell.model.dispatch(Command::PopOutStream);
            window.shell.pass();
            window.shell.model.dispatch(Command::ReturnStream);
            window.shell.pass();
            assert!(window.holds());
            window
                .shell
                .model
                .dispatch(Command::SetStreamFullscreen(true));
            window.shell.pass();
            assert!(!window.shell.exists("room-2"));
        }),
        ("a picture in full", |window| {
            let picture = Command::OpenPicture(ATTACHMENT_SCOREBOARD);
            window.shell.model.dispatch(picture);
            window.shell.pass();
            assert!(window.shell.exists("picture-viewer"));
        }),
        ("the way back", |window| {
            let (x, y) = window.middle("room-2");
            window.shell.tree.mouse_down(x, y, MouseButton::Back);
            window.shell.tree.mouse_up(x, y, MouseButton::Back);
            window.shell.pass();
            assert_eq!(window.shell.model.snapshot().switcher.view, View::Home);
        }),
    ];
    for (how, end) in ends {
        for row in ROWS {
            let mut window = Window::come_from_home();
            let elsewhere = window.middle("room-3");
            window.takes(row);
            window.goes_over("room-2");
            assert!(window.holds() && window.shell.exists("room-2-takes"));
            end(&mut window);
            assert!(!window.holds(), "{how}");
            window.goes_to(elsewhere);
            assert!(!window.holds(), "{how}: the button is still down");
            window.asked();
            let (x, y) = elsewhere;
            window.shell.tree.mouse_up(x, y, MouseButton::Left);
            window.shell.pass();
            assert_eq!(window.asked(), [], "{how} from {row}");
            let state = window.shell.model.snapshot();
            assert_eq!(state.channel_menu, None, "{how}");
        }
    }
}

#[test]
fn escape_and_the_right_button_close_nothing_while_somebody_is_held() {
    for by_key in [true, false] {
        let mut window = Window::new();
        window.shell.click(ON_THE_LEFT);
        assert_eq!(window.card(), Some(ICE_TROLL));
        window.takes(ON_THE_LEFT);
        window.asked();
        if by_key {
            window.shell.key("Escape");
        } else {
            window.goes_over("chat-panel");
            let (x, y) = window.middle("chat-panel");
            window.shell.tree.mouse_down(x, y, MouseButton::Right);
            window.shell.tree.mouse_up(x, y, MouseButton::Right);
            window.shell.pass();
        }
        assert!(!window.holds());
        assert_eq!(window.card(), Some(ICE_TROLL), "by key: {by_key}");
        assert_eq!(window.asked(), []);
    }
}

/// Nobody hears of a button that goes up beyond the window.
#[test]
fn a_hold_ends_as_the_pointer_leaves_the_window() {
    for row in ROWS {
        let mut window = Window::new();
        window.takes(row);
        window.goes_over("room-2");
        window.goes_to((-300.0, 400.0));
        assert!(!window.holds(), "{row}");
        window.lets_go_over("room-3");
        assert_eq!(window.asked(), [], "{row}");
    }

    // The same before anybody was held.
    let mut window = Window::new();
    let (x, y) = window.middle(ON_THE_LEFT);
    window.shell.tree.mouse_move(x, y);
    window.shell.tree.mouse_down(x, y, MouseButton::Left);
    window.goes_to((-300.0, y));
    window.goes_over("room-3");
    assert!(!window.holds());
}

#[test]
fn the_right_button_also_ends_a_press_that_is_no_hold_yet() {
    let mut window = Window::new();
    let (x, y) = window.middle(ON_THE_LEFT);
    window.shell.tree.mouse_move(x, y);
    window.shell.tree.mouse_down(x, y, MouseButton::Left);
    window.shell.tree.mouse_down(x, y, MouseButton::Right);
    window.goes_over("room-3");
    assert!(!window.holds());
}

/// Text that can be selected lies level with every row, in the chat.
#[test]
fn a_hold_selects_no_text_and_a_press_on_a_row_closes_a_menu() {
    let mut window = Window::new();
    window.shell.click("party-menu");
    assert!(window.shell.model.snapshot().party_menu_open);
    window.takes(ON_THE_RIGHT);
    assert!(!window.shell.model.snapshot().party_menu_open);
    window.goes_over("chat-panel");
    window.lets_go_over("chat-panel");
    assert_eq!(window.shell.tree.selected_text(), None);
}

#[test]
fn a_room_that_goes_from_under_the_pointer_takes_nobody() {
    let mut window = Window::new();
    let at = window.middle("room-3");
    window.takes(ON_THE_LEFT);
    window.goes_to(at);
    assert!(window.shell.exists("room-3-takes"));
    window.changes(|state| state.voice_rooms.retain(|room| room.id != ROOM_QUIET_FOCUS));
    assert!(window.holds());
    window.shell.tree.mouse_up(at.0, at.1, MouseButton::Left);
    window.shell.pass();
    assert_eq!(window.asked(), []);
}

/// How far down the list of the rooms is scrolled: where its first row is.
fn first_row(window: &mut Window) -> f32 {
    window.shell.bounds("room-1").1
}

/// The room that is lit as the one under the pointer.
fn lit_room(window: &mut Window) -> Option<String> {
    let mut rooms = (1..50).map(|id| format!("room-{id}"));
    rooms.find(|room| window.shell.exists(&format!("{room}-takes")))
}

#[test]
fn the_list_scrolls_under_a_member_held_at_its_edge_from_either_panel() {
    for row in ROWS {
        let mut shell = Window::with(many_rooms());
        shell.shell = Harness::on_model(shell.shell.model.clone(), true);
        let mut window = shell;
        window
            .shell
            .tree
            .resize(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT);
        window.shell.settle();
        let (_, top, _, _) = window.shell.bounds("room-1");
        let (x, _) = window.middle("room-1");
        let voice_block = window.shell.bounds("voice-block").1;
        let (_, header, _, header_height) = window.shell.bounds("party-header");
        let header = header + header_height;
        window.takes(row);
        window.goes_to((x, (top + voice_block) / 2.0));
        window.shell.advance(200);
        assert_eq!(first_row(&mut window), top, "in the middle it stands");

        // The lowest place where a room is still under the pointer.
        let (edge, first_lit) = (1..30u8)
            .find_map(|up| {
                let y = voice_block - f32::from(up);
                window.goes_to((x, y));
                lit_room(&mut window).map(|room| (y, room))
            })
            .expect("a room at the edge of the list");
        for _ in 0..80 {
            window.shell.advance(16);
        }
        let down = first_row(&mut window);
        assert!(down < top - 5.0, "{row}: {down} from {top}");
        // The pointer stands still and the rooms move: what is lit is what
        // is under it now.
        let lit = lit_room(&mut window).expect("a room under the pointer");
        assert_ne!(lit, first_lit, "{row}");
        let (_, y, _, height) = window.shell.bounds(&lit);
        let near = y - 3.0..y + height + 3.0;
        assert!(near.contains(&edge), "{row}: {lit}");

        window.goes_to((x, header + 4.0));
        for _ in 0..200 {
            window.shell.advance(16);
        }
        assert_eq!(first_row(&mut window), top, "{row}: back at the start");
    }
}

#[test]
fn a_room_that_is_scrolled_out_of_sight_is_no_target() {
    let mut window = Window::with(many_rooms());
    let below = window.middle("voice-block");
    // A room is laid out where the voice block covers the list.
    window.takes(ON_THE_LEFT);
    window.goes_to(below);
    assert!(window.classed("chosen") == 0);
    window
        .shell
        .tree
        .mouse_up(below.0, below.1, MouseButton::Left);
    window.shell.pass();
    assert_eq!(window.asked(), []);
}

#[test]
fn a_member_on_the_way_looks_held_and_the_room_says_so_once_it_takes_long() {
    let mut window = Window::new();
    let on_the_way = |said| {
        move |state: &mut ShellState| {
            state.moves.under_way = vec![MoveUnderWay {
                user: ICE_TROLL,
                to: ROOM_QUIET_FOCUS,
                said,
            }];
        }
    };
    window.changes(on_the_way(false));
    for row in ROWS {
        assert!(window.shell.has_class(row, "held"), "{row}");
    }
    assert!(
        window.shell.exists(ON_THE_LEFT),
        "the row stays where it is"
    );
    assert_eq!(window.classed("takes"), 1);
    assert!(!window.shell.exists("room-3-moving"));
    window.changes(on_the_way(true));
    assert_eq!(window.shell.text("room-3-moving"), "Moving");

    // They are not held again; somebody else is.
    window.takes(ON_THE_LEFT);
    assert!(!window.holds());
    window.lets_go_over("room-2");
    window.takes("room-1-member-3");
    assert!(window.holds());
}

#[test]
fn what_follows_the_pointer_stays_in_the_window() {
    let mut window = Window::new();
    window
        .shell
        .tree
        .resize(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT);
    window.shell.pass();
    let (width, height) = (WINDOW_MIN_WIDTH as f32, WINDOW_MIN_HEIGHT as f32);
    window.takes(ON_THE_RIGHT);
    for at in [
        (300.0, 200.0),
        (width - 14.0, 200.0),
        (300.0, height - 14.0),
        (width - 14.0, height - 14.0),
    ] {
        window.goes_to(at);
        // Its width is known once it was drawn.
        window.goes_to(at);
        let (x, y, w, h) = window.shell.bounds("held-member");
        assert!(x >= 8.0 && x + w <= width - 8.0, "{at:?}: {x} {w}");
        assert!(y >= 8.0 && y + h <= height - 8.0, "{at:?}: {y} {h}");
        assert!(w <= 240.0 && h == 32.0, "{at:?}: {w} by {h}");
        let under = (x..x + w).contains(&at.0) && (y..y + h).contains(&at.1);
        assert!(!under, "the pointer points at something else");
    }
}
