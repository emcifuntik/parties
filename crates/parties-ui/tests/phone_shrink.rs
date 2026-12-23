//! The ways of a stream to the whole phone and back to its room: by the user,
//! and when what it belongs to goes away.

mod common;

use common::{
    looks::{restless, safe_area},
    phone::{Phone, SIZE},
    room::{IVAN, at_once, crowd, fill, lose, quiet, room, watched},
};
use lurq::{app::events::ScrollPhase, layout::quad::QuadContent};
use parties_ui::{Command, model::ShellState, theme::Tokens};

const WIDE: (u32, u32) = (844, 390);

/// Something the user does to the phone.
type Way = fn(&mut Phone);

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

#[test]
fn a_swipe_down_the_button_and_back_all_shrink_it() {
    let ways: [Way; 3] = [
        |phone| phone.swipe((195.0, 300.0), (195.0, 500.0)),
        |phone| phone.press("phone-stream-shrink"),
        |phone| assert!(phone.back()),
    ];
    for way in ways {
        let mut phone = fill(watched(), SIZE);
        way(&mut phone);
        assert_eq!(phone.sent(), [Command::SetStreamFullscreen(false)]);
        assert!(!phone.exists("phone-stream-ground"));
        // The stream is watched on.
        assert!(phone.exists("phone-stream-close"));
    }
    // Another way is none.
    let mut phone = fill(watched(), SIZE);
    phone.swipe((195.0, 500.0), (195.0, 300.0));
    phone.swipe((195.0, 420.0), (300.0, 420.0));
    assert_eq!(phone.sent(), []);
}

#[test]
fn the_button_on_the_stage_fills_the_phone_with_a_fade() {
    let mut phone = Phone::new(watched());
    phone.press("phone-tab-room");
    phone.with_motion();
    phone.sent();
    let stage = phone.bounds("phone-stage");
    phone.window.click("phone-stream-fill");
    assert_eq!(phone.sent(), [Command::SetStreamFullscreen(true)]);
    phone.advance(100);
    // It fades where it is: nothing of it moves.
    let ground = phone.bounds("phone-stream-ground");
    assert_eq!(ground, (0.0, 0.0, 390.0, 844.0));
    let quads = phone.window.tree.painted_quads();
    let black = tokens(&phone).behind_video;
    let on_the_way = quads.iter().find(|quad| {
        matches!(quad.content, QuadContent::Rect { color, .. } if color == black)
            && quad.height == 844.0
    });
    assert_eq!(
        on_the_way.map(|quad| (quad.y, quad.transform.ty)),
        Some((0.0, 0.0))
    );
    phone.advance(150);
    phone.advance(50);
    assert!(!phone.exists("phone-stage"), "it took BASE and no more");
    let page = |phone: &Phone| {
        let quads = phone.window.tree.painted_quads();
        let mut found = quads
            .iter()
            .filter(|quad| (quad.width, quad.height) == (stage.2, stage.3));
        let quad = found.next().expect("the stage is painted");
        (quad.x, quad.y, quad.transform.ty)
    };
    phone.window.click("phone-stream-shrink");
    phone.advance(20);
    assert_eq!(page(&phone), (stage.0, stage.1, 0.0), "it fades as well");
    phone.settle();
    assert_eq!(phone.bounds("phone-stage"), stage);
}

#[test]
fn a_filled_phone_goes_back_to_the_room_with_its_stream() {
    let ends: [fn(&mut ShellState); 3] = [
        // The stream is over.
        |state| {
            room(state).streams.clear();
            state.stream_view = None;
        },
        // Who shares left the room, which is heard of first.
        |state| room(state).members.retain(|person| person.user != IVAN),
        // The user was put out of the room.
        |state| {
            state.me.room = None;
            state.stream_view = None;
        },
    ];
    for (number, end) in ends.into_iter().enumerate() {
        let mut phone = fill(watched(), SIZE);
        at_once(&mut phone, (320, 180));
        phone.change(end);
        assert!(!phone.exists("phone-stream-ground"), "{number}");
        assert!(
            phone.exists("phone-frame") && phone.exists("phone-tabs"),
            "{number}"
        );
        assert_eq!(restless(&mut phone), 0, "{number}");
        // The way back is that of the page: nobody sees a stream to leave.
        phone.sent();
        assert!(phone.back(), "{number}");
        assert!(
            !phone.exists("phone-controls"),
            "{number}: still in the room"
        );
        let left = [Command::CloseStream, Command::SetStreamFullscreen(false)];
        let sent = phone.sent();
        assert!(
            !sent.iter().any(|command| left.contains(command)),
            "{sent:?}"
        );
    }
}

