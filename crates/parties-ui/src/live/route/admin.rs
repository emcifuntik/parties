//! Routing of what the settings of a party ask for.

use parties_perm::Permissions;
use parties_proto::v2::{self, delete_overwrite, overwrite::Target};

use super::super::effect::{Effect, Page, PageKind, PartyRequest, Then};
use super::super::project::{
    OWNER_ROW, admin_channel, channel_row, overrides, role_draft, role_list, wire_color,
};
use super::super::source::{PartyData, SessionSource, Sources};
use super::super::text;
use super::super::view::ViewState;
use super::{ask, confirm, copy, front, picks};
use crate::commands::AdminCommand;
use crate::model::{
    AdminChannel, ChannelOverride, ConfirmAction, JoinQr, Nickname, NicknameOf, PartyAdmin, Prompt,
    Role, RoleId, RoleKind, Roles, UserId,
};

/// The name of a member: of the directory, or of a page the user loaded.
pub(super) fn name_of(view: &ViewState, data: &PartyData, party: u64, user: u64) -> String {
    match data.member(user) {
        Some(member) => PartyData::name_of(member).to_owned(),
        None => view
            .admin
            .pages
            .get(&party)
            .and_then(|pages| pages.members.get(&user))
            .map(|member| PartyData::name_of(member).to_owned())
            .unwrap_or_else(|| "this member".to_owned()),
    }
}

/// The role in the editor, as the user has edited it so far.
fn draft(view: &ViewState, data: &PartyData) -> Role {
    role_draft(&role_list(data), view)
}

/// Changes the role in the editor.
fn edit_draft(view: &mut ViewState, data: &PartyData, edit: impl FnOnce(&mut Role)) {
    let mut role = draft(view, data);
    edit(&mut role);
    set_draft(view, Some(role));
}

/// Puts a role into the editor; the name field shows its name from now on.
fn set_draft(view: &mut ViewState, role: Option<Role>) {
    view.admin.role_draft = role;
    view.admin.role_name_typed = None;
}

/// Puts the name and the topic of the channel in the editor into their
/// fields.
pub(super) fn fill_channel_fields(view: &mut ViewState, data: &PartyData) {
    let row = admin_channel(data, view).and_then(|channel| channel_row(data, channel));
    view.admin.channel_name = row.map(|row| row.name.clone()).unwrap_or_default();
    view.admin.channel_topic = row.map(|row| row.topic.clone()).unwrap_or_default();
}

/// Puts a channel into the editor of the Channels page.
pub(super) fn select_channel(view: &mut ViewState, data: &PartyData, channel: AdminChannel) {
    if channel_row(data, channel).is_none() {
        return;
    }
    if admin_channel(data, view) == Some(channel) {
        // The fields keep what the user typed for the channel they are on.
        view.admin.channel = Some(channel);
        return;
    }
    view.admin.channel = Some(channel);
    view.admin.override_target = None;
    view.admin.extra_overrides.clear();
    fill_channel_fields(view, data);
}

/// Deletes the role in the editor: what the confirm dialog goes through
/// with.
pub(super) fn delete_role(
    view: &mut ViewState,
    data: &PartyData,
    party: u64,
    session: &SessionSource,
) -> Vec<Effect> {
    let role = draft(view, data);
    if role.kind != RoleKind::Custom {
        return Vec::new();
    }
    // The editor moves to whatever role is first once this one is gone.
    set_draft(view, None);
    if view.admin.role_filter == Some(role.id) {
        view.admin.role_filter = None;
    }
    vec![ask(
        party,
        session,
        PartyRequest::DeleteRole(v2::DeleteRole { role_id: role.id.0 }),
        format!("delete the role {}", role.name),
        Then::Nothing,
    )]
}

/// The lowest role the party made for itself, else `everyone`.
fn lowest_role(roles: &[Role]) -> Option<&Role> {
    roles
        .iter()
        .rev()
        .find(|role| role.kind == RoleKind::Custom)
        .or_else(|| roles.iter().find(|role| role.kind == RoleKind::Everyone))
}

fn ask_delete_role(view: &mut ViewState, data: &PartyData) {
    let list = role_list(data);
    let role = role_draft(&list, view);
    if role.kind != RoleKind::Custom || !list.iter().any(|entry| entry.id == role.id) {
        return;
    }
    let others: Vec<Role> = list
        .iter()
        .filter(|entry| entry.id != role.id)
        .cloned()
        .collect();
    let body = match (role.member_count, lowest_role(&others)) {
        (0, _) | (_, None) => {
            "Nobody holds it. Channels lose the overrides they have for it.".to_owned()
        }
        (holders, Some(fallback)) => format!(
            "Its {holders} holders keep {}. Channels lose the overrides they have for it.",
            fallback.name
        ),
    };
    view.prompt = Some(confirm(
        ConfirmAction::DeleteRole,
        format!("Delete {}?", role.name),
        &body,
        "Delete",
    ));
}

