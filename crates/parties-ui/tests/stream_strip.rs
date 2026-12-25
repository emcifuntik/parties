//! Headless tests of the strip under a stream that is watched: which tiles
//! it has and where, what they say, and how one switches between streams.
//! The keyboard and what moves are in `stream_strip_moves.rs`.

mod common;

use common::{Harness, close, strip::*};
use lurq::{app::events::MouseButton, node::CursorIcon};
use parties_ui::{
    fixtures::{self, Pictures},
    model::{RoomActivity, StreamSource, UserId},
};

// --- What stands in the strip ---

#[test]
fn with_two_streams_each_has_a_tile_and_the_people_share_what_they_leave() {
    let mut shell = Harness::with(strip(3, 1));
    assert_eq!(shell.bounds("stream-strip").0, X);
    assert_eq!(tiles(&mut shell), [FIRST, SECOND, CAMERA, "strip-person-1"]);
    let top = shell.bounds("stream-strip").1;
    for (index, id) in [FIRST, SECOND, CAMERA].iter().enumerate() {
        let at = X + index as f32 * STEP;
        assert_eq!(shell.bounds(id), (at, top, STREAM, 116.0), "{id}");
    }
    // At 1440 three streams and a person fit to the pixel.
    let person = shell.bounds("strip-person-1");
    assert_eq!((person.0, person.2), (X + 3.0 * STEP, 178.0));
    assert!(!shell.exists("strip-back") && !shell.exists("strip-more"));
    // The stream above lost nothing to it.
    let stream = shell.bounds("stream-view");
    assert!(close(stream.1 + stream.3 + GAP, top));

    // Two streams and nobody else: they keep their size, at the left.
    change(&mut shell, |state| {
        let room = &mut state.voice_rooms[0];
        room.streams.truncate(2);
        room.members
            .retain(|member| [2, 4].contains(&member.user.0));
    });
    assert_eq!(tiles(&mut shell), [FIRST, SECOND]);
    assert_eq!(shell.bounds(SECOND).0, X + STEP);
    assert_eq!(shell.bounds(SECOND).2, STREAM);
}

/// With one stream there is nothing to switch to: the people alone, and
/// not its owner, whatever music is there beside it.
#[test]
fn with_one_stream_the_strip_has_the_people_without_its_owner() {
    let mut shell = Harness::with(strip(1, 4));
    let people = ["1", "4", "3", "5"].map(|user| format!("strip-person-{user}"));
    assert_eq!(tiles(&mut shell), people);
    assert!(!shell.exists("strip-streams"));
    shares_music(&mut shell, 3);
    assert_eq!(tiles(&mut shell), people);
}

#[test]
fn a_member_with_a_screen_and_a_camera_has_two_tiles_side_by_side() {
    let mut shell = Harness::with(fixtures::glass_stream_camera(&Pictures::none()));
    let seen = tiles(&mut shell);
    assert_eq!(
        seen[..2],
        ["strip-stream-4-screen", "strip-stream-4-camera"]
    );
    assert!(!seen.contains(&"strip-person-4".to_owned()));
    assert!(!shell.exists("strip-stream-4-screen-watch"));
}

fn shares_music(shell: &mut Harness, user: u64) {
    change(shell, |state| {
        let streams = &mut state.voice_rooms[0].streams;
        let mut music = streams[0].clone();
        (music.owner, music.source) = (UserId(user), StreamSource::Music);
        streams.push(music);
    });
}

/// The texts of the element `id`, joined.
fn said(shell: &Harness, id: &str) -> String {
    let nodes = common::audit::nodes(&shell.tree);
    let texts = (0..nodes.len())
        .filter(|&index| nodes[index].is_text() && common::audit::is_in(&nodes, index, id));
    let texts: Vec<String> = texts
        .filter_map(|index| nodes[index].text.clone())
        .collect();
    texts.join("|")
}

#[test]
fn who_shares_only_music_is_a_person_with_a_sign() {
    let mut shell = Harness::with(strip(2, 2));
    does(&mut shell, 3, RoomActivity::Listening);
    assert!(said(&shell, "strip-person-3").contains("Listening"));
    shares_music(&mut shell, 3);
    assert_eq!(
        tiles(&mut shell),
        [FIRST, SECOND, "strip-person-1", "strip-person-3"]
    );
    let sign = "strip-person-3-music";
    assert_eq!(shell.bounds(sign).2, 14.0);
    assert!(said(&shell, "strip-person-3").contains("Sharing music"));
    // What they do wins over it on the line, and the sign stays.
    for (activity, line) in [
        (RoomActivity::Speaking, "Speaking"),
        (RoomActivity::Muted, "Muted"),
        (RoomActivity::Deafened, "Deafened"),
    ] {
        does(&mut shell, 3, activity);
        let said = said(&shell, "strip-person-3");
        assert!(said.contains(line) && !said.contains("music"), "{said}");
        assert!(shell.exists(sign), "{line}");
    }
    // A name that is too long gives way to the sign.
    change(&mut shell, |state| {
        let members = &mut state.voice_rooms[0].members;
        members.last_mut().expect("a member").name = "Maximiliane Hohenstein".repeat(3);
    });
    let (tile, sign) = (shell.bounds("strip-person-3"), shell.bounds(sign));
    assert!(
        sign.0 + sign.2 <= tile.0 + tile.2 - 16.0,
        "{sign:?} in {tile:?}"
    );
    assert_eq!(sign.2, 14.0);
    // A press on them is a press on a person.
    shell.click("strip-person-3");
    assert_eq!(on_show(&shell), Some((UserId(2), StreamSource::Screen)));
}

