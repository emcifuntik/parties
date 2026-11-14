//! The dialog that picks people or roles: who is on each list, and what a
//! pick asks of the party.
//!
//! The rows are the session's: the members it mirrors and the pages the
//! user loaded, the roles by rank. They are taken when the dialog opens.

use parties_proto::v2;

use super::super::effect::{Effect, PartyRequest, Then};
use super::super::project::{admin_channel, channel_row, overrides, role_draft, role_list};
use super::super::source::{PartyData, SessionSource};
use super::super::view::ViewState;
use super::admin::name_of;
use super::ask;
use crate::model::{
    Avatar, PickMark, PickPurpose, PickRow, Picker, Prompt, RoleId, RoleKind, UserId,
};

fn show(view: &mut ViewState, purpose: PickPurpose, rows: Vec<PickRow>) {
    view.prompt = Some(Prompt::Pick(Picker {
        purpose,
        rows,
        search: String::new(),
    }));
}

/// Every member the window knows of the party: the directory the session
/// mirrors and the pages the user loaded, by name and id.
fn members<'a>(view: &'a ViewState, data: &'a PartyData, party: u64) -> Vec<&'a v2::Member> {
    let mut members: Vec<&v2::Member> = data.members.values().map(|member| &**member).collect();
    if !data.members.contains(data.user_id) {
        members.push(&data.me);
    }
    if let Some(pages) = view.admin.pages.get(&party) {
        members.extend(
            pages
                .members
                .values()
                .filter(|member| data.member(member.user_id).is_none()),
        );
    }
    members
        .sort_by_cached_key(|member| (PartyData::name_of(member).to_lowercase(), member.user_id));
    members
}

/// A row for each member `admits` lets through, with their highest role
/// next to the name.
fn member_rows(
    view: &ViewState,
    data: &PartyData,
    party: u64,
    admits: impl Fn(&v2::Member) -> bool,
) -> Vec<PickRow> {
    members(view, data, party)
        .into_iter()
        .filter(|member| admits(member))
        .map(|member| {
            let name = PartyData::name_of(member).to_owned();
            PickRow {
                id: member.user_id,
                detail: data
                    .top_role(member)
                    .map(|role| role.name.clone())
                    .unwrap_or_default(),
                mark: PickMark::Person(Avatar::monogram(&name)),
                name,
                checked: false,
                locked: false,
            }
        })
        .collect()
}

/// "Add member" of the role editor: the members who do not hold the role.
/// Only a role the party made has holders to add.
pub(super) fn ask_role_holder(view: &mut ViewState, data: &PartyData, party: u64) {
    let role = role_draft(&role_list(data), view);
    if role.kind != RoleKind::Custom {
        return;
    }
    let rows = member_rows(view, data, party, |member| {
        !member.role_ids.contains(&role.id.0)
    });
    show(
        view,
        PickPurpose::RoleHolder {
            role: role.id,
            role_name: role.name,
        },
        rows,
    );
}

/// The highest position among the roles the user holds; `None` for the
/// owner, whom no role outranks.
fn own_rank(data: &PartyData) -> Option<u32> {
    if data.owner_id != 0 && data.owner_id == data.user_id {
        return None;
    }
    Some(data.top_role(data.own()).map_or(0, |role| role.position))
}

/// "Change roles" of a member: the roles of the party, ticked where the
/// member holds them. A role that is not under the user's own is shown and
/// cannot be changed: the party would refuse it.
pub(super) fn ask_member_roles(view: &mut ViewState, data: &PartyData, party: u64, user: u64) {
    let Some(member) = members(view, data, party)
        .into_iter()
        .find(|member| member.user_id == user)
    else {
        return;
    };
    let rank = own_rank(data);
    let rows = role_list(data)
        .into_iter()
        .filter(|role| role.kind == RoleKind::Custom)
        .map(|role| PickRow {
            id: role.id.0,
            detail: match role.member_count {
                1 => "1 member".to_owned(),
                count => format!("{count} members"),
            },
            mark: PickMark::Role(role.color),
            checked: member.role_ids.contains(&role.id.0),
            locked: rank.is_some_and(|rank| {
                data.roles
                    .get(role.id.0)
                    .is_none_or(|row| row.position >= rank)
            }),
            name: role.name,
        })
        .collect();
    let name = PartyData::name_of(member).to_owned();
    show(
        view,
        PickPurpose::MemberRoles {
            user: UserId(user),
            name,
        },
        rows,
    );
}

