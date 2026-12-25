//! The party the join dialog asks about: one task, always the latest wish.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use parties_core::{NamedKey, QueryFailure};

use super::super::effect::{Looked, Lookup, Outcome};
use super::{Input, Shared};
use crate::view_model::ShellModel;

/// What the line of the join dialog says about `lookup`, as the outcome a
/// turn takes.
fn looked(lookup: &Lookup, found: Looked) -> Input {
    Input::Outcome(Outcome::Looked {
        address: lookup.text.clone(),
        found,
    })
}

/// Asks the engine how the party is that the join dialog names, and no
/// other: always the latest wish, and only once the address field has
/// been left alone for [`LOOKUP_STILL`].
///
/// The field is the toolkit's and changes without a command. Whoever
/// writes it wakes this task ([`Shared::address_typed`]); the task waits
/// for the field to be still, lets one turn take its text, and then asks
/// about what that turn wants. A query that is under way when the field
/// is written again, when the wish changes or when the dialog closes is
/// dropped where it stands: its socket closes, and nothing it would have
/// brought is shown.
pub(in crate::live) async fn keep_lookup(shared: Arc<Shared>, model: ShellModel) {
    let Some(engine) = shared.engine() else {
        return;
    };
    // The queries of this window's join dialog: the engine holds them to
    // its budget, whatever is typed.
    let mut lookups = engine.queries().lookups();
    drop(engine);
    let mut wanted = shared.lookup_wanted.subscribe();
    let mut stopped = shared.stopped();
    // The wish that was last asked about, answered or not.
    let mut asked: Option<Lookup> = None;
    loop {
        if *stopped.borrow() {
            break;
        }
        // What a new text in the field holds is read from it at once: a
        // turn, and no query.
        if shared.link_arrived.swap(false, Ordering::AcqRel) {
            shared.background(&model, Input::Refresh);
        }
        // Nothing is asked about a field that is being typed into.
        if let Some(wait) = shared.address_unsettled() {
            tokio::select! {
                _ = stopped.changed() => break,
                () = shared.address_changed.notified() => {}
                () = tokio::time::sleep(wait) => {}
            }
            continue;
        }
        // The field is still: a turn takes its text and says which party
        // it names.
        if shared.address_dirty.swap(false, Ordering::AcqRel) {
            shared.background(&model, Input::Refresh);
        }
        let wish = wanted.borrow_and_update().clone();
        if wish != asked {
            asked.clone_from(&wish);
            if let Some(lookup) = wish {
                shared.background(&model, looked(&lookup, Looked::Looking));
                let answer = tokio::select! {
                    _ = stopped.changed() => break,
                    // Another wish: this one was not asked to its end, and
                    // is not remembered as asked.
                    _ = wanted.changed() => {
                        asked = None;
                        continue;
                    }
                    () = shared.address_changed.notified() => {
                        // The text is being changed: what the field holds
                        // once it is still is asked about anew, also when
                        // it is this text again.
                        asked = None;
                        continue;
                    }
                    answer = lookups.ask(
                        lookup.address.clone(),
                        Some(NamedKey::Hash(lookup.key_hash)),
                    ) => answer,
                };
                // An answer of another key says nothing of the party; why
                // nothing answered is not the user's concern here: the line
                // says that nothing did, and they may still connect.
                let found = match answer {
                    Ok(answer) => Looked::Found(answer),
                    Err(QueryFailure::WrongKey) => Looked::OtherKey,
                    Err(_) => Looked::Nobody,
                };
                shared.background(&model, looked(&lookup, found));
            }
        }
        tokio::select! {
            _ = stopped.changed() => break,
            changed = wanted.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            () = shared.address_changed.notified() => {}
        }
    }
}