/// The dialog that asks before a member is removed. The user is not asked
/// about themself.
fn ask_remove(view: &mut ViewState, data: &PartyData, party: u64, user: u64, ban: bool) {
    view.admin.member_menu = None;
    if user == data.user_id {
        return;
    }
    let name = name_of(view, data, party, user);
    // The card of the member gives way to the question about them.
    view.profile_card = None;
    view.prompt = Some(if ban {
        confirm(
            ConfirmAction::Ban(crate::model::UserId(user)),
            format!("Ban {name}?"),
            "They leave the party now, and their key cannot join again, even with a valid \
             join code.",
            "Ban",
        )
    } else {
        confirm(
            ConfirmAction::Kick(crate::model::UserId(user)),
            format!("Kick {name}?"),
            "They leave the party now. They can come back with a new join code.",
            "Kick",
        )
    });
}

/// Saves the role editor: the name field and every change.
fn save_role(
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
    let doing = format!("save the role {}", saved.name);
    // The draft stays as edited: it reads as saved once the party says the
    // role is what the draft is.
    set_draft(view, Some(role));
    if unchanged {
        return Vec::new();
    }
    vec![ask(
        party,
        session,
        PartyRequest::UpdateRole(update),
        doing,
        Then::Nothing,
    )]
}

fn cycle_role_filter(view: &mut ViewState, data: &PartyData) {
    let roles: Vec<RoleId> = role_list(data)
        .iter()
        .filter(|role| role.kind == RoleKind::Custom)
        .map(|role| role.id)
        .collect();
    view.admin.role_filter = match view.admin.role_filter {
        None => roles.first().copied(),
        Some(current) => roles
            .iter()
            .position(|role| *role == current)
            .and_then(|at| roles.get(at + 1))
            .copied(),
    };
    view.admin.member_menu = None;
}

/// Takes the party name and description fields as the party's.
fn commit_profile(
    view: &mut ViewState,
    data: &PartyData,
    party: u64,
    session: &SessionSource,
) -> Vec<Effect> {
    let settings = &data.settings;
    let name = view.admin.name.trim().to_owned();
    if name.is_empty() {
        // A party keeps its name when the field is emptied.
        view.admin.name.clone_from(&settings.name);
    } else {
        view.admin.name.clone_from(&name);
    }
    // What does not fit is cut, as the server would refuse it.
    if view.admin.description.chars().count() > PartyAdmin::DESCRIPTION_MAX {
        view.admin.description = view
            .admin
            .description
            .chars()
            .take(PartyAdmin::DESCRIPTION_MAX)
            .collect();
    }
    let update = v2::UpdateServerSettings {
        base_revision: settings.revision,
        name: Some(view.admin.name.clone()).filter(|name| *name != settings.name),
        description: Some(view.admin.description.clone())
            .filter(|description| *description != settings.description),
        ..v2::UpdateServerSettings::default()
    };
    if update.name.is_none() && update.description.is_none() {
        return Vec::new();
    }
    vec![ask(
        party,
        session,
        PartyRequest::UpdateServerSettings(Box::new(update)),
        "change the party's profile",
        Then::Nothing,
    )]
}

/// Takes the name and topic fields as the channel's.
fn commit_channel(
    view: &mut ViewState,
    data: &PartyData,
    party: u64,
    session: &SessionSource,
) -> Vec<Effect> {
    let Some(row) = admin_channel(data, view).and_then(|channel| channel_row(data, channel)) else {
        return Vec::new();
    };
    let name = view.admin.channel_name.trim().to_owned();
    let topic = view.admin.channel_topic.trim().to_owned();
    if name.is_empty() {
        view.admin.channel_name.clone_from(&row.name);
    } else {
        view.admin.channel_name.clone_from(&name);
    }
    view.admin.channel_topic.clone_from(&topic);
    let update = v2::UpdateChannel {
        channel_id: row.id,
        base_revision: row.revision,
        name: Some(view.admin.channel_name.clone()).filter(|name| *name != row.name),
        topic: Some(topic).filter(|topic| *topic != row.topic),
        ..v2::UpdateChannel::default()
    };
    if update.name.is_none() && update.topic.is_none() {
        return Vec::new();
    }
    vec![ask(
        party,
        session,
        PartyRequest::UpdateChannel(update),
        "save the channel",
        Then::Nothing,
    )]
}

