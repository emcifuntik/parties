//! The name and the description of a party, and what the fields of the
//! Overview page would make of them.
//!
//! The rules are the server's own ([`parties_proto::text`]): the page says
//! what is wrong while the user types, with the same answer the server
//! would give.

use parties_proto::text::{TextError, description, normal_description, server_name};

use super::PartyAdmin;
use crate::msg;

/// The name of a party, and what it says about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PartyProfile {
    pub name: String,
    pub description: String,
}

/// What saving would change, in the form the party keeps it in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileChange {
    pub name: Option<String>,
    pub description: Option<String>,
}

/// Why the party would not take what is in the fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileProblem {
    Name(TextError),
    Description(TextError),
}

impl PartyProfile {
    /// What `typed` would change of this profile: `None` when nothing, and
    /// a problem when the party would refuse it. White space around a text
    /// is no change. A text that was not touched is not judged.
    pub fn changed_by(&self, typed: &Self) -> Option<Result<ProfileChange, ProfileProblem>> {
        let name = match (typed.name != self.name).then(|| server_name(&typed.name)) {
            Some(Err(error)) => return Some(Err(ProfileProblem::Name(error))),
            Some(Ok(name)) => Some(name.into_owned()).filter(|name| *name != self.name),
            None => None,
        };
        let text = typed.description.as_str();
        let description = match (text != self.description).then(|| description(text)) {
            Some(Err(error)) => return Some(Err(ProfileProblem::Description(error))),
            Some(Ok(text)) => Some(text.into_owned()).filter(|text| *text != self.description),
            None => None,
        };
        (name.is_some() || description.is_some()).then_some(Ok(ProfileChange { name, description }))
    }
}

impl ProfileChange {
    /// The change in one line: "A new name".
    pub fn summary(&self) -> &'static str {
        match (&self.name, &self.description) {
            (Some(_), Some(_)) => msg::profile_change_both(),
            (_, None) => msg::profile_change_name(),
            (None, Some(_)) => msg::profile_change_description(),
        }
    }
}

impl ProfileProblem {
    /// What is wrong, in one line.
    pub fn text(self) -> String {
        match self {
            Self::Name(TextError::Empty) => msg::profile_name_empty().to_owned(),
            Self::Name(TextError::TooLong { max, .. }) => msg::profile_name_long(max),
            Self::Name(_) => msg::profile_name_forbidden().to_owned(),
            Self::Description(TextError::TooLong { max, .. }) => msg::profile_description_long(max),
            Self::Description(TextError::TooManyLines { max, .. }) => {
                msg::profile_description_lines(max)
            }
            Self::Description(_) => msg::profile_description_forbidden().to_owned(),
        }
    }
}

impl PartyAdmin {
    /// The longest description a party may have, in characters.
    pub const DESCRIPTION_MAX: usize = parties_proto::limits::MAX_DESCRIPTION_CHARS;

    /// How many characters the description in the field has as the party
    /// counts them, for the counter under it.
    pub fn description_chars(&self) -> usize {
        normal_description(&self.description).chars().count()
    }

    /// What the fields of the Overview page would change of the party
    /// ([`PartyProfile::changed_by`]).
    pub fn profile_change(&self) -> Option<Result<ProfileChange, ProfileProblem>> {
        self.saved_profile.changed_by(&PartyProfile {
            name: self.name.clone(),
            description: self.description.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str, description: &str) -> PartyProfile {
        PartyProfile {
            name: name.to_owned(),
            description: description.to_owned(),
        }
    }

    #[test]
    fn a_change_is_what_the_party_would_keep() {
        let saved = profile("Night Shift", "Late hours");
        assert_eq!(saved.changed_by(&saved), None);
        // The party trims both: white space around a text changes nothing.
        assert_eq!(
            saved.changed_by(&profile(" Night Shift ", "Late hours\n")),
            None
        );
        let change = saved
            .changed_by(&profile(" Day Shift ", "Late hours"))
            .expect("a change")
            .expect("one the party takes");
        assert_eq!(change.name.as_deref(), Some("Day Shift"));
        assert_eq!(change.description, None);
        assert_eq!(change.summary(), "A new name");
        // The breaks of a pasted text are line feeds there.
        let change = saved
            .changed_by(&profile("Night Shift", "Late hours\r\nBring tea\n"))
            .expect("a change")
            .expect("one the party takes");
        assert_eq!(change.description.as_deref(), Some("Late hours\nBring tea"));
        assert_eq!(
            profile("Night Shift", "Late\nhours")
                .changed_by(&profile("Night Shift", "Late\r\nhours")),
            None
        );
        // A description may be taken away.
        let change = saved
            .changed_by(&profile("Day Shift", ""))
            .expect("a change")
            .expect("one the party takes");
        assert_eq!(change.description.as_deref(), Some(""));
        assert_eq!(change.summary(), "A new name and a new description");
    }

    #[test]
    fn what_the_party_would_refuse_is_named() {
        let saved = profile("Night Shift", "Late hours");
        let said = |typed: PartyProfile| {
            saved
                .changed_by(&typed)
                .expect("a change")
                .expect_err("a problem")
                .text()
        };
        assert_eq!(said(profile("  ", "Late hours")), "A party needs a name");
        assert_eq!(
            said(profile(&"x".repeat(65), "Late hours")),
            "The name is too long: 64 characters at most"
        );
        assert_eq!(
            said(profile("Night\u{200B}Shift", "Late hours")),
            "The name has a character that is not allowed"
        );
        assert_eq!(
            said(profile("Night Shift", &"x".repeat(1025))),
            "The description is too long: 1024 characters at most"
        );
        assert_eq!(
            said(profile("Night Shift", &vec!["x"; 33].join("\n"))),
            "The description is too long: 32 lines at most"
        );
        assert_eq!(
            said(profile("Night Shift", "Late\u{202E}hours")),
            "The description has a character that is not allowed"
        );
    }

    #[test]
    fn a_text_that_was_not_touched_is_not_judged() {
        // A party may have a name from before a rule: its description can
        // still be changed.
        let saved = profile("", "Late hours");
        let change = saved.changed_by(&profile("", "Early hours"));
        assert!(matches!(change, Some(Ok(_))), "{change:?}");
    }
}