// --- What a tile says ---

#[test]
fn the_tile_on_show_says_so_and_the_others_offer_to_be_watched() {
    let mut shell = Harness::with(strip(3, 1));
    assert_eq!(said(&shell, &format!("{FIRST}-watching")), "Watching");
    assert!(shell.exists(&format!("{FIRST}-scrim")));
    assert!(!shell.exists(&format!("{SECOND}-scrim")));
    assert!(!shell.exists(&format!("{SECOND}-watch")));

    let over = |shell: &mut Harness, id: &str| {
        let (x, y, width, height) = shell.bounds(id);
        shell.tree.mouse_move(x + width / 2.0, y + height / 2.0);
        shell.pass();
    };
    over(&mut shell, SECOND);
    assert_eq!(said(&shell, &format!("{SECOND}-watch")), "Watch");
    assert!(shell.exists(&format!("{SECOND}-scrim")));
    assert_eq!(shell.tree.cursor(), CursorIcon::Pointer);
    // In the middle of the tile, 28 high.
    let (tile, watch) = (
        shell.bounds(SECOND),
        shell.bounds(&format!("{SECOND}-watch")),
    );
    assert_eq!(watch.3, 28.0);
    assert!(close(watch.0 + watch.2 / 2.0, tile.0 + tile.2 / 2.0));
    assert!(close(watch.1 + watch.3 / 2.0, tile.1 + tile.3 / 2.0));

    // The one on show has no hover, and the usual pointer.
    over(&mut shell, FIRST);
    assert_eq!(shell.tree.cursor(), CursorIcon::Default);
    assert!(!shell.exists(&format!("{FIRST}-watch")));
    assert!(!shell.exists(&format!("{SECOND}-watch")));
}

#[test]
fn chips_and_plate_say_what_the_stream_is_and_who_shares_it() {
    let mut shell = Harness::with(strip(3, 1));
    assert!(said(&shell, SECOND).starts_with("Live"));
    assert!(said(&shell, CAMERA).starts_with("Camera"));
    let (tile, plate) = (
        shell.bounds(CAMERA),
        shell.bounds(&format!("{CAMERA}-plate")),
    );
    assert_eq!((plate.0, plate.1), (tile.0 + 8.0, tile.1 + 82.0));
    assert_eq!(plate.3, 26.0);
    // As wide as what it says, and never wider than the tile lets it.
    assert!(plate.2 < 190.0, "{}", plate.2);
    change(&mut shell, |state| {
        for member in &mut state.voice_rooms[0].members {
            member.name = "Maximiliane Hohenstein".repeat(3);
        }
    });
    let plate = shell.bounds(&format!("{CAMERA}-plate"));
    assert!(close(plate.2, 190.0), "{}", plate.2);
}

/// The signs of what the owner does stand after the name, and stay whole
/// however long the name is. Speech never touches the edge.
#[test]
fn the_plate_has_a_sign_for_what_the_owner_does() {
    let mut shell = Harness::with(strip(2, 1));
    change(&mut shell, |state| {
        state.voice_rooms[0].members[2].name = "Maximiliane Hohenstein".repeat(3);
    });
    let signs = ["speaking", "muted", "deafened"];
    for (activity, sign) in [
        (RoomActivity::Listening, None),
        (RoomActivity::Speaking, Some("speaking")),
        (RoomActivity::Muted, Some("muted")),
        (RoomActivity::Deafened, Some("deafened")),
    ] {
        does(&mut shell, 4, activity);
        let plate = shell.bounds(&format!("{SECOND}-plate"));
        for other in signs {
            let id = format!("{SECOND}-{other}");
            assert_eq!(shell.exists(&id), Some(other) == sign, "{id}");
        }
        let Some(sign) = sign else { continue };
        let bounds = shell.bounds(&format!("{SECOND}-{sign}"));
        assert_eq!(bounds.2, 14.0);
        assert!(
            close(bounds.0 + bounds.2 + 8.0, plate.0 + plate.2),
            "{sign}"
        );
    }
}

/// Another picture that moved would cost and distract: the tiles show the
/// stills, of the stream above too. One that has none is empty.
#[test]
fn every_tile_shows_a_still_and_none_a_live_picture() {
    let shell = Harness::with(strip(3, 1));
    let ids: Vec<String> = common::audit::nodes(&shell.tree)
        .into_iter()
        .filter_map(|node| node.id)
        .collect();
    let stills: Vec<&String> = ids
        .iter()
        .filter(|id| id.starts_with("strip-still-"))
        .collect();
    assert_eq!(stills, ["strip-still-2-screen", "strip-still-4-screen"]);
}

