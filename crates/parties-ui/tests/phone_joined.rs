//! Where the user is after "Join a party" on the phone: however the join ends,
//! and whatever is asked while it is under way.

mod common;

use common::{
    entrance::{self, leads},
    looks::texts,
    phone::Phone,
};
use parties_ui::{
    Command,
    fixtures::FIXTURE_JOIN_CODE,
    model::{JoinServer, PartyId, ShellState, View},
};

/// The live core answers a join that went through with the party in front.
fn joined(state: &mut ShellState, party: PartyId) {
    state.join = None;
    state.switcher.connected = Some(party);
    state.switcher.view = View::Party(party);
}

/// Presses "Join" on the page over `tab`, in the state `before`.
fn joins_from(tab: &str, before: ShellState) -> Phone {
    let mut phone = Phone::new(before);
    phone.press(tab);
    phone.window.model.dispatch(Command::JoinWithCode);
    phone
        .window
        .model
        .join_code_dialog_signal()
        .set(FIXTURE_JOIN_CODE.to_owned());
    phone.change(|state| state.join.as_mut().expect("the page").holds = leads(true));
    phone.slow_core();
    phone.window.click("phone-join-accept");
    phone.change(|state| state.join.as_mut().expect("the page").server = JoinServer::Joining);
    phone
}

#[test]
fn a_party_that_was_joined_is_in_front_wherever_the_user_was() {
    for (tab, before) in [
        ("phone-tab-parties", entrance::no_party()),
        ("phone-tab-room", entrance::no_party()),
        ("phone-tab-chat", entrance::no_party()),
        ("phone-tab-you", entrance::no_party()),
        // One that was in front already is joined again.
        ("phone-tab-room", entrance::on_party()),
        ("phone-tab-chat", entrance::on_party()),
    ] {
        let mut phone = joins_from(tab, before);
        phone.change(|state| joined(state, PartyId(1)));
        assert!(!phone.exists("phone-join-page"), "{tab}: the page is gone");
        assert!(phone.exists("phone-party"), "{tab}: the party is in front");
        assert!(phone.exists("phone-tabs"));
        // Your parties are under it.
        phone.press("phone-back");
        assert!(phone.exists("phone-parties"), "{tab}");
    }
}

#[test]
fn a_join_that_was_given_up_takes_the_user_nowhere() {
    let mut phone = joins_from("phone-tab-room", entrance::on_party());
    phone.back();
    phone.change(|state| state.join = None);
    assert!(phone.exists("phone-room"));
    // Something else of the party changes later.
    phone.change(|state| state.party.name = "Another name".to_owned());
    assert!(phone.exists("phone-room") && !phone.exists("phone-party"));
}

/// How a join ends that a question about another party lies over.
#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    Joined,
    Refused,
    /// The question about the key of its party takes the place of the other.
    KeyChanged,
}

fn ends(phone: &mut Phone, end: End) {
    phone.change(|state| match end {
        End::Joined => joined(state, PartyId(1)),
        End::Refused => {
            let dialog = state.join.as_mut().expect("the page");
            (dialog.server, dialog.error) = (JoinServer::Unknown, Some("Used.".to_owned()));
        }
        End::KeyChanged => {
            state.join = None;
            state.trust = Some(entrance::at_the_code(entrance::key_changed()));
        }
    });
}

/// Gives `answer` to the question on show, "back" or a button.
fn answers(phone: &mut Phone, answer: &str) {
    if answer == "back" {
        phone.back();
    } else {
        assert!(phone.exists(answer), "{answer} is there");
        phone.press(answer);
    }
    phone.change(|state| state.trust = None);
}

/// Every order of a join, a question about another party of the list that comes
/// while it is under way, and the answer to it, over every tab: only a join
/// that went through moves the user, once nothing is asked any more.
#[test]
fn whatever_is_asked_while_it_joins_only_a_join_that_went_through_moves_the_user() {
    // There are many: each tab has a thread.
    std::thread::scope(|scope| {
        for tab in ["parties", "room", "chat", "you"] {
            scope.spawn(move || {
                let tab = format!("phone-tab-{tab}");
                every_order_over(&tab, &entrance::no_party());
                every_order_over(&tab, &entrance::on_party());
            });
        }
    });
}

