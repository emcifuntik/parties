//! The dialogs that pick people or roles, in the fixture core: who is on
//! each list, and what a pick does.

use parties_perm::Permissions;

use super::{edit_role, everyone_role, log, role_name};
use crate::model::{
    AuditCategory, ChannelOverride, PartyAdmin, PickMark, PickPurpose, PickRow, Picker, Prompt,
    RoleHolder, RoleId, RoleKind, ShellState, UserId,
};

fn show(state: &mut ShellState, purpose: PickPurpose, rows: Vec<PickRow>) {
    state.prompt = Some(Prompt::Pick(Picker {
        purpose,
        rows,
        search: String::new(),
    }));
}

/// A row for each member `admits` lets through, with their highest role
/// next to the name.
fn member_rows(admin: &PartyAdmin, admits: impl Fn(UserId) -> bool) -> Vec<PickRow> {
    admin
        .members
        .rows
        .iter()
        .filter(|row| admits(row.user))
        .map(|row| PickRow {
            id: row.user.0,
            name: row.name.clone(),
            detail: role_name(admin, row.role),
            mark: PickMark::Person(row.avatar.clone()),
            checked: false,
            locked: false,
        })
        .collect()
}

fn holds(admin: &PartyAdmin, role: RoleId, user: UserId) -> bool {
    admin.roles.get(role).is_some_and(|role| {
        role.holders.iter().any(|holder| holder.user == user)
            || admin
                .members
                .rows
                .iter()
                .any(|row| row.user == user && row.role == role.id)
    })
}

/// "Add member" of the role editor: the members who do not hold the role.
/// Only a role the party made has holders to add.
pub(in crate::fixtures::core) fn ask_role_holder(state: &mut ShellState) {
    let admin = &state.party_admin;
    let role = &admin.roles.draft;
    if role.kind != RoleKind::Custom {
        return;
    }
    let (id, role_name) = (role.id, role.name.clone());
    let rows = member_rows(admin, |user| !holds(admin, id, user));
    show(
        state,
        PickPurpose::RoleHolder {
            role: id,
            role_name,
        },
        rows,
    );
}

/// "Change roles" of a member: the roles of the party, ticked where the
/// member holds them.
pub(in crate::fixtures::core) fn ask_member_roles(state: &mut ShellState, user: UserId) {
    let admin = &state.party_admin;
    let Some(member) = admin.members.rows.iter().find(|row| row.user == user) else {
        return;
    };
    let name = member.name.clone();
    let rows = admin
        .roles
        .list
        .iter()
        .filter(|role| role.kind == RoleKind::Custom)
        .map(|role| PickRow {
            id: role.id.0,
            name: role.name.clone(),
            detail: match role.member_count {
                1 => "1 member".to_owned(),
                count => format!("{count} members"),
            },
            mark: PickMark::Role(role.color),
            checked: holds(admin, role.id, user),
            locked: false,
        })
        .collect();
    show(state, PickPurpose::MemberRoles { user, name }, rows);
}

/// "Add" on the Channels page: the roles without overrides in the channel
/// in the editor. Nothing opens when every role has some.
pub(in crate::fixtures::core) fn ask_override_role(state: &mut ShellState) {
    let admin = &state.party_admin;
    let channels = &admin.channels;
    let rows: Vec<PickRow> = admin
        .roles
        .list
        .iter()
        .filter(|role| role.kind != RoleKind::Owner)
        .filter(|role| channels.overrides.iter().all(|entry| entry.role != role.id))
        .map(|role| PickRow {
            id: role.id.0,
            name: role.name.clone(),
            detail: String::new(),
            mark: PickMark::Role(role.color),
            checked: false,
            locked: false,
        })
        .collect();
    if rows.is_empty() {
        return;
    }
    let channel = channels.name.clone();
    show(state, PickPurpose::OverrideRole { channel }, rows);
}

/// The member the Channels page explains a permission for: anyone.
pub(in crate::fixtures::core) fn ask_effective_member(state: &mut ShellState) {
    let rows = member_rows(&state.party_admin, |_| true);
    show(state, PickPurpose::EffectiveMember, rows);
}

