//! The save of the role editor.

use parties_proto::v2;

use super::super::ask;
use super::set_draft;
use crate::live::effect::{Effect, PartyRequest, Then};
use crate::live::project::{role_draft, role_list, wire_color};
use crate::live::source::{PartyData, SessionSource};
use crate::live::view::{Saving, ViewState};
use crate::model::{RoleId, RoleKind};
use crate::msg;

/// Saves the role editor: the name field and every change. While a save of
/// the role is under way there is no second one.
pub(super) fn save_role(
    view: &mut ViewState,
    data: &PartyData,
    party: u64,
    session: &SessionSource,
) -> Vec<Effect> {
    let list = role_list(data);
    let mut role = role_draft(&list, view);
    let Some(saved) = list.iter().find(|entry| entry.id == role.id) else {
        return Vec::new();
    };
    let Some(row) = data.roles.get(role.id.0) else {
        return Vec::new();
    };
    let under_way = |(id, saving): (RoleId, Saving)| id == role.id && !saving.is_over(row.revision);
    if view.admin.role_saving.is_some_and(under_way) {
        return Vec::new();
    }
    role.name = role.name.trim().to_owned();
    if role.name.is_empty() || role.kind != RoleKind::Custom {
        role.name.clone_from(&saved.name);
    }
    let update = v2::UpdateRole {
        role_id: row.id,
        base_revision: row.revision,
        name: Some(role.name.clone()).filter(|name| *name != saved.name),
        color: (role.color != saved.color).then(|| wire_color(role.color)),
        permissions: (role.permissions != saved.permissions).then(|| role.permissions.bits()),
        limits: None,
        hoisted: (role.hoisted != saved.hoisted).then_some(role.hoisted),
        mentionable: (role.mentionable != saved.mentionable).then_some(role.mentionable),
        requires_hardware_key: None,
    };
    let unchanged = update.name.is_none()
        && update.color.is_none()
        && update.permissions.is_none()
        && update.hoisted.is_none()
        && update.mentionable.is_none();
    let id = role.id;
    let failed = msg::failed_save_role(&saved.name);
    // The draft stays as edited: it reads as saved once the party says the
    // role is what the draft is.
    set_draft(view, Some(role));
    if unchanged {
        return Vec::new();
    }
    view.admin.role_saving = Some((id, Saving::new(row.revision)));
    vec![ask(
        party,
        session,
        PartyRequest::UpdateRole(update),
        failed,
        Then::RoleSaved(id),
    )]
}
