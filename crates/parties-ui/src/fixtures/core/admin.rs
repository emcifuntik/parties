//! The party settings in the fixture core: every command edits the state in
//! memory, and what a moderator does lands in the audit log.

use std::collections::HashMap;

use parties_perm::Permissions;

use super::toast;
use crate::{
    commands::AdminCommand,
    fixtures::party_admin::{FIXTURE_NEW_CODE, effective_check, new_join_code},
    model::{
        AdminChannel, AuditActor, AuditCategory, AuditEntry, AuditPart, Avatar, Ban, ChannelId,
        ChannelOverride, CodeEnds, CodeStatus, JoinCodeRow, JoinQr, NewJoinCode, PartyAdmin,
        Picture, Presence, ProfileCard, Prompt, Role, RoleColor, RoleId, RoleKind, RoomId,
        ShellState, TextChannel, ToastKind, UserId, VoiceRoom,
    },
    msg,
};

pub(super) mod picks;
mod prompts;

/// The codes the fixture hands out after the first one.
const MORE_CODES: [&str; 3] = ["M3VXH8T2QK", "B9RLC5WD7N", "Z4GTY6PJ1E"];

/// What the fixture remembers about the party settings between commands.
#[derive(Debug, Default)]
pub(super) struct AdminCore {
    /// The overrides of the channels that are not in the editor.
    parked_overrides: HashMap<AdminChannel, Vec<ChannelOverride>>,
    /// How many things the fixture has created: codes, roles, channels.
    created: u64,
    /// How loud each member is for the user, and whether they are muted
    /// for them: what the card of a member sets.
    heard: HashMap<UserId, (i32, bool)>,
}