// --- Switching ---

#[test]
fn a_press_puts_a_stream_on_show_and_moves_nothing() {
    let mut shell = Harness::with(strip(4, 1));
    let before = tiles(&mut shell);
    let places: Vec<_> = before.iter().map(|id| shell.bounds(id)).collect();
    shell.click(SECOND);
    assert_eq!(on_show(&shell), Some((UserId(4), StreamSource::Screen)));
    assert_eq!(tiles(&mut shell), before);
    let after: Vec<_> = before.iter().map(|id| shell.bounds(id)).collect();
    assert_eq!(after, places);
    assert!(shell.exists(&format!("{SECOND}-watching")));
    assert!(!shell.exists(&format!("{FIRST}-watching")));
    // A press on the one on show, and on a person, does nothing.
    let state = shell.model.snapshot();
    shell.click(SECOND);
    assert_eq!(shell.model.snapshot(), state);
    shell.click(CAMERA);
    assert_eq!(on_show(&shell), Some((UserId(3), StreamSource::Camera)));
}

#[test]
fn ones_own_stream_is_there_like_the_others() {
    let mut shell = Harness::with(strip(2, 2));
    change(&mut shell, |state| {
        let mut own = state.voice_rooms[0].streams[0].clone();
        (own.owner, own.source) = (UserId(1), StreamSource::Camera);
        state.voice_rooms[0].streams.insert(0, own);
    });
    let own = "strip-stream-1-camera";
    assert_eq!(tiles(&mut shell)[..3], [own, FIRST, SECOND]);
    assert!(said(&shell, own).ends_with("you"));
    shell.click(own);
    assert_eq!(on_show(&shell), Some((UserId(1), StreamSource::Camera)));
}

#[test]
fn a_stream_in_its_own_window_says_so_and_another_takes_its_window() {
    let mut state = strip(2, 1);
    state.stream_view.as_mut().expect("watched").popped_out = true;
    let mut shell = Harness::with(state);
    assert!(shell.exists("stream-popped-out"));
    let own = |id: &str| format!("{id}-own-window");
    assert_eq!(said(&shell, &own(FIRST)), "In its own window");
    assert!(!shell.exists(&format!("{FIRST}-watching")));
    shell.click(SECOND);
    let view = shell.model.snapshot().stream_view.expect("watched");
    assert_eq!((view.owner, view.popped_out), (UserId(4), true));
    assert!(shell.exists(&own(SECOND)) && !shell.exists(&own(FIRST)));
}

#[test]
fn the_right_button_opens_the_card_of_who_shares() {
    let mut shell = Harness::with(strip(2, 1));
    for (id, user) in [(FIRST, 2), (SECOND, 4), ("strip-person-1", 1)] {
        shell.right_click(id);
        let card = shell.model.snapshot().profile_card.map(|card| card.user);
        assert_eq!(card, Some(UserId(user)), "{id}");
        shell.key("Escape");
    }
    assert_eq!(on_show(&shell), Some((UserId(2), StreamSource::Screen)));
}

#[test]
fn the_middle_button_does_nothing_on_a_tile() {
    let mut shell = Harness::with(strip(2, 1));
    shell.press(SECOND, 0.5, MouseButton::Middle);
    assert_eq!(on_show(&shell), Some((UserId(2), StreamSource::Screen)));
}

#[cfg(feature = "mcp")]
#[test]
fn a_screen_reader_is_told_what_each_tile_is() {
    let mut state = strip(3, 1);
    let mut own = state.voice_rooms[0].streams[0].clone();
    own.owner = UserId(1);
    state.voice_rooms[0].streams.push(own);
    let mut shell = Harness::with(state);
    let members = shell.model.snapshot().voice_rooms[0].members.clone();
    let mut told = |id: &str, what: &str| {
        let element = shell.tree.get_element_by_id_mut(id).expect("the tile");
        element.description(what)
    };
    let name = |user: u64| {
        let member = members.iter().find(|member| member.user.0 == user);
        member.expect("in the room").name.clone()
    };
    let screen = format!("Screen of {}", name(2));
    let camera = format!("Camera of {}", name(3));
    assert_eq!(told(FIRST, "a11y_name"), Some(screen));
    assert_eq!(told(CAMERA, "a11y_name"), Some(camera));
    let own = "strip-stream-1-screen";
    assert_eq!(told(own, "a11y_name").as_deref(), Some("Your screen"));
    assert_eq!(told(FIRST, "a11y_role").as_deref(), Some("tab"));
    assert_eq!(told(FIRST, "a11y_selected").as_deref(), Some("true"));
    assert_eq!(told(SECOND, "a11y_selected").as_deref(), Some("false"));
}
