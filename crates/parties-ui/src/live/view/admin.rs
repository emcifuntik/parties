//! What only the window knows of the settings of a party.

use std::collections::BTreeMap;

use super::{PartyPages, ProfileDraft, Saving};
use crate::model::{
    AdminChannel, AuditFilter, CodeFilter, MemberFilter, NewJoinCode, Role, RoleId,
};

/// The window's own part of the party settings.
#[derive(Clone, Debug, PartialEq)]
pub struct AdminView {
    pub profile: ProfileDraft,
    /// The texts of the fields, as their inputs hold them.
    pub member_search: String,
    pub channel_name: String,
    pub channel_topic: String,
    /// The role in the editor, as the user has edited it.
    pub role_draft: Option<Role>,
    /// What the user typed into the name field of the role editor since
    /// the draft was last made: the name of the draft once there is one.
    pub role_name_typed: Option<String>,
    /// The save of a role that is under way, and the role.
    pub role_saving: Option<(RoleId, Saving)>,
    pub member_filter: MemberFilter,
    pub role_filter: Option<RoleId>,
    /// The member whose menu is open on the Members page.
    pub member_menu: Option<u64>,
    pub code_filter: CodeFilter,
    /// The join code that was just created, shown in full this once.
    pub created: Option<NewJoinCode>,
    pub audit_filter: AuditFilter,
    /// The channel in the editor of the Channels page.
    pub channel: Option<AdminChannel>,
    /// The role whose overrides the Channels page shows.
    pub override_target: Option<RoleId>,
    /// Roles the user added to the overrides of the channel in the editor
    /// that do not override anything there yet.
    pub extra_overrides: Vec<RoleId>,
    /// The member whose permission the Channels page explains; the user
    /// themself while nobody else was picked.
    pub effective_member: Option<u64>,
    /// The rows the bulk requests brought, by party.
    pub pages: BTreeMap<u64, PartyPages>,
}

impl Default for AdminView {
    fn default() -> Self {
        Self {
            profile: ProfileDraft::default(),
            member_search: String::new(),
            channel_name: String::new(),
            channel_topic: String::new(),
            role_draft: None,
            role_name_typed: None,
            role_saving: None,
            member_filter: MemberFilter::All,
            role_filter: None,
            member_menu: None,
            code_filter: CodeFilter::All,
            created: None,
            audit_filter: AuditFilter::All,
            channel: None,
            override_target: None,
            extra_overrides: Vec::new(),
            effective_member: None,
            pages: BTreeMap::new(),
        }
    }
}
