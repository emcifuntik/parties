//! The settings of the party in front: Overview, Roles, Members, Join
//! codes, the audit log, the bans and Channels.

use parties_perm::{
    ChannelId as PermChannel, ChannelView, MemberView, NewMemberPolicy, Overwrite, OverwriteTarget,
    Permissions, Role as PermRole, RoleId as PermRoleId, RoleLimits, ServerView, Timestamp,
    UserId as PermUser, effective,
};
use parties_proto::ids::TimeSortableId;
use parties_proto::v2::{self, AuditAction, ChannelKind, JoinCodeState, overwrite::Target};

use super::super::lists::{codes_per_member_label, user_limit_label};
use super::super::source::PartyData;
use super::super::text;
use super::super::view::{PartyPages, ViewState};
use super::online_count;
use super::party::{PartyView, count, joined, people_in, presence};
use crate::model::{
    AdminChannel, AuditActor, AuditCategory, AuditEntry, AuditLog, AuditPart, Avatar, Ban,
    ChannelId, ChannelOverride, ChannelSettings, CodeStatus, EffectiveCheck, JoinCodeRow,
    JoinCodes, JoinPolicy, MemberKey, MemberRow, PartyAdmin, PartyMembers, PartyStats, Presence,
    Role, RoleColor, RoleHolder, RoleId, RoleKind, Roles, RoomId, UserId, permission_copy::copy_of,
};
use crate::msg;

/// The row of the role list that stands for the owner. No role of a server
/// has the id 0.
pub(in crate::live) const OWNER_ROW: RoleId = RoleId(0);

/// The colour each swatch of the role editor is on the wire, 0xRRGGBB.
const SWATCHES: [(RoleColor, u32); 8] = [
    (RoleColor::Amber, 0x00F5_A623),
    (RoleColor::Pink, 0x00E8_619B),
    (RoleColor::Blue, 0x004A_90E2),
    (RoleColor::Violet, 0x008E_6CEF),
    (RoleColor::Teal, 0x002B_B5A8),
    (RoleColor::Green, 0x004C_AF50),
    (RoleColor::Red, 0x00E5_484D),
    (RoleColor::Grey, 0x008A_8F98),
];

/// The colour a swatch is on the wire.
pub(in crate::live) fn wire_color(color: RoleColor) -> u32 {
    SWATCHES
        .iter()
        .find(|(swatch, _)| *swatch == color)
        .map_or(0, |(_, rgb)| *rgb)
}

