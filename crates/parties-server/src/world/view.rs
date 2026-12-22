//! Visibility (`docs/rust-rewrite/03-protocol-v2.md` section 5.3,
//! `docs/rust-rewrite/05-permissions-and-roles.md` section 7.3): a member
//! never receives the name, the members or the activity of a channel it may
//! not view, in the snapshot or in an event. Not even its identifier.
//!
//! That rule is not a filter the handlers apply. It holds by construction:
//!
//! - Every session has a [`SessionView`]: the channels it has been told
//!   about, with the permissions it was told it has there. Its fields are
//!   private to this module.
//! - The outbox of events ([`Outbox`]) can only be written from this
//!   module. A handler says what happened by identifier (`emit_*`); which
//!   sessions hear of it, and what each of them is sent, is decided here,
//!   from the views.
//! - The wire form of anything that belongs to a channel (the channel, a
//!   voice state, a track, a chat message, the channel references of the
//!   settings) is built here and nowhere else, always for one receiving
//!   view. A reference to a channel the receiver does not see is sent as 0,
//!   and a message of such a channel is not sent at all: not as an event,
//!   not in a page of history or of a search, not in a response.
//! - The state snapshot of a new session is built by the same functions.
//!
//! A view changes in exactly two places: when a channel is created or
//! deleted, and in `World::reconcile`, which runs at the end of every call
//! that may have changed someone's permissions. Reconciling compares what a
//! session was told with what holds now and sends the difference: a channel
//! that became visible is created for the session, together with the voice
//! states and tracks in it; one that stopped being visible is deleted for
//! it; changed permissions are sent as `PermissionsUpdated`. It also carries
//! out what a lost permission means for voice
//! (`docs/rust-rewrite/05-permissions-and-roles.md` section 7.5).

use std::collections::{BTreeMap, BTreeSet};

use parties_perm::{
    ChannelId, Overwrite, OverwriteTarget, Permissions, RoleId, RoleLimits, UserId,
};
use parties_proto::bytes::Bytes;
use parties_proto::ids::{JoinCodeId, MessageId, SessionId, TrackId};
use parties_proto::limits::MAX_MEMBERS_IN_READY;
use parties_proto::v2::{self, event::Body};

use super::access::Perm;
use super::{Scope, Session, Track, World};
use crate::model::{
    ChannelKind, ChannelState, JoinCodeRecord, JoinCodeStatus, KeyAlgorithm, MemberState, RoleState,
};
use crate::outcome::Delivery;
use crate::routing::TrackKind;
use crate::settings::{caps_to_wire, limits_to_wire, new_members_to_wire};
use crate::storage::{
    Mentions, StorageError, StoredAttachment, StoredMessage, StoredReaction, SystemNotice,
};

/// What one session has been told: the channels it sees with its
/// permissions there, its permissions server-wide and its limits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SessionView {
    channels: BTreeMap<ChannelId, Permissions>,
    server: Permissions,
    limits: RoleLimits,
}

impl SessionView {
    /// Whether the session has been told about the channel.
    pub(super) fn sees(&self, channel: ChannelId) -> bool {
        self.channels.contains_key(&channel)
    }

    /// Whether the session may read what was said in the channel before.
    fn reads_history(&self, channel: ChannelId) -> bool {
        self.channels
            .get(&channel)
            .is_some_and(|held| held.contains(Permissions::READ_MESSAGE_HISTORY))
    }

    /// The channels the session has been told about.
    pub(super) fn channels(&self) -> impl Iterator<Item = ChannelId> {
        self.channels.keys().copied()
    }

    /// A reference to a channel, as this session may see it: the id, or 0
    /// when the session does not see the channel.
    fn reference(&self, channel: Option<ChannelId>) -> u64 {
        channel.filter(|id| self.sees(*id)).map_or(0, |id| id.0)
    }
}

/// The events of the call in progress. Only this module adds to it.
#[derive(Debug, Default)]
pub(super) struct Outbox {
    seq: u64,
    deliveries: Vec<Delivery>,
}

impl Outbox {
    /// The sequence number of the last event.
    pub(super) const fn seq(&self) -> u64 {
        self.seq
    }

    /// How many events the call has collected: a mark for
    /// [`Outbox::exclude_since`].
    pub(super) fn mark(&self) -> usize {
        self.deliveries.len()
    }

    /// Takes a session out of the recipients of the events collected since
    /// `mark`: a session that is ending does not hear how it ended.
    pub(super) fn exclude_since(&mut self, mark: usize, session: SessionId) {
        for delivery in self.deliveries.iter_mut().skip(mark) {
            delivery
                .recipients
                .retain(|recipient| *recipient != session);
        }
        let mut index = 0;
        self.deliveries.retain(|delivery| {
            index += 1;
            index <= mark || !delivery.recipients.is_empty()
        });
    }

    /// Hands out the events collected so far.
    pub(super) fn take(&mut self) -> Vec<Delivery> {
        core::mem::take(&mut self.deliveries)
    }

    /// Adds one event for these sessions. An event nobody may see is not
    /// an event.
    fn push(&mut self, body: Body, mut recipients: Vec<SessionId>) {
        if recipients.is_empty() {
            return;
        }
        recipients.sort_unstable();
        recipients.dedup();
        self.seq += 1;
        self.deliveries.push(Delivery {
            event: v2::Event {
                seq: self.seq,
                body: Some(body),
            },
            recipients,
        });
    }

    fn push_groups(&mut self, groups: Groups) {
        for (body, recipients) in groups.0 {
            self.push(body, recipients);
        }
    }
}

/// Events that differ by receiver, with the sessions that get the same one
/// put together.
#[derive(Default)]
struct Groups(Vec<(Body, Vec<SessionId>)>);

impl Groups {
    fn add(&mut self, session: SessionId, body: Body) {
        match self.0.iter_mut().find(|(known, _)| *known == body) {
            Some((_, recipients)) => recipients.push(session),
            None => self.0.push((body, vec![session])),
        }
    }
}

