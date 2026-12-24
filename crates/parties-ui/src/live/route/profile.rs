//! The name and the description of a party, from the fields of the
//! Overview page.
//!
//! What was typed stays in the fields until the party has it: while the
//! request is under way, after a refusal, on another page, and while
//! somebody else changes the party.

use parties_proto::v2;

use super::super::effect::{Effect, PartyRequest, Then};
use super::super::source::{PartyData, SessionSource, Sources};
use super::super::view::{ProfileDraft, Saving, ViewState};
use super::{ask, front};
use crate::msg;

/// Sends what the fields change. A text the party would refuse is not sent
/// and stays as typed: the bar under the page says what is wrong with it.
/// While a save is under way there is no second one.
pub(super) fn commit(
    view: &mut ViewState,
    data: &PartyData,
    party: u64,
    session: &SessionSource,
) -> Vec<Effect> {
    let saved = ProfileDraft::saved(&data.settings);
    let draft = &mut view.admin.profile;
    if draft.saving.is_some() {
        return Vec::new();
    }
    let change = match saved.changed_by(&draft.fields(&saved)) {
        Some(Ok(change)) => change,
        Some(Err(_)) => return Vec::new(),
        None => {
            draft.reset();
            return Vec::new();
        }
    };
    // The fields show the texts as the party will keep them.
    draft.name.clone_from(&change.name);
    draft.description.clone_from(&change.description);
    draft.saving = Some(Saving::new(data.settings.revision));
    vec![ask(
        party,
        session,
        PartyRequest::UpdateServerSettings(Box::new(v2::UpdateServerSettings {
            base_revision: data.settings.revision,
            name: change.name,
            description: change.description,
            ..v2::UpdateServerSettings::default()
        })),
        msg::failed_save_party_profile(),
        Then::ProfileSaved,
    )]
}

/// Lets go of what was typed once the party has it, so that the fields
/// follow the party from then on. Nothing while a save is under way.
pub(super) fn upkeep(view: &mut ViewState, sources: &Sources) {
    if let Some((_, session)) = front(view, sources) {
        view.admin.profile.follow(&session.data.settings);
    }
}
