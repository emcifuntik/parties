//! Asking parties how they are: when the saved parties are asked, and what
//! the join dialog asks about the address it holds.
//!
//! Like the chat on show, the address the join dialog asks about is a wish
//! the driver follows ([`wanted_lookup`]): the latest wish wins, and a
//! query for a wish that is over is dropped with whatever it would have
//! brought.
//!
//! - **The saved parties** are asked by the engine while Home is on show
//!   and the window is on the screen ([`parties_watched`]), and at no
//!   other time.
//! - **The address of the join dialog** is asked about once it names a
//!   party: a host with or without a port, or a whole join link. The
//!   driver waits until the field has been left alone for a moment before
//!   it asks; a field that holds half an address asks nothing.
//! - **What the line says** belongs to the text it was asked for
//!   ([`JoinLine`]): once the field holds another text the line says
//!   nothing, until that text has been asked about. While a connect of the
//!   dialog is under way the line is the connect's ("Looking for the
//!   party"), and what a connect found out (the party asked for a join
//!   code) is not asked about again: the party itself said so. The driver
//!   asks about a wish once; a line that is taken away makes the address
//!   a new wish ([`ViewState::join_asks`]), so that a field that comes
//!   back to a text it held before is asked about again.
//! - **A join link with a code** fills the boxes of the code as soon as
//!   the field holds the whole link ([`join_upkeep`]), once for each link.
//!
//! What an answer is worth is the engine's to say (`parties_core::query`).
//! For a typed address nobody vouches for the answer: its name, its count
//! and whether it needs a join code are one line of text in the dialog and
//! nothing else, and the dialog says under it that the party's identity
//! is not verified yet (`ServerAnswer::verified`, carried as `verified`
//! of [`JoinServer::Found`]). They are not stored, they pin nothing, and
//! "Continue" does the same whatever the line says: the check of the
//! party's key follows as if no answer had come. A join link brings the
//! party's key, and the address of a saved party has its pin: then only
//! an answer that key signed is shown, without that note; anything else
//! is "No party answers at this address".

use super::super::effect::{Effect, Looked, Lookup};
use super::super::target;
use super::super::view::{JoinLine, ViewState};
use crate::model::{JoinDialog, JoinServer, View};

/// What the line of the dialog calls a party that answered without a name
/// the window may show.
const UNNAMED_PARTY: &str = "A party";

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

/// Keeps the join dialog in line with the text of its address field: a
/// join link that carries a code fills the boxes of the code, and a line
/// about another text than the field holds says nothing.
pub fn join_upkeep(view: &mut ViewState) {
    let Some(dialog) = &mut view.join else {
        view.join_line = None;
        view.join_link = None;
        view.join_unasked = None;
        return;
    };
    let address = dialog.address.trim();
    // A link from outside is left unasked only for as long as the field
    // holds it: what the user writes there is theirs to ask about.
    if view
        .join_unasked
        .as_deref()
        .is_some_and(|unasked| unasked != address)
    {
        view.join_unasked = None;
    }
    // The code of a link, once for each link: what the user types into the
    // boxes afterwards is theirs.
    match target::link_code(address) {
        Some(code) => {
            if view.join_link.as_deref() != Some(address) {
                view.join_link = Some(address.to_owned());
                let shown: String = JoinDialog::code_characters(&dialog.code)
                    .into_iter()
                    .collect();
                if shown != code {
                    dialog.code = code;
                    // A refusal belongs to the code it was given for.
                    dialog.error = None;
                }
            }
        }
        None => view.join_link = None,
    }
    // While a connect is under way the line is the connect's.
    if view.joining {
        return;
    }
    let about_this = view
        .join_line
        .as_ref()
        .is_some_and(|line| line.address == address);
    if !about_this {
        // A line that is taken away makes what the field holds something
        // new to ask about, also when it holds the same text again later.
        if view.join_line.is_some()
            || !matches!(dialog.server, JoinServer::Unknown | JoinServer::NotAsked)
        {
            view.join_asks = view.join_asks.wrapping_add(1);
        }
        // A link from outside that nobody was asked about says so,
        // instead of asking for an address the field already holds.
        dialog.server = if view.join_unasked.as_deref() == Some(address) {
            JoinServer::NotAsked
        } else {
            JoinServer::Unknown
        };
        view.join_line = None;
    }
}

/// The party the join dialog asks about: the one its address field names,
/// while the dialog is open, no connect is under way and no connect has
/// said how the party is already.
pub fn wanted_lookup(view: &ViewState) -> Option<Lookup> {
    let dialog = view.join.as_ref()?;
    if view.joining {
        return None;
    }
    let address = dialog.address.trim();
    let told_by_connect = view
        .join_line
        .as_ref()
        .is_some_and(|line| line.from_connect && line.address == address);
    if told_by_connect {
        return None;
    }
    // A link that came from outside the window names a host its author
    // chose: nothing is sent there before the user acts.
    if view.join_unasked.as_deref() == Some(address) {
        return None;
    }
    target::lookup(address).map(|lookup| Lookup {
        serial: view.join_asks,
        ..lookup
    })
}

/// The party the dialog names was asked how it is: the line under the
/// address field says so, when the field still holds the text that was
/// asked about.
pub(super) fn looked(view: &mut ViewState, address: String, found: Looked) {
    let Some(dialog) = &mut view.join else {
        return;
    };
    // The connect's line stands, and so does what a connect found out.
    let told_by_connect = view
        .join_line
        .as_ref()
        .is_some_and(|line| line.from_connect && line.address == address);
    if view.joining || told_by_connect || dialog.address.trim() != address {
        return;
    }
    dialog.server = match found {
        Looked::Looking => JoinServer::Looking,
        Looked::Found(answer) => {
            let told = answer.details;
            JoinServer::Found {
                // The name is text of whoever answered: shown as it is.
                // The engine hands out none that is not a server's name.
                name: if answer.name.is_empty() {
                    UNNAMED_PARTY.to_owned()
                } else {
                    answer.name
                },
                online: told.map(|told| told.users),
                needs_code: told.is_some_and(|told| told.needs_join_credential),
                // The engine says whether a key signed the answer that
                // the client had for the party before it asked.
                verified: answer.verified,
            }
        }
        Looked::Nobody => JoinServer::Unreachable,
    };
    view.join_line = Some(JoinLine {
        address,
        from_connect: false,
    });
}