/// What reconciling found for one session.
struct Difference {
    session: SessionId,
    server: Permissions,
    limits: RoleLimits,
    gained: Vec<(ChannelId, Permissions)>,
    lost: Vec<ChannelId>,
    changed: Vec<(ChannelId, Permissions)>,
}

// ----------------------------------------------------------------------
// Wire forms that do not depend on the receiver
// ----------------------------------------------------------------------

pub(super) fn wire_role(role: &RoleState) -> v2::Role {
    v2::Role {
        id: role.role.id.0,
        revision: role.revision,
        name: role.name.clone(),
        color: role.color,
        position: role.role.position,
        permissions: role.role.permissions.bits(),
        limits: Some(limits_to_wire(&role.role.limits)),
        hoisted: role.hoisted,
        mentionable: role.mentionable,
        requires_hardware_key: role.requires_hardware_key,
    }
}

fn wire_overwrite(overwrite: &Overwrite) -> v2::Overwrite {
    v2::Overwrite {
        allow: overwrite.allow().bits(),
        deny: overwrite.deny().bits(),
        target: Some(match overwrite.target() {
            OverwriteTarget::Role(role) => v2::overwrite::Target::RoleId(role.0),
            OverwriteTarget::Member(user) => v2::overwrite::Target::UserId(user.0),
        }),
    }
}

/// The identity key of an account on the wire.
pub(super) fn wire_key(
    algorithm: KeyAlgorithm,
    key: &parties_identity::PublicKey,
) -> v2::IdentityKey {
    v2::IdentityKey {
        algorithm: match algorithm {
            KeyAlgorithm::Ed25519 => v2::KeyAlgorithm::Ed25519 as i32,
        },
        public_key: Bytes::copy_from_slice(key.as_bytes()),
    }
}

fn wire_track(track: &Track) -> v2::Track {
    v2::Track {
        id: track.id.0,
        kind: track.kind.to_wire() as i32,
        session_id: track.session.0,
        user_id: track.user.0,
        channel_id: track.channel.0,
        linked_track_id: track.linked.map_or(0, |linked| linked.0),
        codec: track.codec,
        width: track.width,
        height: track.height,
        preview_version: track.preview.as_ref().map_or(0, |preview| preview.version),
    }
}

/// The voice state of a session as a receiver sees it. `channel` is 0 for
/// a receiver that does not see the channel the session is in: all such a
/// receiver learns is that the session is in no channel it can see.
fn wire_voice_state(id: SessionId, session: &Session, channel: u64) -> v2::VoiceState {
    match (&session.seat, channel) {
        (Some(seat), channel) if channel != 0 => v2::VoiceState {
            session_id: id.0,
            user_id: session.user.0,
            channel_id: channel,
            self_muted: seat.self_muted,
            self_deafened: seat.self_deafened,
            speak_granted: false,
            decode_codecs: seat.decode_codecs.clone(),
        },
        _ => v2::VoiceState {
            session_id: id.0,
            user_id: session.user.0,
            ..v2::VoiceState::default()
        },
    }
}

/// A channel as one receiver sees it. The category it is in is named only
/// to a receiver that sees the category.
fn wire_channel(channel: &ChannelState, view: &SessionView) -> v2::Channel {
    v2::Channel {
        id: channel.id.0,
        revision: channel.revision,
        kind: match channel.kind {
            ChannelKind::Category => v2::ChannelKind::Category as i32,
            ChannelKind::Voice => v2::ChannelKind::Voice as i32,
            ChannelKind::Text => v2::ChannelKind::Text as i32,
        },
        parent_id: view.reference(channel.parent),
        position: channel.position,
        name: channel.name.clone(),
        topic: channel.topic.clone(),
        overwrites: channel.overwrites.iter().map(wire_overwrite).collect(),
        user_limit: channel.user_limit,
        limit_caps: Some(caps_to_wire(&channel.limit_caps)),
        slow_mode_seconds: channel.slow_mode_seconds,
    }
}

/// A file of a message on the wire.
pub(super) fn wire_attachment(attachment: &StoredAttachment) -> v2::Attachment {
    v2::Attachment {
        id: attachment.id.0,
        name: attachment.name.clone(),
        size: attachment.size,
        media_type: attachment.media_type.clone(),
        sha512: Bytes::copy_from_slice(&attachment.sha512),
        width: attachment.width,
        height: attachment.height,
    }
}

/// Who a message notifies, on the wire.
pub(super) fn wire_mentions(mentions: &Mentions) -> v2::Mentions {
    v2::Mentions {
        user_ids: mentions.users.iter().map(|user| user.0).collect(),
        role_ids: mentions.roles.iter().map(|role| role.0).collect(),
        everyone: mentions.everyone,
    }
}

fn wire_reaction(reaction: &StoredReaction) -> v2::Reaction {
    v2::Reaction {
        emoji: reaction.emoji.clone(),
        count: reaction.count,
        me: reaction.me,
    }
}

fn permissions_updated(
    server: Permissions,
    limits: &RoleLimits,
    channels: &[(ChannelId, Permissions)],
) -> Body {
    Body::PermissionsUpdated(v2::PermissionsUpdated {
        server_permissions: server.bits(),
        channel_permissions: channels
            .iter()
            .map(|(channel, permissions)| v2::ChannelPermissions {
                channel_id: channel.0,
                permissions: permissions.bits(),
            })
            .collect(),
        limits: Some(limits_to_wire(limits)),
    })
}

impl World {
    // ------------------------------------------------------------------
    // Wire forms
    // ------------------------------------------------------------------

