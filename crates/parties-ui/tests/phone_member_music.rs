//! The music of a member in their sheet: how loud it is for the user, for as
//! long as they hear it.

mod common;

use common::{
    looks::{SIZES, cut, has_icon, ink, is_surface, look, texts},
    people::{card, list, open, party_of},
    phone::{Phone, SIZE},
    room::{room, share_music},
    voice::painted,
};
use lurq::app::events::TouchPhase;
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures::{self, Pictures},
    model::{ShellState, StreamSource, UserId},
    theme::{Tokens, tokens::RADIUS_CONTROL},
};

/// Whose sheet is open, and who shares the music.
const OWNER: UserId = UserId(2);
const ROW: &str = "phone-member-music";
const VOLUME: &str = "phone-member-music-volume";
const VALUE: &str = "phone-member-music-volume-value";
const MUTE: &str = "phone-member-music-mute";
/// What is over it in the sheet.
const OVER: [&str; 3] = [
    "phone-member-name",
    "phone-member-volume",
    "phone-member-mute",
];
const ACTS: &str = "phone-member-acts";

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

/// The user is in a room with nobody sharing.
fn in_a_room() -> ShellState {
    let me = fixtures::glass_shell(&Pictures::none()).me;
    let mut state = party_of(list(1..=20, []));
    state.me = me;
    for room in &mut state.voice_rooms {
        room.streams.clear();
    }
    state
}

/// The sheet of the member, who shares music into the room of the user.
fn at_size(size: (u32, u32)) -> Phone {
    let mut state = in_a_room();
    share_music(&mut state, OWNER);
    let mut phone = open(state, size);
    phone.change(|state| state.profile_card = Some(card(OWNER.0)));
    phone.sent();
    phone
}

fn sheet() -> Phone {
    let mut phone = at_size(SIZE);
    assert!(phone.exists(ROW));
    phone
}

fn volume(phone: &Phone) -> i32 {
    phone.window.model.music_heard(OWNER).volume
}

fn ends(state: &mut ShellState) {
    room(state)
        .streams
        .retain(|stream| stream.source != StreamSource::Music);
}

/// The finger of these tests at `share` of the slider's place, `at`.
fn finger(phone: &mut Phone, phase: TouchPhase, at: (f32, f32, f32, f32), share: f32) {
    let (x, y) = (at.0 + at.2 * share, at.1 + at.3 / 2.0);
    phone.window.tree.finger(1, phase, x, y, None);
    phone.window.pass();
}

fn slide(phone: &mut Phone, from: f32, to: f32) {
    let (x, y, width, height) = phone.in_sheet(VOLUME);
    let at = |share: f32| (x + width * share, y + height / 2.0);
    phone.swipe(at(from), at(to));
}

#[test]
fn the_row_is_there_while_the_user_hears_the_music() {
    let mut phone = sheet();
    assert_eq!(texts(&phone, ROW), ["Music volume", "100%"]);
    // Between the user's own mute and what a moderator may do.
    let (_, y, width, _) = phone.in_sheet(ROW);
    let mute = phone.in_sheet("phone-member-mute");
    assert_eq!((y, width), (mute.1 + mute.3 + 16.0, mute.2));
    let row = phone.in_sheet(ROW);
    assert_eq!(phone.in_sheet(ACTS).1, row.1 + row.3 + 16.0);

    let music = |state: &mut ShellState| share_music(state, OWNER);
    type Change = fn(&mut ShellState);
    let nobody_hears: [(&str, Change); 3] = [
        ("another member shares", |state| {
            ends(state);
            share_music(state, UserId(3));
        }),
        ("into another room", |state| {
            let music = room(state).streams.pop().expect("the music");
            state.voice_rooms[1].streams.push(music);
        }),
        ("the user is in no room", |state| state.me.room = None),
    ];
    for (what, change) in nobody_hears {
        let mut state = in_a_room();
        music(&mut state);
        change(&mut state);
        let mut phone = open(state, SIZE);
        phone.change(|state| state.profile_card = Some(card(OWNER.0)));
        assert!(phone.exists("phone-member"), "{what}");
        assert!(!phone.exists(ROW), "{what}");
    }
}

#[test]
fn it_is_as_the_design_has_it() {
    let mut phone = sheet();
    let tokens = tokens(&phone);
    let (x, y, width, height) = phone.in_sheet(ROW);
    // The words are those over the slider of the voice.
    assert_eq!(height, phone.in_sheet("phone-member-volume").3 + 22.0);
    let (track, mute) = (phone.in_sheet(VOLUME), phone.in_sheet(MUTE));
    assert_eq!((track.0, track.1, track.3), (x, y + 22.0, 44.0));
    assert_eq!(mute, (x + width - 44.0, y + 22.0, 44.0, 44.0));
    assert_eq!(track.2, width - 44.0 - 16.0);
    assert_eq!(ink(&mut phone, VALUE), [tokens.text_muted]);
    assert!(is_surface(&mut phone, MUTE, tokens.control, RADIUS_CONTROL));
    assert!(has_icon(&mut phone, MUTE, Icon::Speaker, tokens.text));
}