/// Allows or denies a permission for the role in view, in the channel in
/// the editor, or leaves it to the role. Each change is sent at once: the
/// page has no "save".
fn set_override(
    view: &mut ViewState,
    data: &PartyData,
    party: u64,
    session: &SessionSource,
    permission: Permissions,
    to: crate::model::OverrideState,
) -> Vec<Effect> {
    let Some(row) = admin_channel(data, view).and_then(|channel| channel_row(data, channel)) else {
        return Vec::new();
    };
    let list = overrides(data, row, &view.admin.extra_overrides);
    let target = view
        .admin
        .override_target
        .filter(|target| list.iter().any(|entry| entry.role == *target))
        .unwrap_or(RoleId(data.everyone_role_id));
    let Some(mut entry) = list.iter().find(|entry| entry.role == target).copied() else {
        return Vec::new();
    };
    let before = entry;
    entry.set(permission, to);
    if entry == before {
        return Vec::new();
    }
    let ChannelOverride { role, allow, deny } = entry;
    // The role stays in the list when its last override is taken away.
    if !view.admin.extra_overrides.contains(&role) {
        view.admin.extra_overrides.push(role);
    }
    let request = if allow.is_empty() && deny.is_empty() {
        PartyRequest::DeleteOverwrite(v2::DeleteOverwrite {
            channel_id: row.id,
            base_revision: row.revision,
            target: Some(delete_overwrite::Target::RoleId(role.0)),
        })
    } else {
        PartyRequest::SetOverwrite(v2::SetOverwrite {
            channel_id: row.id,
            base_revision: row.revision,
            overwrite: Some(v2::Overwrite {
                target: Some(Target::RoleId(role.0)),
                allow: allow.bits(),
                deny: deny.bits(),
            }),
        })
    };
    vec![ask(
        party,
        session,
        request,
        "change the overrides of the channel",
        Then::Nothing,
    )]
}

/// Moves the role in the editor one place up or down among the roles the
/// party made: the party is given the whole order, lowest first.
fn move_role(
    view: &ViewState,
    data: &PartyData,
    party: u64,
    session: &SessionSource,
    up: bool,
) -> Vec<Effect> {
    let mut list = role_list(data);
    let draft = role_draft(&list, view);
    let roles = Roles {
        list: list.clone(),
        draft,
    };
    let Some((at, to)) = roles.move_target(roles.draft.id, up) else {
        return Vec::new();
    };
    list.swap(at, to);
    let name = list[to].name.clone();
    vec![ask(
        party,
        session,
        PartyRequest::ReorderRoles(v2::ReorderRoles {
            role_ids: list
                .iter()
                .rev()
                .filter(|role| role.kind == RoleKind::Custom)
                .map(|role| role.id.0)
                .collect(),
        }),
        format!("move the role {name}"),
        Then::Nothing,
    )]
}

/// The join code that was just created: of the dialog of the party menu,
/// or of the panel of the Join codes page.
fn new_code(view: &ViewState) -> Option<&crate::model::NewJoinCode> {
    match &view.prompt {
        Some(Prompt::JoinCode(code)) => Some(code),
        _ => view.admin.created.as_ref(),
    }
}

