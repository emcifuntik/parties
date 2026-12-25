//! The roles, the settings and the channels a session mirrors, as
//! `parties-perm` takes them.
//!
//! What is resolved here is a preview: the server's gate is the rule.

use std::collections::BTreeMap;

use parties_perm::{
    ChannelId, ChannelView, MemberView, NewMemberPolicy, Overwrite, OverwriteTarget, Permissions,
    Role, RoleId, RoleLimits, ServerView, Timestamp, UserId, effective,
};
use parties_proto::v2::{self, overwrite::Target};

use super::super::source::PartyData;

/// A party's side of every permission check, read once for many of them.
pub(super) struct PartyRules<'a> {
    data: &'a PartyData,
    everyone: Role,
    roles: BTreeMap<u64, Role>,
    /// Who was granted to speak, and where.
    speak_grants: BTreeMap<u64, ChannelId>,
    now: Timestamp,
}

/// A member as the checks take them.
pub(super) struct RankedMember<'a> {
    user: UserId,
    roles: Vec<&'a Role>,
    joined_at: Timestamp,
    timeout_until: Option<Timestamp>,
    speak_grant: Option<ChannelId>,
}

/// What is said about a channel for some of the party.
pub(super) struct ChannelRules {
    id: ChannelId,
    overwrites: Vec<Overwrite>,
}

impl RankedMember<'_> {
    pub fn view(&self) -> MemberView<'_> {
        let mut view = MemberView::new(self.user, &self.roles);
        view.joined_at = self.joined_at;
        view.timeout_until = self.timeout_until;
        view.speak_grant = self.speak_grant;
        view
    }
}

impl ChannelRules {
    pub fn of(channel: &v2::Channel) -> Self {
        Self {
            id: ChannelId(channel.id),
            overwrites: overwrites(channel),
        }
    }
}

impl<'a> PartyRules<'a> {
    pub fn of(data: &'a PartyData, now_ms: i64) -> Self {
        let roles: BTreeMap<u64, Role> = data
            .roles
            .values()
            .map(|role| (role.id, checked_role(role)))
            .collect();
        let everyone = roles.get(&data.everyone_role_id).copied().unwrap_or(Role {
            id: RoleId(data.everyone_role_id),
            position: 0,
            permissions: Permissions::EMPTY,
            limits: RoleLimits::NONE,
        });
        let mut speak_grants = BTreeMap::new();
        for state in data.voice_states.values() {
            if state.speak_granted {
                let room = ChannelId(state.channel_id);
                speak_grants.entry(state.user_id).or_insert(room);
            }
        }
        Self {
            data,
            everyone,
            roles,
            speak_grants,
            now: Timestamp(u64::try_from(now_ms).unwrap_or(0)),
        }
    }

    pub fn server(&self) -> ServerView<'_> {
        let mut server = ServerView::new(UserId(self.data.owner_id), &self.everyone);
        if let Some(policy) = &self.data.settings.new_members {
            server.new_members = NewMemberPolicy {
                period_ms: policy.period_ms,
                require_role: policy.require_role,
                restricted: Permissions::from_bits_truncate(policy.restricted),
            };
        }
        server
    }

    pub fn member(&self, member: &v2::Member) -> RankedMember<'_> {
        RankedMember {
            user: UserId(member.user_id),
            roles: member
                .role_ids
                .iter()
                .filter(|id| **id != self.data.everyone_role_id)
                .filter_map(|id| self.roles.get(id))
                .collect(),
            joined_at: Timestamp(member.joined_at_ms),
            timeout_until: (member.timeout_until_ms != 0)
                .then_some(Timestamp(member.timeout_until_ms)),
            speak_grant: self.speak_grants.get(&member.user_id).copied(),
        }
    }

    /// Whether the session mirrors every role `member` holds. Without one
    /// of them what the member may do cannot be told.
    pub fn knows_roles_of(&self, member: &v2::Member) -> bool {
        member.role_ids.iter().all(|id| self.roles.contains_key(id))
    }

    /// What a member holds, server-wide or in a channel.
    pub fn held(&self, member: &RankedMember<'_>, channel: Option<&ChannelRules>) -> Permissions {
        let channel = channel.map(|rules| ChannelView::new(rules.id, &rules.overwrites));
        effective(&member.view(), &self.server(), channel.as_ref(), self.now)
    }
}

fn checked_role(role: &v2::Role) -> Role {
    Role {
        id: RoleId(role.id),
        position: role.position,
        permissions: Permissions::from_bits_truncate(role.permissions),
        limits: RoleLimits::NONE,
    }
}

/// The overwrites of a channel as `parties-perm` takes them. A mask that
/// overlaps is malformed: the denial stands, so it cannot grant anything.
fn overwrites(channel: &v2::Channel) -> Vec<Overwrite> {
    channel
        .overwrites
        .iter()
        .filter_map(|overwrite| {
            let target = match overwrite.target? {
                Target::RoleId(id) => OverwriteTarget::Role(RoleId(id)),
                Target::UserId(id) => OverwriteTarget::Member(UserId(id)),
            };
            let deny = Permissions::from_bits_truncate(overwrite.deny);
            let allow = Permissions::from_bits_truncate(overwrite.allow).difference(deny);
            Overwrite::new(target, allow, deny).ok()
        })
        .collect()
}

/// The effective permissions of a member, server-wide or in a channel, by
/// the resolution of `parties-perm` on the roles and overwrites the session
/// mirrors.
pub(in crate::live) fn resolve(
    data: &PartyData,
    member: &v2::Member,
    channel: Option<&v2::Channel>,
    now_ms: i64,
) -> Permissions {
    let rules = PartyRules::of(data, now_ms);
    let channel = channel.map(ChannelRules::of);
    rules.held(&rules.member(member), channel.as_ref())
}
