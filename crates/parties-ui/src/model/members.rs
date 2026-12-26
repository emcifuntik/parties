//! What the member list shows of a party while somebody searches it.

use super::{Member, MemberList, UserId, name_matches};

/// A group of the list with those of its members a search found. One without
/// any is not there.
#[derive(Clone, Debug, PartialEq)]
pub struct FoundGroup<'a> {
    pub title: &'a str,
    /// The number next to the title. A search finds others than it counts.
    pub count: Option<u32>,
    pub members: Vec<&'a Member>,
}

impl MemberList {
    /// The groups with the members whose name holds `typed`, whatever its
    /// case and the space around it; all of them for an empty text.
    pub fn found_by(&self, typed: &str) -> Vec<FoundGroup<'_>> {
        let typed = typed.trim().to_lowercase();
        let groups = self.groups.iter().map(|group| FoundGroup {
            title: &group.title,
            count: group.count.filter(|_| typed.is_empty()),
            members: group
                .members
                .iter()
                .filter(|member| name_matches(&member.name, &typed))
                .collect(),
        });
        groups.filter(|group| !group.members.is_empty()).collect()
    }

    /// How many people the party has, those included that are not listed.
    pub fn people(&self) -> usize {
        let listed: usize = self.groups.iter().map(|group| group.members.len()).sum();
        listed + self.hidden as usize
    }

    /// Whether the list says of `user` that they speak.
    pub fn speaks(&self, user: UserId) -> bool {
        let mut members = self.groups.iter().flat_map(|group| &group.members);
        members.any(|member| member.user == user && member.speaking)
    }

    /// How many members there are beyond the listed ones, if any. It cannot
    /// be said how many of them a search for `typed` would find.
    pub fn hidden_from(&self, typed: &str) -> Option<u32> {
        (self.hidden > 0 && typed.trim().is_empty()).then_some(self.hidden)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Avatar, MemberGroup, Presence};

    fn list() -> MemberList {
        let group = |title: &str, names: &[&str]| MemberGroup {
            title: title.to_owned(),
            count: Some(40),
            members: (1..)
                .zip(names)
                .map(|(user, name)| Member {
                    user: UserId(user),
                    name: (*name).to_owned(),
                    avatar: Avatar::monogram(name),
                    presence: Presence::Online,
                    status: String::new(),
                    speaking: false,
                })
                .collect(),
        };
        MemberList {
            groups: vec![group("Online", &["Sara", "Mila"]), group("Offline", &[])],
            hidden: 38,
        }
    }

    /// The titles, the numbers and the names a search for `typed` leaves.
    fn found(typed: &str) -> Vec<(String, Option<u32>, Vec<String>)> {
        let names = |group: FoundGroup<'_>| {
            let names = group.members.iter().map(|member| member.name.clone());
            (group.title.to_owned(), group.count, names.collect())
        };
        list().found_by(typed).into_iter().map(names).collect()
    }

    #[test]
    fn a_group_nobody_is_shown_of_is_not_there() {
        let all = vec!["Sara".to_owned(), "Mila".to_owned()];
        assert_eq!(found(" "), [("Online".to_owned(), Some(40), all)]);
        assert_eq!(list().hidden_from(" "), Some(38));
        assert_eq!(found("zz"), []);
    }

    #[test]
    fn everybody_is_counted_and_a_voice_is_found() {
        let mut list = list();
        assert_eq!(list.people(), 40);
        list.groups[0].members[1].speaking = true;
        assert!(list.speaks(UserId(2)));
        assert!(!list.speaks(UserId(1)));
        assert!(!list.speaks(UserId(9)));
    }

    #[test]
    fn a_search_shows_whom_it_found_and_counts_nobody() {
        let sara = vec!["Sara".to_owned()];
        assert_eq!(found(" AR "), [("Online".to_owned(), None, sara)]);
        assert_eq!(list().hidden_from("ar"), None);
    }
}
