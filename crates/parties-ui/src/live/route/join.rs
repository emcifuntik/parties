//! The join dialog and its "Join": the party the code in its field names is
//! connected to, with the hash of the code as what the server's key must
//! have and the secret of the code as what admits. And how that connect
//! ends: for the one the user waits for, and for one they gave up.

use parties_core::NamedKey;
use parties_identity::KeyHash;

use super::super::effect::{Connected, Effect, JoinTarget};
use super::super::source::Sources;
use super::super::target;
use super::super::view::{JoinLine, ViewState};
use super::{show_party, trust};
use crate::model::{JoinDialog, JoinHolds, JoinServer, Secret, TrustDialog, TrustKind};
use crate::msg;

/// Opens the join dialog with its field empty: Home has no field of its
/// own, the code is pasted into the dialog's.
///
/// One that was open is over, whatever it waited for: a link may take its
/// place while a connect is under way or a key is asked about.
pub(super) fn open(view: &mut ViewState, sources: &Sources) {
    view.joining.give_up();
    if let Some(TrustDialog {
        kind: TrustKind::NewKeyInCode { .. },
        ..
    }) = view.trust
    {
        view.trust = None;
    }
    view.join = Some(empty(sources));
    ask_anew(view);
}

/// The join dialog with nothing in its field.
fn empty(sources: &Sources) -> JoinDialog {
    JoinDialog {
        code: Secret::default(),
        holds: JoinHolds::Nothing,
        server: JoinServer::Unknown,
        name: sources.client.settings.account.display_name.clone(),
        error: None,
    }
}

/// What the dialog said about its party is over: the party is asked about
/// anew, also for a code it was asked about before.
pub(super) fn ask_anew(view: &mut ViewState) {
    if let Some(dialog) = &mut view.join {
        dialog.server = JoinServer::Unknown;
    }
    view.join_line = None;
    view.join_asks = view.join_asks.wrapping_add(1);
}

/// Joins with the code in the dialog; with `new_key`, the user chose the key
/// the code names over the one this device trusts for the party at its
/// address.
pub(super) fn go_on(view: &mut ViewState, sources: &Sources, new_key: bool) -> Vec<Effect> {
    if view.joining.is_under_way() {
        // One attempt at a time.
        return Vec::new();
    }
    let Some(dialog) = &mut view.join else {
        return Vec::new();
    };
    dialog.holds = target::holds(&dialog.code);
    dialog.error = None;
    if !dialog.holds.is_party() {
        // What is wrong with the text stands under the field already: a
        // typing mistake is told here, and nothing is sent anywhere.
        return Vec::new();
    }
    dialog.server = JoinServer::Joining;
    let name = dialog.name.trim();
    vec![Effect::Join(JoinTarget {
        number: view.joining.begin(),
        code: dialog.code.trim().to_owned().into(),
        // The name of the profile is what the client signs in with anyway.
        name: Some(name.to_owned()).filter(|name| {
            !name.is_empty() && *name != sources.client.settings.account.display_name
        }),
        new_key,
    })]
}

/// "Trust the new key", of a user who was shown `named`: the code is joined
/// with again, and the pin gives way to its key once the server proved it.
/// The key that was shown is the only one that is trusted: with the code of
/// another in the field nothing is.
pub(super) fn with_new_key(view: &mut ViewState, sources: &Sources, named: &str) -> Vec<Effect> {
    let names_it = view.join.as_ref().is_some_and(|dialog| {
        target::lookup(&dialog.code).is_some_and(|party| party.key_hash.to_string() == named)
    });
    if names_it {
        go_on(view, sources, true)
    } else {
        Vec::new()
    }
}

/// The join dialog as it is; one for nothing when it is gone.
fn join_dialog(view: &mut ViewState, sources: &Sources) -> JoinDialog {
    view.join.take().unwrap_or_else(|| empty(sources))
}

/// The window enters the party that was joined. A question about the key of
/// this very party is settled with it: the code named the key.
fn enter(view: &mut ViewState, sources: &Sources, party: Option<u64>) -> Vec<Effect> {
    view.join = None;
    let Some(party) = party else {
        return Vec::new();
    };
    view.connecting.remove(&party);
    view.unreachable.remove(&party);
    show_party(view, party);
    let asked_about_it = sources.party(party).is_some_and(|record| {
        view.trust
            .as_ref()
            .is_some_and(|trust| trust.address == record.address)
    });
    if asked_about_it {
        trust::turn_down(view)
    } else {
        Vec::new()
    }
}