impl AdminCore {
    pub(super) fn handle(&mut self, state: &mut ShellState, command: AdminCommand) {
        match command {
            AdminCommand::CommitPartyProfile => commit_profile(state),
            // A fixture has no files to choose from: the picture the party
            // has is the one to adjust, or the sample when it has none.
            AdminCommand::ChangePartyPicture => {
                let source = state
                    .party
                    .picture
                    .clone()
                    .unwrap_or_else(crate::fixtures::sample_picture);
                state.crop = Some(crate::fixtures::crop_of(source).for_party(true));
            }
            AdminCommand::RemovePartyPicture => {
                if state.party.picture.is_some() {
                    set_party_picture(state, None);
                    toast(state, ToastKind::Done, msg::party_picture_removed());
                }
            }
            // The link of the code that was just created, as a picture.
            AdminCommand::ShowJoinQr => {
                if let Some(created) = &state.party_admin.join_codes.created {
                    state.prompt = Some(Prompt::JoinQr(JoinQr {
                        link: created.link.clone(),
                        party: state.party.name.clone(),
                        validity: created.validity.clone(),
                    }));
                }
            }
            AdminCommand::ChangeMemberNickname(user) => {
                state.party_admin.members.menu = None;
                prompts::ask_nickname(state, user);
            }
            AdminCommand::AddRoleHolder => picks::ask_role_holder(state),
            AdminCommand::ChangeMemberRoles(user) => {
                state.party_admin.members.menu = None;
                picks::ask_member_roles(state, user);
            }
            AdminCommand::PickEffectiveMember => picks::ask_effective_member(state),
            // The clipboard belongs to the shell; the notice is what a
            // person sees of it.
            AdminCommand::CopyPartyAddress => toast(state, ToastKind::Done, msg::copied_address()),
            AdminCommand::CopyPartyKey => {
                toast(state, ToastKind::Done, msg::copied_party_fingerprint())
            }
            AdminCommand::CopyNewJoinCode => toast(state, ToastKind::Done, msg::copied_join_code()),
            AdminCommand::CopyJoinLink => toast(state, ToastKind::Done, msg::copied_join_link()),

            AdminCommand::SelectRole(role) => select_role(&mut state.party_admin, role),
            AdminCommand::SetRoleColor(color) => {
                let draft = &mut state.party_admin.roles.draft;
                if draft.kind == RoleKind::Custom {
                    draft.color = color;
                }
            }
            AdminCommand::SetRoleHoisted(on) => {
                let draft = &mut state.party_admin.roles.draft;
                if draft.kind == RoleKind::Custom {
                    draft.hoisted = on;
                }
            }
            AdminCommand::SetRoleMentionable(on) => {
                let draft = &mut state.party_admin.roles.draft;
                if draft.kind == RoleKind::Custom {
                    draft.mentionable = on;
                }
            }
            AdminCommand::SetRolePermission(permission, on) => {
                let draft = &mut state.party_admin.roles.draft;
                if on {
                    draft.permissions |= permission;
                } else {
                    draft.permissions -= permission;
                }
            }
            AdminCommand::ResetRole => {
                let roles = &mut state.party_admin.roles;
                if let Some(saved) = roles.saved().cloned() {
                    roles.draft = saved;
                }
            }
            AdminCommand::SaveRole => save_role(state),
            AdminCommand::NewRole => self.new_role(&mut state.party_admin),
            AdminCommand::DeleteRole => prompts::ask_delete_role(state),
            AdminCommand::MoveRole { up } => move_role(state, up),
            AdminCommand::RemoveRoleHolder(user) => remove_holder(state, user),

            AdminCommand::SetMemberFilter(filter) => {
                let members = &mut state.party_admin.members;
                members.filter = filter;
                members.menu = None;
            }
            AdminCommand::CycleMemberRoleFilter => cycle_role_filter(&mut state.party_admin),
            AdminCommand::ToggleMemberMenu(user) => {
                let members = &mut state.party_admin.members;
                members.menu = (members.menu != Some(user)).then_some(user);
            }
            AdminCommand::CloseMemberMenu => state.party_admin.members.menu = None,
            AdminCommand::SetServerMute(user, on) => set_server_mute(state, user, on),
            AdminCommand::KickMember(user) => prompts::ask_kick(state, user),
            AdminCommand::BanMember(user) => prompts::ask_ban(state, user),
            // A fixture has no members beyond the ones it lists.
            AdminCommand::LoadMoreMembers => {}

            AdminCommand::SetCodeFilter(filter) => state.party_admin.join_codes.filter = filter,
            // The panel asks first; the code is made on purpose.
            AdminCommand::CreateJoinCode => {
                state.party_admin.join_codes.created = Some(code_draft(state));
            }
            AdminCommand::MakeJoinCode => {
                if let Some(draft) = state
                    .party_admin
                    .join_codes
                    .created
                    .take_if(|code| !code.is_made())
                {
                    self.create_code(state, &draft);
                }
            }
            AdminCommand::RevokeJoinCode(code) => revoke_code(state, code),
            AdminCommand::CloseNewJoinCode => state.party_admin.join_codes.created = None,

            AdminCommand::SetAuditFilter(filter) => state.party_admin.audit.filter = filter,
            AdminCommand::LoadOlderAudit => load_older(state),
            AdminCommand::Unban(ban) => unban(state, ban),

            AdminCommand::SelectAdminChannel(channel) => self.select_channel(state, channel),
            AdminCommand::CommitChannel => commit_channel(state),
            AdminCommand::SelectOverrideRole(role) => {
                let channels = &mut state.party_admin.channels;
                if channels.overrides.iter().any(|entry| entry.role == role) {
                    channels.target = role;
                }
            }
            AdminCommand::SetOverride(permission, to) => {
                let channels = &mut state.party_admin.channels;
                let target = channels.target;
                if let Some(entry) = channels
                    .overrides
                    .iter_mut()
                    .find(|entry| entry.role == target)
                {
                    entry.set(permission, to);
                }
            }
            AdminCommand::AddOverrideRole => picks::ask_override_role(state),
        }
    }

    /// Keeps what the open card holds for its member.
    pub(super) fn remember_card(&mut self, state: &ShellState) {
        if let Some(card) = &state.profile_card {
            self.heard
                .insert(card.user, (card.volume, card.muted_for_me));
        }
    }

    /// The open card after the party settings changed under it: the member
    /// may be muted for everyone now, or gone.
    pub(super) fn refresh_card(&self, state: &mut ShellState) {
        let Some(user) = state.profile_card.as_ref().map(|card| card.user) else {
            return;
        };
        // A question about them takes the place of the card.
        state.profile_card = if state.prompt.is_some() {
            None
        } else {
            self.profile_card(state, user)
        };
    }

