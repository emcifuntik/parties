//! A join code that the party does not make.

use parties_core::RequestError;
use parties_perm::Permissions;

use super::super::effect::Outcome;
use super::super::testing::{NOW, one_party};
use super::*;
use crate::model::ToastKind;

/// The server answers a party without a public address with "failed
/// precondition". The dialog has closed by then, and what is left is the
/// notice that says why.
#[test]
fn a_party_without_an_address_leaves_the_reason_and_no_dialog() {
    let mut sources = one_party();
    sources.sessions[0].data.server_permissions = Permissions::ALL;
    let mut view = ViewState::new(true, "Mila");
    show_party(&mut view, 1);
    route(&mut view, &sources, Command::CreatePartyJoinCode, NOW);
    assert!(matches!(view.prompt, Some(Prompt::JoinCode(_))));

    let mut effects = route(&mut view, &sources, Command::AcceptPrompt, NOW);
    let Some(Effect::Request(ask)) = effects.pop() else {
        panic!("the party is asked for a code");
    };
    let refused = Outcome::Request {
        party: ask.party,
        failed: ask.failed,
        then: ask.then,
        result: Err(RequestError::FailedPrecondition {
            message: "the public address is not set".to_owned(),
        }),
    };
    assert!(settle(&mut view, &sources, refused, NOW).is_empty());
    assert_eq!(view.prompt, None);
    let said: Vec<_> = view.toasts.iter().map(|entry| &entry.toast).collect();
    assert_eq!(said.len(), 1);
    assert_eq!(said[0].kind, ToastKind::Failed);
    assert_eq!(said[0].text, msg::error_no_join_codes());
}
