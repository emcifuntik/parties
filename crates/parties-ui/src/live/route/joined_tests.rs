//! The join dialog from its one field to the party: what is sent, and what
//! each end of the connect does.

use parties_core::{KeyChange, NamedKey};
use parties_identity::KeyHash;
use parties_store::Timestamp;

use super::super::effect::{Connected, JoinTarget};
use super::super::testing::{
    KEY_WORDS, NOW, join_code, join_ended, key, one_party, sources, trust_needed,
};
use super::*;
use crate::model::{JoinHolds, JoinServer, TrustKind};

fn go(view: &mut ViewState, sources: &Sources, command: Command) -> Vec<Effect> {
    route(view, sources, command, NOW)
}

/// The join code of Night Shift as a person is handed it.
fn night_code() -> String {
    join_code(Some("K7QMD-4XR2P")).to_code().as_str().to_owned()
}

#[test]
fn the_join_dialog_takes_one_code_and_joins_with_it_alone() {
    let sources = sources(vec![]);
    let mut view = ViewState::new(true, "Mila");
    // Home has no field of its own: the dialog opens empty.
    go(&mut view, &sources, Command::JoinWithCode);
    let dialog = view.join.clone().expect("the dialog is open");
    assert_eq!((dialog.code.as_str(), dialog.name.as_str()), ("", "Mila"));
    assert_eq!(dialog.holds, JoinHolds::Nothing);

    // Less than a code joins nothing, and so does what is none: what is
    // wrong stands under the field, and nothing is sent.
    view.join.as_mut().unwrap().code = "FRE0g".to_owned().into();
    assert!(go(&mut view, &sources, Command::ContinueJoin).is_empty());
    assert_eq!(view.join.as_ref().unwrap().holds, JoinHolds::Unfinished);
    assert!(!view.joining.is_under_way());
    let other_start = format!("Q{}", &night_code()[1..]);
    for (text, said) in [
        ("night.example.org", super::super::target::an_address()),
        (other_start.as_str(), super::super::target::other_start()),
    ] {
        view.join.as_mut().unwrap().code = text.to_owned().into();
        assert!(go(&mut view, &sources, Command::ContinueJoin).is_empty());
        assert_eq!(
            view.join.as_ref().unwrap().holds,
            JoinHolds::Invalid {
                reason: said.to_owned()
            }
        );
        assert!(!view.joining.is_under_way());
    }

    // Case is part of a code: typed back in lower case it is none.
    let code = night_code();
    view.join.as_mut().unwrap().code = code.to_lowercase().into();
    assert!(go(&mut view, &sources, Command::ContinueJoin).is_empty());
    assert!(matches!(
        view.join.as_ref().unwrap().holds,
        JoinHolds::Invalid { .. }
    ));

    // A whole code, as a message wrapped it and with a space around it:
    // it is all the dialog needs.
    let wrapped = format!("{}\n{}", &code[..25], &code[25..]);
    view.join.as_mut().unwrap().code = format!(" {wrapped} ").into();
    let effects = go(&mut view, &sources, Command::ContinueJoin);
    assert_eq!(
        effects,
        [Effect::Join(JoinTarget {
            number: 1,
            code: wrapped.into(),
            name: None,
            new_key: false,
        })]
    );
    let dialog = view.join.as_ref().unwrap();
    assert_eq!(
        dialog.holds,
        JoinHolds::Party {
            address: "night.example.org:7800".to_owned(),
            admits: true,
        }
    );
    assert_eq!(
        (dialog.error.as_ref(), &dialog.server),
        (None, &JoinServer::Joining)
    );
    // One attempt at a time.
    assert!(go(&mut view, &sources, Command::ContinueJoin).is_empty());
    // The code is a credential: it is in no debug output of the effect.
    assert!(!format!("{effects:?}").contains(&code[..11]));

    go(&mut view, &sources, Command::CancelJoin);
    assert_eq!(view.join, None);
}

#[test]
fn a_name_for_this_party_only_goes_with_the_join() {
    let sources = sources(vec![]);
    let mut view = ViewState::new(true, "Mila");
    go(&mut view, &sources, Command::JoinWithCode);
    let dialog = view.join.as_mut().unwrap();
    dialog.code = night_code().into();
    dialog.name = " Night Owl ".to_owned();
    match &go(&mut view, &sources, Command::ContinueJoin)[..] {
        [Effect::Join(target)] => {
            assert_eq!(target.name.as_deref(), Some("Night Owl"));
            assert_eq!(target.code, night_code());
        }
        other => panic!("a join was expected, not {other:?}"),
    }
}

/// A join dialog that has just been sent off.
fn joining() -> (ViewState, Sources) {
    let sources = sources(vec![]);
    let mut view = ViewState::new(true, "Mila");
    go(&mut view, &sources, Command::JoinWithCode);
    view.join.as_mut().unwrap().code = night_code().into();
    assert_eq!(go(&mut view, &sources, Command::ContinueJoin).len(), 1);
    (view, sources)
}