/// "Add" on the Channels page: the roles without overrides in the channel
/// in the editor. Nothing opens when every role has some.
pub(super) fn ask_override_role(view: &mut ViewState, data: &PartyData) {
    let Some(row) = admin_channel(data, view).and_then(|channel| channel_row(data, channel)) else {
        return;
    };
    let listed = overrides(data, row, &view.admin.extra_overrides);
    let rows: Vec<PickRow> = role_list(data)
        .into_iter()
        .filter(|role| role.kind != RoleKind::Owner)
        .filter(|role| listed.iter().all(|entry| entry.role != role.id))
        .map(|role| PickRow {
            id: role.id.0,
            name: role.name,
            detail: String::new(),
            mark: PickMark::Role(role.color),
            checked: false,
            locked: false,
        })
        .collect();
    if rows.is_empty() {
        return;
    }
    show(
        view,
        PickPurpose::OverrideRole {
            channel: row.name.clone(),
        },
        rows,
    );
}

/// The member the Channels page explains a permission for: anyone the
/// window knows.
pub(super) fn ask_effective_member(view: &mut ViewState, data: &PartyData, party: u64) {
    let rows = member_rows(view, data, party, |_| true);
    show(view, PickPurpose::EffectiveMember, rows);
}

/// A press on the row `id` of the open dialog: a tick where several rows
/// are chosen, else the pick itself, which closes the dialog.
pub(super) fn pick(
    view: &mut ViewState,
    party: u64,
    session: &SessionSource,
    id: u64,
) -> Vec<Effect> {
    let Some(Prompt::Pick(picker)) = &mut view.prompt else {
        return Vec::new();
    };
    if picker.multiple() {
        picker.toggle(id);
        return Vec::new();
    }
    if !picker.rows.iter().any(|row| row.id == id && !row.locked) {
        return Vec::new();
    }
    let Some(Prompt::Pick(picker)) = view.prompt.take() else {
        return Vec::new();
    };
    let data = &session.data;
    match picker.purpose {
        PickPurpose::RoleHolder { role, role_name } => vec![ask(
            party,
            session,
            PartyRequest::AssignRole(v2::AssignRole {
                user_id: id,
                role_id: role.0,
            }),
            format!(
                "give the role {role_name} to {}",
                name_of(view, data, party, id)
            ),
            Then::Nothing,
        )],
        // The role is listed with nothing overridden; the party hears of it
        // with the first permission that is allowed or denied.
        PickPurpose::OverrideRole { .. } => {
            let role = RoleId(id);
            if !view.admin.extra_overrides.contains(&role) {
                view.admin.extra_overrides.push(role);
            }
            view.admin.override_target = Some(role);
            Vec::new()
        }
        // The projection resolves the permission for them from now on.
        PickPurpose::EffectiveMember => {
            view.admin.effective_member = Some(id);
            Vec::new()
        }
        // Ticked and saved, not picked.
        PickPurpose::MemberRoles { .. } => Vec::new(),
    }
}

/// Going through with the dialog. "Save" of the roles of a member: a
/// request for every role that was ticked or unticked. In a dialog that
/// picks, Enter in the search field picks the one row that is left.
pub(super) fn accept(
    view: &mut ViewState,
    party: u64,
    session: &SessionSource,
    picker: Picker,
) -> Vec<Effect> {
    let PickPurpose::MemberRoles { user, name } = &picker.purpose else {
        let only = match picker.visible().as_slice() {
            [row] => Some(row.id),
            _ => None,
        };
        view.prompt = Some(Prompt::Pick(picker));
        return match only {
            Some(id) => pick(view, party, session, id),
            None => Vec::new(),
        };
    };
    let data = &session.data;
    // What the member holds now: the dialog may have been open a while.
    let held: Vec<u64> = data
        .member(user.0)
        .or_else(|| {
            view.admin
                .pages
                .get(&party)
                .and_then(|pages| pages.members.get(&user.0))
        })
        .map(|member| member.role_ids.clone())
        .unwrap_or_default();
    picker
        .rows
        .iter()
        .filter(|row| !row.locked)
        .filter_map(|row| {
            let holds = held.contains(&row.id);
            if row.checked && !holds {
                Some(ask(
                    party,
                    session,
                    PartyRequest::AssignRole(v2::AssignRole {
                        user_id: user.0,
                        role_id: row.id,
                    }),
                    format!("give the role {} to {name}", row.name),
                    Then::Nothing,
                ))
            } else if !row.checked && holds {
                Some(ask(
                    party,
                    session,
                    PartyRequest::RevokeRole(v2::RevokeRole {
                        user_id: user.0,
                        role_id: row.id,
                    }),
                    format!("take the role {} from {name}", row.name),
                    Then::Nothing,
                ))
            } else {
                None
            }
        })
        .collect()
}
