//! The ring around the picture of somebody who speaks: it is drawn outside of
//! the picture, and nothing it is in may cut it off.

mod common;

use common::{
    looks::{SIZES, safe_area},
    people::{card, list, open, party_of},
    phone::Phone,
    room::{quiet, room},
};
use lurq::layout::quad::{ClipRect, Quad, RoundedClip};
use parties_ui::{
    model::{RoomActivity, ShellState, UserId},
    theme::Tokens,
};

/// Whom these tests open the sheet of.
const SPEAKER: UserId = UserId(2);

/// The rings painted in the element `id`, `width` wide around a picture of
/// `side`.
fn rings(phone: &mut Phone, id: &str, side: f32, width: f32) -> Vec<Quad> {
    let accent = Tokens::for_light(phone.window.model.light()).accent;
    let outer = side + 2.0 * width;
    // Those that hang over the element count too.
    let (x, y, wide, high) = if phone.exists("sheet") {
        phone.in_sheet(id)
    } else {
        phone.bounds(id)
    };
    let is_there = |quad: &Quad| {
        let middle = (quad.x + outer / 2.0, quad.y + outer / 2.0);
        (x..x + wide).contains(&middle.0) && (y..y + high).contains(&middle.1)
    };
    let mut quads = phone.window.tree.painted_quads();
    quads.retain(|quad| {
        let line = quad.border.and_then(|border| border.top);
        (quad.width, quad.height) == (outer, outer)
            && line.is_some_and(|line| line.color == accent && line.width == width)
            && is_there(quad)
    });
    quads
}

/// Whether `clip` leaves the point `at`.
fn leaves(clip: &ClipRect, at: (f32, f32)) -> bool {
    let is_in = |(x, y, width, height): (f32, f32, f32, f32)| {
        let to_side = (at.0 - x).min(x + width - at.0);
        let to_end = (at.1 - y).min(y + height - at.1);
        to_side >= -0.01 && to_end >= -0.01
    };
    let is_in_corners = |clip: &RoundedClip| {
        let (left, top) = (at.0 - clip.x, at.1 - clip.y);
        let (right, bottom) = (clip.width - left, clip.height - top);
        let radius = clip.radius;
        let corners = [
            (radius.top_left, left, top),
            (radius.top_right, right, top),
            (radius.bottom_left, left, bottom),
            (radius.bottom_right, right, bottom),
        ];
        is_in((clip.x, clip.y, clip.width, clip.height))
            && corners.into_iter().all(|(radius, across, down)| {
                across >= radius
                    || down >= radius
                    || (radius - across).hypot(radius - down) <= radius + 0.01
            })
    };
    !clip.active
        || is_in((clip.x, clip.y, clip.width, clip.height))
            && clip.rounded.iter().flatten().all(is_in_corners)
}

/// Looks at the one ring in `id`: all the way round, it is in every clip.
fn is_whole(phone: &mut Phone, id: &str, (side, width): (f32, f32), what: &str) {
    let rings = rings(phone, id, side, width);
    assert_eq!(rings.len(), 1, "{what}: the ring in {id}");
    let ring = &rings[0];
    let radius = ring.width / 2.0;
    let middle = (ring.x + radius, ring.y + radius);
    for step in 0..64_u8 {
        let (sine, cosine) = (f32::from(step) * core::f32::consts::TAU / 64.0).sin_cos();
        let at = (middle.0 + cosine * radius, middle.1 + sine * radius);
        let clip = &ring.clip;
        assert!(
            leaves(clip, at),
            "{what}: the ring at {}, {} is cut at {at:?} by {}, {}, {} x {}",
            ring.x,
            ring.y,
            clip.x,
            clip.y,
            clip.width,
            clip.height
        );
    }
}

fn speaks(state: &mut ShellState) {
    let mut people = state
        .members
        .groups
        .iter_mut()
        .flat_map(|group| &mut group.members);
    let speaker = people.find(|member| member.user == SPEAKER);
    speaker.expect("they are in the list").speaking = true;
}

#[test]
fn the_ring_of_a_member_is_whole_in_their_sheet_and_moves_nothing() {
    for size in SIZES {
        let mut phone = open(party_of(list(1..=20, [])), size);
        phone.change(|state| state.profile_card = Some(card(SPEAKER.0)));
        let places = |phone: &mut Phone| {
            ["name", "status", "volume", "mute"]
                .map(|part| phone.in_sheet(&format!("phone-member-{part}")))
        };
        let before = places(&mut phone);
        phone.change(speaks);
        is_whole(
            &mut phone,
            "phone-member",
            (72.0, 3.0),
            &format!("{size:?}"),
        );
        assert_eq!(places(&mut phone), before, "{size:?}");
    }
}

#[test]
fn the_ring_is_whole_in_the_list_of_the_members() {
    for size in SIZES {
        let mut state = party_of(list(1..=20, []));
        speaks(&mut state);
        let mut phone = open(state, size);
        let row = format!("phone-member-{}", SPEAKER.0);
        is_whole(&mut phone, &row, (40.0, 2.0), &format!("{size:?}"));
    }
}

fn is_in_view(phone: &mut Phone, row: &str) -> bool {
    let (page, row) = (phone.bounds("phone-content"), phone.bounds(row));
    row.1 >= page.1 && row.1 + row.3 <= page.1 + page.3
}

/// The people of the room on the page of the party, and under it the strip
/// with the picture of the user.
#[test]
fn the_ring_is_whole_in_a_room_of_the_party_and_in_the_strip() {
    for size in SIZES {
        let what = format!("{size:?}");
        let mut state = quiet();
        let mut people = Vec::new();
        for person in &mut room(&mut state).members {
            person.activity = RoomActivity::Speaking;
            people.push(person.user);
        }
        let mut phone = Phone::sized(state, size, safe_area(size));
        phone.press("phone-tab-parties");
        phone.press("phone-party-1");
        let mut seen = 0;
        for person in people {
            let row = format!("phone-person-{}", person.0);
            // The page scrolls: a row at its lower edge may be cut.
            if !phone.exists(&row) || !is_in_view(&mut phone, &row) {
                continue;
            }
            is_whole(&mut phone, &row, (28.0, 2.0), &what);
            seen += 1;
        }
        assert!(seen > 0, "{what}");
        // Beside the tabs the strip has no room for the picture.
        if size.0 < size.1 {
            is_whole(&mut phone, "phone-voice-strip", (36.0, 2.0), &what);
        }
    }
}
