//! Permissions from the mirror
//! (`docs/rust-rewrite/05-permissions-and-roles.md` sections 4 and 10).
//!
//! The server computes the member's effective permissions and sends them
//! with the snapshot and in `PermissionsUpdated`. Where it has not sent a
//! value (a channel that was just created, before the update that follows
//! it), and for previews of other members, the client runs the same
//! resolution on the roles and overwrites it mirrors: `parties-perm`.
//!
//! A locally computed value is a preview. Hiding a control is a
//! convenience; the server's gate is the rule.

use parties_perm::{
    ChannelId, ChannelView, MemberView, NewMemberPolicy, Overwrite, OverwriteTarget, Permissions,
    Role, RoleId, RoleLimits, ServerView, Timestamp, UserId, effective, effective_limits,
};
use parties_proto::v2::{self, overwrite::Target};

use super::SessionState;

/// The limits of a role or of a member as the wire carries them. Absent
/// means all zero.
pub(crate) fn limits(limits: Option<&v2::RoleLimits>) -> RoleLimits {
    limits.map_or(RoleLimits::NONE, |limits| RoleLimits {
        max_video_bitrate: limits.max_video_bitrate,
        max_video_height: limits.max_video_height,
        max_video_fps: limits.max_video_fps,
        max_aux_audio_bitrate: limits.max_aux_audio_bitrate,
        max_upload_size: limits.max_upload_size,
        daily_upload_quota: limits.daily_upload_quota,
        max_published_video_tracks: limits.max_published_video_tracks,
    })
}

/// Caps as the wire carries them: a limit that is not set is not capped.
fn caps(caps: Option<&v2::LimitCaps>) -> RoleLimits {
    caps.map_or(RoleLimits::UNLIMITED, |caps| RoleLimits {
        max_video_bitrate: caps.max_video_bitrate.unwrap_or(u32::MAX),
        max_video_height: caps.max_video_height.unwrap_or(u32::MAX),
        max_video_fps: caps.max_video_fps.unwrap_or(u32::MAX),
        max_aux_audio_bitrate: caps.max_aux_audio_bitrate.unwrap_or(u32::MAX),
        max_upload_size: caps.max_upload_size.unwrap_or(u32::MAX),
        daily_upload_quota: caps.daily_upload_quota.unwrap_or(u32::MAX),
        max_published_video_tracks: caps.max_published_video_tracks.unwrap_or(u32::MAX),
    })
}

fn role(role: &v2::Role) -> Role {
    Role {
        id: RoleId(role.id),
        position: role.position,
        permissions: Permissions::from_bits_truncate(role.permissions),
        limits: limits(role.limits.as_ref()),
    }
}

/// The overwrites of a channel. A server never sends masks that overlap;
/// if one does, the denial stands and the bit is taken out of the allow
/// mask, so that a malformed overwrite cannot grant anything.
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

impl SessionState {
    /// The limits the server applies to the member in a channel: the
    /// limits it sent ([`SessionState::limits`], the member's own under
    /// the server-wide cap), under the cap of that channel. A channel the
    /// mirror does not hold caps nothing.
    #[must_use]
    pub fn limits_in(&self, channel_id: u64) -> RoleLimits {
        match self.channels.get(channel_id) {
            Some(channel) => self.limits.min(caps(channel.limit_caps.as_ref())),
            None => self.limits,
        }
    }

    /// The member's own effective permissions in a channel: the value the
    /// server sent when it sent one, otherwise the value computed here
    /// from the mirrored roles and overwrites. `None` for a channel the
    /// mirror does not hold.
    ///
    /// `now_ms` is the wall clock in milliseconds since the Unix epoch: a
    /// timeout and the restrictions on new members depend on it.
    #[must_use]
    pub fn permissions_in(&self, channel_id: u64, now_ms: u64) -> Option<Permissions> {
        if let Some(sent) = self.channel_permissions.get(&channel_id) {
            return self.channels.contains(channel_id).then_some(*sent);
        }
        self.preview_permissions(&self.me, Some(channel_id), now_ms)
    }

    /// The effective permissions of any member, computed here: server-wide
    /// for `channel_id` `None`, in that channel otherwise. For the role
    /// editor's live preview and for "view the server as"; the member need
    /// not exist, so a made-up record previews a set of roles.
    ///
    /// `None` for a channel the mirror does not hold.
    #[must_use]
    pub fn preview_permissions(
        &self,
        member: &v2::Member,
        channel_id: Option<u64>,
        now_ms: u64,
    ) -> Option<Permissions> {
        self.with_views(member, channel_id, |member, server, channel| {
            effective(member, server, channel, Timestamp(now_ms))
        })
    }

    /// The limits that apply to any member, computed here: server-wide for
    /// `channel_id` `None`, with that channel's caps otherwise.
    ///
    /// `None` for a channel the mirror does not hold.
    #[must_use]
    pub fn preview_limits(
        &self,
        member: &v2::Member,
        channel_id: Option<u64>,
    ) -> Option<RoleLimits> {
        self.with_views(member, channel_id, |member, server, channel| {
            effective_limits(member, server, channel)
        })
    }

    /// Builds the views `parties-perm` works on and runs one resolution on
    /// them. `None` for a channel the mirror does not hold.
    fn with_views<R>(
        &self,
        member: &v2::Member,
        channel_id: Option<u64>,
        resolve: impl FnOnce(&MemberView<'_>, &ServerView<'_>, Option<&ChannelView<'_>>) -> R,
    ) -> Option<R> {
        // A server always sends `@everyone`; without it the role grants
        // nothing.
        let everyone = self.roles.get(self.everyone_role_id).map_or(
            Role {
                id: RoleId(self.everyone_role_id),
                position: 0,
                permissions: Permissions::EMPTY,
                limits: RoleLimits::NONE,
            },
            |everyone| role(everyone),
        );
        // A role id the mirror does not hold (deleted since) grants
        // nothing.
        let held: Vec<Role> = member
            .role_ids
            .iter()
            .filter(|id| **id != self.everyone_role_id)
            .filter_map(|id| self.roles.get(*id))
            .map(|held| role(held))
            .collect();
        let held: Vec<&Role> = held.iter().collect();

        let mut server = ServerView::new(UserId(self.owner_id), &everyone);
        server.limit_caps = caps(self.settings.limit_caps.as_ref());
        if let Some(policy) = &self.settings.new_members {
            server.new_members = NewMemberPolicy {
                period_ms: policy.period_ms,
                require_role: policy.require_role,
                restricted: Permissions::from_bits_truncate(policy.restricted),
            };
        }

        let mut view = MemberView::new(UserId(member.user_id), &held);
        view.joined_at = Timestamp(member.joined_at_ms);
        view.timeout_until =
            (member.timeout_until_ms != 0).then_some(Timestamp(member.timeout_until_ms));
        view.speak_grant = self
            .voice_states
            .values()
            .find(|state| state.user_id == member.user_id && state.speak_granted)
            .map(|state| ChannelId(state.channel_id));

        let channel = match channel_id {
            Some(id) => Some(self.channels.get(id)?),
            None => None,
        };
        let channel_overwrites = channel.map(|channel| overwrites(channel));
        let channel_view = match (channel, &channel_overwrites) {
            (Some(channel), Some(channel_overwrites)) => {
                let mut channel_view = ChannelView::new(ChannelId(channel.id), channel_overwrites);
                channel_view.limit_caps = caps(channel.limit_caps.as_ref());
                Some(channel_view)
            }
            _ => None,
        };

        Some(resolve(&view, &server, channel_view.as_ref()))
    }
}
