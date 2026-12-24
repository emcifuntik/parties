//! The sheet of a member: what is said of them, how loud they are, and what
//! the user may do to them.

mod common;

use common::{
    looks::{SIZES, cut, has_icon, ids, ink, is_surface, look, painted_in, restless, texts},
    people::{card, list, open, party_of},
    phone::{Phone, SIZE},
    room::lose,
};
use lurq::app::events::TouchPhase;
use parties_ui::{
    Command,
    commands::AdminCommand,
    components::icon::Icon,
    model::{
        Confirm, ConfirmAction, MemberActions, ProfileCard, Prompt, RoleId, ShellState, UserId,
        View,
    },
    theme::{
        Tokens,
        tokens::{RADIUS_BLOCK, RADIUS_CONTROL},
    },
};

const SHEET: &str = "phone-member";
const VOLUME: &str = "phone-member-volume";
const MUTE: &str = "phone-member-mute";
const SERVER_MUTE: &str = "phone-member-server-mute";
const KICK: &str = "phone-member-kick";
const ACTS: &str = "phone-member-acts";
/// What can be pressed in it, from the top down.
const PARTS: [&str; 5] = [VOLUME, MUTE, ACTS, SERVER_MUTE, KICK];

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

/// The page of the members with the sheet of member 2 over it.
fn at_size(change: impl FnOnce(&mut ProfileCard), size: (u32, u32)) -> Phone {
    let mut phone = open(party_of(list(1..=20, [])), size);
    let mut shown = card(2);
    change(&mut shown);
    phone.change(|state| state.profile_card = Some(shown));
    assert!(phone.exists(SHEET));
    phone.sent();
    phone
}

fn sheet(change: impl FnOnce(&mut ProfileCard)) -> Phone {
    at_size(change, SIZE)
}

fn parts(phone: &mut Phone) -> Vec<&'static str> {
    PARTS.into_iter().filter(|id| phone.exists(id)).collect()
}

fn edit(phone: &mut Phone, change: impl FnOnce(&mut ProfileCard)) {
    phone.change(|state| change(state.profile_card.as_mut().expect("the card")));
}

/// A finger on the slider from `from` to `to`, each a share of its width.
fn slide(phone: &mut Phone, from: f32, to: f32) {
    let (x, y, width, height) = phone.in_sheet(VOLUME);
    let at = |share: f32| (x + width * share, y + height / 2.0);
    phone.swipe(at(from), at(to));
}

#[test]
fn each_row_stands_under_its_condition() {
    let none = MemberActions {
        mute: false,
        kick: false,
        ..MemberActions::ALL
    };
    let mut phone = sheet(|_| {});
    assert_eq!(parts(&mut phone), PARTS);
    let words = texts(&phone, SHEET);
    for text in [
        "Volume for you",
        "100%",
        "Mute for me",
        "Server mute",
        "Kick",
    ] {
        assert!(words.iter().any(|here| here == text), "{text} in {words:?}");
    }
    assert!(!phone.exists("phone-member-key"), "the party told no key");
    // Nothing of what is left out.
    for text in ["Ban", "Message", "Roles", "Nickname"] {
        assert!(!words.iter().any(|here| here == text), "{text}");
    }
    let can = |mute, kick| MemberActions { mute, kick, ..none };
    for (actions, expected) in [
        (can(true, false), &[VOLUME, MUTE, ACTS, SERVER_MUTE][..]),
        (can(false, true), &[VOLUME, MUTE, ACTS, KICK]),
        // There is no empty group.
        (can(false, false), &[VOLUME, MUTE]),
    ] {
        edit(&mut phone, |card| card.actions = actions);
        assert_eq!(parts(&mut phone), expected);
    }
    // Oneself is neither turned down nor muted.
    edit(&mut phone, |card| card.is_self = true);
    assert_eq!(parts(&mut phone), [] as [&str; 0]);
    assert!(phone.exists("phone-member-name"));
    let key = "a1b2 c3d4 e5f6 a7b8 c9d0 e1f2 a3b4 c5d6";
    edit(&mut phone, |card| key.clone_into(&mut card.fingerprint));
    assert_eq!(phone.window.text("phone-member-key"), key);
}