    /// A member as the directory shows them. The directory is the same
    /// for every member.
    pub(super) fn wire_member(&self, member: &MemberState, presence: v2::Presence) -> v2::Member {
        let settings = &self.d.settings;
        let offline = presence == v2::Presence::Offline;
        v2::Member {
            user_id: member.id.0,
            display_name: member.display_name.clone(),
            nickname: member.nickname.clone(),
            role_ids: member.roles.iter().map(|role| role.0).collect(),
            picture_sha512: member
                .picture
                .map_or_else(Bytes::new, |hash| Bytes::copy_from_slice(hash.as_bytes())),
            presence: presence as i32,
            joined_at_ms: member.joined_at.0,
            timeout_until_ms: member.timeout_until.map_or(0, |until| until.0),
            server_muted: member.server_muted,
            server_deafened: member.server_deafened,
            last_seen_at_ms: match member.last_seen_at {
                Some(seen) if offline && settings.show_last_seen => seen.0,
                _ => 0,
            },
        }
    }

    /// A join code as its creator and the members who manage join codes
    /// see it. The code itself is not part of it.
    pub(super) fn wire_join_code(&self, code: &JoinCodeRecord) -> v2::JoinCode {
        v2::JoinCode {
            id: code.id.0,
            label: code.label.clone(),
            creator_id: code.creator.0,
            max_uses: code.max_uses,
            uses: code.uses(),
            expires_at_ms: code.expires_at.0,
            role_ids: code.roles.iter().map(|role| role.0).collect(),
            state: match code.status(self.now) {
                JoinCodeStatus::Active => v2::JoinCodeState::Active,
                JoinCodeStatus::Spent => v2::JoinCodeState::Spent,
                JoinCodeStatus::Expired => v2::JoinCodeState::Expired,
                JoinCodeStatus::Revoked => v2::JoinCodeState::Revoked,
            } as i32,
            redeemed_by: code.redeemed_by.iter().map(|user| user.0).collect(),
        }
    }

    /// The settings as one receiver sees them. The join password is never
    /// part of them, and the default channel is named only to a receiver
    /// that sees it.
    fn wire_settings(&self, view: &SessionView) -> v2::ServerSettings {
        let settings = &self.d.settings;
        v2::ServerSettings {
            revision: settings.revision,
            name: settings.name.clone(),
            description: settings.description.clone(),
            default_channel_id: view.reference(settings.default_channel),
            join_policy: settings.join_policy.to_wire() as i32,
            join_password_set: settings.join_password.is_some(),
            min_identity_level: settings.min_identity_level,
            new_members: Some(new_members_to_wire(&settings.new_members)),
            max_members: settings.max_members,
            max_sessions: settings.max_sessions,
            max_sessions_per_member: settings.max_sessions_per_member,
            query_visibility: settings.query_visibility.to_wire() as i32,
            limit_caps: Some(caps_to_wire(&settings.limit_caps)),
            speaker_limit: settings.speaker_limit,
            pictures_enabled: settings.pictures_enabled,
            show_last_seen: settings.show_last_seen,
            max_join_code_lifetime_seconds: settings.max_join_code_lifetime_seconds,
            max_unused_join_codes_per_member: settings.max_unused_join_codes_per_member,
            picture_sha512: settings
                .picture
                .map(|hash| hash.as_bytes().to_vec().into())
                .unwrap_or_default(),
            max_message_chars: settings.max_message_chars,
            default_slow_mode_seconds: settings.default_slow_mode_seconds,
            message_retention_days: settings.message_retention_days,
            file_retention_days: settings.file_retention_days,
            file_storage_quota: settings.file_storage_quota,
            audit_retention_days: settings.audit_retention_days,
        }
    }

    /// The author of a message as the wire names them: 0 for a message of
    /// the server and for one whose author is no longer a member.
    fn wire_author(&self, author: Option<UserId>) -> u64 {
        author
            .filter(|author| self.d.members.contains_key(author))
            .map_or(0, |author| author.0)
    }

    /// A chat message on the wire. Private: a message leaves this module
    /// only through a function that has checked the receiver's view.
    /// `history` is whether the receiver may read the channel's history:
    /// the quote of a reply is a piece of it, and without the permission
    /// the message is shown as if it answered nothing.
    fn wire_message(&self, message: &StoredMessage, history: bool) -> v2::Message {
        v2::Message {
            id: message.id.0,
            channel_id: message.channel.0,
            author_id: self.wire_author(message.author),
            text: message.text.clone(),
            reply_to: message.reply_to.as_ref().filter(|_| history).map(|reply| {
                v2::ReplyReference {
                    message_id: reply.message.0,
                    author_id: self.wire_author(reply.author),
                    excerpt: reply.excerpt.clone(),
                    deleted: reply.deleted,
                    has_attachments: reply.has_attachments,
                }
            }),
            attachments: message.attachments.iter().map(wire_attachment).collect(),
            reactions: message.reactions.iter().map(wire_reaction).collect(),
            mentions: Some(wire_mentions(&message.mentions)),
            edited_at_ms: message.edited_at.map_or(0, |edited| edited.0),
            pinned: message.pinned,
            system: message.system.map(|notice| v2::SystemNotice {
                kind: Some(match notice {
                    SystemNotice::MemberJoined { user, code_creator } => {
                        v2::system_notice::Kind::MemberJoined(v2::MemberJoinedNotice {
                            user_id: user.0,
                            join_code_creator_id: code_creator.map_or(0, |creator| creator.0),
                        })
                    }
                }),
            }),
        }
    }

    // ------------------------------------------------------------------
    // Wire forms for the response to one session
    // ------------------------------------------------------------------

    /// Whether a session has been told about a channel.
    pub(super) fn session_sees(&self, session: SessionId, channel: ChannelId) -> bool {
        self.sessions
            .get(&session)
            .is_some_and(|session| session.view.sees(channel))
    }

    /// A channel for the response to `session`; nothing when the session
    /// does not see the channel (any more).
    pub(super) fn channel_for(
        &self,
        session: SessionId,
        channel: ChannelId,
    ) -> Option<v2::Channel> {
        let view = &self.sessions.get(&session)?.view;
        if !view.sees(channel) {
            return None;
        }
        Some(wire_channel(self.d.channels.get(&channel)?, view))
    }

    /// A track for the response to `session`; nothing when the session
    /// does not see the track's channel.
    pub(super) fn track_for(&self, session: SessionId, track: TrackId) -> Option<v2::Track> {
        let view = &self.sessions.get(&session)?.view;
        let track = self.tracks.get(&track)?;
        view.sees(track.channel).then(|| wire_track(track))
    }

