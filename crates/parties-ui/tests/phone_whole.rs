//! The pages that have the window of the phone for themselves, each with
//! something in it: in windows of several sizes, with long names, with the
//! keyboard up, and with other things over and under them.

mod common;

use common::{
    entrance::{
        self, HASH, asks, first_contact, first_start, found, join, join_whole, key_changed, pages,
        picture, read, restore, write_down,
    },
    looks::{SIZES, cut, look, restless, safe_area},
    phone::{KEYBOARD, Phone, SAFE},
};
use lurq::app::window::SafeAreaInsets;
use parties_ui::{
    Command,
    fixtures::FIXTURE_PHRASE,
    model::{JoinHolds, JoinServer, ShellState, TrustDialog, TrustKind},
};

const LONG: &str = "Donaudampfschifffahrtsgesellschaft der Kapit\u{e4}ne zur See e. V.";
const LONG_ADDRESS: &str =
    "a-very-long-name-of-a-server.somewhere-far-away.night.example.org:65535";
/// Six of the longest words a key is said in.
const LONG_WORDS: &str = "strength blossom envelope universe dinosaur marriage";

/// The one button most of the pages lead on with.
fn way_on(page: &str) -> &'static str {
    match page {
        "phone-check-key" => "phone-trust-join",
        "phone-key-changed" => "phone-stay-out",
        "phone-join-page" => "phone-join-accept",
        "phone-picture" => "phone-picture-save",
        "phone-first-start" => "phone-name-continue",
        "phone-write-down" => "phone-phrase-continue",
        _ => "phone-restore-accept",
    }
}

/// The same with everything as long as it gets.
fn long_pages() -> Vec<(&'static str, ShellState)> {
    let holds = JoinHolds::Party {
        address: LONG_ADDRESS.to_owned(),
        admits: false,
    };
    let server = JoinServer::Found {
        name: LONG.to_owned(),
        online: Some(100_000),
        needs_code: true,
    };
    let mut named = join(holds, server);
    named.join.as_mut().expect("the page").name = LONG.to_owned();
    let trust = |kind| {
        asks(TrustDialog {
            party_name: LONG.to_owned(),
            address: LONG_ADDRESS.to_owned(),
            kind,
        })
    };
    let known = LONG_WORDS.to_owned();
    let first = TrustKind::FirstContact {
        fingerprint: known.clone(),
        matches_link: true,
        remember: true,
    };
    let changed = TrustKind::KeyChanged {
        known: known.clone(),
        trusted_since: "30 September 2026".to_owned(),
        presented: known.clone(),
    };
    let named_new = TrustKind::NewKeyInCode {
        known,
        named: "W".repeat(HASH.len()),
    };
    vec![
        ("phone-join-page", named),
        ("phone-check-key", trust(first)),
        ("phone-key-changed", trust(changed)),
        ("phone-key-changed", trust(named_new)),
        ("phone-first-start", first_start(LONG)),
        ("phone-restore", read(&["strength"; 12], true, None)),
    ]
}

/// Shows `state` in a window of `size` and looks at it as it is.
fn open(page: &str, state: ShellState, size: (u32, u32)) -> Phone {
    let mut phone = Phone::sized(state, size, safe_area(size));
    assert!(phone.exists(page), "{page} is not there");
    phone
}

/// Whether nothing of `id` is over or under what the page has of the window.
fn is_seen(phone: &mut Phone, id: &str, bottom: f32) -> bool {
    let (_, y, _, height) = phone.bounds(id);
    let (_, top, ..) = phone.bounds("phone-whole-scrolls");
    y >= top - 0.5 && y + height <= bottom + 0.5
}

// --- Sizes ---