    /// The card of a member the party settings know.
    pub(super) fn profile_card(&self, state: &ShellState, user: UserId) -> Option<ProfileCard> {
        let admin = &state.party_admin;
        let row = admin.members.rows.iter().find(|row| row.user == user)?;
        // "14 Mar 2026, join code from tuxick": when, and how.
        let (since, how) = row.joined.split_once(", ").unwrap_or((&row.joined, ""));
        let mut joined_with = how.to_owned();
        if let Some(first) = joined_with.get(..1) {
            let upper = first.to_uppercase();
            joined_with.replace_range(..1, &upper);
        }
        // What the members panel says about them, after their presence.
        let listed = state
            .members
            .groups
            .iter()
            .flat_map(|group| &group.members)
            .find(|member| member.user == user);
        let status = match listed {
            Some(member) if !member.status.is_empty() => {
                let mut doing = member.status.clone();
                if let Some(first) = doing.get(..1) {
                    let lower = first.to_lowercase();
                    doing.replace_range(..1, &lower);
                }
                format!("{}, {doing}", row.presence.label())
            }
            _ => row.presence.label().to_owned(),
        };
        let (volume, muted_for_me) = self.heard.get(&user).copied().unwrap_or((100, false));
        // The fixture's user owns the party: they may moderate everyone.
        Some(ProfileCard {
            user,
            name: row.name.clone(),
            avatar: row.avatar.clone(),
            presence: row.presence,
            is_self: row.is_self,
            role: Some(row.role),
            status,
            member_since: since.to_owned(),
            key: row.key,
            fingerprint: row.fingerprint.clone(),
            joined_with,
            volume,
            muted_for_me,
            server_muted: row.server_muted,
            actions: row.actions,
        })
    }

    fn next(&mut self) -> u64 {
        self.created += 1;
        self.created
    }

    /// A role with no permissions of its own, right above `everyone`.
    fn new_role(&mut self, admin: &mut PartyAdmin) {
        let id = RoleId(1000 + self.next());
        let role = Role {
            id,
            name: msg::roles_new().to_owned(),
            color: RoleColor::Grey,
            kind: RoleKind::Custom,
            member_count: 0,
            hoisted: false,
            mentionable: false,
            permissions: Permissions::EMPTY,
            holders: Vec::new(),
        };
        let roles = &mut admin.roles;
        let at = roles
            .list
            .iter()
            .position(|role| role.kind == RoleKind::Everyone)
            .unwrap_or(roles.list.len());
        roles.list.insert(at, role.clone());
        roles.draft = role;
    }

    /// Makes the code `draft` asked for, and shows it.
    pub(in crate::fixtures::core) fn create_code(
        &mut self,
        state: &mut ShellState,
        draft: &NewJoinCode,
    ) {
        let n = self.next();
        let codes = &mut state.party_admin.join_codes;
        let id = codes.codes.iter().map(|code| code.id).max().unwrap_or(0) + 1;
        let role = draft.role;
        // The code of the frame first, when the list does not hold it yet.
        let taken = codes
            .codes
            .iter()
            .any(|code| FIXTURE_NEW_CODE.starts_with(&code.prefix));
        let code = if taken {
            MORE_CODES[(n as usize - 1) % MORE_CODES.len()]
        } else {
            FIXTURE_NEW_CODE
        };
        let mut created = new_join_code(id, role, code);
        created.note.clone_from(&draft.note);
        if created.expires != draft.expires {
            created.validity = NewJoinCode::validity_text(1, CodeEnds::Within(&draft.expires));
            created.expires.clone_from(&draft.expires);
        }
        // A row shows the first half of the secret, as the party does.
        let prefix: String = code.chars().take(5).collect();
        codes.codes.insert(
            0,
            JoinCodeRow {
                id,
                prefix,
                creator: state.me.name.clone(),
                creator_avatar: state.me.avatar.clone(),
                mine: true,
                role,
                expires: format!("in {}", created.expires),
                status: CodeStatus::Unused,
                note: "Just now".to_owned(),
            },
        );
        codes.created = Some(created);
        let role_name = role_name(&state.party_admin, role);
        log(
            state,
            &format!("created a join code for role {role_name}"),
            AuditCategory::JoinCodes,
        );
    }

