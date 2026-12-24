//! Applying events to the mirror
//! (`docs/architecture/03-protocol-v2.md` sections 5.3 and 5.5).
//!
//! Everything here comes from a server, so nothing here trusts it: an event
//! that names something the mirror does not hold changes nothing, an event
//! without its message changes nothing, and an event of a kind this version
//! does not know only moves the sequence number. Two things are faults,
//! because going on would leave the mirror wrong or without bound: a
//! sequence number that does not increase, and a collection that grows
//! beyond [`MAX_TABLE_ROWS`](crate::limits::MAX_TABLE_ROWS).

use std::sync::Arc;

use parties_perm::Permissions;
use parties_proto::v2::{self, Member, Message, ReadState, RemovalKind as WireRemovalKind};

use super::change::{Change, Row};
use super::connection::{Removal, RemovalKind};
use super::table::TableFull;
use super::{SessionState, perms};
use crate::chat::validate::Reader;
use crate::chat::{MessageKey, unread};

/// The server sent events a client cannot apply. The session closes the
/// connection with `PROTOCOL_VIOLATION`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EventFault {
    /// The sequence number of an event is not greater than the one before
    /// it, or than the one of the snapshot.
    OutOfOrder {
        /// The last sequence number applied.
        last: u64,
        /// The one that arrived.
        seq: u64,
    },
    /// A collection of the mirror would grow beyond its bound.
    TableFull,
}

impl From<TableFull> for EventFault {
    fn from(_: TableFull) -> Self {
        Self::TableFull
    }
}

