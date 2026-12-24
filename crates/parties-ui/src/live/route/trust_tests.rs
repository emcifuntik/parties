//! The questions about the key of a party of the list, and what an answer to
//! one is worth.

use parties_core::{KeyChange, NamedKey};
use parties_identity::KeyHash;
use parties_store::Timestamp;

use super::super::effect::{Connected, Outcome};
use super::super::testing::{
    KEY_WORDS, NOW, join_code, join_ended, key, one_party, sources, trust_needed,
};
use super::*;
use crate::model::{JoinServer, TrustKind};

fn go(view: &mut ViewState, sources: &Sources, command: Command) -> Vec<Effect> {
    route(view, sources, command, NOW)
}

/// "Trust", of a user who was shown `key`.
fn trusts(key: &str) -> Command {
    Command::TrustParty(key.to_owned())
}

fn answer(words: &str, accept: bool, remember: bool) -> Effect {
    Effect::AnswerTrust {
        words: words.to_owned(),
        accept,
        remember,
    }
}

/// The connect to a party of the list ended with `result`.
fn connect_ended(view: &mut ViewState, sources: &Sources, party: u64, result: Connected) {
    let outcome = Outcome::Connect { party, result };
    assert!(settle(view, sources, outcome, NOW).is_empty());
}

/// The party of the list presents another key than the pinned one.
fn changed_key() -> Connected {
    Connected::KeyChanged(KeyChange {
        trusted: NamedKey::Key(key(1)),
        presented_key: key(2),
        pinned_at: None,
    })
}

/// "Join" was pressed with a code of the party at night.example.org, and a
/// party of the list at another address connects meanwhile.
fn joining_beside_a_listed_party() -> (ViewState, Sources) {
    let mut sources = sources(vec![(1, "Night Shift", None), (2, "Cinema", None)]);
    "night.example.org:7800".clone_into(&mut sources.client.parties[0].address);
    "cinema.example.org:7800".clone_into(&mut sources.client.parties[1].address);
    let mut view = ViewState::new(true, "Mila");
    go(&mut view, &sources, Command::RetryParty(PartyId(2)));
    go(&mut view, &sources, Command::JoinWithCode);
    write_code(&mut view);
    (view, sources)
}

fn write_code(view: &mut ViewState) {
    let code = join_code(Some("K7QMD-4XR2P")).to_code().as_str().to_owned();
    view.join.as_mut().expect("the dialog").code = code.into();
}

/// The question of [`trust_needed`], of the party at another address.
fn cinema_asks() -> Connected {
    Connected::TrustNeeded {
        words: KEY_WORDS.to_owned(),
        address: "cinema.example.org:7800".to_owned(),
        name: String::new(),
    }
}

#[test]
fn a_changed_key_is_shown_and_cannot_be_trusted_here() {
    let sources = sources(vec![(1, "Night Shift", None)]);
    let mut view = ViewState::new(true, "Mila");
    go(
        &mut view,
        &sources,
        Command::ShowView(View::Party(PartyId(1))),
    );
    let change = KeyChange {
        trusted: NamedKey::Key(key(1)),
        presented_key: key(2),
        pinned_at: Some(Timestamp::from_unix_millis(1_773_446_400_000)),
    };
    settle(
        &mut view,
        &sources,
        Outcome::Connect {
            party: 1,
            result: Connected::KeyChanged(change),
        },
        NOW,
    );
    let trust = view.trust.clone().expect("the dialog is open");
    assert_eq!(trust.party_name, "Night Shift");
    match &trust.kind {
        TrustKind::KeyChanged {
            known,
            trusted_since,
            presented,
        } => {
            assert_eq!(
                Some(known.clone()),
                change.pinned_words().map(|words| words.to_string())
            );
            assert_eq!(presented, &change.presented_words().to_string());
            assert_ne!(known, presented);
            assert_eq!(trusted_since, "14 Mar 2026");
        }
        other => panic!("a changed key was expected, not {other:?}"),
    }
    assert!(view.unreachable.contains(&1));
    // There is no "trust it anyway", whichever key is named.
    for words in [change.presented_words(), key(1).fingerprint().words()] {
        assert!(go(&mut view, &sources, trusts(&words.to_string())).is_empty());
        assert!(view.trust.is_some());
    }
    // Closing it answers no prompt: the engine waits with none.
    assert!(go(&mut view, &sources, Command::CancelTrust).is_empty());
    assert_eq!(view.trust, None);
}

#[test]
fn a_party_of_the_list_without_a_pin_asks_and_then_opens() {
    let sources = sources(vec![(1, "Night Shift", None)]);
    let mut view = ViewState::new(true, "Mila");
    go(
        &mut view,
        &sources,
        Command::ShowView(View::Party(PartyId(1))),
    );
    settle(
        &mut view,
        &sources,
        Outcome::Connect {
            party: 1,
            result: trust_needed(),
        },
        NOW,
    );
    assert_eq!(view.trust.as_ref().unwrap().party_name, "Night Shift");
    assert_eq!(
        go(&mut view, &sources, trusts(KEY_WORDS)),
        [answer(KEY_WORDS, true, true)]
    );
    settle(
        &mut view,
        &one_party(),
        Outcome::Connect {
            party: 1,
            result: Connected::Session { party: Some(1) },
        },
        NOW,
    );
    assert_eq!(view.view, View::Party(PartyId(1)));
}

