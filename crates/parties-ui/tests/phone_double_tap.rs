//! The second tap of two, over every pair of pages of which one takes the
//! place of the other: it was meant for what stood there before, and does
//! nothing to what came.

mod common;

use common::{
    entrance::{self, first_contact, join_whole, key_changed, new_key_in_code, pages},
    phone::Phone,
};
use parties_ui::{
    Command,
    model::{JoinHolds, JoinServer, Onboarding, ShellState},
};

/// Every button of the pages of the whole window, of the bars and of the
/// controls of a room.
const BUTTONS: [&str; 26] = [
    "phone-whole-back",
    "phone-trust-join",
    "phone-trust-cancel",
    "phone-stay-out",
    "phone-trust-new-key",
    "phone-join-accept",
    "phone-name-continue",
    "phone-have-key",
    "phone-choose-picture",
    "phone-phrase-written",
    "phone-phrase-continue",
    "phone-restore-accept",
    "phone-picture-save",
    "phone-picture-another",
    "phone-back",
    "phone-join",
    "phone-open-members",
    "phone-tab-parties",
    "phone-tab-room",
    "phone-tab-chat",
    "phone-tab-you",
    "phone-strip-mic",
    "phone-strip-leave",
    "phone-strip-room",
    "phone-leave",
    "phone-controls",
];
/// What can be in front: a page of the whole window, or those with the bars.
const FRONTS: [&str; 8] = [
    "phone-join-page",
    "phone-check-key",
    "phone-key-changed",
    "phone-first-start",
    "phone-write-down",
    "phone-restore",
    "phone-picture",
    "phone-pages",
];
/// The gaps between two taps, in the order they are tried.
const GAPS: [u64; 3] = [60, 200, 350];

/// Where the buttons that `phone` shows are.
fn buttons(phone: &mut Phone) -> Vec<(&'static str, (f32, f32))> {
    let there: Vec<_> = BUTTONS.into_iter().filter(|id| phone.exists(id)).collect();
    let middle = |id| {
        let (x, y, width, height) = phone.bounds(id);
        (id, (x + width / 2.0, y + height / 2.0))
    };
    there.into_iter().map(middle).collect()
}

/// The pages of the whole window, each once with every set of buttons it has
/// on: a code that is not whole yet has the same places as one that is.
fn whole() -> Vec<(&'static str, ShellState)> {
    let can_join = |state: &ShellState| {
        let dialog = state.join.as_ref();
        dialog.is_none_or(|dialog| dialog.holds.is_party() && dialog.error.is_none())
    };
    let mut seen = Vec::new();
    let mut whole = pages();
    whole.retain(|(id, state)| {
        let trust = state.trust.as_ref().map(|trust| trust.kind.clone());
        let is_new = can_join(state) && !seen.contains(&(*id, trust.clone()));
        if is_new {
            seen.push((*id, trust));
        }
        is_new
    });
    let mut written = entrance::write_down();
    if let Some(Onboarding::Backup(backup)) = &mut written.onboarding {
        backup.written = true;
    }
    whole.push(("phone-write-down", written));
    whole
}

/// Those, and the pages with the bars.
fn all() -> Vec<(&'static str, ShellState)> {
    let mut all = whole();
    all.push(("phone-pages", entrance::home()));
    all.push(("phone-pages", entrance::on_party()));
    all
}

/// What is in front, by its id.
fn front(phone: &mut Phone) -> &'static str {
    let front = FRONTS.into_iter().find(|id| phone.exists(id));
    front.expect("something is in front")
}

/// A page that takes the place of another while a finger taps: an answer came
/// late, a link was opened, a question arrived.
#[test]
fn a_page_that_comes_between_two_taps_hears_nothing_of_the_second() {
    let mut heard_later = 0;
    for (before, first) in all() {
        // To mount a phone takes far longer than to show it another state.
        let mut phone = Phone::new(first.clone());
        for (after, second) in all() {
            if before == after && first.trust == second.trust {
                // The same page with something else on it.
                continue;
            }
            if after == "phone-pages" {
                // The taps on the bars of the turn before led elsewhere.
                phone = Phone::new(first.clone());
            }
            phone.slow_core();
            phone.change(|state| *state = first.clone());
            let taps = buttons(&mut phone);
            assert!(!taps.is_empty(), "{before} has buttons");
            phone.begin(|state| *state = second.clone());
            let mut passed = 0;
            for gap in GAPS {
                phone.advance(gap - passed);
                passed = gap;
                // What the phone says of the pages to the state.
                phone.sent();
                for (id, at) in &taps {
                    phone.touch(*at);
                    phone.window.pass();
                    let what = format!("{id} of {before}, then {after} at {gap} ms");
                    assert_eq!(phone.sent(), [], "{what}");
                    assert!(phone.exists(after), "{what}");
                    assert_eq!(phone.window.focused(), None, "{what}");
                }
            }
            // It does not stay deaf.
            phone.advance(100);
            phone.sent();
            for (_, at) in &taps {
                phone.touch(*at);
                phone.window.pass();
                heard_later += phone.sent().len();
            }
        }
    }
    assert!(heard_later > 100, "{heard_later}");
}

/// `under`, with what of `over` lies over it.
fn stacked(under: &ShellState, over: &ShellState) -> ShellState {
    let mut state = under.clone();
    state.join = state.join.or_else(|| over.join.clone());
    state.trust = state.trust.or_else(|| over.trust.clone());
    state.crop = state.crop.or_else(|| over.crop.clone());
    state.onboarding = state.onboarding.or_else(|| over.onboarding.clone());
    state
}

