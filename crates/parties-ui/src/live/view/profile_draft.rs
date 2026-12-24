use parties_proto::v2;

use super::Saving;
use crate::model::PartyProfile;

/// What the user typed into the fields of the party's profile and did not
/// save. A field without a text here shows what the party has: when
/// somebody else changes it, the field follows, and what was typed stays.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileDraft {
    pub name: Option<String>,
    pub description: Option<String>,
    /// The save that is under way.
    pub saving: Option<Saving>,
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

    /// Puts the fields back to what the party has. A save that is under way
    /// goes on.
    pub fn reset(&mut self) {
        (self.name, self.description) = (None, None);
    }

    /// Takes the settings of the party as they are now: lets go of a text
    /// that is what the party has. Not while a save is under way: a text
    /// that is what the party still has is another once the save is over.
    pub fn follow(&mut self, settings: &v2::ServerSettings) {
        self.saving
            .take_if(|saving| saving.is_over(settings.revision));
        if self.saving.is_some() {
            return;
        }
        let saved = Self::saved(settings);
        self.name.take_if(|typed| *typed == saved.name);
        self.description
            .take_if(|typed| *typed == saved.description);
    }
}