impl SessionState {
    /// Applies one event and appends what it changed to `changes`.
    ///
    /// # Errors
    ///
    /// An [`EventFault`]; the mirror is then of no further use for this
    /// connection.
    pub(crate) fn apply(
        &mut self,
        event: v2::Event,
        changes: &mut Vec<Change>,
    ) -> Result<(), EventFault> {
        use v2::event::Body;

        if event.seq <= self.seq {
            return Err(EventFault::OutOfOrder {
                last: self.seq,
                seq: event.seq,
            });
        }
        self.seq = event.seq;
        // A kind of event a later version added.
        let Some(body) = event.body else {
            return Ok(());
        };

        match body {
            Body::MemberJoined(v2::MemberJoined {
                member: Some(member),
            }) => {
                if !self.members.contains(member.user_id) {
                    self.member_count = self.member_count.saturating_add(1);
                    changes.push(Change::Server);
                }
                self.put_member(member, changes)?;
            }
            Body::MemberUpdated(v2::MemberUpdated {
                member: Some(member),
            }) => self.put_member(member, changes)?,
            Body::MemberLeft(left) => self.member_left(left.user_id, changes),
            Body::PresenceUpdated(update) => match self.member(update.user_id) {
                Some(current) => {
                    let mut member = Member::clone(current);
                    member.presence = update.presence;
                    member.last_seen_at_ms = update.last_seen_at_ms;
                    self.put_member(member, changes)?;
                }
                None => changes.push(Change::UnknownMember(update.user_id)),
            },
            Body::PermissionsUpdated(update) => self.permissions_updated(&update, changes),

            Body::VoiceStateUpdated(v2::VoiceStateUpdated { state: Some(state) }) => {
                let session_id = state.session_id;
                if state.channel_id == 0 {
                    self.drop_voice_states(&[session_id], changes);
                } else if let Some(row) = self.voice_states.upsert(session_id, state)? {
                    changes.push(Change::VoiceState(Row::Upserted(session_id, row)));
                }
            }
            Body::TrackPublished(v2::TrackPublished { track: Some(track) })
            | Body::TrackUpdated(v2::TrackUpdated { track: Some(track) }) => {
                let id = track.id;
                if let Some(row) = self.tracks.upsert(id, track)? {
                    changes.push(Change::Track(Row::Upserted(id, row)));
                }
            }
            Body::TrackUnpublished(unpublished) => {
                self.drop_tracks(&[unpublished.track_id], changes);
            }
            // A new preview picture of a stream: the track says which one
            // is current, and whoever shows the stream fetches it. A
            // track the mirror does not hold has nothing to preview.
            Body::TrackPreviewChanged(changed) => {
                if let Some(current) = self.tracks.get(changed.track_id) {
                    let mut track = v2::Track::clone(current);
                    track.preview_version = changed.version;
                    if let Some(row) = self.tracks.upsert(changed.track_id, track)? {
                        changes.push(Change::Track(Row::Upserted(changed.track_id, row)));
                    }
                }
            }

            Body::Removed(removed) => {
                self.removal = Some(Removal {
                    kind: match WireRemovalKind::try_from(removed.kind) {
                        Ok(WireRemovalKind::Kicked) => RemovalKind::Kicked,
                        Ok(WireRemovalKind::Banned) => RemovalKind::Banned,
                        Ok(WireRemovalKind::Left) => RemovalKind::Left,
                        Ok(WireRemovalKind::Unspecified) | Err(_) => RemovalKind::Other,
                    },
                    reason: removed.reason,
                    ban_expires_at_ms: removed.ban_expires_at_ms,
                });
            }

            Body::ChannelCreated(v2::ChannelCreated {
                channel: Some(channel),
            }) => self.put_channel(channel, changes)?,
            Body::ChannelUpdated(updated) => {
                for channel in updated.channels {
                    self.put_channel(channel, changes)?;
                }
            }
            Body::ChannelDeleted(deleted) => self.channel_deleted(deleted.channel_id, changes),

            Body::RoleCreated(v2::RoleCreated { role: Some(role) }) => {
                self.put_role(role, changes)?;
            }
            Body::RoleUpdated(updated) => {
                for role in updated.roles {
                    self.put_role(role, changes)?;
                }
            }
            Body::RoleDeleted(deleted) => {
                if self.roles.remove(deleted.role_id) {
                    changes.push(Change::Role(Row::Removed(deleted.role_id)));
                }
            }

            Body::ServerUpdated(updated) => {
                let settings = updated.settings.map(Arc::new);
                let settings_changed = settings
                    .as_ref()
                    .is_some_and(|settings| **settings != *self.settings);
                // An event carries what changed and nothing else: the
                // settings are not set when only the owner changed, and
                // the owner is 0 when only the settings did. What is not
                // there stays as the mirror has it. A server whose
                // settings change still has its owner.
                let owner_changed = updated.owner_id != 0 && updated.owner_id != self.owner_id;
                if settings_changed || owner_changed {
                    if let Some(settings) = settings.filter(|_| settings_changed) {
                        self.settings = settings;
                    }
                    if owner_changed {
                        self.owner_id = updated.owner_id;
                    }
                    changes.push(Change::Server);
                }
            }

            // The chat events are passed on as they are; the session
            // applies them to the chats that are open. The unread markers
            // are part of the mirror, and a new message moves the one of
            // its channel.
            Body::MessageCreated(created) => {
                if let Some(message) = &created.message {
                    self.message_created(message, changes)?;
                }
                changes.push(Change::Event(Arc::new(Body::MessageCreated(created))));
            }
            // No state is kept for these: who subscribes to a track is not
            // part of the snapshot, frames the server refused are the
            // business of the share they belong to, and join codes are a
            // list a view fetches.
            body @ (Body::MessageUpdated(_)
            | Body::MessageDeleted(_)
            | Body::ReactionChanged(_)
            | Body::TypingStarted(_)
            | Body::SubscriberChanged(_)
            | Body::FramesRefused(_)
            | Body::JoinCodeChanged(_)) => changes.push(Change::Event(Arc::new(body))),

            // An event without the message it is about.
            Body::MemberJoined(_)
            | Body::MemberUpdated(_)
            | Body::VoiceStateUpdated(_)
            | Body::TrackPublished(_)
            | Body::TrackUpdated(_)
            | Body::ChannelCreated(_)
            | Body::RoleCreated(_) => {}
        }
        Ok(())
    }

    /// Puts a member's record in place, and the member's own record when
    /// it is the one.
    fn put_member(&mut self, member: Member, changes: &mut Vec<Change>) -> Result<(), TableFull> {
        let id = member.user_id;
        if let Some(row) = self.members.upsert(id, member)? {
            changes.push(Change::Member(Row::Upserted(id, Arc::clone(&row))));
            if id == self.user_id {
                self.me = row;
                changes.push(Change::Me);
            }
        } else if id == self.user_id
            && let Some(row) = self.members.get(id)
            && **row != *self.me
        {
            self.me = Arc::clone(row);
            changes.push(Change::Me);
        }
        Ok(())
    }