#[test]
fn the_room_is_scrolled_where_it_was_behind_a_filled_stream() {
    let mut state = watched();
    crowd(&mut state, 40);
    let mut phone = Phone::new(state);
    phone.press("phone-tab-room");
    let tree = &mut phone.window.tree;
    tree.scroll(195.0, 500.0, 0.0, -150.0, ScrollPhase::Scroll);
    phone.settle();
    let people = phone.bounds("phone-people");
    let ways: [[Way; 2]; 2] = [
        [
            |phone| phone.press("phone-stream-fill"),
            |phone| assert!(phone.back()),
        ],
        [|phone| turn(phone, WIDE), |phone| turn(phone, SIZE)],
    ];
    for [there, back] in ways {
        there(&mut phone);
        assert!(phone.exists("phone-stream-ground"));
        assert!(!phone.exists("phone-frame") && !phone.exists("phone-people"));
        back(&mut phone);
        assert_eq!(phone.bounds("phone-people"), people);
    }

    // Also where the room is seen on its side for a while, before the core
    // answered or after the stream was shrunk there.
    turn(&mut phone, WIDE);
    assert!(phone.back());
    assert_ne!(phone.bounds("phone-people").0, people.0);
    let tree = &mut phone.window.tree;
    tree.scroll(600.0, 200.0, 0.0, -300.0, ScrollPhase::Scroll);
    phone.settle();
    turn(&mut phone, SIZE);
    assert_eq!(phone.bounds("phone-people"), people);
}

fn turn(phone: &mut Phone, size: (u32, u32)) {
    phone.window.tree.resize(size.0, size.1);
    phone.safe_area(safe_area(size));
}

#[test]
fn a_stream_that_came_after_the_room_was_opened_shrinks_without_a_motion() {
    let moves = |phone: &mut Phone| {
        phone.advance(20);
        let (_, _, width, height) = phone.bounds("phone-stage");
        let quads = phone.window.tree.painted_quads();
        let mut found = quads
            .iter()
            .filter(|quad| (quad.width, quad.height) == (width, height));
        let stage = found.next().expect("the stage is painted");
        !stage.transform.is_identity()
    };
    let comes = || {
        let mut phone = Phone::new(quiet());
        phone.press("phone-tab-room");
        phone.with_motion();
        phone.begin(|state| *state = watched());
        phone
    };
    let mut phone = comes();
    assert!(moves(&mut phone), "it comes in with a motion");
    phone.settle();
    phone.press("phone-stream-fill");
    phone.begin(|state| state.stream_view.as_mut().unwrap().fullscreen = false);
    assert!(!moves(&mut phone));

    let mut phone = comes();
    phone.settle();
    phone.press("phone-tab-chat");
    phone.window.click("phone-tab-room");
    assert!(!moves(&mut phone), "nor behind another tab");
}

#[test]
fn a_lost_party_takes_its_stream_from_the_whole_phone() {
    let mut phone = fill(watched(), SIZE);
    lose(&mut phone);
    assert_eq!(phone.sent(), [Command::SetStreamFullscreen(false)]);
    assert!(!phone.exists("phone-stream-ground"));
    assert!(phone.exists("phone-connection-lost"));
    // It does not come back over the page by itself.
    phone.change(|state| state.reconnecting = None);
    assert!(phone.exists("phone-stage") && !phone.exists("phone-stream-ground"));
    assert_eq!(phone.sent(), []);
}