    fn select_channel(&mut self, state: &mut ShellState, channel: AdminChannel) {
        let (name, topic, people_now) = match channel {
            AdminChannel::Voice(id) => {
                let Some(room) = state.voice_rooms.iter().find(|room| room.id == id) else {
                    return;
                };
                (
                    room.name.clone(),
                    room.topic.clone(),
                    room.members.len() as u32,
                )
            }
            AdminChannel::Text(id) => {
                let Some(text) = state.text_channels.iter().find(|entry| entry.id == id) else {
                    return;
                };
                let topic = if state.chat.channel == id {
                    state.chat.topic.clone()
                } else {
                    String::new()
                };
                (text.name.clone(), topic, 0)
            }
        };
        let everyone = everyone_role(&state.party_admin.roles.list);
        let channels = &mut state.party_admin.channels;
        if channels.selected == channel {
            return;
        }
        let next = self.parked_overrides.remove(&channel).unwrap_or_else(|| {
            vec![ChannelOverride {
                role: everyone,
                allow: Permissions::EMPTY,
                deny: Permissions::EMPTY,
            }]
        });
        let previous = std::mem::replace(&mut channels.overrides, next);
        self.parked_overrides.insert(channels.selected, previous);
        channels.selected = channel;
        channels.name = name;
        channels.topic = topic;
        channels.people_now = people_now;
        channels.target = everyone;
    }

    fn new_channel(&mut self, state: &mut ShellState, voice: bool, name: String) {
        let n = self.next();
        let channel = if voice {
            let id = RoomId(1000 + n);
            state.voice_rooms.push(VoiceRoom {
                id,
                name,
                topic: String::new(),
                members: Vec::new(),
                streams: Vec::new(),
            });
            state.party_admin.stats.voice_rooms += 1;
            AdminChannel::Voice(id)
        } else {
            let id = ChannelId(1000 + n);
            state.text_channels.push(TextChannel {
                id,
                name,
                unread: false,
                mentions: 0,
            });
            state.party_admin.stats.text_channels += 1;
            AdminChannel::Text(id)
        };
        self.select_channel(state, channel);
        let what = if voice { "voice room" } else { "text channel" };
        log(state, &format!("created a {what}"), AuditCategory::Channels);
    }
}

/// Adds what the user just did to the top of the audit log.
fn log(state: &mut ShellState, action: &str, category: AuditCategory) {
    state.party_admin.audit.entries.insert(
        0,
        AuditEntry {
            actor: AuditActor::Member {
                name: state.me.name.clone(),
                avatar: state.me.avatar.clone(),
            },
            action: vec![AuditPart::Text(action.to_owned())],
            category,
            when: "Just now".to_owned(),
        },
    );
}

fn role_name(admin: &PartyAdmin, role: RoleId) -> String {
    admin
        .roles
        .get(role)
        .map_or_else(String::new, |role| role.name.clone())
}

fn everyone_role(roles: &[Role]) -> RoleId {
    roles
        .iter()
        .find(|role| role.kind == RoleKind::Everyone)
        .or(roles.last())
        .map_or(RoleId(0), |role| role.id)
}

/// The lowest role the party made for itself, else `everyone`.
fn lowest_role(roles: &[Role]) -> RoleId {
    roles
        .iter()
        .rev()
        .find(|role| role.kind == RoleKind::Custom)
        .map_or_else(|| everyone_role(roles), |role| role.id)
}

/// Applies `edit` to a role as the party has it and, when it is the one in
/// the editor, to the draft too: a change of membership is not an edit of
/// the role.
fn edit_role(admin: &mut PartyAdmin, id: RoleId, edit: impl Fn(&mut Role)) {
    let roles = &mut admin.roles;
    if let Some(role) = roles.list.iter_mut().find(|role| role.id == id) {
        edit(role);
    }
    if roles.draft.id == id {
        edit(&mut roles.draft);
    }
}