#[test]
fn every_page_fits_its_window_and_has_it_alone() {
    for size in SIZES {
        for (page, state) in pages() {
            let what = format!("{page} at {size:?}");
            let mut phone = open(page, state, size);
            look(&mut phone, &what, false);
            for id in ["phone-tabs", "phone-voice-strip", "phone-pages"] {
                assert!(!phone.exists(id), "{id} on {what}");
            }
            // Sideways a page is no wider than a hand reaches, in the middle.
            let (x, _, width, _) = phone.bounds("phone-whole-scrolls");
            let widest = if size.0 > size.1 {
                480.0
            } else {
                size.0 as f32
            };
            assert_eq!(width, widest, "{what}");
            assert!(
                (x + width / 2.0 - size.0 as f32 / 2.0).abs() < 0.6,
                "{what}"
            );
        }
    }
}

#[test]
fn of_long_names_and_keys_only_the_name_of_a_found_party_loses_its_end() {
    for size in SIZES {
        for (page, state) in long_pages() {
            let what = format!("{page} with long names at {size:?}");
            let mut phone = open(page, state, size);
            look(&mut phone, &what, true);
            for text in cut(&phone) {
                assert_eq!((page, text.as_str()), ("phone-join-page", LONG), "{what}");
            }
        }
    }
}

#[test]
fn wider_texts_have_room_on_every_page() {
    let size = (360, 640);
    for (page, state) in pages() {
        let mut phone = open(page, state, size);
        phone.wider_texts();
        look(&mut phone, page, false);
    }
}

#[test]
fn every_page_is_at_rest() {
    for (page, state) in pages() {
        let mut phone = open(page, state, (390, 844));
        phone.with_motion();
        assert_eq!(restless(&mut phone), 0, "{page} is drawn anew");
    }
}

/// The foot is at the lower edge, clear of what the system asks for there; in
/// a low window it comes after the content where that would have no room.
#[test]
fn the_way_on_is_at_the_lower_edge() {
    for (page, state) in pages() {
        let mut phone = open(page, state, (390, 844));
        let (_, y, _, height) = phone.bounds("phone-whole-foot");
        assert_eq!(y + height, 844.0, "{page}");
        let (_, y, _, height) = phone.bounds(way_on(page));
        assert!(y + height <= 844.0 - SAFE.bottom, "{page}");
    }
}

// --- The keyboard ---

#[test]
fn the_keyboard_leaves_the_field_and_the_way_on_in_view() {
    let fields = [
        ("phone-join-page", "phone-join-code", join_whole(found())),
        ("phone-join-page", "phone-join-name", join_whole(found())),
        ("phone-first-start", "phone-name", first_start("Mila")),
        ("phone-restore", "phone-phrase-input", restore("")),
        (
            "phone-restore",
            "phone-phrase-input",
            read(&FIXTURE_PHRASE, true, None),
        ),
    ];
    for size in SIZES {
        for (page, field, state) in &fields {
            let what = format!("{field} at {size:?}");
            let mut phone = open(page, state.clone(), size);
            let (_, y, _, height) = phone.bounds(field);
            let middle = (size.0 as f32 / 2.0, size.1 as f32 / 2.0);
            phone.scroll(middle, y + height / 2.0 - middle.1);
            phone.press(field);
            let safe = safe_area(size);
            let low = size.0 > size.1;
            let keyboard = if low { 200.0 } else { KEYBOARD.keyboard };
            let covered = safe.bottom + keyboard;
            phone.safe_area(SafeAreaInsets {
                bottom: covered,
                keyboard,
                ..safe
            });
            let edge = size.1 as f32 - covered;
            assert_eq!(phone.window.focused().as_deref(), Some(*field), "{what}");
            assert!(!phone.exists("phone-whole-line"), "{what}");
            // Sideways the keyboard leaves room for the field alone.
            if low {
                let (_, y, _, height) = phone.bounds(field);
                assert!(y >= 0.0 && y + height.min(44.0) <= edge, "{what}: {y}");
                continue;
            }
            assert!(is_seen(&mut phone, way_on(page), edge), "{what}");
            let (_, foot, ..) = phone.bounds("phone-whole-foot");
            assert!(is_seen(&mut phone, field, foot), "{what}");
        }
    }
}

