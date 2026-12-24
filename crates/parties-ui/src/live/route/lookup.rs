//! Asking parties how they are: when the saved parties are asked, and what
//! the join dialog asks about the party its code names.
//!
//! Like the chat on show, the party the join dialog asks about is a wish
//! the driver follows ([`wanted_lookup`]): the latest wish wins, and a
//! query for a wish that is over is dropped with whatever it would have
//! brought.
//!
//! - **The saved parties** are asked by the engine while Home is on show
//!   and the window is on the screen ([`parties_watched`]), and at no
//!   other time.
//! - **What the code holds** is read from the text of the field alone, at
//!   every turn ([`join_upkeep`]): where it leads, or what is wrong with
//!   it. Nothing is sent for that, and a text with a typing mistake names
//!   no party: nobody is ever asked about it.
//! - **The party of the code** is asked how it is once the field holds a
//!   whole join code, or its link. The driver waits until the field has
//!   been left alone for a moment before it asks.
//! - **What the line says** belongs to the text it was asked for
//!   ([`JoinLine`]): once the field holds another text the line says
//!   nothing, until that text has been asked about. While a connect of the
//!   dialog is under way the line is the connect's ("Looking for the
//!   party"), and what a connect found out (the party refused the code)
//!   is not asked about again: the party itself said so. The driver asks
//!   about a wish once; a line that is taken away makes the code a new
//!   wish ([`ViewState::join_asks`]), so that a field that comes back to a
//!   text it held before is asked about again.
//!
//! What an answer is worth is the engine's to say (`parties_core::query`).
//! A join code names the party's key by a hash, and an answer names the
//! key it is signed with: the engine takes the answer when that key has
//! the hash of the code and the signature holds under it (at the address
//! of a saved party, when the party's pin signed it). Then the party's
//! name is shown, and how many are there. An answer of another key, or
//! with a signature that does not hold, is shown as nothing but that a
//! server answers at the address ([`JoinServer::Answers`]), and nothing
//! answering is "No party with this key answers at this address". The
//! answer is not stored and pins nothing, and "Join" does the same
//! whatever the line says: the server must present a key with the hash of
//! the code before anything is sent to it.

use super::super::effect::{Effect, Looked, Lookup};
use super::super::target;
use super::super::view::{JoinLine, ViewState};
use crate::model::{JoinHolds, JoinServer, Secret, View};
use crate::msg;

/// What the line of the dialog calls a party that answered without a name
/// the window may show.
fn unnamed_party() -> String {
    msg::join_unnamed_party().to_owned()
}

/// Whether somebody looks at the saved parties: Home is on show, in a
/// window that is on the screen. The first run has no parties to show.
pub fn parties_watched(view: &ViewState) -> bool {
    view.shown && view.onboarding.is_none() && view.view == View::Home
}

/// The engine asks the saved parties while somebody looks at them. `was`
/// is whether it was told so before the turn; the effect tells it when
/// that changed.
pub fn watch_effect(was: bool, view: &ViewState) -> Option<Effect> {
    let now = parties_watched(view);
    (now != was).then_some(Effect::WatchParties(now))
}

/// Keeps the join dialog in line with the text of its field: what the
/// text holds is read from it anew, and a line about another text than the
/// field holds says nothing.
pub fn join_upkeep(view: &mut ViewState) {
    let Some(dialog) = &mut view.join else {
        view.join_line = None;
        view.join_unasked = None;
        return;
    };
    // Read from the text alone, at every turn: this is what the dialog
    // shows before anything is sent.
    dialog.holds = target::holds(&dialog.code);
    let code = dialog.code.trim();
    // A link from outside is left unasked only for as long as the field
    // holds it: what the user writes there is theirs to ask about.
    if view
        .join_unasked
        .as_ref()
        .is_some_and(|unasked| **unasked != code)
    {
        view.join_unasked = None;
    }
    // While a connect is under way the line is the connect's.
    if view.joining.is_under_way() {
        return;
    }
    let about_this = view
        .join_line
        .as_ref()
        .is_some_and(|line| *line.address == code);
    if !about_this {
        // A line that is taken away makes what the field holds something
        // new to ask about, also when it holds the same text again later.
        if view.join_line.is_some()
            || !matches!(dialog.server, JoinServer::Unknown | JoinServer::NotAsked)
        {
            view.join_asks = view.join_asks.wrapping_add(1);
        }
        // A link from outside that nobody was asked about says so.
        dialog.server = if view.join_unasked.is_some() {
            JoinServer::NotAsked
        } else {
            JoinServer::Unknown
        };
        view.join_line = None;
    }
}

/// The party the join dialog asks about: the one the code in its field
/// names, while the dialog is open, no connect is under way and no connect
/// has said how the party is already.
pub fn wanted_lookup(view: &ViewState) -> Option<Lookup> {
    let dialog = view.join.as_ref()?;
    if view.joining.is_under_way() {
        return None;
    }
    let address = dialog.code.trim();
    let told_by_connect = view
        .join_line
        .as_ref()
        .is_some_and(|line| line.from_connect && *line.address == address);
    if told_by_connect {
        return None;
    }
    // A link that came from outside the window names a host its author
    // chose: nothing is sent there before the user acts.
    if view
        .join_unasked
        .as_ref()
        .is_some_and(|unasked| **unasked == address)
    {
        return None;
    }
    target::lookup(address).map(|lookup| Lookup {
        serial: view.join_asks,
        ..lookup
    })
}

/// The party the dialog names was asked how it is: the line of the party
/// says so, when the field still holds the text that was asked about.
pub(super) fn looked(view: &mut ViewState, address: Secret<String>, found: Looked) {
    let Some(dialog) = &mut view.join else {
        return;
    };
    // The connect's line stands, and so does what a connect found out.
    let told_by_connect = view
        .join_line
        .as_ref()
        .is_some_and(|line| line.from_connect && line.address == address);
    if view.joining.is_under_way() || told_by_connect || dialog.code.trim() != *address {
        return;
    }
    // Whether the code admits: a party that asks new people for a join
    // code is no news to someone who holds one.
    let admits = matches!(dialog.holds, JoinHolds::Party { admits: true, .. });
    dialog.server = match found {
        Looked::Looking => JoinServer::Looking,
        // The engine took the answer only if the key the code names
        // signed it. One that nobody vouches for says that somebody is
        // there, and nothing else of it is shown.
        Looked::Found(answer) if !answer.verified => JoinServer::Answers,
        Looked::OtherKey => JoinServer::Answers,
        Looked::Found(answer) => {
            let told = answer.details;
            JoinServer::Found {
                // The name is text of whoever answered: shown as it is.
                // The engine hands out none that is not a server's name.
                name: if answer.name.is_empty() {
                    unnamed_party()
                } else {
                    answer.name
                },
                online: told.map(|told| told.users),
                needs_code: !admits && told.is_some_and(|told| told.needs_join_credential),
            }
        }
        Looked::Nobody => JoinServer::Unreachable,
    };
    view.join_line = Some(JoinLine {
        address,
        from_connect: false,
    });
}