    /// A message for the response to `session`; nothing when the session
    /// does not see the message's channel.
    pub(super) fn message_for(
        &self,
        session: SessionId,
        message: &StoredMessage,
    ) -> Option<v2::Message> {
        let view = &self.sessions.get(&session)?.view;
        view.sees(message.channel)
            .then(|| self.wire_message(message, view.reads_history(message.channel)))
    }

    /// Messages for a page sent to `session`: the ones in channels the
    /// session sees.
    pub(super) fn messages_for(
        &self,
        session: SessionId,
        messages: &[StoredMessage],
    ) -> Vec<v2::Message> {
        messages
            .iter()
            .filter_map(|message| self.message_for(session, message))
            .collect()
    }

    /// The settings for the response to `session`.
    pub(super) fn settings_for(&self, session: SessionId) -> Option<v2::ServerSettings> {
        let view = &self.sessions.get(&session)?.view;
        Some(self.wire_settings(view))
    }

    // ------------------------------------------------------------------
    // Events for everyone: roles, members, presence
    // ------------------------------------------------------------------

    fn everyone_connected(&self) -> Vec<SessionId> {
        self.sessions.keys().copied().collect()
    }

    pub(super) fn emit_role_created(&mut self, role: RoleId) {
        if let Some(role) = self.d.roles.get(&role) {
            let body = Body::RoleCreated(v2::RoleCreated {
                role: Some(wire_role(role)),
            });
            let recipients = self.everyone_connected();
            self.outbox.push(body, recipients);
        }
    }

    pub(super) fn emit_roles_updated(&mut self, roles: &[RoleId]) {
        let roles: Vec<v2::Role> = roles
            .iter()
            .filter_map(|role| self.d.roles.get(role))
            .map(wire_role)
            .collect();
        if !roles.is_empty() {
            let recipients = self.everyone_connected();
            self.outbox
                .push(Body::RoleUpdated(v2::RoleUpdated { roles }), recipients);
        }
    }

    pub(super) fn emit_role_deleted(&mut self, role: RoleId) {
        let recipients = self.everyone_connected();
        self.outbox.push(
            Body::RoleDeleted(v2::RoleDeleted { role_id: role.0 }),
            recipients,
        );
    }

    pub(super) fn emit_member_joined(&mut self, user: UserId) {
        if let Some(member) = self.d.members.get(&user) {
            let member = self.wire_member(member, self.presence_of(user));
            let recipients = self.everyone_connected();
            self.outbox.push(
                Body::MemberJoined(v2::MemberJoined {
                    member: Some(member),
                }),
                recipients,
            );
        }
    }

    pub(super) fn emit_member_updated(&mut self, user: UserId) {
        if let Some(member) = self.d.members.get(&user) {
            let member = self.wire_member(member, self.presence_of(user));
            let recipients = self.everyone_connected();
            self.outbox.push(
                Body::MemberUpdated(v2::MemberUpdated {
                    member: Some(member),
                }),
                recipients,
            );
        }
    }

    pub(super) fn emit_presence(&mut self, user: UserId) {
        let presence = self.presence_of(user);
        let last_seen = match self
            .d
            .members
            .get(&user)
            .and_then(|member| member.last_seen_at)
        {
            Some(seen) if presence == v2::Presence::Offline && self.d.settings.show_last_seen => {
                seen.0
            }
            _ => 0,
        };
        let recipients = self.everyone_connected();
        self.outbox.push(
            Body::PresenceUpdated(v2::PresenceUpdated {
                user_id: user.0,
                presence: presence as i32,
                last_seen_at_ms: last_seen,
            }),
            recipients,
        );
    }

    /// A member left the server or was removed from it: for everyone
    /// else. The sessions of the member are told how, if at all, by
    /// [`World::emit_removed`].
    pub(super) fn emit_member_left(&mut self, user: UserId) {
        let recipients = self
            .sessions
            .iter()
            .filter(|(_, session)| session.user != user)
            .map(|(id, _)| *id)
            .collect();
        self.outbox.push(
            Body::MemberLeft(v2::MemberLeft { user_id: user.0 }),
            recipients,
        );
    }

    /// A member was removed: for each of their sessions, just before the
    /// sessions are closed.
    pub(super) fn emit_removed(
        &mut self,
        user: UserId,
        kind: v2::RemovalKind,
        reason: &str,
        ban_expires_at: Option<parties_perm::Timestamp>,
    ) {
        let recipients = self.sessions_of(user);
        self.outbox.push(
            Body::Removed(v2::Removed {
                kind: kind as i32,
                reason: reason.to_owned(),
                ban_expires_at_ms: ban_expires_at.map_or(0, |until| until.0),
            }),
            recipients,
        );
    }

    /// The settings changed. Every session gets them as it may see them.
    pub(super) fn emit_settings(&mut self) {
        let mut groups = Groups::default();
        for (id, session) in &self.sessions {
            groups.add(
                *id,
                Body::ServerUpdated(v2::ServerUpdated {
                    settings: Some(self.wire_settings(&session.view)),
                    owner_id: 0,
                }),
            );
        }
        self.outbox.push_groups(groups);
    }

    /// The server got its owner: for everyone.
    pub(super) fn emit_owner(&mut self) {
        let Some(owner) = self.d.owner else {
            return;
        };
        let recipients = self.everyone_connected();
        self.outbox.push(
            Body::ServerUpdated(v2::ServerUpdated {
                settings: None,
                owner_id: owner.0,
            }),
            recipients,
        );
    }

