//! The names of people who are no longer members of the party
//! (`docs/architecture/08-client-design.md` section 2, "Former members").
//!
//! The server keeps the name of somebody whose membership ended and sends it
//! beside whatever names them: a page of messages, an event, an entry of the
//! audit log. The mirror remembers the names it was given, and the name of a
//! member it knew when they went. The directory comes first: a name in here
//! says nothing about who is a member.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use parties_proto::names;
use parties_proto::v2::{self, FormerMember, MessageUpdated, Response, event, response::Payload};

use super::SessionState;
use super::change::Change;

/// How many names of former members a session holds: those of eight of the
/// longest pages. Beyond it the one nobody named for the longest time is
/// forgotten; the next page that names the person brings it back.
pub const MAX_FORMER_NAMES: usize = 8 * names::MAX_FORMER_MEMBERS_PER_PAGE;

/// The names of former members a session knows, by user id.
#[derive(Clone, Debug, Default)]
pub struct FormerNames(Arc<Known>);

#[derive(Clone, Debug, Default)]
struct Known {
    by_id: BTreeMap<u64, String>,
    /// The ids in the order they were last named, each once.
    named: VecDeque<u64>,
}

impl FormerNames {
    /// The name somebody went by before they were gone, when it is known.
    #[must_use]
    pub fn get(&self, user_id: u64) -> Option<&str> {
        self.0.by_id.get(&user_id).map(String::as_str)
    }

    /// The names known, with whose they are, by user id.
    pub fn iter(&self) -> impl Iterator<Item = (u64, &str)> {
        self.0.by_id.iter().map(|(id, name)| (*id, name.as_str()))
    }

    /// Takes a name in, when it is one a member can have. Returns whether a
    /// name is new.
    pub fn learn(&mut self, former: &FormerMember) -> bool {
        let Some((user_id, name)) = names::checked(former) else {
            return false;
        };
        let is_new = self.get(user_id) != Some(name);
        if !is_new && self.0.named.back() == Some(&user_id) {
            return false;
        }
        let known = Arc::make_mut(&mut self.0);
        // Whoever is named again moves to the end: a page that names them
        // beside somebody new must not push their name out.
        if let Some(place) = known.named.iter().rposition(|id| *id == user_id) {
            known.named.remove(place);
        }
        known.named.push_back(user_id);
        if is_new {
            known.by_id.insert(user_id, name.to_owned());
        }
        if known.named.len() > MAX_FORMER_NAMES
            && let Some(oldest) = known.named.pop_front()
        {
            known.by_id.remove(&oldest);
        }
        is_new
    }

    /// Keeps the name a member went by.
    pub(super) fn keep(&mut self, member: &v2::Member) -> bool {
        self.learn(&FormerMember {
            user_id: member.user_id,
            name: SessionState::member_name(member).to_owned(),
        })
    }
}

impl SessionState {
    /// Takes in the names a message of the server carries.
    fn learn_former(&mut self, former: &[FormerMember], changes: &mut Vec<Change>) {
        let mut learned = false;
        for member in former {
            learned |= self.former.learn(member);
        }
        if learned {
            changes.push(Change::FormerMembers);
        }
    }

    /// Takes in the names an event carries.
    pub(super) fn learn_from_event(&mut self, body: &event::Body, changes: &mut Vec<Change>) {
        let former = match body {
            event::Body::MessageCreated(created) => &created.former_members,
            event::Body::MessageUpdated(MessageUpdated {
                edit: Some(edit), ..
            }) => &edit.former_members,
            event::Body::JoinCodeChanged(changed) => &changed.former_members,
            _ => return,
        };
        self.learn_former(former, changes);
    }

    /// Takes in the names the result of a request carries.
    pub(crate) fn learn_from_response(&mut self, response: &Response, changes: &mut Vec<Change>) {
        let former = match &response.payload {
            Some(Payload::FetchHistory(page)) => &page.former_members,
            Some(Payload::SearchMessages(page)) => &page.former_members,
            Some(Payload::FetchPins(page)) => &page.former_members,
            Some(Payload::ListBans(page)) => &page.former_members,
            Some(Payload::ListJoinCodes(page)) => &page.former_members,
            Some(Payload::FetchAuditLog(page)) => &page.former_members,
            Some(Payload::SendMessage(result) | Payload::EditMessage(result)) => {
                &result.former_members
            }
            _ => return,
        };
        self.learn_former(former, changes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn former(user_id: u64, name: &str) -> FormerMember {
        FormerMember {
            user_id,
            name: name.to_owned(),
        }
    }

    #[test]
    fn the_name_nobody_named_for_the_longest_time_is_forgotten_first() {
        let mut names = FormerNames::default();
        let last = u64::try_from(MAX_FORMER_NAMES).unwrap() + 1;
        for id in 1..=last {
            assert!(names.learn(&former(id, "Somebody")));
        }
        assert_eq!(names.0.by_id.len(), MAX_FORMER_NAMES);
        assert_eq!(names.0.named.len(), MAX_FORMER_NAMES);
        assert_eq!(names.get(1), None);
        assert_eq!(names.get(2), Some("Somebody"));
        assert_eq!(names.get(last), Some("Somebody"));

        // A name that changes is no second one.
        assert!(names.learn(&former(2, "Somebody else")));
        assert!(!names.learn(&former(2, "Somebody else")));
        assert_eq!(names.0.named.len(), MAX_FORMER_NAMES);
        assert_eq!(names.get(2), Some("Somebody else"));

        // A page names the one named longest ago and somebody new: neither
        // is forgotten for the other.
        assert!(!names.learn(&former(3, "Somebody")));
        assert!(names.learn(&former(last + 1, "Somebody")));
        assert_eq!(names.get(3), Some("Somebody"));
        assert_eq!(names.get(last + 1), Some("Somebody"));
        assert_eq!(names.get(4), None);
        assert_eq!(names.0.by_id.len(), MAX_FORMER_NAMES);
        assert_eq!(names.0.named.len(), MAX_FORMER_NAMES);
    }

    #[test]
    fn a_name_no_member_can_have_is_not_taken() {
        let mut names = FormerNames::default();
        for (user_id, name) in [
            (0, "Nobody"),
            (7, ""),
            (7, " Ada"),
            (7, "Ada\u{202e}"),
            (7, "Ada\nBob"),
            (7, "a name that is longer than thirty-two characters"),
        ] {
            assert!(!names.learn(&former(user_id, name)), "{name:?}");
            assert_eq!(names.get(user_id), None);
        }
        assert!(names.learn(&former(7, "Ada")));
    }
}