    /// A member left the server: the record goes, and with it what the
    /// member had in voice. A server sends those events too; the mirror
    /// does not depend on it.
    fn member_left(&mut self, user_id: u64, changes: &mut Vec<Change>) {
        self.member_count = self.member_count.saturating_sub(1);
        changes.push(Change::Server);
        if self.members.remove(user_id) {
            changes.push(Change::Member(Row::Removed(user_id)));
        }
        let sessions = self
            .voice_states
            .ids_where(|state| state.user_id == user_id);
        self.drop_voice_states(&sessions, changes);
        let tracks = self.tracks.ids_where(|track| track.user_id == user_id);
        self.drop_tracks(&tracks, changes);
    }

    fn permissions_updated(&mut self, update: &v2::PermissionsUpdated, changes: &mut Vec<Change>) {
        let server_permissions = Permissions::from_bits_truncate(update.server_permissions);
        let limits = perms::limits(update.limits.as_ref());
        let mut changed = server_permissions != self.server_permissions || limits != self.limits;
        self.server_permissions = server_permissions;
        self.limits = limits;
        for row in &update.channel_permissions {
            // Only for channels the mirror holds: the map cannot outgrow
            // the channels.
            if !self.channels.contains(row.channel_id) {
                continue;
            }
            let permissions = Permissions::from_bits_truncate(row.permissions);
            if self.channel_permissions.get(&row.channel_id) != Some(&permissions) {
                Arc::make_mut(&mut self.channel_permissions).insert(row.channel_id, permissions);
                changed = true;
            }
        }
        if changed {
            changes.push(Change::Permissions);
        }
    }

    fn put_channel(
        &mut self,
        channel: v2::Channel,
        changes: &mut Vec<Change>,
    ) -> Result<(), TableFull> {
        let id = channel.id;
        if let Some(row) = self.channels.upsert(id, channel)? {
            changes.push(Change::Channel(Row::Upserted(id, row)));
        }
        Ok(())
    }

    /// A channel is gone, or the member may no longer view it: everything
    /// the mirror holds about it goes with it. A member is never told what
    /// happens in a channel it cannot view, so nothing else would remove
    /// these rows.
    fn channel_deleted(&mut self, channel_id: u64, changes: &mut Vec<Change>) {
        if self.channels.remove(channel_id) {
            changes.push(Change::Channel(Row::Removed(channel_id)));
        }
        let sessions = self
            .voice_states
            .ids_where(|state| state.channel_id == channel_id);
        self.drop_voice_states(&sessions, changes);
        let tracks = self
            .tracks
            .ids_where(|track| track.channel_id == channel_id);
        self.drop_tracks(&tracks, changes);
        if self.read_states.remove(channel_id) {
            changes.push(Change::ReadState(Row::Removed(channel_id)));
        }
        if self.channel_permissions.contains_key(&channel_id) {
            Arc::make_mut(&mut self.channel_permissions).remove(&channel_id);
            changes.push(Change::Permissions);
        }
    }

    fn put_role(&mut self, role: v2::Role, changes: &mut Vec<Change>) -> Result<(), TableFull> {
        let id = role.id;
        if let Some(row) = self.roles.upsert(id, role)? {
            changes.push(Change::Role(Row::Upserted(id, row)));
        }
        Ok(())
    }

    /// Sessions left voice: their states go, and the tracks they
    /// published.
    pub(super) fn drop_voice_states(&mut self, sessions: &[u64], changes: &mut Vec<Change>) {
        for &session_id in sessions {
            if self.voice_states.remove(session_id) {
                changes.push(Change::VoiceState(Row::Removed(session_id)));
            }
            let tracks = self
                .tracks
                .ids_where(|track| track.session_id == session_id);
            self.drop_tracks(&tracks, changes);
        }
    }

    fn drop_tracks(&mut self, tracks: &[u32], changes: &mut Vec<Change>) {
        for &track_id in tracks {
            if self.tracks.remove(track_id) {
                changes.push(Change::Track(Row::Removed(track_id)));
            }
        }
    }

