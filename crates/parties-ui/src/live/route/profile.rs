//! The name and the description of a party, from the fields of the
//! Overview page.
//!
//! What was typed stays in the fields until the party has it: while the
//! request is under way, after a refusal, on another page, and while
//! somebody else changes the party.

use parties_proto::v2;

use super::super::effect::{Effect, PartyRequest, SettingsSave, Then};
use super::super::source::{PartyData, SessionSource, Sources};
use super::super::view::{ProfileDraft, ViewState};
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
    if view.admin.saves.of_the_profile(party) {
        return Vec::new();
    }
    let saved = ProfileDraft::saved(&data.settings);
    let draft = &mut view.admin.profile;
    let change = match saved.changed_by(&draft.fields(&saved)) {
        Some(Ok(change)) => change,
        Some(Err(_)) => return Vec::new(),
        None => {
            *draft = ProfileDraft::default();
            return Vec::new();
        }
    };
    // The fields show the texts as the party will keep them.
    draft.name.clone_from(&change.name);
    draft.description.clone_from(&change.description);
    view.admin.saves.begin(party, SettingsSave::Profile);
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
        Then::Saved(SettingsSave::Profile),
    )]
}

/// Ends the saves that are over, and lets go of what was typed once the
/// party has it, so that the fields follow the party from then on. Not
/// while a save is under way: a text that is what the party still has is
/// another once the save is over.
pub(super) fn upkeep(view: &mut ViewState, sources: &Sources) {
    view.admin.saves.follow(sources);
    if let Some((party, session)) = front(view, sources)
        && !view.admin.saves.of_the_profile(party)
    {
        let saved = ProfileDraft::saved(&session.data.settings);
        view.admin.profile.settle(&saved);
    }
}