pub(super) fn route(
    view: &mut ViewState,
    sources: &Sources,
    command: AdminCommand,
    _now_ms: i64,
) -> Vec<Effect> {
    let Some((party, session)) = front(view, sources) else {
        return Vec::new();
    };
    let data = &session.data;
    let fetch = |page| Effect::Fetch {
        session: session.key,
        party,
        page,
    };
    match command {
        AdminCommand::CommitPartyProfile => commit_profile(view, data, party, session),
        // The shell chooses the file; the dialog that adjusts it opens once
        // it was read, and what it keeps goes to this party.
        AdminCommand::ChangePartyPicture => {
            view.picture_for_party = true;
            vec![Effect::ChoosePicture]
        }
        AdminCommand::RemovePartyPicture => {
            if data.settings.picture_sha512.is_empty() {
                Vec::new()
            } else {
                vec![Effect::RemovePartyPicture {
                    session: session.key,
                }]
            }
        }
        // The link of the code that was just created, as a picture.
        AdminCommand::ShowJoinQr => {
            if let Some(created) = &view.admin.created {
                view.prompt = Some(Prompt::JoinQr(JoinQr {
                    link: created.link.clone(),
                    party: sources.party_name(party),
                    validity: created.validity.clone(),
                }));
            }
            Vec::new()
        }
        AdminCommand::AddRoleHolder => {
            picks::ask_role_holder(view, data, party);
            Vec::new()
        }
        AdminCommand::ChangeMemberRoles(user) => {
            view.admin.member_menu = None;
            picks::ask_member_roles(view, data, party, user.0);
            Vec::new()
        }
        AdminCommand::ChangeMemberNickname(user) => {
            view.admin.member_menu = None;
            let name = name_of(view, data, party, user.0);
            let known = data.member(user.0).is_some()
                || view
                    .admin
                    .pages
                    .get(&party)
                    .is_some_and(|pages| pages.members.contains_key(&user.0));
            if known {
                view.prompt = Some(Prompt::Nickname(Nickname {
                    of: NicknameOf::Member {
                        user: UserId(user.0),
                        current: name.clone(),
                    },
                    name,
                }));
            }
            Vec::new()
        }
        AdminCommand::PickEffectiveMember => {
            picks::ask_effective_member(view, data, party);
            Vec::new()
        }
        AdminCommand::MoveRole { up } => move_role(view, data, party, session, up),
        AdminCommand::CopyPartyAddress => copy(data.address.to_string(), "Address copied"),
        // The fingerprint as the page shows it: what two people compare.
        AdminCommand::CopyPartyKey => copy(
            text::short_fingerprint(&data.server_key.fingerprint()),
            "Key fingerprint copied",
        ),
        AdminCommand::CopyNewJoinCode => new_code(view)
            .map(|code| copy(code.code.clone(), "Join code copied"))
            .unwrap_or_default(),
        AdminCommand::CopyJoinLink => new_code(view)
            .map(|code| copy(code.link.clone(), "Join link copied"))
            .unwrap_or_default(),

        AdminCommand::SelectRole(role) => {
            // The owner's row is not a role anyone edits.
            if role != OWNER_ROW
                && let Some(saved) = role_list(data).into_iter().find(|entry| entry.id == role)
            {
                set_draft(view, Some(saved));
            }
            Vec::new()
        }
        AdminCommand::SetRoleColor(color) => {
            edit_draft(view, data, |role| {
                if role.kind == RoleKind::Custom {
                    role.color = color;
                }
            });
            Vec::new()
        }
        AdminCommand::SetRoleHoisted(on) => {
            edit_draft(view, data, |role| {
                if role.kind == RoleKind::Custom {
                    role.hoisted = on;
                }
            });
            Vec::new()
        }
        AdminCommand::SetRoleMentionable(on) => {
            edit_draft(view, data, |role| {
                if role.kind == RoleKind::Custom {
                    role.mentionable = on;
                }
            });
            Vec::new()
        }
        AdminCommand::SetRolePermission(permission, on) => {
            edit_draft(view, data, |role| {
                if on {
                    role.permissions |= permission;
                } else {
                    role.permissions -= permission;
                }
            });
            Vec::new()
        }
        AdminCommand::ResetRole => {
            let list = role_list(data);
            let id = role_draft(&list, view).id;
            set_draft(view, list.into_iter().find(|entry| entry.id == id));
            Vec::new()
        }
        AdminCommand::SaveRole => save_role(view, data, party, session),
        AdminCommand::NewRole => vec![ask(
            party,
            session,
            PartyRequest::CreateRole(v2::CreateRole {
                name: "New role".to_owned(),
                ..v2::CreateRole::default()
            }),
            "create a role",
            Then::EditNewRole,
        )],
        AdminCommand::DeleteRole => {
            ask_delete_role(view, data);
            Vec::new()
        }
        AdminCommand::RemoveRoleHolder(user) => {
            let role = draft(view, data);
            if role.kind != RoleKind::Custom
                || !role.holders.iter().any(|holder| holder.user == user)
            {
                return Vec::new();
            }
            vec![ask(
                party,
                session,
                PartyRequest::RevokeRole(v2::RevokeRole {
                    user_id: user.0,
                    role_id: role.id.0,
                }),
                format!(
                    "take the role {} from {}",
                    role.name,
                    name_of(view, data, party, user.0)
                ),
                Then::Nothing,
            )]
        }

        AdminCommand::SetMemberFilter(filter) => {
            view.admin.member_filter = filter;
            view.admin.member_menu = None;
            Vec::new()
        }
        AdminCommand::CycleMemberRoleFilter => {
            cycle_role_filter(view, data);
            Vec::new()
        }
        AdminCommand::ToggleMemberMenu(user) => {
            view.admin.member_menu = (view.admin.member_menu != Some(user.0)).then_some(user.0);
            Vec::new()
        }
        AdminCommand::CloseMemberMenu => {
            view.admin.member_menu = None;
            Vec::new()
        }
        AdminCommand::SetServerMute(user, on) => {
            view.admin.member_menu = None;
            let name = name_of(view, data, party, user.0);
            vec![ask(
                party,
                session,
                PartyRequest::ServerMute(v2::ServerMute {
                    user_id: user.0,
                    muted: on,
                }),
                if on {
                    format!("mute {name}")
                } else {
                    format!("unmute {name}")
                },
                Then::Nothing,
            )]
        }
        AdminCommand::KickMember(user) => {
            ask_remove(view, data, party, user.0, false);
            Vec::new()
        }
        AdminCommand::BanMember(user) => {
            ask_remove(view, data, party, user.0, true);
            Vec::new()
        }
        AdminCommand::LoadMoreMembers => {
            let pages = view.admin.pages.get(&party);
            match pages {
                // The last page has arrived.
                Some(pages) if pages.members_loaded && pages.members_after.is_none() => Vec::new(),
                Some(pages) => vec![fetch(Page::Members {
                    after: pages.members_after.unwrap_or(0),
                })],
                None => vec![fetch(Page::Members { after: 0 })],
            }
        }

        AdminCommand::SetCodeFilter(filter) => {
            view.admin.code_filter = filter;
            Vec::new()
        }
        // The panel asks what the code is to be; nothing is made yet.
        AdminCommand::CreateJoinCode => {
            view.admin.created = Some(super::new_code(data));
            Vec::new()
        }
        // One request makes it. The panel shows the code once the party
        // made it.
        AdminCommand::MakeJoinCode => match view.admin.created.take() {
            Some(code) if !code.is_made() => {
                vec![super::make_code(
                    party,
                    session,
                    &code,
                    Then::ShowCodeOnPage,
                )]
            }
            other => {
                view.admin.created = other;
                Vec::new()
            }
        },
        AdminCommand::RevokeJoinCode(handle) => {
            let Some(id) = view
                .admin
                .pages
                .get(&party)
                .and_then(|pages| pages.handles.id(handle))
            else {
                return Vec::new();
            };
            if view
                .admin
                .created
                .as_ref()
                .is_some_and(|created| created.id == handle)
            {
                view.admin.created = None;
            }
            vec![ask(
                party,
                session,
                PartyRequest::RevokeJoinCode(v2::RevokeJoinCode { join_code_id: id }),
                "revoke the join code",
                Then::Refetch(PageKind::JoinCodes),
            )]
        }
        AdminCommand::CloseNewJoinCode => {
            view.admin.created = None;
            Vec::new()
        }

        AdminCommand::SetAuditFilter(filter) => {
            view.admin.audit_filter = filter;
            Vec::new()
        }
        AdminCommand::LoadOlderAudit => match view.admin.pages.get(&party) {
            Some(pages) if pages.audit_has_older => pages
                .audit
                .last()
                .map(|oldest| vec![fetch(Page::Audit { before: oldest.id })])
                .unwrap_or_default(),
            _ => Vec::new(),
        },
        AdminCommand::Unban(handle) => {
            let Some(id) = view
                .admin
                .pages
                .get(&party)
                .and_then(|pages| pages.handles.id(handle))
            else {
                return Vec::new();
            };
            vec![ask(
                party,
                session,
                PartyRequest::UnbanMember(v2::UnbanMember { ban_id: id }),
                "lift the ban",
                Then::Refetch(PageKind::Bans),
            )]
        }

        AdminCommand::SelectAdminChannel(channel) => {
            select_channel(view, data, channel);
            Vec::new()
        }
        AdminCommand::CommitChannel => commit_channel(view, data, party, session),
        AdminCommand::SelectOverrideRole(role) => {
            let listed = admin_channel(data, view)
                .and_then(|channel| channel_row(data, channel))
                .is_some_and(|row| {
                    overrides(data, row, &view.admin.extra_overrides)
                        .iter()
                        .any(|entry| entry.role == role)
                });
            if listed {
                view.admin.override_target = Some(role);
            }
            Vec::new()
        }
        AdminCommand::SetOverride(permission, to) => {
            set_override(view, data, party, session, permission, to)
        }
        AdminCommand::AddOverrideRole => {
            picks::ask_override_role(view, data);
            Vec::new()
        }
    }
}
