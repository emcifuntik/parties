//! What must not leave the window as text is in no `Debug` output: not of the
//! state, and not of what goes out and comes back.

use core::fmt::Debug;

use parties_identity::pin::Pin;
use parties_proto::v2;

use super::super::effect::{Answer, JoinTarget, KeyOutcome, KeyRequestId, Looked, Outcome};
use super::super::project::project;
use super::super::target;
use super::super::testing::{NOW, created_code, one_party};
use super::super::view::{JoinLine, Owned};
use super::*;
use crate::model::{
    BackupPhrase, CheckedPhrase, JoinQr, KeyPin, KeyReply, PinAsked, RestoreIdentity, TypedPin,
};
use crate::view_model::ShellModel;

/// Twelve words that are in no text of the application.
const PHRASE: [&str; 12] = [
    "amberz", "vesselz", "orbitz", "lunarz", "candlez", "riverz", "cobaltz", "meadowz", "signalz",
    "harborz", "violetz", "stonez",
];
const PIN: &str = "918273645";

fn words() -> Vec<String> {
    PHRASE.map(str::to_owned).to_vec()
}

fn pin() -> Pin {
    Pin::new(PIN.to_owned())
}

fn code() -> String {
    created_code("K7QMD-4XR2P")
}

/// A code goes by any of its parts: where the host is said beside it, what
/// stands before and behind is still the secret's.
fn assert_hides(what: &dyn Debug) {
    let code = code();
    let (start, end) = (&code[..12], &code[code.len() - 12..]);
    let secrets = PHRASE
        .iter()
        .copied()
        .chain([PIN, "K7QMD", "4XR2P", start, end]);
    for printed in [format!("{what:?}"), format!("{what:#?}")] {
        for secret in secrets.clone() {
            assert!(!printed.contains(secret), "{secret} is in {printed}");
        }
    }
}

/// A window with a code in the join dialog and one that was just made, and
/// with `step` and `dialog` on top.
fn window(
    step: Option<Onboarding>,
    dialog: Option<KeyDialog>,
    prompt: Option<Prompt>,
) -> ViewState {
    let mut view = ViewState::new(true, "Mila");
    join::open(&mut view, &one_party());
    view.join.as_mut().expect("the dialog").code = code().into();
    view.join_line = Some(JoinLine {
        address: code().into(),
        from_connect: false,
    });
    view.join_unasked = Some(code().into());
    view.admin.created = Some(made());
    view.onboarding = step;
    view.key_dialog = dialog;
    view.prompt = prompt;
    view
}

fn made() -> NewJoinCode {
    let mut made = NewJoinCode::draft(RoleId(4), "7 days");
    made.code = code().into();
    made.link = link().into();
    made
}

fn link() -> String {
    format!(
        "parties://night.example.org/j/K7QMD-4XR2P#h={}",
        &code()[20..]
    )
}

fn restoring() -> RestoreIdentity {
    RestoreIdentity {
        phrase: PHRASE.join(" ").into(),
        asking: Some(words().into()),
        checked: Some(CheckedPhrase {
            words: words().into(),
            fingerprint: "71:08:BB:6E".to_owned(),
        }),
        ..RestoreIdentity::new()
    }
}

#[test]
fn no_state_of_the_window_prints_a_phrase_a_pin_or_a_join_code() {
    let backup = BackupPhrase {
        words: words().into(),
        written: false,
        in_passkey: false,
    };
    let asked = KeyPin::new(PinAsked::First, 3, 1);
    let qr = JoinQr {
        link: link().into(),
        party: "Night Shift".to_owned(),
        validity: String::new(),
    };
    let sources = one_party();
    for view in [
        window(Some(Onboarding::Backup(backup)), None, None),
        window(Some(Onboarding::Restore(restoring())), None, None),
        window(None, Some(KeyDialog::RecoveryPhrase(words().into())), None),
        window(None, Some(KeyDialog::Pin(asked)), None),
        window(None, None, Some(Prompt::JoinCode(made()))),
        window(None, None, Some(Prompt::JoinQr(qr))),
    ] {
        let mut view = view;
        // On its way to the key, for the one turn.
        view.keys.typed = Some(TypedPin::Pin(pin()));
        view.front = Some(1);
        view.view = View::Party(PartyId(1));
        view.party_settings = Some(PartySettingsPage::JoinCodes);
        let state = project(&sources, &view, NOW);
        assert!(state.join.is_some());
        assert_hides(&view);
        assert_hides(&state);
        assert_hides(&Owned::of(&state));
        // What the MCP tool `app_state` prints.
        let shown = ShellModel::new(state.clone()).snapshot();
        assert_eq!(shown.join, state.join, "the state itself holds the code");
        assert_hides(&shown);
    }
}

#[test]
fn nothing_that_goes_out_or_comes_back_prints_them() {
    let phrase = || PHRASE.join(" ").into();
    let made = v2::CreateJoinCodeResult {
        join_code: None,
        code: code(),
    };
    let request = KeyRequestId::NONE.next();
    let answer = |reply| Effect::AnswerKey { request, reply };
    let key_came = |came| Outcome::Key { request, came };
    let lookup = target::lookup(&code()).expect("a whole code");
    let sent = [
        Effect::Join(JoinTarget {
            number: 1,
            code: code().into(),
            name: None,
            new_key: false,
        }),
        Effect::CheckPhrase { phrase: phrase() },
        Effect::RestoreIdentity { phrase: phrase() },
        Effect::RestoreSecret { phrase: phrase() },
        Effect::Copy {
            text: phrase(),
            said: String::new(),
        },
        answer(KeyReply::Pin(pin())),
        answer(KeyReply::NewPin(pin())),
    ];
    let came = [
        Outcome::IdentityCreated {
            words: words().into(),
        },
        Outcome::PhraseChecked {
            words: words().into(),
            read: Err(String::new()),
        },
        key_came(KeyOutcome::Created {
            words: Some(words().into()),
        }),
        key_came(KeyOutcome::Words(words().into())),
        Outcome::RecoveryPhrase(Ok(words().into())),
        Outcome::Looked {
            address: code().into(),
            found: Looked::Nobody,
        },
    ];
    assert_hides(&sent);
    assert_hides(&came);
    assert_hides(&Answer::JoinCode(made.into()));
    // It says who is asked, by the hash of their key, which a code ends
    // with: that is no secret, and the rest of the code is.
    let printed = format!("{lookup:?}");
    assert!(!printed.contains(&code()[..12]) && !printed.contains("K7QMD"));
}