    /// A join code was created, redeemed, revoked or expired: for its
    /// creator and for the members who hold `ManageJoinCodes`.
    pub(super) fn emit_join_code(&mut self, code: JoinCodeId) {
        let Some(code) = self.d.join_codes.get(&code) else {
            return;
        };
        let body = Body::JoinCodeChanged(v2::JoinCodeChanged {
            join_code: Some(self.wire_join_code(code)),
        });
        let recipients = self
            .sessions
            .iter()
            .filter(|(_, session)| {
                session.user == code.creator
                    || session.view.server.contains(Permissions::MANAGE_JOIN_CODES)
            })
            .map(|(id, _)| *id)
            .collect();
        self.outbox.push(body, recipients);
    }

    // ------------------------------------------------------------------
    // Events of channels: for the sessions that see the channel
    // ------------------------------------------------------------------

    /// A channel was created. The sessions whose members may view it are
    /// told about it and about their permissions in it.
    pub(super) fn emit_channel_created(&mut self, channel: ChannelId) {
        let Some(state) = self.d.channels.get(&channel) else {
            return;
        };
        let now = self.now;
        let mut by_user: BTreeMap<UserId, Permissions> = BTreeMap::new();
        let mut created = Groups::default();
        let mut permissions = Groups::default();
        for (id, session) in &mut self.sessions {
            let Some(member) = self.d.members.get(&session.user) else {
                continue;
            };
            let held = *by_user.entry(session.user).or_insert_with(|| {
                Perm::new(&self.d, self.everyone, &self.local, member).in_channel(state, now)
            });
            if !held.contains(Permissions::VIEW_CHANNEL) {
                continue;
            }
            session.view.channels.insert(channel, held);
            created.add(
                *id,
                Body::ChannelCreated(v2::ChannelCreated {
                    channel: Some(wire_channel(state, &session.view)),
                }),
            );
            permissions.add(
                *id,
                permissions_updated(
                    session.view.server,
                    &session.view.limits,
                    &[(channel, held)],
                ),
            );
        }
        self.outbox.push_groups(created);
        self.outbox.push_groups(permissions);
    }

    /// Channels changed. Each session gets the ones it sees.
    pub(super) fn emit_channels_updated(&mut self, channels: &[ChannelId]) {
        let mut groups = Groups::default();
        for (id, session) in &self.sessions {
            let seen: Vec<v2::Channel> = channels
                .iter()
                .filter(|channel| session.view.sees(**channel))
                .filter_map(|channel| self.d.channels.get(channel))
                .map(|channel| wire_channel(channel, &session.view))
                .collect();
            if !seen.is_empty() {
                groups.add(
                    *id,
                    Body::ChannelUpdated(v2::ChannelUpdated { channels: seen }),
                );
            }
        }
        self.outbox.push_groups(groups);
    }

    /// A channel was deleted. The sessions that saw it are told, and stop
    /// seeing it.
    pub(super) fn emit_channel_deleted(&mut self, channel: ChannelId) {
        let recipients = self
            .sessions
            .iter_mut()
            .filter_map(|(id, session)| session.view.channels.remove(&channel).map(|_| *id))
            .collect();
        self.outbox.push(
            Body::ChannelDeleted(v2::ChannelDeleted {
                channel_id: channel.0,
            }),
            recipients,
        );
    }

    /// A session joined, moved, left or changed its voice state. A
    /// receiver that sees the channel the session is in now gets the state;
    /// one that only saw the channel it came from learns that the session
    /// is in no channel it can see.
    pub(super) fn emit_voice(
        &mut self,
        session: SessionId,
        from: Option<ChannelId>,
        to: Option<ChannelId>,
    ) {
        let Some(subject) = self.sessions.get(&session) else {
            return;
        };
        let mut groups = Groups::default();
        for (id, receiver) in &self.sessions {
            let state = match (from, to) {
                (_, Some(to)) if receiver.view.sees(to) => wire_voice_state(session, subject, to.0),
                (Some(from), _) if receiver.view.sees(from) => {
                    wire_voice_state(session, subject, 0)
                }
                _ => continue,
            };
            groups.add(
                *id,
                Body::VoiceStateUpdated(v2::VoiceStateUpdated { state: Some(state) }),
            );
        }
        self.outbox.push_groups(groups);
    }

    fn seeing(&self, channel: ChannelId) -> Vec<SessionId> {
        self.sessions
            .iter()
            .filter(|(_, session)| session.view.sees(channel))
            .map(|(id, _)| *id)
            .collect()
    }

    pub(super) fn emit_track_published(&mut self, track: TrackId) {
        if let Some(track) = self.tracks.get(&track) {
            let body = Body::TrackPublished(v2::TrackPublished {
                track: Some(wire_track(track)),
            });
            let recipients = self.seeing(track.channel);
            self.outbox.push(body, recipients);
        }
    }

    pub(super) fn emit_track_updated(&mut self, track: TrackId) {
        if let Some(track) = self.tracks.get(&track) {
            let body = Body::TrackUpdated(v2::TrackUpdated {
                track: Some(wire_track(track)),
            });
            let recipients = self.seeing(track.channel);
            self.outbox.push(body, recipients);
        }
    }

    /// The server holds a new preview of a track: for everyone who sees the
    /// track. The event names the picture; who may watch the track fetches
    /// it.
    pub(super) fn emit_track_preview(&mut self, track: TrackId) {
        let Some(track) = self.tracks.get(&track) else {
            return;
        };
        let Some(version) = track.preview.as_ref().map(|preview| preview.version) else {
            return;
        };
        let body = Body::TrackPreviewChanged(v2::TrackPreviewChanged {
            track_id: track.id.0,
            version,
        });
        let recipients = self.seeing(track.channel);
        self.outbox.push(body, recipients);
    }

    /// A track ended. `channel` is the channel it was published in.
    pub(super) fn emit_track_unpublished(&mut self, track: TrackId, channel: ChannelId) {
        let recipients = self.seeing(channel);
        self.outbox.push(
            Body::TrackUnpublished(v2::TrackUnpublished { track_id: track.0 }),
            recipients,
        );
    }

