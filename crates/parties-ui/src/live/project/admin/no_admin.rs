//! The settings of no party.

use parties_perm::Permissions;

use super::super::super::view::ViewState;
use super::OWNER_ROW;
use crate::model::{
    AdminChannel, AuditLog, Avatar, ChannelId, ChannelSettings, EffectiveCheck, JoinCodes,
    JoinPolicy, PartyAdmin, PartyMembers, PartyProfile, PartyStats, Role, RoleColor, RoleKind,
    Roles,
};

/// The settings of a window that is on no party: empty, with the filters
/// the user left.
pub(super) fn no_admin(view: &ViewState) -> PartyAdmin {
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
        saved_profile: PartyProfile::default(),
        profile_saving: false,
        role_saving: false,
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