#[test]
fn the_head_says_who_they_are_and_rings_their_voice() {
    let mut phone = sheet(|_| {});
    let tokens = tokens(&phone);
    let role = |phone: &Phone| {
        let roles = &phone.window.model.party_admin().roles;
        roles.get(RoleId(2)).expect("a role").name.clone()
    };
    let role = role(&phone);
    assert_eq!(phone.window.text("phone-member-name"), "Member 2");
    let status = phone.window.text("phone-member-status");
    assert_eq!(status, format!("{role}, Online, in General"));
    assert_eq!(
        ink(&mut phone, "phone-member-status"),
        [tokens.text_secondary]
    );
    edit(&mut phone, |card| card.role = None);
    let status = phone.window.text("phone-member-status");
    assert_eq!(status, "Online, in General");

    let ring = |phone: &mut Phone| {
        let quads = painted_in(phone, "sheet").into_iter();
        let around = quads.filter(|quad| (quad.width, quad.height) == (78.0, 78.0));
        around.filter_map(|quad| quad.border?.top).next()
    };
    assert!(ring(&mut phone).is_none());
    phone.change(|state| state.members.groups[0].members[1].speaking = true);
    let line = ring(&mut phone).expect("the ring of a voice");
    assert_eq!((line.width, line.color), (3.0, tokens.accent));
}

#[test]
fn the_volume_follows_each_step_of_a_finger_and_the_sheet_stays() {
    let mut phone = sheet(|_| {});
    let before = phone.in_sheet("sheet");
    let volume = |phone: &Phone| phone.window.model.card_volume_signal().get();
    slide(&mut phone, 0.5, 0.75);
    let louder = volume(&phone);
    assert!((140..=165).contains(&louder), "{louder}");
    let said = format!("{VOLUME}-value");
    assert_eq!(phone.window.text(&said), format!("{louder}%"));
    // Also downwards on the way, which would drag a sheet.
    let (x, y, width, height) = phone.in_sheet(VOLUME);
    let (knob, y) = (x + width * 0.75, y + height / 2.0);
    let way = [(-10.0, 0.0), (-30.0, 0.0), (-60.0, 60.0), (-90.0, 250.0)];
    phone
        .window
        .tree
        .finger(1, TouchPhase::Start, knob, y, None);
    for (right, down) in way {
        let at = (knob + right, y + down);
        phone
            .window
            .tree
            .finger(1, TouchPhase::Move, at.0, at.1, None);
        phone.advance(20);
        assert_eq!(phone.in_sheet("sheet"), before);
    }
    let end = (knob - 90.0, y + 250.0);
    phone
        .window
        .tree
        .finger(1, TouchPhase::End, end.0, end.1, None);
    phone.settle();
    assert!(volume(&phone) < louder);
    assert_eq!(phone.in_sheet("sheet"), before);
    assert!(phone.exists(SHEET));
    assert_eq!(phone.sent(), [], "the signal is the slider's");

    // Every step of the way is one, and not only its end.
    let (x, y, width, height) = phone.in_sheet(VOLUME);
    let start = x + 11.0 + (width - 22.0) * volume(&phone) as f32 / 200.0;
    let y = y + height / 2.0;
    let mut seen = Vec::new();
    phone
        .window
        .tree
        .finger(1, TouchPhase::Start, start, y, None);
    for step in 0..20 {
        let x = start + step as f32 * 2.0;
        phone.window.tree.finger(1, TouchPhase::Move, x, y, None);
        phone.window.pass();
        seen.push(volume(&phone));
    }
    phone
        .window
        .tree
        .finger(1, TouchPhase::End, start + 38.0, y, None);
    phone.settle();
    seen.dedup();
    assert!(seen.len() > 10, "{seen:?}");
}

#[test]
fn the_volume_is_set_without_a_finger_too() {
    let mut phone = sheet(|_| {});
    let volume = |phone: &Phone| phone.window.model.card_volume_signal().get();
    phone.window.key("Tab");
    while phone.window.focused().as_deref() != Some(VOLUME) {
        phone.window.key("Tab");
    }
    phone.window.key("ArrowRight");
    assert_eq!(volume(&phone), 101);
    phone.window.key("End");
    assert_eq!(volume(&phone), 200);
    phone.window.key("Home");
    assert_eq!(volume(&phone), 0);
    // Then the rest, from the top down.
    let mut order = Vec::new();
    for _ in 0..3 {
        phone.window.key("Tab");
        order.extend(phone.window.focused());
    }
    assert_eq!(order, [MUTE, SERVER_MUTE, KICK]);
}