#[test]
fn a_join_code_leads_into_its_party_without_a_question_about_the_key() {
    let (mut view, _) = joining();
    // The party admits the session: the window enters it. Nobody was
    // asked to compare anything.
    let connected = one_party();
    let effects = join_ended(&mut view, &connected, Connected::Session { party: Some(1) });
    assert!(effects.is_empty());
    assert_eq!(view.trust, None);
    assert_eq!(view.view, View::Party(PartyId(1)));
    assert_eq!(view.front, Some(1));
    assert_eq!(view.join, None);
}

/// The server at the address of the code presents another key than the
/// code names: the dialog says that it is the key, and that nothing was
/// sent. No dialog offers to trust the other key.
#[test]
fn a_server_with_another_key_than_the_code_names_is_refused_in_words() {
    let (mut view, sources) = joining();
    let change = KeyChange {
        // The key came with the code, named by its hash: the client had
        // no pin for it, and never held the key.
        trusted: NamedKey::Hash(KeyHash::of(&key(1))),
        presented_key: key(2),
        pinned_at: None,
    };
    assert!(change.came_with_the_code());
    assert_eq!(change.pinned_words(), None);
    let effects = join_ended(&mut view, &sources, Connected::KeyChanged(change));
    assert!(effects.is_empty());
    assert_eq!(view.trust, None, "nothing to trust, and nothing to compare");
    let dialog = view.join.as_ref().expect("the join dialog stays");
    assert_eq!(dialog.error.as_deref(), Some(join::other_key()));
    assert!(join::other_key().contains("another key than this join code names"));
    assert!(join::other_key().contains("Nothing was sent"));
    assert_eq!(dialog.server, JoinServer::Unknown);
    assert!(!view.joining.is_under_way());
    assert_eq!(view.view, View::Home);

    // The code names the key the client has pinned for a party of its
    // list, and the server presents another: that is the changed key of a
    // saved party, and has its own dialog.
    let (mut view, sources) = joining();
    let change = KeyChange {
        trusted: NamedKey::Key(key(1)),
        pinned_at: Some(Timestamp::from_unix_millis(1_773_446_400_000)),
        ..change
    };
    assert!(!change.came_with_the_code());
    join_ended(&mut view, &sources, Connected::KeyChanged(change));
    let trust = view.trust.clone().expect("the dialog of a changed key");
    let TrustKind::KeyChanged { known, .. } = &trust.kind else {
        panic!("a changed key was expected, not {:?}", trust.kind);
    };
    assert_eq!(
        known,
        &key(1).fingerprint().words().to_string(),
        "the pin is a whole key, and has its words"
    );
    assert_eq!(trust.address, "night.example.org:7800");
    assert_eq!(view.join, None);
}

/// A join code pasted on purpose names another key than the one this
/// device trusts for the party at its address: both keys are shown, and
/// "Trust the new key" joins with the code again, letting the pin give
/// way. Cancel leaves the pin and the dialog as they were.
#[test]
fn a_code_that_names_a_new_key_offers_to_trust_it() {
    let (mut view, _) = joining();
    let sources = sources(vec![(1, "Night", None)]);
    let named = KeyHash::of(&key(1));
    let effects = join_ended(
        &mut view,
        &sources,
        Connected::CodeNamesNewKey {
            known: key(2).fingerprint(),
            named: NamedKey::Hash(named),
        },
    );
    assert!(effects.is_empty(), "nothing is trusted without the user");
    let trust = view.trust.clone().expect("the question");
    assert_eq!(trust.party_name, "Night");
    assert_eq!(trust.address, "night.example.org:7800");
    assert_eq!(
        trust.kind,
        TrustKind::NewKeyInCode {
            known: key(2).fingerprint().words().to_string(),
            named: named.to_string(),
        }
    );
    assert!(view.join.is_some(), "the join dialog stays under it");
    assert!(!view.joining.is_under_way());

    // Cancel: nothing is sent, and the code stays in the dialog.
    assert!(go(&mut view, &sources, Command::CancelTrust).is_empty());
    assert_eq!(view.trust, None);
    assert_eq!(view.join.as_ref().unwrap().code, night_code());

    // "Join" again, and yes: the same code, this time letting the pin
    // give way.
    assert_eq!(go(&mut view, &sources, Command::ContinueJoin).len(), 1);
    join_ended(
        &mut view,
        &sources,
        Connected::CodeNamesNewKey {
            known: key(2).fingerprint(),
            named: NamedKey::Hash(named),
        },
    );
    assert_eq!(
        go(&mut view, &sources, Command::TrustParty(named.to_string())),
        [Effect::Join(JoinTarget {
            number: 3,
            code: night_code().into(),
            name: None,
            new_key: true,
        })]
    );
    assert_eq!(view.trust, None);
    assert!(view.joining.is_under_way());
}