/// Taps every button of each of `states` twice, `gap` apart, on a phone that
/// `moves` or not, and answers with each that led to another page, and that
/// page. All of them are pages of the whole window: what a tap does under one
/// changes nothing of where its buttons are.
fn taps_twice(
    states: &[ShellState],
    (gap, moves): (u64, bool),
) -> Vec<(&'static str, &'static str)> {
    let mut left = Vec::new();
    let mut phone = Phone::new(entrance::home());
    if moves {
        phone.with_motion();
    }
    for state in states {
        phone.change(|now| *now = state.clone());
        let before = front(&mut phone);
        assert_ne!(before, "phone-pages");
        for (id, at) in buttons(&mut phone) {
            phone.change(|now| *now = state.clone());
            assert_eq!(front(&mut phone), before);
            phone.touch(at);
            phone.window.pass();
            let after = front(&mut phone);
            if after == before {
                continue;
            }
            phone.advance(gap);
            phone.sent();
            phone.touch(at);
            phone.window.pass();
            let what = format!("{id} of {before}, then {after} after {gap} ms");
            assert_eq!(phone.sent(), [], "{what}");
            assert!(phone.exists(after), "{what}");
            left.push((id, after));
        }
    }
    left
}

/// The page that is left by the first tap shows what lay under it: by what
/// each button really does, over everything it can lie over.
#[test]
fn what_lay_under_a_page_hears_nothing_of_the_second_tap() {
    let mut states = Vec::new();
    for (_, over) in whole() {
        for (_, under) in all() {
            let state = stacked(&under, &over);
            if !states.contains(&state) {
                states.push(state);
            }
        }
    }
    let mut left = taps_twice(&states, (120, false));
    left.extend(taps_twice(&states, (350, true)));
    // The walk came by the pairs that are known to matter.
    for pair in [
        ("phone-trust-cancel", "phone-join-page"),
        ("phone-stay-out", "phone-join-page"),
        ("phone-whole-back", "phone-join-page"),
        ("phone-picture-save", "phone-first-start"),
        ("phone-picture-save", "phone-check-key"),
        ("phone-name-continue", "phone-write-down"),
        ("phone-phrase-continue", "phone-join-page"),
    ] {
        assert!(left.contains(&pair), "{pair:?} in {left:?}");
    }
}

/// A question gives way to another on the same page, and a link to another.
#[test]
fn what_a_page_asks_about_now_hears_nothing_of_a_tap_for_what_it_asked_before() {
    let mut other_link = join_whole(JoinServer::NotAsked);
    other_link.join.as_mut().expect("the page").holds = JoinHolds::Party {
        address: "day.example.org:7800".to_owned(),
        admits: true,
    };
    let mut other_party = first_contact(false);
    "Day Shift".clone_into(&mut other_party.party_name);
    for (before, after, button, sent) in [
        (
            join_whole(JoinServer::NotAsked),
            other_link,
            "phone-join-accept",
            Command::ContinueJoin,
        ),
        (
            entrance::asks(key_changed()),
            entrance::asks(new_key_in_code()),
            "phone-whole-back",
            Command::CancelTrust,
        ),
        (
            entrance::asks(first_contact(false)),
            entrance::asks(other_party),
            "phone-trust-cancel",
            Command::CancelTrust,
        ),
    ] {
        let mut phone = Phone::new(before);
        phone.slow_core();
        phone.begin(|state| *state = after);
        phone.advance(350);
        phone.window.click(button);
        assert_eq!(phone.sent(), [], "{button}");
        phone.advance(100);
        phone.window.click(button);
        assert_eq!(phone.sent().first(), Some(&sent), "{button}");
    }
}

/// The page of a code comes with the keyboard for it, and the second tap on
/// "Join a party" sends it away no more than a tap anywhere on what came.
#[test]
fn the_second_tap_on_join_a_party_leaves_the_keyboard_to_the_code() {
    for state in [entrance::home(), entrance::no_party()] {
        for gap in GAPS {
            let mut phone = Phone::new(state.clone());
            let (x, y, width, height) = phone.bounds("phone-join");
            let at = (x + width / 2.0, y + height / 2.0);
            phone.touch(at);
            phone.window.pass();
            assert_eq!(phone.window.focused().as_deref(), Some("phone-join-code"));
            phone.advance(gap);
            phone.touch(at);
            phone.window.pass();
            phone.settle();
            assert_eq!(phone.window.focused().as_deref(), Some("phone-join-code"));
        }
    }
}

/// A join with the code of a link that fails is on the page it was on: the
/// party of the link is not another one because it was not asked meanwhile.
#[test]
fn a_link_that_is_there_again_after_its_join_failed_hears_every_tap() {
    let mut phone = Phone::new(join_whole(JoinServer::NotAsked));
    phone.slow_core();
    phone.change(|state| state.join.as_mut().expect("the page").server = JoinServer::Joining);
    phone.begin(|state| {
        let dialog = state.join.as_mut().expect("the page");
        dialog.server = JoinServer::NotAsked;
        dialog.error = Some("Nobody answers.".to_owned());
    });
    phone.window.click("phone-whole-back");
    assert_eq!(phone.sent(), [Command::CancelJoin]);
}

/// Who joins, or changes a code that came by a link, is held up by nothing.
#[test]
fn a_page_that_only_goes_on_hears_every_tap() {
    let mut phone = Phone::new(join_whole(JoinServer::NotAsked));
    phone.slow_core();
    phone.begin(|state| state.join.as_mut().expect("the page").server = JoinServer::Joining);
    phone.window.click("phone-whole-back");
    assert_eq!(phone.sent(), [Command::CancelJoin]);
}