#[test]
fn each_step_of_a_finger_is_heard_at_once_and_the_sheet_stays() {
    let mut phone = sheet();
    let before = phone.in_sheet("sheet");
    let at = phone.in_sheet(VOLUME);
    finger(&mut phone, TouchPhase::Start, at, 0.5);
    let mut heard = Vec::new();
    for step in 0..=20_u8 {
        finger(
            &mut phone,
            TouchPhase::Move,
            at,
            0.5 + f32::from(step) / 100.0,
        );
        heard.push(volume(&phone));
        let said = format!("{}%", volume(&phone));
        assert_eq!(phone.window.text(VALUE), said);
        assert_eq!(phone.in_sheet("sheet"), before);
    }
    finger(&mut phone, TouchPhase::End, at, 0.7);
    phone.settle();
    let mut steps = heard.clone();
    steps.dedup();
    assert!(steps.len() > 15, "{heard:?}");
    assert!((135..=150).contains(&volume(&phone)), "{heard:?}");
    // The core hears of each of them, and of nothing else.
    let sent = phone.sent();
    let told: Vec<i32> = sent
        .iter()
        .map(|command| match command {
            Command::SetMusicVolume(OWNER, volume) => *volume,
            other => panic!("{other:?}"),
        })
        .collect();
    steps.retain(|volume| *volume != 100);
    assert_eq!(told, steps);
    // How loud they speak is another thing.
    assert_eq!(phone.window.model.card_volume_signal().get(), 100);
}

#[test]
fn the_music_is_muted_and_keeps_its_volume() {
    let mut phone = sheet();
    slide(&mut phone, 0.5, 0.25);
    let quiet = volume(&phone);
    assert!((30..=60).contains(&quiet), "{quiet}");
    phone.sent();
    phone.tap_in_sheet(MUTE);
    assert_eq!(phone.sent(), [Command::SetMusicMuted(OWNER, true)]);
    let tokens = tokens(&phone);
    let danger = tokens.control_danger;
    assert!(is_surface(&mut phone, MUTE, danger, RADIUS_CONTROL));
    assert!(has_icon(
        &mut phone,
        MUTE,
        Icon::SpeakerOff,
        tokens.danger_icon
    ));
    assert_eq!(ink(&mut phone, VALUE), [tokens.text_faint]);
    assert_eq!(phone.window.text(VALUE), format!("{quiet}%"));
    slide(&mut phone, 0.25, 0.9);
    assert_eq!((volume(&phone), phone.sent()), (quiet, Vec::new()));
    phone.tap_in_sheet(MUTE);
    assert_eq!(phone.sent(), [Command::SetMusicMuted(OWNER, false)]);
    slide(&mut phone, 0.25, 0.75);
    assert!(volume(&phone) > quiet);
}

#[test]
fn who_is_muted_for_the_user_still_has_their_music() {
    let mut phone = sheet();
    phone.change(|state| state.profile_card.as_mut().unwrap().muted_for_me = true);
    let text = tokens(&phone).text;
    assert!(has_icon(&mut phone, MUTE, Icon::Speaker, text));
    slide(&mut phone, 0.5, 0.75);
    assert!(volume(&phone) > 130);
    assert_eq!(phone.window.model.card_volume_signal().get(), 100);
}

/// How high the sheet stands in the window.
fn height_of(phone: &mut Phone) -> f32 {
    SIZE.1 as f32 - phone.in_sheet("sheet").1
}

/// Where these are in the sheet, from its upper edge.
fn places(phone: &mut Phone) -> Vec<f32> {
    let top = phone.in_sheet("sheet").1;
    OVER.map(|id| phone.in_sheet(id).1 - top).to_vec()
}

#[test]
fn the_music_begins_and_ends_while_the_sheet_is_up() {
    let mut phone = open(in_a_room(), SIZE);
    phone.change(|state| state.profile_card = Some(card(OWNER.0)));
    phone.with_motion();
    let (before, height) = (places(&mut phone), height_of(&mut phone));
    assert!(!phone.exists(ROW));
    phone.begin(|state| share_music(state, OWNER));
    assert!(phone.exists(ROW));
    for _ in 0..12 {
        assert_eq!(places(&mut phone), before);
        phone.advance(30);
    }
    phone.settle();
    assert_eq!(height_of(&mut phone), height + 66.0 + 16.0);

    phone.begin(ends);
    // Out of the way of what was under it, it fades where it was.
    assert!(!phone.exists(ROW));
    assert!(painted(&phone, "Music volume").is_some());
    for _ in 0..12 {
        assert_eq!(places(&mut phone), before);
        phone.advance(30);
    }
    phone.settle();
    assert!(painted(&phone, "Music volume").is_none());
    assert_eq!(height_of(&mut phone), height);
    assert_eq!(places(&mut phone), before);
}

