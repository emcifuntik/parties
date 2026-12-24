//! The join dialog when something comes between it and its answer: another
//! link, a question about a key, a second press.

use parties_core::{KeyChange, NamedKey};
use parties_identity::KeyHash;

use super::super::effect::{Connected, JoinTarget, Outcome};
use super::super::testing::{NOW, join_code, join_ended, key, one_party, sources, trust_needed};
use super::*;
use crate::model::{JoinServer, TrustDialog, TrustKind};

fn go(view: &mut ViewState, sources: &Sources, command: Command) -> Vec<Effect> {
    route(view, sources, command, NOW)
}

/// A code that names `key(1)`.
fn code() -> String {
    join_code(Some("K7QMD-4XR2P")).to_code().as_str().to_owned()
}

fn write(view: &mut ViewState, code: &str) {
    view.join.as_mut().expect("the dialog").code = code.to_owned().into();
}

fn server(view: &ViewState) -> &JoinServer {
    &view.join.as_ref().expect("the dialog").server
}

/// "Join" with [`code`] at a party this device trusts `key(2)` for: both keys
/// are asked about.
fn asked_about_a_new_key() -> (ViewState, Sources) {
    let sources = sources(vec![(1, "Night Shift", None)]);
    let mut view = ViewState::new(true, "Mila");
    go(&mut view, &sources, Command::JoinWithCode);
    write(&mut view, &code());
    assert_eq!(go(&mut view, &sources, Command::ContinueJoin).len(), 1);
    assert_eq!(server(&view), &JoinServer::Joining);
    let result = Connected::CodeNamesNewKey {
        known: key(2).fingerprint(),
        named: NamedKey::Hash(KeyHash::of(&key(1))),
    };
    join_ended(&mut view, &sources, result);
    assert!(view.trust.is_some());
    (view, sources)
}

#[test]
fn the_dialog_under_a_question_about_the_key_waits_for_nothing() {
    let (mut view, sources) = asked_about_a_new_key();
    assert_eq!(server(&view), &JoinServer::Unknown);
    // Turned down: the party is asked about anew, as for a code just typed.
    go(&mut view, &sources, Command::CancelTrust);
    join_upkeep(&mut view);
    assert!(wanted_lookup(&view).is_some());
}

#[test]
fn a_new_key_is_trusted_only_for_the_code_it_was_asked_about() {
    let (mut view, sources) = asked_about_a_new_key();
    let shown = KeyHash::of(&key(1)).to_string();
    let same = view.clone();
    // Another text took the place of the code.
    write(&mut view, "parties:nonsense");
    assert!(go(&mut view, &sources, Command::TrustParty(shown.clone())).is_empty());
    assert!(!view.joining.is_under_way());
    assert_eq!(view.trust, None, "the question is over");

    // And a code of another key than the one that was shown.
    let mut view = same.clone();
    let Some(TrustDialog {
        kind: TrustKind::NewKeyInCode { named, .. },
        ..
    }) = &mut view.trust
    else {
        panic!("the question about the new key");
    };
    let another = KeyHash::of(&key(3)).to_string();
    named.clone_from(&another);
    assert!(go(&mut view, &sources, Command::TrustParty(another)).is_empty());
    assert!(!view.joining.is_under_way());

    let mut view = same;
    assert_eq!(
        go(&mut view, &sources, Command::TrustParty(shown)),
        [Effect::Join(JoinTarget {
            number: 2,
            code: code().into(),
            name: None,
            new_key: true,
        })]
    );
}

#[test]
fn a_dialog_that_is_opened_anew_takes_the_question_and_the_wait_with_it() {
    // A link was opened while the key of another code is asked about.
    let (mut view, sources) = asked_about_a_new_key();
    go(&mut view, &sources, Command::JoinWithCode);
    assert_eq!(view.trust, None);
    assert_eq!(view.join.as_ref().expect("the dialog").code, "");

    // And while another code is joined with: the new one can be, too.
    write(&mut view, &code());
    assert_eq!(go(&mut view, &sources, Command::ContinueJoin).len(), 1);
    assert!(view.joining.is_under_way());
    go(&mut view, &sources, Command::JoinWithCode);
    assert!(!view.joining.is_under_way());
    write(&mut view, &code());
    assert_eq!(go(&mut view, &sources, Command::ContinueJoin).len(), 1);
}