/// A join code never leaves a key for the user to judge. Should the engine
/// ask all the same, the key is turned down and the dialog says so.
#[test]
fn a_question_about_a_key_is_never_put_to_someone_who_joins_with_a_code() {
    let (mut view, sources) = joining();
    let effects = join_ended(&mut view, &sources, trust_needed());
    assert_eq!(
        effects,
        [Effect::AnswerTrust {
            words: KEY_WORDS.to_owned(),
            accept: false,
            remember: false
        }]
    );
    assert_eq!(view.trust, None);
    assert!(view.join.as_ref().expect("the dialog").error.is_some());
    assert!(!view.joining.is_under_way());
}

#[test]
fn a_code_the_party_refuses_is_said_in_the_dialog() {
    let (mut view, sources) = joining();
    join_ended(
        &mut view,
        &sources,
        Connected::JoinRequired {
            server_key: key(1),
            name: "Night Shift".to_owned(),
        },
    );
    let dialog = view.join.clone().expect("the join dialog stays");
    assert_eq!(dialog.code, night_code());
    assert_eq!(
        dialog.server,
        JoinServer::Found {
            name: "Night Shift".to_owned(),
            online: None,
            needs_code: false,
        }
    );
    assert_eq!(
        dialog.error.as_deref(),
        Some("This code was already used or has expired.")
    );
    // Another code is another attempt.
    view.join.as_mut().unwrap().code = join_code(Some("B9RLC-5WD7N"))
        .to_code()
        .as_str()
        .to_owned()
        .into();
    assert!(matches!(
        &go(&mut view, &sources, Command::ContinueJoin)[..],
        [Effect::Join(_)]
    ));

    // A code that only says where the party is, at a party that asks new
    // people for a join code: the refusal says what is missing.
    let mut view = ViewState::new(true, "Mila");
    go(&mut view, &sources, Command::JoinWithCode);
    view.join.as_mut().unwrap().code = join_code(None).to_code().as_str().to_owned().into();
    assert_eq!(go(&mut view, &sources, Command::ContinueJoin).len(), 1);
    assert_eq!(
        view.join.as_ref().unwrap().holds,
        JoinHolds::Party {
            address: "night.example.org:7800".to_owned(),
            admits: false,
        }
    );
    join_ended(
        &mut view,
        &sources,
        Connected::JoinRequired {
            server_key: key(1),
            name: "Night Shift".to_owned(),
        },
    );
    let dialog = view.join.as_ref().expect("the join dialog stays");
    assert_eq!(
        dialog.error.as_deref(),
        Some("This party needs a join code that admits you.")
    );
    assert_eq!(
        dialog.server,
        JoinServer::Found {
            name: "Night Shift".to_owned(),
            online: None,
            needs_code: true,
        }
    );
}

#[test]
fn a_join_the_user_gave_up_opens_nothing_when_it_ends() {
    // The party lets the session in after the dialog was closed: it is in
    // the list, and the window stays where it is.
    let (mut view, sources) = joining();
    go(&mut view, &sources, Command::CancelJoin);
    let effects = join_ended(
        &mut view,
        &one_party(),
        Connected::Session { party: Some(1) },
    );
    assert!(effects.is_empty());
    assert_eq!((view.view, view.front), (View::Home, None));

    // A key that turns up for a dialog that is gone is turned down.
    let (mut view, sources) = joining();
    go(&mut view, &sources, Command::CancelJoin);
    let effects = join_ended(&mut view, &sources, trust_needed());
    assert_eq!(
        effects,
        [Effect::AnswerTrust {
            words: KEY_WORDS.to_owned(),
            accept: false,
            remember: false
        }]
    );
    assert_eq!((view.trust.as_ref(), view.join.as_ref()), (None, None));

    // And a failure is said nowhere.
    let (mut view, sources) = joining();
    go(&mut view, &sources, Command::CancelJoin);
    join_ended(
        &mut view,
        &sources,
        Connected::Failed("Nothing answers at the address of this party.".to_owned()),
    );
    assert_eq!(view.join, None);
    assert!(view.toasts.is_empty());
}

#[test]
fn a_join_that_fails_says_why_in_the_dialog() {
    let (mut view, sources) = joining();
    join_ended(
        &mut view,
        &sources,
        Connected::Failed("Nothing answers at the address of this party.".to_owned()),
    );
    let dialog = view.join.as_ref().unwrap();
    assert_eq!(
        dialog.error.as_deref(),
        Some("Nothing answers at the address of this party.")
    );
    assert_eq!(dialog.server, JoinServer::Unknown);
    assert!(view.toasts.is_empty());
}