/// The toolkit lets a finger go on with the slider it landed on.
#[test]
fn a_finger_on_music_that_ended_sets_nothing_any_more() {
    for begins_again in [false, true] {
        let mut phone = sheet();
        phone.with_motion();
        let at = phone.in_sheet(VOLUME);
        finger(&mut phone, TouchPhase::Start, at, 0.5);
        finger(&mut phone, TouchPhase::Move, at, 0.6);
        let louder = volume(&phone);
        assert!(louder > 110, "{louder}");
        phone.sent();
        phone.begin(ends);
        if begins_again {
            phone.advance(40);
            phone.begin(|state| share_music(state, OWNER));
        }
        let kept = volume(&phone);
        for step in 0..30_u8 {
            let share = if step % 2 == 0 { 0.9 } else { 0.8 };
            finger(&mut phone, TouchPhase::Move, at, share);
            phone.advance(20);
        }
        finger(&mut phone, TouchPhase::End, at, 0.9);
        phone.settle();
        assert_eq!(phone.sent(), [], "{begins_again}");
        assert_eq!(volume(&phone), kept);
        assert_eq!(phone.exists(ROW), begins_again);
        if begins_again {
            assert_eq!(phone.window.text(VALUE), format!("{kept}%"));
            // The next finger is on the new one.
            slide(&mut phone, 0.5, 0.25);
            assert!(volume(&phone) < kept - 30);
        }
    }
}

/// The one that goes with the sheet, too.
#[test]
fn a_finger_on_the_music_of_a_sheet_that_leaves_sets_nothing() {
    let mut phone = sheet();
    phone.with_motion();
    let at = phone.in_sheet(VOLUME);
    finger(&mut phone, TouchPhase::Start, at, 0.5);
    finger(&mut phone, TouchPhase::Move, at, 0.6);
    let louder = volume(&phone);
    phone.sent();
    phone.begin(|state| state.profile_card = None);
    for share in [0.7, 0.8, 0.9] {
        finger(&mut phone, TouchPhase::Move, at, share);
        phone.advance(20);
    }
    finger(&mut phone, TouchPhase::End, at, 0.9);
    phone.settle();
    assert_eq!((volume(&phone), phone.sent()), (louder, Vec::new()));
}

#[test]
fn keys_go_from_the_top_down_and_set_it() {
    let mut phone = sheet();
    while phone.window.focused().as_deref() != Some("phone-member-mute") {
        phone.window.key("Tab");
    }
    let mut order = Vec::new();
    for _ in 0..3 {
        phone.window.key("Tab");
        order.extend(phone.window.focused());
        if order.len() == 1 {
            phone.window.key("ArrowRight");
            assert_eq!(phone.sent(), [Command::SetMusicVolume(OWNER, 101)]);
        }
    }
    assert_eq!(order, [VOLUME, MUTE, "phone-member-server-mute"]);
}

#[test]
fn it_fits_every_window_and_scrolls_where_that_is_low() {
    for size in SIZES {
        let mut phone = at_size(size);
        look(&mut phone, "a member with music", false);
        assert_eq!(cut(&phone), [] as [String; 0], "{size:?}");
        phone.wider_texts();
        look(&mut phone, "a member with music and wide texts", false);
        let sheet = phone.in_sheet("sheet");
        assert!(sheet.1 >= 0.0, "{size:?}");
        let mute = phone.in_sheet(MUTE);
        assert!(mute.0 + mute.2 <= sheet.0 + sheet.2, "{size:?}");
        if size.0 < size.1 {
            continue;
        }
        // The last row is under the edge, until a finger brings it.
        let ends = |phone: &mut Phone| {
            let row = phone.in_sheet("phone-member-kick");
            row.1 + row.3
        };
        assert!(ends(&mut phone) > size.1 as f32, "{size:?}");
        let on_sheet = (sheet.0 + sheet.2 / 2.0, (sheet.1 + size.1 as f32) / 2.0);
        phone.scroll(on_sheet, 600.0);
        assert!(ends(&mut phone) <= size.1 as f32, "{size:?}");
    }
}

/// lurq keeps the names only for the tools of a test build.
#[cfg(feature = "mcp")]
#[test]
fn it_is_said_to_who_does_not_see_it() {
    let mut phone = sheet();
    let said = |phone: &mut Phone, id: &str, what: &str| {
        let element = phone.window.tree.get_element_by_id_mut(id).expect(id);
        element.description(what).unwrap_or_default().to_owned()
    };
    assert_eq!(said(&mut phone, VOLUME, "a11y_name"), "Volume of the music");
    assert_eq!(said(&mut phone, MUTE, "a11y_role"), "switch");
    assert_eq!(said(&mut phone, MUTE, "a11y_name"), "Mute the music");
    assert_eq!(said(&mut phone, MUTE, "a11y_checked"), "false");
    phone.tap_in_sheet(MUTE);
    assert_eq!(said(&mut phone, MUTE, "a11y_checked"), "true");
}
