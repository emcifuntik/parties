use parties_proto::v2;

use crate::model::PartyProfile;

/// What the user typed into the fields of the party's profile and did not
/// save. A field without a text here shows what the party has: when
/// somebody else changes it, the field follows, and what was typed stays.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileDraft {
    pub name: Option<String>,
    pub description: Option<String>,
}

impl ProfileDraft {
    /// The profile as the party has it.
    pub fn saved(settings: &v2::ServerSettings) -> PartyProfile {
        PartyProfile {
            name: settings.name.clone(),
            description: settings.description.clone(),
        }
    }

    /// The texts of the two fields, for a party that has `saved`.
    pub fn fields(&self, saved: &PartyProfile) -> PartyProfile {
        let shown =
            |typed: &Option<String>, saved: &String| typed.as_ref().unwrap_or(saved).clone();
        PartyProfile {
            name: shown(&self.name, &saved.name),
            description: shown(&self.description, &saved.description),
        }
    }

    /// Lets go of a text that is what the party has.
    pub fn settle(&mut self, saved: &PartyProfile) {
        self.name.take_if(|typed| *typed == saved.name);
        self.description
            .take_if(|typed| *typed == saved.description);
    }
}