/// A press on the row `id` of the open dialog: a tick where several rows
/// are chosen, else the pick itself, which closes the dialog.
pub(in crate::fixtures::core) fn pick(state: &mut ShellState, id: u64) {
    let Some(Prompt::Pick(picker)) = &mut state.prompt else {
        return;
    };
    if picker.multiple() {
        picker.toggle(id);
        return;
    }
    if !picker.rows.iter().any(|row| row.id == id && !row.locked) {
        return;
    }
    let Some(Prompt::Pick(picker)) = state.prompt.take() else {
        return;
    };
    match picker.purpose {
        PickPurpose::RoleHolder { role, .. } => {
            if let Some(name) = give_role(&mut state.party_admin, role, UserId(id)) {
                let role = role_name(&state.party_admin, role);
                log(
                    state,
                    &format!("gave role {role} to {name}"),
                    AuditCategory::Roles,
                );
            }
        }
        PickPurpose::OverrideRole { .. } => {
            let channels = &mut state.party_admin.channels;
            channels.overrides.push(ChannelOverride {
                role: RoleId(id),
                allow: Permissions::EMPTY,
                deny: Permissions::EMPTY,
            });
            channels.target = RoleId(id);
        }
        PickPurpose::EffectiveMember => {
            let admin = &mut state.party_admin;
            if let Some(row) = admin.members.rows.iter().find(|row| row.user.0 == id) {
                // A fixture resolves nothing: the answer stays, for another
                // member.
                admin.channels.effective.member = row.name.clone();
                admin.channels.effective.avatar = row.avatar.clone();
            }
        }
        // Ticked and saved, not picked.
        PickPurpose::MemberRoles { .. } => {}
    }
}

/// Going through with the dialog. "Save" of the roles of a member: they
/// hold the ticked roles and no other role the party made.
pub(in crate::fixtures::core) fn accept(state: &mut ShellState, picker: Picker) {
    let PickPurpose::MemberRoles { user, name } = &picker.purpose else {
        // Enter in the search field: the one row that is left is the
        // pick; with more or none the dialog stays.
        let only = match picker.visible().as_slice() {
            [row] => Some(row.id),
            _ => None,
        };
        state.prompt = Some(Prompt::Pick(picker));
        if let Some(id) = only {
            pick(state, id);
        }
        return;
    };
    let admin = &mut state.party_admin;
    let mut changed = 0;
    for row in &picker.rows {
        let role = RoleId(row.id);
        let held = holds(admin, role, *user);
        if row.checked && !held {
            give_role(admin, role, *user);
            changed += 1;
        } else if !row.checked && held {
            edit_role(admin, role, |role| {
                role.holders.retain(|holder| holder.user != *user);
                role.member_count = role.member_count.saturating_sub(1);
            });
            changed += 1;
        }
    }
    // The list is highest first: the first ticked role is the one their
    // row shows.
    let highest = picker
        .rows
        .iter()
        .find(|row| row.checked)
        .map_or_else(|| everyone_role(&admin.roles.list), |row| RoleId(row.id));
    // The owner's row shows the owner's role, whatever else they hold.
    let owner = admin
        .roles
        .list
        .iter()
        .find(|role| role.kind == RoleKind::Owner)
        .map(|role| role.id);
    if let Some(member) = admin.members.rows.iter_mut().find(|row| row.user == *user)
        && Some(member.role) != owner
    {
        member.role = highest;
    }
    if changed > 0 {
        log(
            state,
            &format!("changed the roles of {name}"),
            AuditCategory::Roles,
        );
    }
}

/// Makes `user` a holder of `role`. Their row shows the role when it is
/// higher than the one it showed. Returns their name.
fn give_role(admin: &mut PartyAdmin, role: RoleId, user: UserId) -> Option<String> {
    let member = admin.members.rows.iter().find(|row| row.user == user)?;
    let holder = RoleHolder {
        user,
        name: member.name.clone(),
        avatar: member.avatar.clone(),
    };
    let name = holder.name.clone();
    let already = admin
        .roles
        .get(role)
        .is_some_and(|role| role.holders.iter().any(|entry| entry.user == user));
    if !already {
        edit_role(admin, role, |role| {
            role.holders.push(holder.clone());
            role.member_count += 1;
        });
    }
    let place = |id: RoleId| admin.roles.list.iter().position(|entry| entry.id == id);
    let shown = admin
        .members
        .rows
        .iter()
        .find(|row| row.user == user)
        .map(|row| row.role)?;
    if let (Some(new), Some(old)) = (place(role), place(shown))
        && new < old
        && let Some(member) = admin.members.rows.iter_mut().find(|row| row.user == user)
    {
        member.role = role;
    }
    Some(name)
}