#[test]
fn a_member_who_is_not_heard_cannot_be_turned_up() {
    let mut phone = sheet(|_| {});
    let tokens = tokens(&phone);
    assert!(is_surface(&mut phone, MUTE, tokens.control, RADIUS_CONTROL));
    assert!(has_icon(&mut phone, MUTE, Icon::SpeakerOff, tokens.text));
    phone.tap_in_sheet(MUTE);
    assert_eq!(phone.sent(), [Command::SetMutedForMe(true)]);
    assert!(phone.exists(SHEET));
    assert_eq!(texts(&phone, MUTE), ["Muted for me"]);
    let danger = tokens.control_danger;
    assert!(is_surface(&mut phone, MUTE, danger, RADIUS_CONTROL));
    assert!(has_icon(
        &mut phone,
        MUTE,
        Icon::SpeakerOff,
        tokens.danger_label
    ));
    slide(&mut phone, 0.5, 0.9);
    assert_eq!(phone.window.model.card_volume_signal().get(), 100);
    phone.tap_in_sheet(MUTE);
    assert_eq!(phone.sent(), [Command::SetMutedForMe(false)]);
    slide(&mut phone, 0.5, 0.9);
    assert!(phone.window.model.card_volume_signal().get() > 150);
}

#[test]
fn a_moderator_mutes_at_once_and_is_asked_before_a_kick() {
    let mut phone = sheet(|_| {});
    let tokens = tokens(&phone);
    assert!(is_surface(&mut phone, ACTS, tokens.control, RADIUS_BLOCK));
    for id in [SERVER_MUTE, KICK] {
        assert_eq!(phone.in_sheet(id).3, 56.0);
    }
    assert!(has_icon(&mut phone, KICK, Icon::Kick, tokens.danger_label));
    assert_eq!(ink(&mut phone, KICK), [tokens.danger_label]);
    // The whole row is the target.
    phone.slow_core();
    let (x, y, _, height) = phone.in_sheet(SERVER_MUTE);
    phone.tap((x + 4.0, y + height / 2.0));
    let mutes = |on| Command::Admin(AdminCommand::SetServerMute(UserId(2), on));
    assert_eq!(phone.sent(), [mutes(true)]);
    edit(&mut phone, |card| card.server_muted = true);
    phone.tap_in_sheet(SERVER_MUTE);
    assert_eq!(phone.sent(), [mutes(false)]);

    phone.tap_in_sheet(KICK);
    let kicks = Command::Admin(AdminCommand::KickMember(UserId(2)));
    assert_eq!(phone.sent(), [kicks]);
    assert!(phone.exists(SHEET), "nothing happened yet");
    phone.change(ask_to_kick);
    assert!(!phone.exists(SHEET) && phone.exists("sheet"));
    assert_eq!(texts(&phone, "sheet")[0], "Kick Member 2?");
}

fn ask_to_kick(state: &mut ShellState) {
    state.prompt = Some(Prompt::Confirm(Confirm {
        action: ConfirmAction::Kick(UserId(2)),
        title: "Kick Member 2?".to_owned(),
        body: "They can come back with a join code.".to_owned(),
        accept: "Kick".to_owned(),
    }));
}

#[test]
fn the_second_tap_on_kick_does_not_agree_to_it() {
    for moves in [false, true] {
        // The question waits until this sheet is down, and its button crosses
        // the place of the row on the way up.
        let later = (400..=900).step_by(20).filter(|_| moves);
        for gap in [60, 200, 350].into_iter().chain(later) {
            let mut phone = sheet(|_| {});
            if moves {
                phone.with_motion();
            }
            phone.slow_core();
            let (x, y, width, height) = phone.in_sheet(KICK);
            let lands = (x + width / 2.0, y + height / 2.0);
            phone.touch(lands);
            phone.window.pass();
            phone.sent();
            phone.begin(ask_to_kick);
            phone.advance(gap);
            phone.touch(lands);
            phone.window.pass();
            assert_eq!(phone.sent(), [], "after {gap} ms");
            phone.settle();
            assert_eq!(texts(&phone, "sheet")[0], "Kick Member 2?");
        }
    }
}