/// What the join dialog says when the server at the address of a join code
/// presents another key than the code names. Nothing was sent to it.
pub fn other_key() -> &'static str {
    msg::join_other_key()
}

/// What the join dialog says when a server asks the user to trust a key,
/// which a join code never leaves open.
fn no_key_to_check() -> &'static str {
    msg::join_no_key_to_check()
}

/// The connect of the join dialog with `number` ended.
///
/// A question about the key of a party of the list may lie over the dialog
/// meanwhile. It is not the dialog's, and stays; only a question the connect
/// itself brings takes its place, for one is asked at a time.
pub(super) fn joined(
    view: &mut ViewState,
    sources: &Sources,
    number: u32,
    result: Connected,
) -> Vec<Effect> {
    if !view.joining.ended(number) {
        // The user gave this connect up, and may be joining with another
        // code by now: no dialog says how it ended, and the window does not
        // jump into a party. One that let the user in is connected all the
        // same, and is in the list. A key that waits for an answer is
        // turned down.
        return match result {
            Connected::TrustNeeded { words, .. } => vec![trust::reject(words)],
            _ => Vec::new(),
        };
    }
    // Why the attempt failed, when it did: the line is the dialog's again.
    let failed = |view: &mut ViewState, text: String| {
        let mut dialog = join_dialog(view, sources);
        dialog.error = Some(text);
        view.join = Some(dialog);
        // The line was the connect's, and it is gone.
        ask_anew(view);
    };
    match result {
        Connected::Session { party } => return enter(view, sources, party),
        // A join code names the key the server must present, so nobody is
        // asked to trust one: the engine has no such question for a code.
        // Should one come all the same, the key is turned down.
        Connected::TrustNeeded { words, .. } => {
            failed(view, no_key_to_check().to_owned());
            return vec![trust::reject(words)];
        }
        // The key of the code is not the key of whoever answers at its
        // address: the user is told that it is the key, and that nothing
        // was sent. No dialog offers to trust the other key.
        Connected::KeyChanged(change) if change.came_with_the_code() => {
            failed(view, other_key().to_owned());
        }
        // The party is one of the list, the code names the key the client
        // has pinned for it, and the server presents another: the key of
        // a saved party changed.
        Connected::KeyChanged(change) => {
            let dialog = join_dialog(view, sources);
            let address = match &dialog.holds {
                JoinHolds::Party { address, .. } => address.clone(),
                _ => String::new(),
            };
            view.trust = Some(trust::key_changed(address.clone(), address, &change));
        }
        // The code names another key than the one this device trusts for
        // the party at its address. Nothing was sent. The user is shown
        // both and may trust the code's key; the join dialog stays under
        // the question, to go on with.
        Connected::CodeNamesNewKey { known, named } => {
            let dialog = join_dialog(view, sources);
            let address = match &dialog.holds {
                JoinHolds::Party { address, .. } => address.clone(),
                _ => String::new(),
            };
            let party_name = sources
                .client
                .parties
                .iter()
                .find(|party| party.address == address)
                .map_or_else(|| address.clone(), |party| party.name.clone());
            view.trust = Some(TrustDialog {
                party_name,
                address,
                kind: TrustKind::NewKeyInCode {
                    known: known.words().to_string(),
                    named: match named {
                        NamedKey::Key(key) => KeyHash::of(&key).to_string(),
                        NamedKey::Hash(hash) => hash.to_string(),
                    },
                },
            });
            view.join = Some(dialog);
            // Nobody connects any more.
            ask_anew(view);
        }
        Connected::JoinRequired { name, .. } => {
            let mut dialog = join_dialog(view, sources);
            let admits = matches!(dialog.holds, JoinHolds::Party { admits: true, .. });
            dialog.server = JoinServer::Found {
                name,
                // The party did not say how many are there.
                online: None,
                needs_code: !admits,
            };
            // The party said so itself, signed in the handshake: it is not
            // asked about again while the code stays.
            view.join_line = Some(JoinLine {
                address: dialog.code.trim().to_owned().into(),
                from_connect: true,
            });
            dialog.error = Some(if admits {
                // A wrong, a used and an expired code are one refusal.
                msg::join_code_spent().to_owned()
            } else {
                msg::join_code_does_not_admit().to_owned()
            });
            view.join = Some(dialog);
        }
        Connected::Failed(text) => failed(view, text),
    }
    Vec::new()
}