    /// Someone subscribed to or unsubscribed from a track: for the session
    /// that publishes it.
    pub(super) fn emit_subscriber(
        &mut self,
        track: TrackId,
        subscriber: SessionId,
        subscribed: bool,
    ) {
        let Some(publisher) = self.tracks.get(&track).map(|track| track.session) else {
            return;
        };
        let Some(user) = self.sessions.get(&subscriber).map(|session| session.user) else {
            return;
        };
        if self.sessions.contains_key(&publisher) {
            self.outbox.push(
                Body::SubscriberChanged(v2::SubscriberChanged {
                    track_id: track.0,
                    user_id: user.0,
                    session_id: subscriber.0,
                    subscribed,
                }),
                vec![publisher],
            );
        }
    }

    /// Frames of a track were refused for a role limit: for the session
    /// that publishes it, when `publisher` is that session.
    pub(super) fn emit_frames_refused(
        &mut self,
        publisher: SessionId,
        track: TrackId,
        reason: v2::FrameRefusalReason,
        count: u32,
        last_frame_seq: u32,
    ) {
        let owner = self.tracks.get(&track).map(|track| track.session);
        if owner == Some(publisher) && self.sessions.contains_key(&publisher) {
            self.outbox.push(
                Body::FramesRefused(v2::FramesRefused {
                    track_id: track.0,
                    reason: reason as i32,
                    count,
                    last_frame_seq,
                }),
                vec![publisher],
            );
        }
    }

    // ------------------------------------------------------------------
    // Events of the chat: for the sessions that see the channel
    // ------------------------------------------------------------------

    /// A message was posted. It has no reactions yet, so it is the same
    /// for every receiver, but for the quote of a reply: that is for those
    /// who may read the channel's history.
    pub(super) fn emit_message_created(&mut self, message: &StoredMessage) {
        let (readers, others): (Vec<_>, Vec<_>) = self
            .seeing(message.channel)
            .into_iter()
            .partition(|session| {
                message.reply_to.is_none()
                    || self
                        .sessions
                        .get(session)
                        .is_some_and(|session| session.view.reads_history(message.channel))
            });
        for (recipients, history) in [(readers, true), (others, false)] {
            let body = Body::MessageCreated(v2::MessageCreated {
                message: Some(self.wire_message(message, history)),
            });
            self.outbox.push(body, recipients);
        }
    }

    /// A message was edited, pinned or unpinned.
    pub(super) fn emit_message_updated(
        &mut self,
        channel: ChannelId,
        message: MessageId,
        edit: Option<v2::MessageEdit>,
        pinned: Option<bool>,
    ) {
        let recipients = self.seeing(channel);
        self.outbox.push(
            Body::MessageUpdated(v2::MessageUpdated {
                channel_id: channel.0,
                message_id: message.0,
                edit,
                pinned,
            }),
            recipients,
        );
    }

    /// A message was deleted.
    pub(super) fn emit_message_deleted(&mut self, channel: ChannelId, message: MessageId) {
        let recipients = self.seeing(channel);
        self.outbox.push(
            Body::MessageDeleted(v2::MessageDeleted {
                channel_id: channel.0,
                message_id: message.0,
            }),
            recipients,
        );
    }

    /// A member added or took back a reaction; `count` is how many members
    /// react with the emoji now.
    pub(super) fn emit_reaction(
        &mut self,
        channel: ChannelId,
        message: MessageId,
        emoji: &str,
        user: UserId,
        added: bool,
        count: u32,
    ) {
        let recipients = self.seeing(channel);
        self.outbox.push(
            Body::ReactionChanged(v2::ReactionChanged {
                channel_id: channel.0,
                message_id: message.0,
                emoji: emoji.to_owned(),
                user_id: user.0,
                added,
                count,
            }),
            recipients,
        );
    }

    /// A member is typing: for the other sessions that see the channel.
    pub(super) fn emit_typing(&mut self, channel: ChannelId, user: UserId, typist: SessionId) {
        let recipients = self
            .seeing(channel)
            .into_iter()
            .filter(|session| *session != typist)
            .collect();
        self.outbox.push(
            Body::TypingStarted(v2::TypingStarted {
                channel_id: channel.0,
                user_id: user.0,
            }),
            recipients,
        );
    }

    // ------------------------------------------------------------------
    // The state snapshot
    // ------------------------------------------------------------------

    /// The state snapshot a session would get if it connected now: what
    /// its member may see, as of the last event. A client that has
    /// applied every event it was sent holds exactly this, except for the
    /// unread markers, which a client keeps current by counting. `None`
    /// for a session the world does not know, and when the database could
    /// not be read.
    ///
    /// The cache key of the server is not in it
    /// (`picture_cache_key` is empty): that is given at a sign-in only.
    #[must_use]
    pub fn snapshot(&self, session: SessionId) -> Option<v2::Ready> {
        let user = self.sessions.get(&session)?.user;
        let member = self.d.members.get(&user)?;
        self.build_ready(member, self.presence_of(user))
            .ok()
            .map(|(ready, _)| ready)
    }

    /// The unread markers of `me` for the channels of `view`: one for
    /// every channel that has a message or a marker.
    fn read_states(
        &self,
        me: &MemberState,
        view: &SessionView,
    ) -> Result<Vec<v2::ReadState>, StorageError> {
        let markers = self.storage.read_states(me.id)?;
        // Everyone has the role `@everyone`, so a mention of it counts.
        let mut roles = me.roles.clone();
        roles.push(self.everyone);
        let mentions = self.storage.mention_counts(me.id, &roles)?;
        Ok(view
            .channels
            .keys()
            .filter_map(|channel| {
                let last_read = markers.get(channel).map_or(0, |message| message.0);
                let last_message = self
                    .last_messages
                    .get(channel)
                    .map_or(0, |message| message.0);
                (last_read != 0 || last_message != 0).then(|| v2::ReadState {
                    channel_id: channel.0,
                    last_read_id: last_read,
                    last_message_id: last_message,
                    mention_count: mentions.get(channel).copied().unwrap_or(0),
                })
            })
            .collect())
    }

