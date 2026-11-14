//! The dialog that picks people or roles from a list: who gets a role,
//! which roles a member holds, which role a channel overrides, whose
//! permissions are checked.

use super::{Avatar, RoleColor, RoleId, UserId};

/// What a pick is for. It decides the texts of the dialog and whether one
/// row is picked or several are ticked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickPurpose {
    /// Give a role to a member: the rows are the members without it.
    RoleHolder { role: RoleId, role_name: String },
    /// Choose the roles of a member: the rows are the roles, ticked where
    /// the member holds them.
    MemberRoles { user: UserId, name: String },
    /// Give a role overrides in a channel: the rows are the roles without
    /// any there.
    OverrideRole { channel: String },
    /// Choose the member whose permission the Channels page explains.
    EffectiveMember,
}

/// What stands in front of a row.
#[derive(Clone, Debug, PartialEq)]
pub enum PickMark {
    Person(Avatar),
    Role(RoleColor),
}

/// A row of the dialog.
#[derive(Clone, Debug, PartialEq)]
pub struct PickRow {
    /// The user or the role, by the number of its id.
    pub id: u64,
    pub name: String,
    /// What is said next to the name: a member's highest role, how many
    /// hold a role.
    pub detail: String,
    pub mark: PickMark,
    /// Ticked. Only where several rows can be.
    pub checked: bool,
    /// The row is shown and cannot be changed: a role above the user's
    /// own.
    pub locked: bool,
}

/// The dialog that picks from a list.
#[derive(Clone, Debug, PartialEq)]
pub struct Picker {
    pub purpose: PickPurpose,
    pub rows: Vec<PickRow>,
    /// The text in the search field, where there is one.
    pub search: String,
}

impl Picker {
    /// The rows the dialog shows before it scrolls.
    pub const VISIBLE_ROWS: usize = 7;

    pub fn title(&self) -> String {
        match &self.purpose {
            PickPurpose::RoleHolder { role_name, .. } => format!("Add a member to {role_name}"),
            PickPurpose::MemberRoles { name, .. } => format!("Roles of {name}"),
            PickPurpose::OverrideRole { .. } => "Add a role".to_owned(),
            PickPurpose::EffectiveMember => "Check a member".to_owned(),
        }
    }

    /// The line under the title.
    pub fn explanation(&self) -> String {
        match &self.purpose {
            PickPurpose::RoleHolder { .. } => {
                "They get what the role allows as soon as you pick them.".to_owned()
            }
            PickPurpose::MemberRoles { .. } => {
                "A member can do what any of their roles allows.".to_owned()
            }
            PickPurpose::OverrideRole { channel } => {
                format!("The role gets its own permissions in {channel}.")
            }
            PickPurpose::EffectiveMember => {
                "See what they may do in this channel, and which rule decides it.".to_owned()
            }
        }
    }

    /// Several rows are ticked and then saved; otherwise a press on a row
    /// is the pick.
    pub fn multiple(&self) -> bool {
        matches!(self.purpose, PickPurpose::MemberRoles { .. })
    }

    /// The rows are people, who are found by typing.
    pub fn searchable(&self) -> bool {
        matches!(
            self.purpose,
            PickPurpose::RoleHolder { .. } | PickPurpose::EffectiveMember
        )
    }

    /// The rows the search admits, in their order.
    pub fn visible(&self) -> Vec<&PickRow> {
        let wanted = self.search.trim().to_lowercase();
        self.rows
            .iter()
            .filter(|row| wanted.is_empty() || row.name.to_lowercase().contains(&wanted))
            .collect()
    }

    /// Ticks the row `id`, or takes its tick away. A locked row keeps what
    /// it has.
    pub fn toggle(&mut self, id: u64) {
        if let Some(row) = self.rows.iter_mut().find(|row| row.id == id)
            && !row.locked
        {
            row.checked = !row.checked;
        }
    }

    /// The ids of the ticked rows, in the order of the list.
    pub fn checked(&self) -> Vec<u64> {
        self.rows
            .iter()
            .filter(|row| row.checked)
            .map(|row| row.id)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: u64, name: &str) -> PickRow {
        PickRow {
            id,
            name: name.to_owned(),
            detail: String::new(),
            mark: PickMark::Person(Avatar::monogram(name)),
            checked: false,
            locked: false,
        }
    }

    fn picker(purpose: PickPurpose) -> Picker {
        Picker {
            purpose,
            rows: vec![row(1, "Nadia"), row(2, "Oleg"), row(3, "nadir")],
            search: String::new(),
        }
    }

    #[test]
    fn the_search_admits_names_that_hold_the_text_in_any_case() {
        let mut picker = picker(PickPurpose::EffectiveMember);
        assert_eq!(picker.visible().len(), 3);
        picker.search = "  NAD ".to_owned();
        let names: Vec<_> = picker
            .visible()
            .iter()
            .map(|row| row.name.as_str())
            .collect();
        assert_eq!(names, ["Nadia", "nadir"]);
        picker.search = "zz".to_owned();
        assert!(picker.visible().is_empty());
    }

    #[test]
    fn a_locked_row_keeps_its_tick() {
        let mut picker = picker(PickPurpose::MemberRoles {
            user: UserId(7),
            name: "Kai".to_owned(),
        });
        picker.rows[1].locked = true;
        picker.rows[1].checked = true;
        picker.toggle(1);
        picker.toggle(2);
        picker.toggle(99);
        assert_eq!(picker.checked(), [1, 2]);
        picker.toggle(1);
        assert_eq!(picker.checked(), [2]);
    }

    #[test]
    fn only_the_roles_of_a_member_are_ticked_and_only_people_are_searched() {
        let roles = picker(PickPurpose::MemberRoles {
            user: UserId(7),
            name: "Kai".to_owned(),
        });
        assert!(roles.multiple() && !roles.searchable());
        let holder = picker(PickPurpose::RoleHolder {
            role: RoleId(3),
            role_name: "Moderator".to_owned(),
        });
        assert!(!holder.multiple() && holder.searchable());
        assert_eq!(holder.title(), "Add a member to Moderator");
        let over = picker(PickPurpose::OverrideRole {
            channel: "General".to_owned(),
        });
        assert!(!over.multiple() && !over.searchable());
        assert!(over.explanation().contains("General"));
    }
}