/// The party in view has a new picture, or none: on its header, on its
/// item of the switcher and on its card on Home.
pub(in crate::fixtures) fn set_party_picture(state: &mut ShellState, picture: Option<Picture>) {
    state.party.picture.clone_from(&picture);
    let Some(party) = state.switcher.connected else {
        return;
    };
    for tab in &mut state.switcher.parties {
        if tab.id == party {
            tab.picture.clone_from(&picture);
        }
    }
    for card in &mut state.home.parties {
        if card.id == party {
            card.picture.clone_from(&picture);
        }
    }
}

fn commit_profile(state: &mut ShellState) {
    let admin = &mut state.party_admin;
    let name = admin.name.trim().to_owned();
    if name.is_empty() {
        // A party keeps its name when the field is emptied.
        admin.name.clone_from(&state.party.name);
    } else {
        admin.name.clone_from(&name);
        state.party.name.clone_from(&name);
        let connected = state.switcher.connected;
        for tab in &mut state.switcher.parties {
            if Some(tab.id) == connected {
                tab.name.clone_from(&name);
            }
        }
        for card in &mut state.home.parties {
            if Some(card.id) == connected {
                card.name.clone_from(&name);
            }
        }
    }
    // What does not fit is cut, as the server would refuse it.
    if admin.description.chars().count() > PartyAdmin::DESCRIPTION_MAX {
        admin.description = admin
            .description
            .chars()
            .take(PartyAdmin::DESCRIPTION_MAX)
            .collect();
    }
}

fn select_role(admin: &mut PartyAdmin, id: RoleId) {
    let roles = &mut admin.roles;
    // The owner's row is not a role anyone edits.
    if let Some(role) = roles.get(id).filter(|role| role.kind != RoleKind::Owner) {
        roles.draft = role.clone();
    }
}

fn save_role(state: &mut ShellState) {
    let roles = &mut state.party_admin.roles;
    let Some(saved) = roles.saved().cloned() else {
        return;
    };
    let mut draft = roles.draft.clone();
    draft.name = draft.name.trim().to_owned();
    if draft.name.is_empty() || draft.kind != RoleKind::Custom {
        draft.name.clone_from(&saved.name);
    }
    if draft == saved {
        roles.draft = draft;
        return;
    }
    let action = if draft.permissions != saved.permissions {
        format!("changed permissions of {}", draft.name)
    } else if draft.name != saved.name {
        format!("renamed role {} to {}", saved.name, draft.name)
    } else {
        format!("edited role {}", draft.name)
    };
    if let Some(slot) = roles.list.iter_mut().find(|role| role.id == draft.id) {
        *slot = draft.clone();
    }
    roles.draft = draft;
    log(state, &action, AuditCategory::Roles);
}

fn delete_role(state: &mut ShellState) {
    let admin = &mut state.party_admin;
    let id = admin.roles.draft.id;
    let Some(role) = admin
        .roles
        .get(id)
        .filter(|role| role.kind == RoleKind::Custom)
        .cloned()
    else {
        return;
    };
    admin.roles.list.retain(|entry| entry.id != id);
    // Its holders keep the lowest role that is left.
    let fallback = lowest_role(&admin.roles.list);
    let mut moved = 0;
    for row in &mut admin.members.rows {
        if row.role == id {
            row.role = fallback;
            moved += 1;
        }
    }
    if fallback != everyone_role(&admin.roles.list) {
        edit_role(admin, fallback, |entry| entry.member_count += moved);
    }
    if admin.members.role_filter == Some(id) {
        admin.members.role_filter = None;
    }
    for code in &mut admin.join_codes.codes {
        if code.role == id {
            code.role = fallback;
        }
    }
    admin.channels.overrides.retain(|entry| entry.role != id);
    if admin.channels.target == id {
        admin.channels.target = everyone_role(&admin.roles.list);
    }
    // The editor moves to the role that took its place in the list.
    let next = admin
        .roles
        .list
        .iter()
        .find(|entry| entry.kind != RoleKind::Owner)
        .cloned();
    if let Some(next) = next {
        admin.roles.draft = next;
    }
    log(
        state,
        &format!("deleted role {}", role.name),
        AuditCategory::Roles,
    );
}