#[test]
fn the_second_tap_on_a_row_presses_nothing_in_the_sheet_and_leaves_it() {
    for moves in [false, true] {
        let mut phone = open(party_of(list(1..=20, [])), SIZE);
        if moves {
            phone.with_motion();
        }
        phone.slow_core();
        let rows = ids(&phone, "phone-member-").into_iter();
        let rows: Vec<String> = rows
            .filter(|id| id["phone-member-".len()..].parse::<u64>().is_ok())
            .collect();
        for id in rows {
            let (x, y, width, height) = phone.bounds(&id);
            let at = (x + width / 2.0, y + height / 2.0);
            if at.1 > 700.0 {
                break;
            }
            phone.touch(at);
            phone.window.pass();
            phone.sent();
            phone.begin(|state| state.profile_card = Some(card(2)));
            phone.advance(250);
            phone.touch(at);
            phone.settle();
            assert_eq!(phone.sent(), [], "{id}");
            assert!(phone.exists(SHEET), "{id}");
            phone.change(|state| state.profile_card = None);
        }
    }
}

/// Until it lifts, the finger that set the volume of a member is that of
/// their sheet, also once the state has gone on to the card of another.
#[test]
fn a_finger_on_the_volume_of_a_member_sets_that_of_nobody_else() {
    let mut phone = sheet(|_| {});
    phone.with_motion();
    let (x, y, width, height) = phone.in_sheet(VOLUME);
    let y = y + height / 2.0;
    let finger = |phone: &mut Phone, phase, share: f32| {
        let tree = &mut phone.window.tree;
        tree.finger(1, phase, x + width * share, y, None);
        phone.window.pass();
    };
    finger(&mut phone, TouchPhase::Start, 0.5);
    finger(&mut phone, TouchPhase::Move, 0.6);
    let louder = phone.window.model.card_volume_signal().get();
    assert!(louder > 110, "{louder}");
    phone.begin(|state| state.profile_card = Some(card(3)));
    let mut set = Vec::new();
    for step in 0..60_u8 {
        let share = if step % 2 == 0 { 0.9 } else { 0.8 };
        finger(&mut phone, TouchPhase::Move, share);
        set.push(phone.window.model.card_volume_signal().get());
        phone.advance(20);
    }
    finger(&mut phone, TouchPhase::End, 0.9);
    phone.settle();
    set.dedup();
    assert_eq!(set, [100]);
    let shown = phone.window.model.profile_card().expect("the card");
    assert_eq!((shown.user, shown.volume), (UserId(3), 100));
    assert_eq!(phone.window.text(&format!("{VOLUME}-value")), "100%");
    // The next finger is theirs.
    slide(&mut phone, 0.5, 0.75);
    assert!(phone.window.model.card_volume_signal().get() > 130);
}

/// The knob is larger under a finger, and no finger is on the next sheet.
#[test]
fn a_member_who_leaves_under_a_finger_leaves_the_knob_as_it_was() {
    let knob = |phone: &mut Phone| {
        let sides = painted_in(phone, "sheet").into_iter();
        let round = sides.filter(|quad| {
            let knobs = quad.width == 22.0 || quad.width == 26.0;
            knobs && quad.width == quad.height
        });
        round.map(|quad| quad.width).collect::<Vec<_>>()
    };
    let mut phone = sheet(|_| {});
    assert_eq!(knob(&mut phone), [22.0]);
    let (x, y, width, height) = phone.in_sheet(VOLUME);
    let at = (x + width / 2.0, y + height / 2.0);
    let tree = &mut phone.window.tree;
    tree.finger(1, TouchPhase::Start, at.0, at.1, None);
    phone.window.pass();
    assert_eq!(knob(&mut phone), [26.0]);
    phone.change(|state| state.profile_card = None);
    let tree = &mut phone.window.tree;
    tree.finger(1, TouchPhase::End, at.0, at.1, None);
    phone.change(|state| state.profile_card = Some(card(3)));
    assert_eq!(knob(&mut phone), [22.0]);
}

#[test]
fn the_sheet_goes_with_its_member_and_never_becomes_that_of_another() {
    let mut phone = sheet(|_| {});
    // Another member has the card before this one is down: theirs comes anew.
    phone.with_motion();
    phone.begin(|state| state.profile_card = Some(card(3)));
    assert_eq!(phone.window.text("phone-member-name"), "Member 2");
    phone.settle();
    assert_eq!(phone.window.text("phone-member-name"), "Member 3");
    phone.change(|state| state.profile_card = None);
    assert!(!phone.exists("sheet"));
    // What there was to press is not pressed on the way out.
    assert_eq!(phone.sent(), []);
}