    /// The state snapshot for a session of `me`, and the view that says
    /// what the snapshot told it. `me` is the member as they will be once
    /// the login is carried out; they need not be stored yet. `presence`
    /// is the presence the directory shows for them from then on.
    ///
    /// The unread markers are read from the database, which is the one
    /// thing here that can fail.
    pub(super) fn build_ready(
        &self,
        me: &MemberState,
        presence: v2::Presence,
    ) -> Result<(v2::Ready, SessionView), StorageError> {
        let now = self.now;
        let perm = Perm::new(&self.d, self.everyone, &self.local, me);
        let mut view = SessionView {
            channels: BTreeMap::new(),
            server: perm.server_wide(now),
            limits: perm.limits(),
        };
        for channel in self.d.channels.values() {
            let held = perm.in_channel(channel, now);
            if held.contains(Permissions::VIEW_CHANNEL) {
                view.channels.insert(channel.id, held);
            }
        }

        let mut roles: Vec<&RoleState> = self.d.roles.values().collect();
        roles.sort_by_key(|role| role.role.position);

        let channels: Vec<v2::Channel> = view
            .channels
            .keys()
            .filter_map(|channel| self.d.channels.get(channel))
            .map(|channel| wire_channel(channel, &view))
            .collect();
        let channel_permissions = view
            .channels
            .iter()
            .map(|(channel, held)| v2::ChannelPermissions {
                channel_id: channel.0,
                permissions: held.bits(),
            })
            .collect();

        let mut voice_states = Vec::new();
        for (channel, room) in &self.rooms {
            if !view.sees(*channel) {
                continue;
            }
            for id in room {
                if let Some(session) = self.sessions.get(id) {
                    voice_states.push(wire_voice_state(*id, session, channel.0));
                }
            }
        }
        let tracks = self
            .tracks
            .values()
            .filter(|track| view.sees(track.channel))
            .map(wire_track)
            .collect();

        // The member directory: all of it up to the bound, the connected
        // members above it. The receiver is always part of it.
        let stored = self.d.members.contains_key(&me.id);
        let member_count = self.d.members.len() + usize::from(!stored);
        let partial = member_count > MAX_MEMBERS_IN_READY;
        let me_wire = self.wire_member(me, presence);
        let mut members = vec![me_wire.clone()];
        for member in self.d.members.values() {
            if member.id == me.id {
                continue;
            }
            let presence = self.presence_of(member.id);
            if partial && presence == v2::Presence::Offline {
                continue;
            }
            if members.len() >= MAX_MEMBERS_IN_READY {
                break;
            }
            members.push(self.wire_member(member, presence));
        }

        let ready = v2::Ready {
            more: false,
            seq: self.outbox.seq(),
            settings: Some(self.wire_settings(&view)),
            owner_id: self.d.owner.map_or(0, |owner| owner.0),
            everyone_role_id: self.everyone.0,
            me: Some(me_wire),
            roles: roles.into_iter().map(wire_role).collect(),
            channels,
            server_permissions: view.server.bits(),
            channel_permissions,
            limits: Some(limits_to_wire(&view.limits)),
            voice_states,
            tracks,
            members,
            members_partial: partial,
            member_count: u32::try_from(member_count).unwrap_or(u32::MAX),
            read_states: self.read_states(me, &view)?,
            // Put in where a login is accepted, and nowhere else.
            picture_cache_key: Vec::new().into(),
        };
        Ok((ready, view))
    }

    // ------------------------------------------------------------------
    // Reconciling
    // ------------------------------------------------------------------