/// Moves the role in the editor one place up or down among the roles the
/// party made.
fn move_role(state: &mut ShellState, up: bool) {
    let roles = &mut state.party_admin.roles;
    let Some((at, to)) = roles.move_target(roles.draft.id, up) else {
        return;
    };
    roles.list.swap(at, to);
    let (moved, other) = (roles.list[to].name.clone(), roles.list[at].name.clone());
    let place = if up { "above" } else { "under" };
    log(
        state,
        &format!("moved role {moved} {place} {other}"),
        AuditCategory::Roles,
    );
}

fn remove_holder(state: &mut ShellState, user: UserId) {
    let admin = &mut state.party_admin;
    let id = admin.roles.draft.id;
    let Some(holder) = admin
        .roles
        .get(id)
        .and_then(|role| role.holders.iter().find(|holder| holder.user == user))
        .cloned()
    else {
        return;
    };
    edit_role(admin, id, |role| {
        role.holders.retain(|entry| entry.user != user);
        role.member_count = role.member_count.saturating_sub(1);
    });
    let fallback = lowest_role(&admin.roles.list);
    let fallback = if fallback == id {
        everyone_role(&admin.roles.list)
    } else {
        fallback
    };
    for row in &mut admin.members.rows {
        if row.user == user && row.role == id {
            row.role = fallback;
        }
    }
    let role = role_name(admin, id);
    log(
        state,
        &format!("took role {role} from {}", holder.name),
        AuditCategory::Roles,
    );
}

fn cycle_role_filter(admin: &mut PartyAdmin) {
    let roles: Vec<RoleId> = admin
        .roles
        .list
        .iter()
        .filter(|role| role.kind != RoleKind::Everyone)
        .map(|role| role.id)
        .collect();
    let members = &mut admin.members;
    members.role_filter = match members.role_filter {
        None => roles.first().copied(),
        Some(current) => roles
            .iter()
            .position(|role| *role == current)
            .and_then(|at| roles.get(at + 1))
            .copied(),
    };
    members.menu = None;
}

fn set_server_mute(state: &mut ShellState, user: UserId, on: bool) {
    let members = &mut state.party_admin.members;
    members.menu = None;
    let Some(row) = members.rows.iter_mut().find(|row| row.user == user) else {
        return;
    };
    if row.server_muted == on {
        return;
    }
    row.server_muted = on;
    let name = row.name.clone();
    let action = if on { "muted" } else { "unmuted" };
    log(state, &format!("{action} {name}"), AuditCategory::Members);
}

/// Takes a member out of the party. Returns their name; `None` for the user
/// themself and for someone who is not listed.
fn remove_member(state: &mut ShellState, user: UserId) -> Option<String> {
    let admin = &mut state.party_admin;
    admin.members.menu = None;
    let at = admin
        .members
        .rows
        .iter()
        .position(|row| row.user == user && !row.is_self)?;
    let row = admin.members.rows.remove(at);
    admin.members.total = admin.members.total.saturating_sub(1);
    admin.stats.members = admin.stats.members.saturating_sub(1);
    if row.presence != Presence::Offline {
        admin.members.online = admin.members.online.saturating_sub(1);
        admin.stats.online = admin.stats.online.saturating_sub(1);
    }
    let everyone = everyone_role(&admin.roles.list);
    for role in [row.role, everyone] {
        edit_role(admin, role, |role| {
            role.holders.retain(|holder| holder.user != user);
            role.member_count = role.member_count.saturating_sub(1);
        });
    }
    // They leave the rooms and the members panel too.
    for room in &mut state.voice_rooms {
        room.members.retain(|member| member.user != user);
        room.streams.retain(|stream| stream.owner != user);
    }
    for group in &mut state.members.groups {
        let before = group.members.len();
        group.members.retain(|member| member.user != user);
        if group.members.len() != before {
            group.count = group.count.map(|count| count.saturating_sub(1));
        }
    }
    if state
        .stream_view
        .as_ref()
        .is_some_and(|view| view.owner == user)
    {
        state.stream_view = None;
    }
    Some(row.name)
}