/// A key asked about for a party of the list is another matter: the engine
/// waits for its answer.
#[test]
fn a_dialog_that_is_opened_leaves_the_question_of_a_listed_party() {
    let sources = sources(vec![(1, "Night Shift", None)]);
    let mut view = ViewState::new(true, "Mila");
    let result = trust_needed();
    let ended = Outcome::Connect { party: 1, result };
    settle(&mut view, &sources, ended, NOW);
    go(&mut view, &sources, Command::JoinWithCode);
    assert!(view.trust.is_some() && view.join.is_some());
}

/// How a join is given up: "back" and "Join a party" again, or a second link,
/// which opens the dialog anew at once.
const WAYS_TO_GIVE_UP: [&[Command]; 2] = [
    &[Command::CancelJoin, Command::JoinWithCode],
    &[Command::JoinWithCode],
];

/// A second join under way, with `code`, after the first was given up. The
/// number of the first.
fn second_join(give_up: &[Command], second: &str) -> (ViewState, Sources, u32) {
    let sources = sources(vec![]);
    let mut view = ViewState::new(true, "Mila");
    go(&mut view, &sources, Command::JoinWithCode);
    write(&mut view, &code());
    let first = sent(&go(&mut view, &sources, Command::ContinueJoin));
    for command in give_up {
        go(&mut view, &sources, command.clone());
    }
    write(&mut view, second);
    let number = sent(&go(&mut view, &sources, Command::ContinueJoin));
    assert_ne!(number, first);
    (view, sources, first)
}

fn sent(effects: &[Effect]) -> u32 {
    match effects {
        [Effect::Join(target)] => target.number,
        other => panic!("a join was expected, not {other:?}"),
    }
}

#[test]
fn the_late_answer_of_a_join_given_up_is_not_that_of_the_next() {
    let other = join_code(Some("B9RLC-5WD7N")).to_code().as_str().to_owned();
    for give_up in WAYS_TO_GIVE_UP {
        for second in [code(), other.clone()] {
            for late in [
                Connected::Failed("Nothing answers there.".to_owned()),
                Connected::Session { party: Some(1) },
                Connected::KeyChanged(KeyChange {
                    trusted: NamedKey::Hash(KeyHash::of(&key(1))),
                    presented_key: key(2),
                    pinned_at: None,
                }),
                trust_needed(),
            ] {
                let (mut view, _, first) = second_join(give_up, &second);
                let before = view.clone();
                let asked = matches!(late, Connected::TrustNeeded { .. });
                let ended = Outcome::Join {
                    number: first,
                    result: late,
                };
                let effects = settle(&mut view, &one_party(), ended, NOW);
                assert_eq!(view, before, "the second join goes on as it was");
                // A key somebody would have to judge is turned down.
                assert_eq!(effects.len(), usize::from(asked));

                // And its own answer is taken.
                let session = Connected::Session { party: Some(1) };
                join_ended(&mut view, &one_party(), session);
                assert_eq!((view.view, &view.join), (View::Party(PartyId(1)), &None));
            }
        }
    }
}

/// An answer is taken once: a second one with the same number is of nothing
/// the user waits for.
#[test]
fn a_join_ends_once() {
    let (mut view, sources, _) = second_join(WAYS_TO_GIVE_UP[1], &code());
    join_ended(&mut view, &sources, Connected::Failed("No.".to_owned()));
    let after = view.clone();
    let session = Connected::Session { party: Some(1) };
    join_ended(&mut view, &one_party(), session);
    assert_eq!(view, after);
}