/// The swatch nearest to a colour of the wire. No colour (0) is grey.
pub(in crate::live) fn role_color(rgb: u32) -> RoleColor {
    if rgb == 0 {
        return RoleColor::Grey;
    }
    let channels = |rgb: u32| [(rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff];
    let wanted = channels(rgb);
    SWATCHES
        .iter()
        .min_by_key(|(_, swatch)| {
            channels(*swatch)
                .iter()
                .zip(wanted)
                .map(|(a, b)| a.abs_diff(b).pow(2))
                .sum::<u32>()
        })
        .map_or(RoleColor::Grey, |(color, _)| *color)
}

/// The settings of a window that is on no party: empty, with the filters
/// the user left.
fn no_admin(view: &ViewState) -> PartyAdmin {
    let nothing = Role {
        id: OWNER_ROW,
        name: String::new(),
        color: RoleColor::Grey,
        kind: RoleKind::Custom,
        member_count: 0,
        hoisted: false,
        mentionable: false,
        permissions: Permissions::EMPTY,
        holders: Vec::new(),
    };
    PartyAdmin {
        stats: PartyStats {
            members: 0,
            joined_this_month: 0,
            online: 0,
            in_voice: 0,
            voice_rooms: 0,
            voice_rooms_in_use: 0,
            text_channels: 0,
            storage_used: String::new(),
            storage_total: String::new(),
            storage_fraction: 0.0,
        },
        name: String::new(),
        description: String::new(),
        address: String::new(),
        fingerprint: String::new(),
        join_policy: JoinPolicy::Open,
        default_channel: String::new(),
        roles: Roles {
            list: Vec::new(),
            draft: nothing,
        },
        members: PartyMembers {
            rows: Vec::new(),
            total: 0,
            online: 0,
            filter: view.admin.member_filter,
            role_filter: None,
            search: String::new(),
            menu: None,
        },
        join_codes: JoinCodes {
            codes: Vec::new(),
            filter: view.admin.code_filter,
            created: None,
            unused_per_member: String::new(),
        },
        audit: AuditLog {
            entries: Vec::new(),
            filter: view.admin.audit_filter,
            has_older: false,
        },
        bans: Vec::new(),
        channels: ChannelSettings {
            selected: AdminChannel::Text(ChannelId(0)),
            name: String::new(),
            topic: String::new(),
            user_limit: String::new(),
            people_now: 0,
            overrides: Vec::new(),
            target: OWNER_ROW,
            effective: EffectiveCheck {
                member: String::new(),
                avatar: Avatar::monogram(""),
                permission: String::new(),
                allowed: false,
                reason: String::new(),
            },
        },
    }
}

pub(super) fn party_admin(
    party: Option<&PartyView<'_>>,
    view: &ViewState,
    now_ms: i64,
) -> PartyAdmin {
    let Some(party) = party else {
        return no_admin(view);
    };
    let data = party.data;
    let empty = PartyPages::default();
    let pages = view.admin.pages.get(&party.party).unwrap_or(&empty);
    let list = role_list(data);
    let draft = role_draft(&list, view);
    let admin = &view.admin;
    PartyAdmin {
        stats: stats(party, pages, now_ms),
        name: admin.name.clone(),
        description: admin.description.clone(),
        address: data.address.to_string(),
        fingerprint: text::short_fingerprint(&data.server_key.fingerprint()),
        join_policy: match v2::JoinPolicy::try_from(data.settings.join_policy) {
            Ok(v2::JoinPolicy::Password) => JoinPolicy::Password,
            Ok(v2::JoinPolicy::JoinCode) => JoinPolicy::JoinCode,
            Ok(v2::JoinPolicy::Approval) => JoinPolicy::Approval,
            Ok(v2::JoinPolicy::Open | v2::JoinPolicy::Unspecified) | Err(_) => JoinPolicy::Open,
        },
        default_channel: data
            .channels
            .get(data.settings.default_channel_id)
            .map(|channel| channel.name.clone())
            .unwrap_or_default(),
        members: PartyMembers {
            rows: member_rows(party, pages),
            total: data.member_count,
            online: online_count(data),
            filter: admin.member_filter,
            role_filter: admin
                .role_filter
                .filter(|role| list.iter().any(|entry| entry.id == *role)),
            search: admin.member_search.clone(),
            menu: admin.member_menu.map(UserId),
        },
        join_codes: JoinCodes {
            codes: code_rows(data, pages, now_ms),
            filter: admin.code_filter,
            created: admin.created.clone(),
            unused_per_member: codes_per_member_label(
                data.settings.max_unused_join_codes_per_member,
            ),
        },
        audit: AuditLog {
            entries: pages
                .audit
                .iter()
                .map(|entry| audit_entry(data, entry))
                .collect(),
            filter: admin.audit_filter,
            has_older: pages.audit_has_older,
        },
        bans: ban_rows(data, pages),
        channels: channel_settings(party, view, now_ms),
        roles: Roles { list, draft },
    }
}

fn stats(party: &PartyView<'_>, pages: &PartyPages, now_ms: i64) -> PartyStats {
    let data = party.data;
    let rooms = data.channels_of(ChannelKind::Voice);
    let in_use = rooms
        .iter()
        .filter(|room| !people_in(data, room.id).is_empty())
        .count();
    let mut in_voice: Vec<u64> = data
        .voice_states
        .values()
        .map(|state| state.user_id)
        .collect();
    in_voice.sort_unstable();
    in_voice.dedup();
    let this_month = text::year_month(now_ms);
    let joined_this_month = party
        .everyone()
        .iter()
        .filter(|member| {
            member.joined_at_ms != 0
                && text::year_month(i64::try_from(member.joined_at_ms).unwrap_or(i64::MAX))
                    == this_month
        })
        .count();
    // What the server stores, when the user may ask and has asked.
    let (used, total) = pages.stats.as_ref().map_or((0, 0), |stats| {
        (
            stats.attachment_bytes.saturating_add(stats.database_bytes),
            stats
                .host
                .as_ref()
                .map_or(0, |host| u64::from(host.max_file_storage) * 1024 * 1024),
        )
    });
    PartyStats {
        members: data.member_count,
        joined_this_month: count(joined_this_month),
        online: online_count(data),
        in_voice: count(in_voice.len()),
        voice_rooms: count(rooms.len()),
        voice_rooms_in_use: count(in_use),
        text_channels: count(data.channels_of(ChannelKind::Text).len()),
        storage_used: if pages.stats.is_some() {
            bytes(used)
        } else {
            String::new()
        },
        storage_total: if total > 0 {
            bytes(total)
        } else {
            String::new()
        },
        storage_fraction: if total > 0 {
            (used as f64 / total as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0
        },
    }
}

/// "48 GB", "512 MB", "3 KB".
fn bytes(bytes: u64) -> String {
    let units = [
        (msg::common_gigabytes as fn(u64) -> String, 1 << 30),
        (msg::common_megabytes, 1 << 20),
        (msg::common_kilobytes, 1 << 10),
    ];
    for (unit, size) in units {
        if bytes >= size {
            return unit((bytes + size / 2) / size);
        }
    }
    msg::common_bytes(bytes)
}

fn holder(data: &PartyData, member: &v2::Member) -> RoleHolder {
    let name = PartyData::name_of(member).to_owned();
    RoleHolder {
        user: UserId(member.user_id),
        avatar: data.avatar(member.user_id, &name),
        name,
    }
}

/// The roles as the role list shows them: the owner's row, the roles by
/// rank, `everyone` last.
pub(in crate::live) fn role_list(data: &PartyData) -> Vec<Role> {
    let mut members: Vec<&v2::Member> = data.members.values().map(|member| &**member).collect();
    if !data.members.contains(data.user_id) {
        members.push(&data.me);
    }
    members
        .sort_by_cached_key(|member| (PartyData::name_of(member).to_lowercase(), member.user_id));

    let mut list = Vec::new();
    if data.owner_id != 0 {
        list.push(Role {
            id: OWNER_ROW,
            name: msg::role_owner().to_owned(),
            color: RoleColor::Amber,
            kind: RoleKind::Owner,
            member_count: 1,
            hoisted: false,
            mentionable: false,
            permissions: Permissions::ALL,
            holders: data
                .member(data.owner_id)
                .map(|member| holder(data, member))
                .into_iter()
                .collect(),
        });
    }
    for role in data.roles_by_rank() {
        let everyone = role.id == data.everyone_role_id;
        let holders: Vec<RoleHolder> = if everyone {
            Vec::new()
        } else {
            members
                .iter()
                .filter(|member| member.role_ids.contains(&role.id))
                .map(|member| holder(data, member))
                .collect()
        };
        list.push(Role {
            id: RoleId(role.id),
            name: role.name.clone(),
            color: role_color(role.color),
            kind: if everyone {
                RoleKind::Everyone
            } else {
                RoleKind::Custom
            },
            member_count: if everyone {
                data.member_count
            } else {
                count(holders.len())
            },
            hoisted: role.hoisted,
            mentionable: role.mentionable,
            permissions: Permissions::from_bits_truncate(role.permissions),
            holders,
        });
    }
    list
}

/// The role in the editor: the user's draft while its role exists, with the
/// holders the party has for it; else the first role that can be edited.
/// What the user typed into the name field since is its name.
pub(in crate::live) fn role_draft(list: &[Role], view: &ViewState) -> Role {
    let editable = |role: &&Role| role.kind != RoleKind::Owner;
    let drafted = view.admin.role_draft.as_ref().and_then(|draft| {
        let saved = list
            .iter()
            .filter(editable)
            .find(|role| role.id == draft.id)?;
        Some(Role {
            // Who holds a role is not an edit of the role.
            member_count: saved.member_count,
            holders: saved.holders.clone(),
            kind: saved.kind,
            ..draft.clone()
        })
    });
    let mut role = drafted
        .or_else(|| list.iter().find(editable).or(list.first()).cloned())
        .unwrap_or(Role {
            id: OWNER_ROW,
            name: String::new(),
            color: RoleColor::Grey,
            kind: RoleKind::Custom,
            member_count: 0,
            hoisted: false,
            mentionable: false,
            permissions: Permissions::EMPTY,
            holders: Vec::new(),
        });
    if let Some(typed) = &view.admin.role_name_typed {
        role.name.clone_from(typed);
    }
    role
}

/// "Online now", "Idle", "3 days ago".
fn last_seen(member: &v2::Member, shown: Presence, now_ms: i64) -> String {
    match shown {
        Presence::Online => msg::seen_online().to_owned(),
        Presence::Idle => msg::presence_idle().to_owned(),
        Presence::DoNotDisturb => msg::presence_do_not_disturb().to_owned(),
        Presence::Offline if member.last_seen_at_ms != 0 => {
            let ago = text::ago(
                now_ms,
                i64::try_from(member.last_seen_at_ms).unwrap_or(i64::MAX),
            );
            let mut letters = ago.chars();
            letters
                .next()
                .map(|first| first.to_uppercase().chain(letters).collect())
                .unwrap_or_default()
        }
        Presence::Offline => msg::presence_offline().to_owned(),
    }
}

/// The Members page: the directory the session mirrors and the pages the
/// user loaded, highest role first, then by name.
fn member_rows(party: &PartyView<'_>, pages: &PartyPages) -> Vec<MemberRow> {
    let data = party.data;
    let mut members = party.everyone();
    members.extend(
        pages
            .members
            .values()
            .filter(|member| data.member(member.user_id).is_none()),
    );
    let rank = |member: &v2::Member| data.top_role(member).map_or(0, |role| role.position);
    members.sort_by_cached_key(|member| {
        (
            core::cmp::Reverse(rank(member)),
            PartyData::name_of(member).to_lowercase(),
            member.user_id,
        )
    });
    members
        .into_iter()
        .map(|member| {
            let name = PartyData::name_of(member).to_owned();
            let own = member.user_id == data.user_id;
            let shown = match presence(member.presence) {
                Presence::Offline if own => Presence::Online,
                shown => shown,
            };
            MemberRow {
                user: UserId(member.user_id),
                avatar: data.avatar(member.user_id, &name),
                name,
                presence: shown,
                is_self: own,
                role: RoleId(
                    data.top_role(member)
                        .map_or(data.everyone_role_id, |role| role.id),
                ),
                joined: joined(member),
                last_seen: last_seen(member, shown, party.now_ms),
                // A member's record does not carry their key.
                key: MemberKey::Software,
                fingerprint: String::new(),
                server_muted: member.server_muted,
                actions: data.actions_on(member),
            }
        })
        .collect()
}

/// The name of whoever did something; somebody who was gone before the
/// party kept names has none.
fn actor_name(data: &PartyData, user: u64) -> String {
    match data.member_name(user) {
        "" => msg::member_former().to_owned(),
        name => name.to_owned(),
    }
}

fn code_rows(data: &PartyData, pages: &PartyPages, now_ms: i64) -> Vec<JoinCodeRow> {
    pages
        .codes
        .iter()
        .filter_map(|code| {
            let status = match JoinCodeState::try_from(code.state) {
                Ok(JoinCodeState::Spent) => CodeStatus::Used,
                Ok(JoinCodeState::Expired) => CodeStatus::Expired,
                Ok(JoinCodeState::Revoked) => CodeStatus::Revoked,
                Ok(JoinCodeState::Active | JoinCodeState::Unspecified) | Err(_) => {
                    CodeStatus::Unused
                }
            };
            let creator = actor_name(data, code.creator_id);
            let note = if !code.label.is_empty() {
                code.label.clone()
            } else {
                match (status, code.redeemed_by.first()) {
                    (CodeStatus::Used, Some(user)) => msg::code_used_by(&actor_name(data, *user)),
                    (CodeStatus::Unused, _) => msg::code_never_used().to_owned(),
                    _ => String::new(),
                }
            };
            Some(JoinCodeRow {
                id: pages.handles.get(code.id)?,
                // The server keeps a code hashed: no part of its text comes
                // back.
                prefix: String::new(),
                creator_avatar: data.avatar(code.creator_id, &creator),
                creator,
                mine: code.creator_id == data.user_id,
                role: RoleId(
                    code.role_ids
                        .first()
                        .copied()
                        .filter(|role| data.roles.contains(*role))
                        .unwrap_or(data.everyone_role_id),
                ),
                expires: if status == CodeStatus::Unused {
                    text::until(
                        now_ms,
                        i64::try_from(code.expires_at_ms).unwrap_or(i64::MAX),
                    )
                } else {
                    String::new()
                },
                status,
                note,
            })
        })
        .collect()
}

/// When a time-sortable identifier was made: "6 Nov 2026 23:30".
fn made_at(id: u64) -> String {
    TimeSortableId::from_raw(id)
        .map(|id| text::date_time(i64::try_from(id.unix_ms()).unwrap_or(i64::MAX)))
        .unwrap_or_default()
}

fn ban_rows(data: &PartyData, pages: &PartyPages) -> Vec<Ban> {
    pages
        .bans
        .iter()
        .filter_map(|ban| {
            let mut reason = if ban.reason.is_empty() {
                msg::ban_no_reason().to_owned()
            } else {
                ban.reason.clone()
            };
            if ban.expires_at_ms != 0 {
                reason = msg::ban_reason_until(
                    &reason,
                    &text::date(i64::try_from(ban.expires_at_ms).unwrap_or(i64::MAX)),
                );
            }
            let by = if ban.actor_id == 0 {
                msg::audit_server().to_owned()
            } else {
                actor_name(data, ban.actor_id)
            };
            Some(Ban {
                id: pages.handles.get(ban.id)?,
                name: Some(ban.display_name.clone()).filter(|name| !name.is_empty()),
                // A ban's record does not carry the key.
                fingerprint: String::new(),
                reason,
                by: match made_at(ban.id) {
                    when if when.is_empty() => by,
                    when => msg::ban_by_when(&by, &when),
                },
            })
        })
        .collect()
}

/// What an audit action reads as after the actor's name, and its category.
/// `target` is the name the entry recorded, which may be empty.
fn audit_words(action: Result<AuditAction, ()>, target: &str) -> (String, AuditCategory) {
    use AuditAction as A;
    use AuditCategory as C;
    let named = |named: fn(&str) -> String, unnamed: fn() -> &'static str| {
        if target.is_empty() {
            unnamed().to_owned()
        } else {
            named(target)
        }
    };
    match action {
        Ok(A::ServerUpdated) => (msg::audit_settings().to_owned(), C::Channels),
        Ok(A::OwnershipClaimed) => (msg::audit_claimed().to_owned(), C::Members),
        Ok(A::ChannelCreated) => (
            named(
                msg::audit_channel_created,
                msg::audit_channel_created_unnamed,
            ),
            C::Channels,
        ),
        Ok(A::ChannelUpdated) => (
            named(msg::audit_channel_edited, msg::audit_channel_edited_unnamed),
            C::Channels,
        ),
        Ok(A::ChannelDeleted) => (
            named(
                msg::audit_channel_deleted,
                msg::audit_channel_deleted_unnamed,
            ),
            C::Channels,
        ),
        Ok(A::ChannelsReordered) => (msg::audit_channels_reordered().to_owned(), C::Channels),
        Ok(A::OverwriteSet) => (
            named(
                msg::audit_overrides_changed,
                msg::audit_overrides_changed_unnamed,
            ),
            C::Channels,
        ),
        Ok(A::OverwriteDeleted) => (
            named(
                msg::audit_override_removed,
                msg::audit_override_removed_unnamed,
            ),
            C::Channels,
        ),
        Ok(A::ChannelPermissionsSynced) => (
            named(
                msg::audit_permissions_synced,
                msg::audit_permissions_synced_unnamed,
            ),
            C::Channels,
        ),
        Ok(A::RoleCreated) => (
            named(msg::audit_role_created, msg::audit_role_created_unnamed),
            C::Roles,
        ),
        Ok(A::RoleUpdated) => (
            named(msg::audit_role_edited, msg::audit_role_edited_unnamed),
            C::Roles,
        ),
        Ok(A::RoleDeleted) => (
            named(msg::audit_role_deleted, msg::audit_role_deleted_unnamed),
            C::Roles,
        ),
        Ok(A::RolesReordered) => (msg::audit_roles_reordered().to_owned(), C::Roles),
        Ok(A::RoleAssigned) => (
            named(msg::audit_role_given, msg::audit_role_given_unnamed),
            C::Roles,
        ),
        Ok(A::RoleRevoked) => (
            named(msg::audit_role_taken, msg::audit_role_taken_unnamed),
            C::Roles,
        ),
        Ok(A::MemberKicked) => (
            named(msg::audit_kicked, msg::audit_kicked_unnamed),
            C::Members,
        ),
        Ok(A::MemberLeft) => (msg::audit_left().to_owned(), C::Members),
        Ok(A::MemberBanned) => (
            named(msg::audit_banned, msg::audit_banned_unnamed),
            C::Members,
        ),
        Ok(A::MemberUnbanned) => (
            named(msg::audit_unbanned, msg::audit_unbanned_unnamed),
            C::Members,
        ),
        Ok(A::MemberTimedOut) => (
            named(msg::audit_timed_out, msg::audit_timed_out_unnamed),
            C::Members,
        ),
        Ok(A::MemberTimeoutEnded) => (
            named(msg::audit_timeout_ended, msg::audit_timeout_ended_unnamed),
            C::Members,
        ),
        Ok(A::NicknameChanged) => (
            named(msg::audit_nickname, msg::audit_nickname_unnamed),
            C::Members,
        ),
        Ok(A::PictureRemoved) => (
            named(msg::audit_picture, msg::audit_picture_unnamed),
            C::Members,
        ),
        Ok(A::MemberServerMuted) => (
            named(msg::audit_server_mute, msg::audit_server_mute_unnamed),
            C::Members,
        ),
        Ok(A::MemberServerDeafened) => (
            named(msg::audit_server_deafen, msg::audit_server_deafen_unnamed),
            C::Members,
        ),
        Ok(A::MemberMoved) => (
            named(msg::audit_moved, msg::audit_moved_unnamed),
            C::Members,
        ),
        Ok(A::MemberDisconnected) => (
            named(msg::audit_disconnected, msg::audit_disconnected_unnamed),
            C::Members,
        ),
        Ok(A::MessageDeleted) => (msg::audit_message_deleted().to_owned(), C::Members),
        Ok(A::MessagePinned) => (msg::audit_message_pinned().to_owned(), C::Members),
        Ok(A::MessageUnpinned) => (msg::audit_message_unpinned().to_owned(), C::Members),
        Ok(A::JoinCodeCreated) => (msg::audit_code_created().to_owned(), C::JoinCodes),
        Ok(A::JoinCodeRedeemed) => (msg::audit_code_used().to_owned(), C::JoinCodes),
        Ok(A::JoinCodeRevoked) => (msg::audit_code_revoked().to_owned(), C::JoinCodes),
        Ok(A::JoinLockout) => (msg::audit_lockout().to_owned(), C::JoinCodes),
        Ok(A::Unspecified) | Err(()) => (msg::audit_unknown().to_owned(), C::Members),
    }
}

fn audit_entry(data: &PartyData, entry: &v2::AuditEntry) -> AuditEntry {
    let target = entry
        .target
        .as_ref()
        .map(|target| target.name.as_str())
        .unwrap_or_default();
    let (words, category) =
        audit_words(AuditAction::try_from(entry.action).map_err(|_| ()), target);
    let mut action = vec![AuditPart::Text(words)];
    if !entry.reason.is_empty() {
        action.push(AuditPart::Text(msg::audit_reason(&entry.reason)));
    }
    AuditEntry {
        actor: if entry.actor_id == 0 {
            AuditActor::Server
        } else {
            let name = actor_name(data, entry.actor_id);
            AuditActor::Member {
                avatar: data.avatar(entry.actor_id, &name),
                name,
            }
        },
        action,
        category,
        when: made_at(entry.id),
    }
}

/// The channel in the editor of the Channels page: the one the user chose
/// while it exists, else the first room, else the first text channel.
pub(in crate::live) fn admin_channel(data: &PartyData, view: &ViewState) -> Option<AdminChannel> {
    let exists = |channel: &AdminChannel| match channel {
        AdminChannel::Voice(RoomId(id)) => data.channel(*id, ChannelKind::Voice).is_some(),
        AdminChannel::Text(ChannelId(id)) => data.channel(*id, ChannelKind::Text).is_some(),
    };
    view.admin.channel.filter(exists).or_else(|| {
        data.channels_of(ChannelKind::Voice)
            .first()
            .map(|room| AdminChannel::Voice(RoomId(room.id)))
            .or_else(|| {
                data.channels_of(ChannelKind::Text)
                    .first()
                    .map(|channel| AdminChannel::Text(ChannelId(channel.id)))
            })
    })
}

/// The row of a channel, whichever kind it is.
pub(in crate::live) fn channel_row(
    data: &PartyData,
    channel: AdminChannel,
) -> Option<&v2::Channel> {
    match channel {
        AdminChannel::Voice(RoomId(id)) => data.channel(id, ChannelKind::Voice),
        AdminChannel::Text(ChannelId(id)) => data.channel(id, ChannelKind::Text),
    }
}

/// What a channel changes for each role: `everyone` first, always there;
/// then the roles the channel has overwrites for, by rank; then the roles
/// the user added that override nothing yet.
pub(in crate::live) fn overrides(
    data: &PartyData,
    channel: &v2::Channel,
    extra: &[RoleId],
) -> Vec<ChannelOverride> {
    let masks = |role: u64| {
        channel
            .overwrites
            .iter()
            .find(|overwrite| overwrite.target == Some(Target::RoleId(role)))
            .map(|overwrite| {
                let deny = Permissions::from_bits_truncate(overwrite.deny);
                // A mask that overlaps is malformed: the denial stands.
                (
                    Permissions::from_bits_truncate(overwrite.allow).difference(deny),
                    deny,
                )
            })
    };
    let mut list = Vec::new();
    for role in data.roles_by_rank() {
        let everyone = role.id == data.everyone_role_id;
        let added = extra.contains(&RoleId(role.id));
        let entry = match masks(role.id) {
            Some((allow, deny)) => ChannelOverride {
                role: RoleId(role.id),
                allow,
                deny,
            },
            None if everyone || added => ChannelOverride {
                role: RoleId(role.id),
                allow: Permissions::EMPTY,
                deny: Permissions::EMPTY,
            },
            None => continue,
        };
        if everyone {
            list.insert(0, entry);
        } else {
            list.push(entry);
        }
    }
    list
}

fn channel_settings(party: &PartyView<'_>, view: &ViewState, now_ms: i64) -> ChannelSettings {
    let data = party.data;
    let selected = admin_channel(data, view);
    let row = selected.and_then(|channel| channel_row(data, channel));
    let voice = matches!(selected, Some(AdminChannel::Voice(_)));
    let list = row.map_or_else(Vec::new, |row| {
        overrides(data, row, &view.admin.extra_overrides)
    });
    let everyone = RoleId(data.everyone_role_id);
    let target = view
        .admin
        .override_target
        .filter(|target| list.iter().any(|entry| entry.role == *target))
        .unwrap_or(everyone);
    let permission = if voice {
        Permissions::SPEAK
    } else {
        Permissions::SEND_MESSAGES
    };
    // The member the user picked, while the window still knows them; the
    // user themself otherwise.
    let own = view
        .admin
        .effective_member
        .and_then(|user| {
            data.member(user).or_else(|| {
                view.admin
                    .pages
                    .get(&party.party)
                    .and_then(|pages| pages.members.get(&user))
            })
        })
        .unwrap_or_else(|| data.own());
    let name = PartyData::name_of(own).to_owned();
    let allowed = row.is_some_and(|row| resolve(data, own, Some(row), now_ms).contains(permission));
    ChannelSettings {
        selected: selected.unwrap_or(AdminChannel::Text(ChannelId(0))),
        name: view.admin.channel_name.clone(),
        topic: view.admin.channel_topic.clone(),
        // The bitrate of a room's voices is not a setting of a channel on
        // the wire.
        user_limit: user_limit_label(row.map_or(0, |row| row.user_limit)),
        people_now: row.map_or(0, |row| count(people_in(data, row.id).len())),
        overrides: list,
        target,
        effective: EffectiveCheck {
            avatar: data.avatar(own.user_id, &name),
            permission: copy_of(permission)
                .map(|copy| (copy.label)().to_owned())
                .unwrap_or_default(),
            allowed,
            reason: row.map_or_else(String::new, |row| {
                explain(data, own, row, permission, allowed, now_ms)
            }),
            member: name,
        },
    }
}

fn perm_role(role: &v2::Role) -> PermRole {
    PermRole {
        id: PermRoleId(role.id),
        position: role.position,
        permissions: Permissions::from_bits_truncate(role.permissions),
        limits: RoleLimits::NONE,
    }
}

/// The overwrites of a channel as `parties-perm` takes them. A mask that
/// overlaps is malformed: the denial stands, so it cannot grant anything.
fn perm_overwrites(channel: &v2::Channel) -> Vec<Overwrite> {
    channel
        .overwrites
        .iter()
        .filter_map(|overwrite| {
            let target = match overwrite.target? {
                Target::RoleId(id) => OverwriteTarget::Role(PermRoleId(id)),
                Target::UserId(id) => OverwriteTarget::Member(PermUser(id)),
            };
            let deny = Permissions::from_bits_truncate(overwrite.deny);
            let allow = Permissions::from_bits_truncate(overwrite.allow).difference(deny);
            Overwrite::new(target, allow, deny).ok()
        })
        .collect()
}

/// The effective permissions of a member, server-wide or in a channel, by
/// the resolution of `parties-perm` on the roles and overwrites the session
/// mirrors. A preview: the server's gate is the rule.
pub(in crate::live) fn resolve(
    data: &PartyData,
    member: &v2::Member,
    channel: Option<&v2::Channel>,
    now_ms: i64,
) -> Permissions {
    let now = Timestamp(u64::try_from(now_ms).unwrap_or(0));
    let everyone = data.roles.get(data.everyone_role_id).map_or(
        PermRole {
            id: PermRoleId(data.everyone_role_id),
            position: 0,
            permissions: Permissions::EMPTY,
            limits: RoleLimits::NONE,
        },
        |role| perm_role(role),
    );
    let held: Vec<PermRole> = member
        .role_ids
        .iter()
        .filter(|id| **id != data.everyone_role_id)
        .filter_map(|id| data.roles.get(*id))
        .map(|role| perm_role(role))
        .collect();
    let held: Vec<&PermRole> = held.iter().collect();

    let mut server = ServerView::new(PermUser(data.owner_id), &everyone);
    if let Some(policy) = &data.settings.new_members {
        server.new_members = NewMemberPolicy {
            period_ms: policy.period_ms,
            require_role: policy.require_role,
            restricted: Permissions::from_bits_truncate(policy.restricted),
        };
    }
    let mut view = MemberView::new(PermUser(member.user_id), &held);
    view.joined_at = Timestamp(member.joined_at_ms);
    view.timeout_until =
        (member.timeout_until_ms != 0).then_some(Timestamp(member.timeout_until_ms));
    view.speak_grant = data
        .voice_states
        .values()
        .find(|state| state.user_id == member.user_id && state.speak_granted)
        .map(|state| PermChannel(state.channel_id));

    let overwrites = channel.map(perm_overwrites);
    let channel_view = match (channel, &overwrites) {
        (Some(channel), Some(overwrites)) => {
            Some(ChannelView::new(PermChannel(channel.id), overwrites))
        }
        _ => None,
    };
    effective(&view, &server, channel_view.as_ref(), now)
}

/// Which rule decided a permission of a member in a channel, in words. It
/// names the first rule of the resolution order that agrees with the
/// outcome; when none does, it says only whose roles decided.
fn explain(
    data: &PartyData,
    member: &v2::Member,
    channel: &v2::Channel,
    permission: Permissions,
    allowed: bool,
    now_ms: i64,
) -> String {
    let name = PartyData::name_of(member);
    if data.owner_id != 0 && member.user_id == data.owner_id {
        return msg::decided_by_owning().to_owned();
    }
    let held: Vec<&v2::Role> = data
        .roles_by_rank()
        .into_iter()
        .filter(|role| role.id == data.everyone_role_id || member.role_ids.contains(&role.id))
        .collect();
    let grants = |role: &v2::Role, bits: Permissions| {
        Permissions::from_bits_truncate(role.permissions).contains(bits)
    };
    if let Some(role) = held
        .iter()
        .find(|role| grants(role, Permissions::ADMINISTRATOR))
    {
        return msg::decided_by_administrator(&role.name);
    }
    if !allowed
        && member.timeout_until_ms != 0
        && u64::try_from(now_ms).unwrap_or(0) < member.timeout_until_ms
    {
        return msg::decided_by_timeout(name);
    }
    // An override decides when it says what the outcome is.
    let says = |overwrite: &v2::Overwrite| {
        let mask = if allowed {
            overwrite.allow
        } else {
            overwrite.deny
        };
        Permissions::from_bits_truncate(mask).contains(permission)
    };
    let of = |target: Target| {
        channel
            .overwrites
            .iter()
            .find(|overwrite| overwrite.target == Some(target))
            .filter(|overwrite| says(overwrite))
    };
    if of(Target::UserId(member.user_id)).is_some() {
        return msg::decided_by_member_override(name);
    }
    for role in &held {
        if role.id != data.everyone_role_id && of(Target::RoleId(role.id)).is_some() {
            return msg::decided_by_role_override(&role.name);
        }
    }
    if of(Target::RoleId(data.everyone_role_id)).is_some() {
        return msg::decided_by_everyone_override().to_owned();
    }
    if allowed {
        match held.iter().find(|role| grants(role, permission)) {
            Some(role) if role.id == data.everyone_role_id => msg::decided_by_everyone().to_owned(),
            Some(role) => msg::decided_by_role(&role.name),
            None => msg::decided_by_roles(name),
        }
    } else if held.iter().any(|role| grants(role, permission)) {
        msg::decided_by_roles(name)
    } else {
        msg::decided_by_none(name)
    }
}