fn ban_member(state: &mut ShellState, user: UserId) {
    let Some(fingerprint) = state
        .party_admin
        .members
        .rows
        .iter()
        .find(|row| row.user == user)
        .map(|row| row.fingerprint.clone())
    else {
        return;
    };
    let Some(name) = remove_member(state, user) else {
        return;
    };
    let admin = &mut state.party_admin;
    let id = admin.bans.iter().map(|ban| ban.id).max().unwrap_or(0) + 1;
    admin.bans.insert(
        0,
        Ban {
            id,
            name: Some(name.clone()),
            fingerprint,
            reason: msg::ban_no_reason().to_owned(),
            by: format!("{}, today", state.me.name),
        },
    );
    log(state, &format!("banned {name}"), AuditCategory::Members);
}

fn revoke_code(state: &mut ShellState, id: u32) {
    let me = state.me.name.clone();
    let codes = &mut state.party_admin.join_codes;
    let Some(code) = codes
        .codes
        .iter_mut()
        .find(|code| code.id == id && code.status == CodeStatus::Unused)
    else {
        return;
    };
    code.status = CodeStatus::Revoked;
    code.expires.clear();
    code.note = format!("by {me}, just now");
    if codes
        .created
        .as_ref()
        .is_some_and(|created| created.id == id)
    {
        codes.created = None;
    }
    log(state, msg::audit_code_revoked(), AuditCategory::JoinCodes);
}

/// The entries a fixture has before the ones it starts with.
fn load_older(state: &mut ShellState) {
    let audit = &mut state.party_admin.audit;
    if !audit.has_older {
        return;
    }
    audit.has_older = false;
    for (name, action, category, when) in [
        (
            "Sara",
            "created channel #links",
            AuditCategory::Channels,
            "2 Nov 18:20",
        ),
        (
            "tuxick",
            "created role Moderator",
            AuditCategory::Roles,
            "14 Mar 12:05",
        ),
    ] {
        audit.entries.push(AuditEntry {
            actor: AuditActor::Member {
                name: name.to_owned(),
                avatar: Avatar::monogram(name),
            },
            action: vec![AuditPart::Text(action.to_owned())],
            category,
            when: when.to_owned(),
        });
    }
}

fn unban(state: &mut ShellState, id: u32) {
    let bans = &mut state.party_admin.bans;
    let Some(at) = bans.iter().position(|ban| ban.id == id) else {
        return;
    };
    let ban = bans.remove(at);
    let who = ban.name.unwrap_or_else(|| "a key".to_owned());
    log(state, &format!("unbanned {who}"), AuditCategory::Members);
}

fn commit_channel(state: &mut ShellState) {
    let channels = &mut state.party_admin.channels;
    let name = channels.name.trim().to_owned();
    let topic = channels.topic.trim().to_owned();
    match channels.selected {
        AdminChannel::Voice(id) => {
            let Some(room) = state.voice_rooms.iter_mut().find(|room| room.id == id) else {
                return;
            };
            if name.is_empty() {
                channels.name.clone_from(&room.name);
            } else {
                room.name.clone_from(&name);
                channels.name = name;
            }
            room.topic.clone_from(&topic);
            channels.topic = topic;
            if let Some(own) = state.me.room.as_mut().filter(|own| own.id == id) {
                own.name.clone_from(&room.name);
            }
        }
        AdminChannel::Text(id) => {
            let Some(text) = state.text_channels.iter_mut().find(|entry| entry.id == id) else {
                return;
            };
            if name.is_empty() {
                channels.name.clone_from(&text.name);
            } else {
                text.name.clone_from(&name);
                channels.name = name;
            }
            channels.topic = topic;
            if state.chat.channel == id {
                state.chat.name.clone_from(&text.name);
                state.chat.topic.clone_from(&channels.topic);
            }
        }
    }
    // The answer of the fixture does not depend on the channel.
    channels.effective = effective_check(channels.effective.avatar.clone());
}

/// A join code the dialog asks about: for the role a new member gets when
/// nobody chooses (the lowest one the party made for itself, else
/// `everyone`), for 24 hours, without a note.
pub(in crate::fixtures::core) fn code_draft(state: &ShellState) -> NewJoinCode {
    NewJoinCode::draft(
        lowest_role(&state.party_admin.roles.list),
        msg::span_hours(24),
    )
}