#[test]
fn back_sends_the_keyboard_away_before_it_leaves() {
    let mut phone = Phone::new(join_whole(found()));
    phone.press("phone-join-name");
    phone.safe_area(KEYBOARD);
    assert!(phone.back());
    assert_eq!(phone.sent(), []);
    assert_eq!(phone.window.focused(), None);
    phone.safe_area(SAFE);
    assert!(phone.back());
    assert_eq!(phone.sent(), [Command::CancelJoin]);
}

// --- What lies over and under them ---

#[test]
fn a_sheet_over_a_page_is_left_before_it() {
    let mut phone = Phone::new(entrance::on_party());
    phone.window.model.dispatch(Command::CreatePartyJoinCode);
    phone.window.model.dispatch(Command::JoinWithCode);
    phone.settle();
    assert!(phone.exists("phone-join-page") && phone.exists("phone-code-draft"));
    assert!(phone.back());
    assert!(!phone.exists("phone-code-draft") && phone.exists("phone-join-page"));
    assert!(phone.back());
    assert!(!phone.exists("phone-join-page"));
}

/// A finger from the edge is the "back" of a phone without a button for it.
#[test]
fn a_finger_from_the_edge_leaves_a_page_as_back_does() {
    for (state, left) in [
        (join_whole(found()), vec![Command::CancelJoin]),
        (asks(key_changed()), vec![Command::CancelTrust]),
        (restore(""), vec![Command::BackToCreate]),
        (picture(), vec![Command::CancelCrop]),
        (write_down(), Vec::new()),
    ] {
        let mut phone = Phone::new(state);
        phone.swipe((2.0, 400.0), (320.0, 400.0));
        assert_eq!(phone.sent(), left);
    }
}

/// Whatever waits under a page is left as it was: "back" does nothing to what
/// nobody sees.
#[test]
fn what_is_under_a_page_stays() {
    let mut phone = Phone::new(entrance::on_party());
    phone.press("phone-open-members");
    phone.scroll((195.0, 400.0), 300.0);
    let title = phone.title();
    phone.sent();
    phone.change(|state| state.trust = Some(first_contact(false)));
    assert!(phone.back());
    assert_eq!(phone.sent(), [Command::CancelTrust]);
    assert_eq!(phone.title(), title);
    assert!(phone.exists("phone-back"));
}

/// A core that answers late: the page is still there, and the second press on
/// "back" is for the page that was left already.
#[test]
fn back_twice_before_an_answer_leaves_one_page() {
    let mut phone = Phone::new(entrance::on_party());
    phone.press("phone-open-members");
    phone.change(|state| state.trust = Some(first_contact(false)));
    phone.slow_core();
    phone.back();
    phone.back();
    assert_eq!(phone.sent(), [Command::CancelTrust, Command::CancelTrust]);
    phone.answer();
    phone.answer();
    phone.settle();
    assert!(phone.exists("phone-back"), "the page under it is there");
}

/// Of two pages the state asks for the one that is seen is the one that is
/// left.
#[test]
fn one_page_lies_over_the_other_in_one_order() {
    let mut state = join_whole(JoinServer::Answers);
    state.trust = Some(first_contact(false));
    state.crop = picture().crop;
    let mut phone = Phone::new(state);
    for (page, left) in [
        ("phone-picture", Command::CancelCrop),
        ("phone-check-key", Command::CancelTrust),
        ("phone-join-page", Command::CancelJoin),
    ] {
        assert!(phone.exists(page));
        assert!(phone.back());
        assert_eq!(phone.sent(), [left]);
        assert!(!phone.exists(page));
    }
    assert!(phone.exists("phone-parties"));
}

/// Texts of the desktop client that mean nothing to a phone.
#[test]
fn no_page_speaks_of_a_computer_or_its_keys() {
    for (page, state) in pages() {
        let phone = Phone::new(state);
        let shown = common::looks::texts(&phone, "phone-shell").join("\n");
        assert!(!shown.is_empty());
        for word in [
            "omputer", "Esc", "Windows", "Mac", "iPhone", "Android", "PC",
        ] {
            assert!(!shown.contains(word), "{word} on {page}: {shown}");
        }
    }
}