    /// Brings the sessions of `members` in line with the permissions they
    /// have now in `channels`.
    ///
    /// First what a lost permission means for voice
    /// (`docs/rust-rewrite/05-permissions-and-roles.md` section 7.5): a
    /// session that lost `ViewChannel` or `Connect` in its voice channel
    /// leaves it, and a track whose permission is gone is unpublished. Then
    /// the views: channels that became visible or stopped being visible,
    /// and changed permissions and limits.
    ///
    /// `updated` names channels whose content changed in the same step,
    /// typically their overwrites. The sessions that still see such a
    /// channel get it once more; a session that just lost it gets only its
    /// deletion, and one that just gained it gets it as a new channel.
    pub(super) fn reconcile(
        &mut self,
        members: &Scope<UserId>,
        channels: &Scope<ChannelId>,
        updated: &[ChannelId],
    ) {
        let now = self.now;
        let affected: Vec<SessionId> = self
            .sessions
            .iter()
            .filter(|(_, session)| members.contains(&session.user))
            .map(|(id, _)| *id)
            .collect();

        for id in &affected {
            self.revoke_voice(*id, channels);
        }

        let mut differences = Vec::new();
        for id in &affected {
            let Some(session) = self.sessions.get(id) else {
                continue;
            };
            let Some(member) = self.d.members.get(&session.user) else {
                continue;
            };
            let perm = Perm::new(&self.d, self.everyone, &self.local, member);
            let mut difference = Difference {
                session: *id,
                server: perm.server_wide(now),
                limits: perm.limits(),
                gained: Vec::new(),
                lost: Vec::new(),
                changed: Vec::new(),
            };
            let mut compare = |channel: &ChannelState| {
                let held = perm.in_channel(channel, now);
                let visible = held.contains(Permissions::VIEW_CHANNEL);
                match (session.view.channels.get(&channel.id), visible) {
                    (None, true) => difference.gained.push((channel.id, held)),
                    (Some(_), false) => difference.lost.push(channel.id),
                    (Some(told), true) if *told != held => {
                        difference.changed.push((channel.id, held));
                    }
                    _ => {}
                }
            };
            match channels {
                Scope::All => self.d.channels.values().for_each(&mut compare),
                Scope::Some(set) => set
                    .iter()
                    .filter_map(|channel| self.d.channels.get(channel))
                    .for_each(&mut compare),
            }
            differences.push(difference);
        }

        // Channels that stopped being visible. With the channel, the
        // receiver drops the voice states and tracks in it.
        let mut groups = Groups::default();
        for difference in &differences {
            let Some(session) = self.sessions.get_mut(&difference.session) else {
                continue;
            };
            for channel in &difference.lost {
                session.view.channels.remove(channel);
                groups.add(
                    difference.session,
                    Body::ChannelDeleted(v2::ChannelDeleted {
                        channel_id: channel.0,
                    }),
                );
            }
        }
        self.outbox.push_groups(groups);
        self.emit_channels_updated(updated);

        // Channels that became visible, categories first, then what is
        // going on in them.
        let mut created = Groups::default();
        let mut activity = Groups::default();
        for difference in &differences {
            let Some(session) = self.sessions.get_mut(&difference.session) else {
                continue;
            };
            for (channel, held) in &difference.gained {
                session.view.channels.insert(*channel, *held);
            }
            let mut gained: Vec<&ChannelState> = difference
                .gained
                .iter()
                .filter_map(|(channel, _)| self.d.channels.get(channel))
                .collect();
            gained.sort_by_key(|channel| (channel.kind != ChannelKind::Category, channel.id));
            for channel in gained {
                created.add(
                    difference.session,
                    Body::ChannelCreated(v2::ChannelCreated {
                        channel: Some(wire_channel(channel, &session.view)),
                    }),
                );
            }
        }
        for difference in &differences {
            for (channel, _) in &difference.gained {
                for id in self.rooms.get(channel).into_iter().flatten() {
                    if let Some(session) = self.sessions.get(id) {
                        activity.add(
                            difference.session,
                            Body::VoiceStateUpdated(v2::VoiceStateUpdated {
                                state: Some(wire_voice_state(*id, session, channel.0)),
                            }),
                        );
                    }
                }
                for track in self
                    .tracks
                    .values()
                    .filter(|track| track.channel == *channel)
                {
                    activity.add(
                        difference.session,
                        Body::TrackPublished(v2::TrackPublished {
                            track: Some(wire_track(track)),
                        }),
                    );
                }
            }
        }
        self.outbox.push_groups(created);
        self.outbox.push_groups(activity);

        // What else looks different to a session whose view changed: the
        // channels inside a category that appeared or disappeared, and the
        // channel references of the settings.
        let mut updated = Groups::default();
        let mut settings = Groups::default();
        for difference in &differences {
            let Some(session) = self.sessions.get(&difference.session) else {
                continue;
            };
            let turned: BTreeSet<ChannelId> = difference
                .gained
                .iter()
                .map(|(channel, _)| *channel)
                .chain(difference.lost.iter().copied())
                .collect();
            if turned.is_empty() {
                continue;
            }
            let gained: BTreeSet<ChannelId> = difference
                .gained
                .iter()
                .map(|(channel, _)| *channel)
                .collect();
            let inside: Vec<v2::Channel> = session
                .view
                .channels
                .keys()
                .filter(|channel| !gained.contains(channel))
                .filter_map(|channel| self.d.channels.get(channel))
                .filter(|channel| {
                    channel
                        .parent
                        .is_some_and(|parent| turned.contains(&parent))
                })
                .map(|channel| wire_channel(channel, &session.view))
                .collect();
            if !inside.is_empty() {
                updated.add(
                    difference.session,
                    Body::ChannelUpdated(v2::ChannelUpdated { channels: inside }),
                );
            }
            if self
                .d
                .settings
                .default_channel
                .is_some_and(|channel| turned.contains(&channel))
            {
                settings.add(
                    difference.session,
                    Body::ServerUpdated(v2::ServerUpdated {
                        settings: Some(self.wire_settings(&session.view)),
                        owner_id: 0,
                    }),
                );
            }
        }
        self.outbox.push_groups(updated);
        self.outbox.push_groups(settings);

        // Permissions and limits.
        let mut permissions = Groups::default();
        for difference in differences {
            let Some(session) = self.sessions.get_mut(&difference.session) else {
                continue;
            };
            let view = &mut session.view;
            let told: Vec<(ChannelId, Permissions)> = difference
                .gained
                .iter()
                .chain(&difference.changed)
                .copied()
                .collect();
            if told.is_empty()
                && view.server == difference.server
                && view.limits == difference.limits
            {
                continue;
            }
            view.server = difference.server;
            view.limits = difference.limits;
            for (channel, held) in &difference.changed {
                view.channels.insert(*channel, *held);
            }
            permissions.add(
                difference.session,
                permissions_updated(view.server, &view.limits, &told),
            );
        }
        self.outbox.push_groups(permissions);
    }

    /// What a lost permission means for the voice state of one session.
    fn revoke_voice(&mut self, id: SessionId, channels: &Scope<ChannelId>) {
        let now = self.now;
        let Some(session) = self.sessions.get(&id) else {
            return;
        };
        let Some(seat) = &session.seat else {
            return;
        };
        if !channels.contains(&seat.channel) {
            return;
        }
        let held = match (
            self.d.channels.get(&seat.channel),
            self.d.members.get(&session.user),
        ) {
            (Some(channel), Some(member)) => {
                Perm::new(&self.d, self.everyone, &self.local, member).in_channel(channel, now)
            }
            _ => Permissions::EMPTY,
        };
        if !held.contains(Permissions::VIEW_CHANNEL | Permissions::CONNECT) {
            self.leave_voice(id);
            return;
        }
        let revoked: Vec<TrackId> = session
            .tracks
            .iter()
            .filter_map(|track| self.tracks.get(track))
            .filter(|track| !held.contains(publish_permission(track.kind)))
            .map(|track| track.id)
            .collect();
        for track in revoked {
            self.unpublish(track);
        }
    }
}

/// The permission a published track needs to stay published. A voice track
/// needs none: without `Speak` it stays and is not forwarded.
pub(super) const fn publish_permission(kind: TrackKind) -> Permissions {
    match kind {
        TrackKind::Voice => Permissions::EMPTY,
        TrackKind::AuxAudio => Permissions::USE_AUX_AUDIO,
        TrackKind::Screen | TrackKind::ScreenAudio => Permissions::STREAM_SCREEN,
        TrackKind::Camera => Permissions::STREAM_CAMERA,
    }
}