fn every_order_over(tab: &str, before: &ShellState) {
    let mut was = Phone::new(before.clone());
    was.press(tab);
    let page = texts(&was, "phone-pages");
    let (contact, changed) = (entrance::first_contact(false), entrance::key_changed());
    for (question, button) in [
        (&contact, "phone-trust-cancel"),
        (&contact, "phone-trust-join"),
        (&contact, "back"),
        (&changed, "phone-stay-out"),
        (&changed, "back"),
    ] {
        // Of its own question there is no "yes".
        let of_its_own = if button == "back" {
            "back"
        } else {
            "phone-stay-out"
        };
        for (end, answered_first) in [End::Joined, End::Refused, End::KeyChanged]
            .into_iter()
            .flat_map(|end| [(end, true), (end, false)])
        {
            let party = before.switcher.connected;
            let what = format!("{tab}, {party:?}, {button}, {end:?}, answered: {answered_first}");
            let mut phone = joins_from(tab, before.clone());
            phone.change(|state| state.trust = Some(question.clone()));
            if answered_first {
                answers(&mut phone, button);
            }
            ends(&mut phone, end);
            if end == End::KeyChanged {
                answers(&mut phone, of_its_own);
            } else if !answered_first {
                answers(&mut phone, button);
            }
            assert!(!phone.sent().contains(&Command::CancelJoin), "{what}");
            let is_refused = end == End::Refused;
            assert_eq!(phone.exists("phone-join-page"), is_refused, "{what}");
            if is_refused {
                phone.back();
                phone.change(|state| state.join = None);
            }
            if end == End::Joined {
                assert!(phone.exists("phone-party"), "{what}");
            } else {
                assert_eq!(texts(&phone, "phone-pages"), page, "{what}");
            }
        }
    }
}

/// A question about another party comes over the page of a join that is under
/// way: whatever is answered, the join goes on and its party is shown.
#[test]
fn a_join_under_a_question_about_another_party_still_brings_its_party() {
    for (question, button) in [
        (entrance::first_contact(false), "phone-trust-cancel"),
        (entrance::first_contact(false), "phone-trust-join"),
        (entrance::key_changed(), "phone-stay-out"),
    ] {
        let mut phone = joins_from("phone-tab-room", entrance::on_party());
        phone.change(|state| state.trust = Some(question));
        assert!(!phone.exists("phone-join-page"));
        phone.advance(700);
        phone.press(button);
        phone.change(|state| state.trust = None);
        assert!(phone.exists("phone-join-page"), "{button}");
        assert!(!phone.sent().contains(&Command::CancelJoin), "{button}");
        phone.change(|state| joined(state, PartyId(1)));
        assert!(phone.exists("phone-party"), "{button}: it is in front");
    }
}

/// The join may also end before the question is answered.
#[test]
fn a_join_that_went_through_under_a_question_brings_its_party_after_the_answer() {
    for (question, button) in [
        (entrance::first_contact(false), "phone-trust-cancel"),
        (entrance::key_changed(), "phone-stay-out"),
    ] {
        let mut phone = joins_from("phone-tab-room", entrance::on_party());
        phone.change(|state| state.trust = Some(question));
        phone.change(|state| joined(state, PartyId(1)));
        assert!(phone.exists(button), "the question stays");
        phone.press(button);
        phone.change(|state| state.trust = None);
        assert!(phone.exists("phone-party"), "{button}: it is in front");
    }
}

#[test]
fn a_key_that_changed_on_the_way_takes_the_user_nowhere_either() {
    let mut phone = joins_from("phone-tab-room", entrance::on_party());
    // The join of a listed party ends with the question and without the page.
    phone.change(|state| {
        state.join = None;
        state.trust = Some(entrance::at_the_code(entrance::key_changed()));
    });
    phone.window.click("phone-stay-out");
    phone.change(|state| state.trust = None);
    assert!(phone.exists("phone-room"));
}