#[test]
fn back_leaves_the_sheet_and_then_the_page() {
    let mut phone = sheet(|_| {});
    assert!(phone.back());
    assert_eq!(phone.sent(), [Command::CloseMenus]);
    assert!(!phone.exists(SHEET));
    assert_eq!(phone.title(), "Members");
    assert!(phone.back());
    assert_ne!(phone.title(), "Members");

    // Sent twice, before the core answered, it does not open again.
    let mut phone = sheet(|_| {});
    phone.slow_core();
    phone.back();
    phone.back();
    assert_eq!(phone.sent(), [Command::CloseMenus, Command::CloseMenus]);

    // By a tap beside it, and by a finger that drags it down.
    let mut phone = sheet(|_| {});
    phone.tap((195.0, 100.0));
    assert_eq!(phone.sent(), [Command::CloseMenus]);
    let mut phone = sheet(|_| {});
    let (x, y, width, _) = phone.in_sheet("sheet");
    phone.swipe((x + width / 2.0, y + 10.0), (x + width / 2.0, y + 400.0));
    assert_eq!(phone.sent(), [Command::CloseMenus]);
    assert!(!phone.exists(SHEET));
}

#[test]
fn a_party_that_is_lost_takes_the_sheet_and_leaves_what_is_the_users_own() {
    let mut phone = sheet(|_| {});
    lose(&mut phone);
    assert_eq!(phone.sent(), [Command::CloseMenus]);
    assert!(!phone.exists("sheet"));
    // The rows of the list open it again, for what the party need not hear.
    phone.change(|state| state.profile_card = Some(card(2)));
    assert!(phone.exists(SHEET));
    assert_eq!(phone.sent(), []);
    for id in [SERVER_MUTE, KICK] {
        assert!(phone.window.has_class(id, "dim"), "{id}");
        phone.tap_in_sheet(id);
    }
    assert_eq!(phone.sent(), []);
    phone.tap_in_sheet(MUTE);
    assert_eq!(phone.sent(), [Command::SetMutedForMe(true)]);
    phone.change(|state| state.reconnecting = None);
    assert!(!phone.window.has_class(KICK, "dim"));
}

/// The card stays in the state when the view changes: nobody sees it then,
/// and "back" must not leave it.
#[test]
fn a_card_with_nothing_under_it_is_let_go_of() {
    let mut phone = open(party_of(list(1..=20, [])), SIZE);
    phone.press("phone-tab-you");
    phone.sent();
    phone.change(|state| state.profile_card = Some(card(2)));
    assert!(!phone.exists("sheet"));
    assert_eq!(phone.sent(), [Command::CloseMenus]);
    phone.slow_core();
    phone.change(|state| state.profile_card = Some(card(2)));
    phone.sent();
    assert!(phone.back());
    let left = phone.sent();
    let is_page = matches!(left.first(), Some(Command::ShowView(View::Party(_))));
    assert!(is_page, "the page was left, and not the card: {left:?}");
}

#[test]
fn it_opens_from_the_room_and_from_the_party_too() {
    let mut phone = Phone::new(party_of(list(1..=20, [])));
    phone.change(|state| state.profile_card = Some(card(2)));
    assert!(phone.exists(SHEET), "on the page of the party");
    assert!(phone.back());
    phone.press("phone-tab-chat");
    phone.change(|state| state.profile_card = Some(card(2)));
    assert!(phone.exists(SHEET), "over the channels");
}

#[test]
fn it_fits_every_window_with_long_names_and_wider_texts() {
    const LONG: &str = "Donaudampfschifffahrtsgesellschaft der Kapit\u{e4}ne zur See e. V.";
    for size in SIZES {
        let mut phone = at_size(|_| {}, size);
        look(&mut phone, "a member", false);
        assert_eq!(cut(&phone), [] as [String; 0], "{size:?}");
        edit(&mut phone, |card| {
            LONG.clone_into(&mut card.name);
            card.status = format!("Online, in {LONG}");
            "a1b2 c3d4 e5f6 a7b8 c9d0 e1f2 a3b4 c5d6".clone_into(&mut card.fingerprint);
        });
        look(&mut phone, "a member with a long name", true);
        phone.wider_texts();
        look(&mut phone, "a member with wide texts", true);
        assert_eq!(restless(&mut phone), 0);
    }
}