    /// A message was posted: the unread marker of its channel moves
    /// (section 5.6, "Unread markers").
    fn message_created(
        &mut self,
        message: &Message,
        changes: &mut Vec<Change>,
    ) -> Result<(), TableFull> {
        let channel_id = message.channel_id;
        // An id no server assigns moves no marker: one beyond every real
        // id would hold the marker there for good.
        if !self.channels.contains(channel_id) || MessageKey::of_id(message.id).is_none() {
            return Ok(());
        }
        let mut marker = self.read_states.get(channel_id).map_or_else(
            || ReadState {
                channel_id,
                ..ReadState::default()
            },
            |marker| ReadState::clone(marker),
        );
        let by_me = message.author_id == self.user_id;
        let mentions_me = Reader::of(self).mentioned(message.mentions.as_ref());
        if !unread::posted(&mut marker, message.id, by_me, mentions_me) {
            return Ok(());
        }
        if let Some(row) = self.read_states.upsert(channel_id, marker)? {
            changes.push(Change::ReadState(Row::Upserted(channel_id, row)));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use parties_identity::{Host, SigningKey};
    use parties_proto::v2::event::Body;
    use parties_proto::v2::{
        AuthOk, Channel, ChannelKind, ChannelPermissions, Event, Mentions, Presence, Ready, Role,
        ServerSettings, Track, VoiceState,
    };
    use parties_store::PartyAddress;

    use super::*;

    const ME: u64 = 7;
    const MY_SESSION: u64 = 70;

    fn member(user_id: u64, name: &str) -> Member {
        Member {
            user_id,
            display_name: name.to_owned(),
            presence: Presence::Online as i32,
            ..Member::default()
        }
    }

    fn channel(id: u64, kind: ChannelKind, name: &str) -> Channel {
        Channel {
            id,
            kind: kind as i32,
            name: name.to_owned(),
            ..Channel::default()
        }
    }

    fn state() -> SessionState {
        let ready = Ready {
            seq: 10,
            settings: Some(ServerSettings {
                revision: 1,
                name: "Night Shift".to_owned(),
                ..ServerSettings::default()
            }),
            owner_id: 1,
            everyone_role_id: 100,
            me: Some(member(ME, "Mila")),
            roles: vec![
                Role {
                    id: 100,
                    name: "@everyone".to_owned(),
                    ..Role::default()
                },
                Role {
                    id: 101,
                    name: "Regular".to_owned(),
                    position: 1,
                    ..Role::default()
                },
            ],
            channels: vec![
                channel(50, ChannelKind::Voice, "Lobby"),
                channel(51, ChannelKind::Text, "general"),
            ],
            channel_permissions: vec![ChannelPermissions {
                channel_id: 50,
                permissions: Permissions::CONNECT.bits(),
            }],
            voice_states: vec![VoiceState {
                session_id: 80,
                user_id: 8,
                channel_id: 50,
                ..VoiceState::default()
            }],
            tracks: vec![Track {
                id: 5,
                session_id: 80,
                user_id: 8,
                channel_id: 50,
                ..Track::default()
            }],
            members: vec![member(ME, "Mila"), member(8, "Jonas")],
            member_count: 2,
            ..Ready::default()
        };
        let accepted = AuthOk {
            user_id: ME,
            session_id: MY_SESSION,
            picture_wanted: false,
        };
        let address = PartyAddress::new(Host::parse("voice.example.org").unwrap(), 7800).unwrap();
        SessionState::new(
            SigningKey::from_seed(&[1; 32]).public_key(),
            address,
            None,
            ready,
            &accepted,
        )
    }

    /// Applies one event with the next sequence number and returns what
    /// it changed.
    fn apply(state: &mut SessionState, body: Body) -> Vec<Change> {
        let mut changes = Vec::new();
        let event = Event {
            seq: state.seq + 1,
            body: Some(body),
        };
        state.apply(event, &mut changes).expect("the event applies");
        changes
    }

    #[test]
    fn the_snapshot_fills_every_collection() {
        let state = state();
        assert_eq!(state.seq, 10);
        assert_eq!(state.server_name(), "Night Shift");
        assert_eq!(state.user_id, ME);
        assert_eq!(state.server_session_id, MY_SESSION);
        assert_eq!(state.me.display_name, "Mila");
        assert_eq!(state.roles.len(), 2);
        assert_eq!(state.channels.len(), 2);
        assert_eq!(state.members.len(), 2);
        assert_eq!(state.voice_states.len(), 1);
        assert_eq!(state.tracks.len(), 1);
        assert_eq!(state.channel_permissions[&50], Permissions::CONNECT);
        assert!(state.own_voice_state().is_none());
        assert_eq!(state.voice_states_in(50).count(), 1);
        assert_eq!(state.tracks_in(50).count(), 1);
        assert_eq!(state.channels_of(ChannelKind::Text).len(), 1);
    }

    #[test]
    fn a_sequence_number_must_increase() {
        let mut state = state();
        let mut changes = Vec::new();
        let stale = Event {
            seq: 10,
            body: None,
        };
        assert_eq!(
            state.apply(stale, &mut changes),
            Err(EventFault::OutOfOrder { last: 10, seq: 10 })
        );
        // A gap is fine: a session sees only the events it may see.
        let later = Event {
            seq: 400,
            body: None,
        };
        assert_eq!(state.apply(later, &mut changes), Ok(()));
        assert_eq!(state.seq, 400);
        assert!(changes.is_empty());
    }

    #[test]
    fn members_join_change_and_leave() {
        let mut state = state();

        let joined = apply(
            &mut state,
            Body::MemberJoined(v2::MemberJoined {
                member: Some(member(9, "Ada")),
            }),
        );
        assert!(matches!(
            joined.as_slice(),
            [Change::Server, Change::Member(Row::Upserted(9, _))]
        ));
        assert_eq!(state.member_count, 3);

        let mut renamed = member(9, "Ada");
        renamed.nickname = "Countess".to_owned();
        let updated = apply(
            &mut state,
            Body::MemberUpdated(v2::MemberUpdated {
                member: Some(renamed.clone()),
            }),
        );
        assert_eq!(
            updated,
            [Change::Member(Row::Upserted(9, Arc::new(renamed.clone())))]
        );
        assert_eq!(SessionState::member_name(&renamed), "Countess");

        // The same record again changes nothing.
        let again = apply(
            &mut state,
            Body::MemberUpdated(v2::MemberUpdated {
                member: Some(renamed),
            }),
        );
        assert!(again.is_empty());

        // Jonas leaves the server: his voice state and track go with him.
        let left = apply(&mut state, Body::MemberLeft(v2::MemberLeft { user_id: 8 }));
        assert_eq!(
            left,
            [
                Change::Server,
                Change::Member(Row::Removed(8)),
                Change::VoiceState(Row::Removed(80)),
                Change::Track(Row::Removed(5)),
            ]
        );
        assert_eq!(state.member_count, 2);
        assert!(state.voice_states.is_empty() && state.tracks.is_empty());
    }

    #[test]
    fn the_own_record_follows_member_updates() {
        let mut state = state();
        let mut me = member(ME, "Mila");
        me.role_ids = vec![101];
        let changes = apply(
            &mut state,
            Body::MemberUpdated(v2::MemberUpdated {
                member: Some(me.clone()),
            }),
        );
        assert!(matches!(
            changes.as_slice(),
            [Change::Member(Row::Upserted(ME, _)), Change::Me]
        ));
        assert_eq!(*state.me, me);
    }

    #[test]
    fn presence_changes_a_known_member_and_names_an_unknown_one() {
        let mut state = state();
        let away = apply(
            &mut state,
            Body::PresenceUpdated(v2::PresenceUpdated {
                user_id: 8,
                presence: Presence::Offline as i32,
                last_seen_at_ms: 1234,
            }),
        );
        assert!(matches!(
            away.as_slice(),
            [Change::Member(Row::Upserted(8, _))]
        ));
        let jonas = state.members.get(8).unwrap();
        assert_eq!(jonas.presence, Presence::Offline as i32);
        assert_eq!(jonas.last_seen_at_ms, 1234);

        let unknown = apply(
            &mut state,
            Body::PresenceUpdated(v2::PresenceUpdated {
                user_id: 4000,
                presence: Presence::Online as i32,
                last_seen_at_ms: 0,
            }),
        );
        assert_eq!(unknown, [Change::UnknownMember(4000)]);
        assert!(!state.members.contains(4000));
    }

    #[test]
    fn permissions_update_the_listed_channels_only() {
        let mut state = state();
        let update = v2::PermissionsUpdated {
            server_permissions: Permissions::KICK_MEMBERS.bits(),
            channel_permissions: vec![
                ChannelPermissions {
                    channel_id: 51,
                    permissions: Permissions::SEND_MESSAGES.bits(),
                },
                // A channel the mirror does not hold is not remembered.
                ChannelPermissions {
                    channel_id: 999,
                    permissions: u64::MAX,
                },
            ],
            limits: Some(v2::RoleLimits {
                max_video_height: 720,
                ..v2::RoleLimits::default()
            }),
        };
        let changes = apply(&mut state, Body::PermissionsUpdated(update.clone()));
        assert_eq!(changes, [Change::Permissions]);
        assert_eq!(state.server_permissions, Permissions::KICK_MEMBERS);
        assert_eq!(state.channel_permissions[&50], Permissions::CONNECT);
        assert_eq!(state.channel_permissions[&51], Permissions::SEND_MESSAGES);
        assert!(!state.channel_permissions.contains_key(&999));
        assert_eq!(state.limits.max_video_height, 720);

        assert!(apply(&mut state, Body::PermissionsUpdated(update)).is_empty());
    }

    #[test]
    fn voice_states_and_tracks_follow_their_events() {
        let mut state = state();
        let mine = VoiceState {
            session_id: MY_SESSION,
            user_id: ME,
            channel_id: 50,
            self_muted: true,
            ..VoiceState::default()
        };
        let joined = apply(
            &mut state,
            Body::VoiceStateUpdated(v2::VoiceStateUpdated {
                state: Some(mine.clone()),
            }),
        );
        assert_eq!(
            joined,
            [Change::VoiceState(Row::Upserted(
                MY_SESSION,
                Arc::new(mine.clone())
            ))]
        );
        assert_eq!(state.own_voice_state().map(|own| own.channel_id), Some(50));

        let track = Track {
            id: 6,
            session_id: MY_SESSION,
            user_id: ME,
            channel_id: 50,
            ..Track::default()
        };
        let published = apply(
            &mut state,
            Body::TrackPublished(v2::TrackPublished { track: Some(track) }),
        );
        assert!(matches!(
            published.as_slice(),
            [Change::Track(Row::Upserted(6, _))]
        ));
        let resized = Track {
            width: 1920,
            height: 1080,
            ..track
        };
        let updated = apply(
            &mut state,
            Body::TrackUpdated(v2::TrackUpdated {
                track: Some(resized),
            }),
        );
        assert!(matches!(
            updated.as_slice(),
            [Change::Track(Row::Upserted(6, _))]
        ));
        assert_eq!(state.tracks.get(6).unwrap().width, 1920);

        let unpublished = apply(
            &mut state,
            Body::TrackUnpublished(v2::TrackUnpublished { track_id: 5 }),
        );
        assert_eq!(unpublished, [Change::Track(Row::Removed(5))]);

        // Channel 0 says the session left voice; its track goes with it.
        let left = apply(
            &mut state,
            Body::VoiceStateUpdated(v2::VoiceStateUpdated {
                state: Some(VoiceState {
                    channel_id: 0,
                    ..mine
                }),
            }),
        );
        assert_eq!(
            left,
            [
                Change::VoiceState(Row::Removed(MY_SESSION)),
                Change::Track(Row::Removed(6)),
            ]
        );
        assert!(state.own_voice_state().is_none());
    }

    #[test]
    fn channels_are_created_updated_and_deleted_with_what_they_hold() {
        let mut state = state();
        let created = apply(
            &mut state,
            Body::ChannelCreated(v2::ChannelCreated {
                channel: Some(channel(52, ChannelKind::Voice, "Stage")),
            }),
        );
        assert!(matches!(
            created.as_slice(),
            [Change::Channel(Row::Upserted(52, _))]
        ));

        let updated = apply(
            &mut state,
            Body::ChannelUpdated(v2::ChannelUpdated {
                channels: vec![
                    channel(52, ChannelKind::Voice, "Main stage"),
                    channel(51, ChannelKind::Text, "general"),
                ],
            }),
        );
        // The second channel did not change.
        assert!(matches!(
            updated.as_slice(),
            [Change::Channel(Row::Upserted(52, _))]
        ));
        assert_eq!(state.channels.get(52).unwrap().name, "Main stage");

        let deleted = apply(
            &mut state,
            Body::ChannelDeleted(v2::ChannelDeleted { channel_id: 50 }),
        );
        assert_eq!(
            deleted,
            [
                Change::Channel(Row::Removed(50)),
                Change::VoiceState(Row::Removed(80)),
                Change::Track(Row::Removed(5)),
                Change::Permissions,
            ]
        );
        assert!(!state.channel_permissions.contains_key(&50));
    }

    #[test]
    fn roles_are_created_updated_and_deleted() {
        let mut state = state();
        let role = Role {
            id: 102,
            name: "Moderator".to_owned(),
            position: 2,
            ..Role::default()
        };
        let created = apply(
            &mut state,
            Body::RoleCreated(v2::RoleCreated {
                role: Some(role.clone()),
            }),
        );
        assert_eq!(
            created,
            [Change::Role(Row::Upserted(102, Arc::new(role.clone())))]
        );

        let updated = apply(
            &mut state,
            Body::RoleUpdated(v2::RoleUpdated {
                roles: vec![Role {
                    permissions: Permissions::KICK_MEMBERS.bits(),
                    ..role
                }],
            }),
        );
        assert!(matches!(
            updated.as_slice(),
            [Change::Role(Row::Upserted(102, _))]
        ));

        let deleted = apply(
            &mut state,
            Body::RoleDeleted(v2::RoleDeleted { role_id: 102 }),
        );
        assert_eq!(deleted, [Change::Role(Row::Removed(102))]);
        let twice = apply(
            &mut state,
            Body::RoleDeleted(v2::RoleDeleted { role_id: 102 }),
        );
        assert!(twice.is_empty());
    }

    #[test]
    fn the_server_settings_and_owner_follow_server_updated() {
        let mut state = state();
        let changes = apply(
            &mut state,
            Body::ServerUpdated(v2::ServerUpdated {
                settings: Some(ServerSettings {
                    revision: 2,
                    name: "Day Shift".to_owned(),
                    ..ServerSettings::default()
                }),
                owner_id: 1,
            }),
        );
        assert_eq!(changes, [Change::Server]);
        assert_eq!(state.server_name(), "Day Shift");

        // Only the owner changes: the settings stay.
        let handed_over = apply(
            &mut state,
            Body::ServerUpdated(v2::ServerUpdated {
                settings: None,
                owner_id: ME,
            }),
        );
        assert_eq!(handed_over, [Change::Server]);
        assert_eq!(state.owner_id, ME);
        assert_eq!(state.server_name(), "Day Shift");
    }

    /// The server sends the settings with an owner of 0 whenever they
    /// change: "no change of the owner", not "no owner". The owner who
    /// renamed their server is still its owner.
    #[test]
    fn new_settings_leave_the_owner_who_they_are() {
        let mut state = state();
        apply(
            &mut state,
            Body::ServerUpdated(v2::ServerUpdated {
                settings: None,
                owner_id: ME,
            }),
        );
        let renamed = apply(
            &mut state,
            Body::ServerUpdated(v2::ServerUpdated {
                settings: Some(ServerSettings {
                    revision: 3,
                    name: "Late Shift".to_owned(),
                    ..ServerSettings::default()
                }),
                owner_id: 0,
            }),
        );
        assert_eq!(renamed, [Change::Server]);
        assert_eq!(state.server_name(), "Late Shift");
        assert_eq!(state.owner_id, ME);

        // The same settings again, still without an owner: nothing changed.
        let again = apply(
            &mut state,
            Body::ServerUpdated(v2::ServerUpdated {
                settings: Some(ServerSettings {
                    revision: 3,
                    name: "Late Shift".to_owned(),
                    ..ServerSettings::default()
                }),
                owner_id: 0,
            }),
        );
        assert!(again.is_empty());
        assert_eq!(state.owner_id, ME);
    }

    #[test]
    fn a_new_message_moves_the_unread_marker() {
        let mut state = state();
        let message = Message {
            id: 900,
            channel_id: 51,
            author_id: 8,
            text: "hello".to_owned(),
            mentions: Some(Mentions {
                user_ids: vec![ME],
                ..Mentions::default()
            }),
            ..Message::default()
        };
        let changes = apply(
            &mut state,
            Body::MessageCreated(v2::MessageCreated {
                message: Some(message.clone()),
            }),
        );
        assert!(matches!(
            changes.as_slice(),
            [Change::ReadState(Row::Upserted(51, _)), Change::Event(_)]
        ));
        let marker = state.read_states.get(51).unwrap();
        assert_eq!((marker.last_message_id, marker.mention_count), (900, 1));
        assert!(state.is_unread(51));

        // A message in a channel the mirror does not hold is passed on and
        // leaves no marker.
        let elsewhere = apply(
            &mut state,
            Body::MessageCreated(v2::MessageCreated {
                message: Some(Message {
                    channel_id: 999,
                    ..message
                }),
            }),
        );
        assert!(matches!(elsewhere.as_slice(), [Change::Event(_)]));
        assert!(!state.read_states.contains(999));
    }

    #[test]
    fn events_without_state_are_passed_on() {
        let mut state = state();
        let body = Body::SubscriberChanged(v2::SubscriberChanged {
            track_id: 5,
            user_id: ME,
            session_id: MY_SESSION,
            subscribed: true,
        });
        let changes = apply(&mut state, body.clone());
        assert_eq!(changes, [Change::Event(Arc::new(body))]);
    }

    #[test]
    fn removed_is_remembered_until_the_connection_ends() {
        let mut state = state();
        let changes = apply(
            &mut state,
            Body::Removed(v2::Removed {
                kind: WireRemovalKind::Banned as i32,
                reason: "spam".to_owned(),
                ban_expires_at_ms: 99,
            }),
        );
        assert!(changes.is_empty());
        assert_eq!(
            state.removal,
            Some(Removal {
                kind: RemovalKind::Banned,
                reason: "spam".to_owned(),
                ban_expires_at_ms: 99,
            })
        );
    }

    #[test]
    fn an_event_without_its_message_changes_nothing() {
        let mut state = state();
        for body in [
            Body::MemberJoined(v2::MemberJoined { member: None }),
            Body::MemberUpdated(v2::MemberUpdated { member: None }),
            Body::VoiceStateUpdated(v2::VoiceStateUpdated { state: None }),
            Body::TrackPublished(v2::TrackPublished { track: None }),
            Body::TrackUpdated(v2::TrackUpdated { track: None }),
            Body::ChannelCreated(v2::ChannelCreated { channel: None }),
            Body::RoleCreated(v2::RoleCreated { role: None }),
            Body::TrackUnpublished(v2::TrackUnpublished { track_id: 404 }),
            Body::ChannelDeleted(v2::ChannelDeleted { channel_id: 404 }),
        ] {
            assert!(apply(&mut state, body).is_empty());
        }
        assert_eq!(state.members.len(), 2);
    }

    #[test]
    fn the_permissions_of_a_new_channel_are_computed_here() {
        let mut state = state();
        // `@everyone` may connect; the new channel denies it to them.
        let mut changes = Vec::new();
        state
            .put_role(
                Role {
                    id: 100,
                    name: "@everyone".to_owned(),
                    permissions: (Permissions::VIEW_CHANNEL | Permissions::CONNECT).bits(),
                    ..Role::default()
                },
                &mut changes,
            )
            .unwrap();
        let mut stage = channel(53, ChannelKind::Voice, "Stage");
        stage.overwrites = vec![v2::Overwrite {
            target: Some(v2::overwrite::Target::RoleId(100)),
            allow: 0,
            deny: Permissions::CONNECT.bits(),
        }];
        apply(
            &mut state,
            Body::ChannelCreated(v2::ChannelCreated {
                channel: Some(stage),
            }),
        );

        // The server sent a value for channel 50: it is used as it is.
        assert_eq!(state.permissions_in(50, 0), Some(Permissions::CONNECT));
        // It sent none for the new one: resolved from roles and overwrites.
        let computed = state.permissions_in(53, 0).unwrap();
        assert!(computed.contains(Permissions::VIEW_CHANNEL));
        assert!(!computed.contains(Permissions::CONNECT));
        assert_eq!(state.permissions_in(999, 0), None);

        // The owner has everything, everywhere.
        let owner = member(1, "Owner");
        assert_eq!(
            state.preview_permissions(&owner, Some(53), 0),
            Some(Permissions::ALL)
        );
        assert!(state.preview_limits(&owner, None).is_some());
    }
}