/// A turn nobody pressed anything for puts another question in the place of
/// the one the window still draws.
#[test]
fn a_press_for_a_key_that_is_not_asked_about_any_more_trusts_nothing() {
    const NEXT: &str = "cobalt meadow signal harbor violet stone";
    let sources = sources(vec![(1, "Night Shift", None), (2, "Cinema", None)]);
    let mut view = ViewState::new(true, "Mila");
    connect_ended(&mut view, &sources, 1, trust_needed());
    let next = Connected::TrustNeeded {
        words: NEXT.to_owned(),
        address: "cinema.example.org:7800".to_owned(),
        name: String::new(),
    };
    connect_ended(&mut view, &sources, 2, next);
    let asked = view.trust.clone();
    assert!(go(&mut view, &sources, trusts(KEY_WORDS)).is_empty());
    assert_eq!(view.trust, asked, "the question on show stays open");
    assert_eq!(
        go(&mut view, &sources, trusts(NEXT)),
        [answer(NEXT, true, true)]
    );

    // And the other way round: the key of a code was on show.
    let (mut view, sources) = joining_beside_a_listed_party();
    go(&mut view, &sources, Command::ContinueJoin);
    let hash = KeyHash::of(&key(1));
    let result = Connected::CodeNamesNewKey {
        known: key(2).fingerprint(),
        named: NamedKey::Hash(hash),
    };
    join_ended(&mut view, &sources, result);
    connect_ended(&mut view, &sources, 2, cinema_asks());
    assert!(go(&mut view, &sources, trusts(&hash.to_string())).is_empty());
    assert!(view.trust.is_some());
}

/// A link was opened while a party of the list connects: its question lies
/// over the join dialog, and neither answer is one of the dialog's.
#[test]
fn an_answer_about_a_listed_party_begins_no_join() {
    for answer in [trusts(KEY_WORDS), Command::CancelTrust] {
        let (mut view, sources) = joining_beside_a_listed_party();
        connect_ended(&mut view, &sources, 2, cinema_asks());
        assert_eq!(go(&mut view, &sources, answer.clone()).len(), 1);
        join_upkeep(&mut view);
        assert!(!view.joining.is_under_way(), "{answer:?}");
        assert!(wanted_lookup(&view).is_some(), "{answer:?}");
        let session = Connected::Session { party: Some(2) };
        connect_ended(&mut view, &sources, 2, session);

        // The dialog was not opened anew, and "Join" joins.
        let effects = go(&mut view, &sources, Command::ContinueJoin);
        assert!(matches!(&effects[..], [Effect::Join(_)]), "{answer:?}");
    }
}

/// A join is under way when the question about a party of the list comes over
/// it: whatever the user answers, the join is still theirs.
#[test]
fn an_answer_about_a_listed_party_gives_no_join_up() {
    for (question, answer) in [
        (cinema_asks(), trusts(KEY_WORDS)),
        (cinema_asks(), Command::CancelTrust),
        (changed_key(), Command::CancelTrust),
    ] {
        let (mut view, sources) = joining_beside_a_listed_party();
        go(&mut view, &sources, Command::ContinueJoin);
        connect_ended(&mut view, &sources, 2, question);
        go(&mut view, &sources, answer.clone());
        assert_eq!(view.trust, None);
        assert_eq!(
            view.join.as_ref().expect("the dialog").server,
            JoinServer::Joining
        );
        let same = view.clone();

        // It succeeds: the window enters the party.
        let session = Connected::Session { party: Some(1) };
        assert!(join_ended(&mut view, &one_party(), session).is_empty());
        assert_eq!((view.view, &view.join), (View::Party(PartyId(1)), &None));

        // Or it fails, and the dialog says why.
        let mut view = same;
        join_ended(&mut view, &sources, Connected::Failed("No.".to_owned()));
        let dialog = view.join.as_ref().expect("the dialog stays");
        assert_eq!(dialog.error.as_deref(), Some("No."), "{answer:?}");
    }
}

/// The join ends while the question about another party is still open.
#[test]
fn a_join_that_ends_leaves_the_question_about_another_party_open() {
    for result in [
        Connected::Failed("No.".to_owned()),
        Connected::JoinRequired {
            server_key: key(1),
            name: "Night Shift".to_owned(),
        },
        Connected::Session { party: Some(1) },
    ] {
        let (mut view, sources) = joining_beside_a_listed_party();
        go(&mut view, &sources, Command::ContinueJoin);
        connect_ended(&mut view, &sources, 2, cinema_asks());
        assert!(join_ended(&mut view, &sources, result.clone()).is_empty());
        assert!(view.trust.is_some(), "{result:?}");
    }

    // The question about the very party the code let the user into is
    // settled: the code named its key.
    let (mut view, sources) = joining_beside_a_listed_party();
    go(&mut view, &sources, Command::ContinueJoin);
    connect_ended(&mut view, &sources, 1, trust_needed());
    let session = Connected::Session { party: Some(1) };
    assert_eq!(
        join_ended(&mut view, &sources, session),
        [answer(KEY_WORDS, false, false)]
    );
    assert_eq!(view.trust, None);
}

/// The engine does not wait with the prompt any more: a notice says so, and
/// the join dialog, which has no part in it, is left alone.
#[test]
fn a_key_trusted_too_late_is_said_in_a_notice() {
    let (mut view, sources) = joining_beside_a_listed_party();
    go(&mut view, &sources, Command::ContinueJoin);
    let dialog = view.join.clone();
    settle(&mut view, &sources, Outcome::TrustTooLate, NOW);
    assert_eq!(view.toasts.len(), 1);
    assert_eq!(view.toasts[0].toast.text, msg::trust_too_late());
    assert_eq!(view.join, dialog);
    assert!(view.joining.is_under_way());
}
