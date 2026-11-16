//! The requests of the area "Voice": voice channels, tracks and
//! subscriptions (`docs/rust-rewrite/03-protocol-v2.md` sections 5.4 and
//! 6).
//!
//! A session is in at most one voice channel. Its tracks and subscriptions
//! belong to that channel and end when it leaves, whatever makes it leave:
//! its own request, a move to another channel, a lost permission, the end
//! of its connection.
//!
//! | Request | Refused with | When |
//! |---|---|---|
//! | `JoinVoice` | `NOT_FOUND` | The channel does not exist or is hidden |
//! | | `INVALID` | It is not a voice channel, or a codec is unknown |
//! | | `PERMISSION_DENIED` | `Connect` is missing |
//! | | `LIMIT_EXCEEDED` | The channel is full and the member lacks `BypassUserLimit` |
//! | `PublishTrack` | `FAILED_PRECONDITION` | The session is in no voice channel |
//! | | `PERMISSION_DENIED` | The permission of the kind is missing |
//! | | `LIMIT_EXCEEDED` | A role limit: video tracks, frame height; or the bound on tracks of one session |
//! | | `CONFLICT` | A second voice or auxiliary track, or a second audio for one screen |
//! | `Subscribe` | `NOT_FOUND` | The track is not in the session's channel |
//! | | `INVALID` | The track is not video, or is the session's own |
//!
//! A subscription carries the frames of its track and the audio linked to
//! it, or the audio alone (`Subscribe::audio_only`): a viewer whose window
//! does not show the stream goes on hearing it and is sent no frame. A
//! `Subscribe` for a track the session subscribes to already changes
//! that, and nothing else.

use std::collections::BTreeSet;

use parties_perm::Permissions;
use parties_proto::ids::{SessionId, TrackId};
use parties_proto::v2::{self, response::Payload};

use super::access::{Authorized, Reject};
use super::{Seat, Track, World};
use crate::bounds::{MAX_DECODE_CODECS, MAX_SUBSCRIPTIONS_PER_SESSION, MAX_TRACKS_PER_SESSION};
use crate::model::ChannelKind;
use crate::routing::TrackKind;

/// The codec of a video description: one the schema knows, or 0 while the
/// encoder does not exist yet.
fn video_codec(codec: i32) -> Result<i32, Reject> {
    v2::VideoCodec::try_from(codec)
        .map(|_| codec)
        .map_err(|_| Reject::invalid("codec: unknown"))
}

/// The size of a video description. The header of a video frame carries
/// width and height in 16 bits each.
fn video_size(width: u32, height: u32) -> Result<(), Reject> {
    if width > u32::from(u16::MAX) || height > u32::from(u16::MAX) {
        return Err(Reject::invalid("width, height: more than 65535"));
    }
    Ok(())
}

impl World {
    /// `JoinVoice`: joins a voice channel, leaving the one the session is
    /// in.
    pub(super) fn join_voice(
        &mut self,
        auth: &Authorized,
        request: &v2::JoinVoice,
    ) -> Result<Option<Payload>, Reject> {
        let id = auth.session();
        let channel = auth.channel().ok_or_else(Reject::not_found)?;
        let state = self
            .d
            .channels
            .get(&channel)
            .ok_or_else(Reject::not_found)?;
        if state.kind != ChannelKind::Voice {
            return Err(Reject::invalid("channel_id: not a voice channel"));
        }
        if request.decode_codecs.len() > MAX_DECODE_CODECS {
            return Err(Reject::invalid("decode_codecs: too many"));
        }
        let mut decode_codecs = Vec::with_capacity(request.decode_codecs.len());
        for codec in &request.decode_codecs {
            match v2::VideoCodec::try_from(*codec) {
                Ok(v2::VideoCodec::Unspecified) | Err(_) => {
                    return Err(Reject::invalid("decode_codecs: unknown codec"));
                }
                Ok(_) if decode_codecs.contains(codec) => {}
                Ok(_) => decode_codecs.push(*codec),
            }
        }

        let current = self.session_voice_channel(id);
        if current != Some(channel) {
            let taken = self.rooms.get(&channel).map_or(0, BTreeSet::len);
            let limit = usize::try_from(state.user_limit).unwrap_or(usize::MAX);
            if limit > 0 && taken >= limit && !auth.held().contains(Permissions::BYPASS_USER_LIMIT)
            {
                return Err(Reject::limit("the voice channel is full"));
            }
            // A move: the tracks and subscriptions of the old channel end,
            // and the others see one change of the voice state.
            self.vacate(id);
        }
        if let Some(session) = self.sessions.get_mut(&id) {
            session.seat = Some(Seat {
                channel,
                self_muted: request.self_muted,
                self_deafened: request.self_deafened,
                decode_codecs,
            });
        }
        self.rooms.entry(channel).or_default().insert(id);
        self.routing_dirty = true;
        self.emit_voice(id, current, Some(channel));
        Ok(None)
    }

    /// Takes a session out of its voice channel without announcing the
    /// voice state: its tracks and subscriptions end, its seat is freed.
    /// Returns the channel it was in.
    pub(super) fn vacate(&mut self, id: SessionId) -> Option<parties_perm::ChannelId> {
        let session = self.sessions.get(&id)?;
        let channel = session.seat.as_ref()?.channel;
        let published: Vec<TrackId> = session.tracks.iter().copied().collect();
        let subscribed: Vec<TrackId> = session.subscriptions.iter().copied().collect();
        for track in published {
            self.unpublish(track);
        }
        for track in subscribed {
            self.drop_subscription(id, track);
        }
        if let Some(session) = self.sessions.get_mut(&id) {
            session.seat = None;
        }
        if let Some(room) = self.rooms.get_mut(&channel) {
            room.remove(&id);
            if room.is_empty() {
                self.rooms.remove(&channel);
            }
        }
        self.routing_dirty = true;
        Some(channel)
    }

    /// Takes a session out of its voice channel and tells the sessions
    /// that see the channel. Does nothing for a session that is in none.
    pub(super) fn leave_voice(&mut self, id: SessionId) {
        if let Some(channel) = self.vacate(id) {
            self.emit_voice(id, Some(channel), None);
        }
    }

    /// Ends a track, and the screen audio that belongs to it.
    pub(super) fn unpublish(&mut self, id: TrackId) {
        let linked: Vec<TrackId> = self
            .tracks
            .values()
            .filter(|track| track.linked == Some(id))
            .map(|track| track.id)
            .collect();
        for track in linked {
            self.unpublish(track);
        }
        let Some(track) = self.tracks.remove(&id) else {
            return;
        };
        if let Some(session) = self.sessions.get_mut(&track.session) {
            session.tracks.remove(&id);
        }
        for subscriber in &track.subscribers {
            if let Some(session) = self.sessions.get_mut(subscriber) {
                session.subscriptions.remove(&id);
            }
        }
        self.routing_dirty = true;
        self.emit_track_unpublished(id, track.channel);
    }

    /// Ends a subscription and tells the publisher.
    fn drop_subscription(&mut self, subscriber: SessionId, track: TrackId) {
        let was_subscribed = self.tracks.get_mut(&track).is_some_and(|track| {
            track.audio_only.remove(&subscriber);
            track.subscribers.remove(&subscriber)
        });
        if let Some(session) = self.sessions.get_mut(&subscriber) {
            session.subscriptions.remove(&track);
        }
        if was_subscribed {
            self.routing_dirty = true;
            self.emit_subscriber(track, subscriber, false);
        }
    }

    /// `SetVoiceState`: the session's own mute and deafen.
    pub(super) fn set_voice_state(
        &mut self,
        auth: &Authorized,
        request: v2::SetVoiceState,
    ) -> Result<Option<Payload>, Reject> {
        let id = auth.session();
        let seat = self
            .sessions
            .get_mut(&id)
            .and_then(|session| session.seat.as_mut())
            .ok_or_else(|| Reject::precondition("the session is in no voice channel"))?;
        let before = (seat.self_muted, seat.self_deafened);
        if let Some(muted) = request.self_muted {
            seat.self_muted = muted;
        }
        if let Some(deafened) = request.self_deafened {
            seat.self_deafened = deafened;
        }
        let channel = seat.channel;
        if before != (seat.self_muted, seat.self_deafened) {
            self.routing_dirty = true;
            self.emit_voice(id, Some(channel), Some(channel));
        }
        Ok(None)
    }

    /// `PublishTrack`: every kind of track is published this way, the
    /// microphone included.
    pub(super) fn publish_track(
        &mut self,
        auth: &Authorized,
        request: v2::PublishTrack,
    ) -> Result<Option<Payload>, Reject> {
        let id = auth.session();
        let user = auth.user();
        let channel = auth
            .channel()
            .ok_or_else(|| Reject::precondition("the session is in no voice channel"))?;
        let kind =
            TrackKind::from_wire(request.kind).ok_or_else(|| Reject::invalid("kind: unknown"))?;
        let session = self
            .sessions
            .get(&id)
            .ok_or_else(|| Reject::precondition("the session is not connected"))?;
        let own: Vec<&Track> = session
            .tracks
            .iter()
            .filter_map(|track| self.tracks.get(track))
            .collect();
        if own.len() >= MAX_TRACKS_PER_SESSION {
            return Err(Reject::limit(
                "the session publishes as many tracks as it can",
            ));
        }

        let mut linked = None;
        let (mut codec, mut width, mut height) = (0, 0, 0);
        match kind {
            TrackKind::Voice | TrackKind::AuxAudio => {
                if own.iter().any(|track| track.kind == kind) {
                    return Err(Reject::conflict(
                        "the session already publishes a track of this kind",
                    ));
                }
            }
            TrackKind::ScreenAudio => {
                let screen = TrackId(request.linked_track_id);
                if !own
                    .iter()
                    .any(|track| track.id == screen && track.kind == TrackKind::Screen)
                {
                    return Err(Reject::invalid(
                        "linked_track_id: not a screen track of this session",
                    ));
                }
                if own.iter().any(|track| track.linked == Some(screen)) {
                    return Err(Reject::conflict("the screen track already has its audio"));
                }
                linked = Some(screen);
            }
            TrackKind::Screen | TrackKind::Camera => {
                codec = video_codec(request.codec)?;
                video_size(request.width, request.height)?;
                (width, height) = (request.width, request.height);
                // The limit counts the video tracks of the member, across
                // their sessions.
                let limits = self.limits_in_channel(user, channel);
                let published = self
                    .tracks
                    .values()
                    .filter(|track| track.user == user && track.kind.is_video())
                    .count();
                let allowed =
                    usize::try_from(limits.max_published_video_tracks).unwrap_or(usize::MAX);
                if published >= allowed {
                    return Err(Reject::limit("max_published_video_tracks"));
                }
                if height > limits.max_video_height {
                    return Err(Reject::limit("max_video_height"));
                }
            }
        }

        let tracks = &self.tracks;
        let track = self
            .track_ids
            .next(|candidate| tracks.contains_key(&candidate))
            .ok_or_else(|| Reject::limit("no track identifier is free"))?;
        self.tracks.insert(
            track,
            Track {
                id: track,
                kind,
                session: id,
                user,
                channel,
                linked,
                codec,
                width,
                height,
                subscribers: BTreeSet::new(),
                audio_only: BTreeSet::new(),
            },
        );
        if let Some(session) = self.sessions.get_mut(&id) {
            session.tracks.insert(track);
        }
        self.routing_dirty = true;
        self.emit_track_published(track);
        Ok(Some(Payload::PublishTrack(v2::PublishTrackResult {
            track: self.track_for(id, track),
        })))
    }

    /// The limits applied to a member in a channel.
    pub(super) fn limits_in_channel(
        &self,
        user: parties_perm::UserId,
        channel: parties_perm::ChannelId,
    ) -> parties_perm::RoleLimits {
        match (self.perm(user), self.d.channels.get(&channel)) {
            (Some(perm), Some(channel)) => perm.limits_in(channel),
            _ => parties_perm::RoleLimits::NONE,
        }
    }

    /// A track of the session that asks; anything else is not found.
    fn own_track(&self, auth: &Authorized, track: u32) -> Result<&Track, Reject> {
        self.tracks
            .get(&TrackId(track))
            .filter(|track| track.session == auth.session())
            .ok_or_else(Reject::not_found)
    }

    /// `UpdateTrack`: a new video description of a track the session
    /// publishes.
    pub(super) fn update_track(
        &mut self,
        auth: &Authorized,
        request: v2::UpdateTrack,
    ) -> Result<Option<Payload>, Reject> {
        let track = self.own_track(auth, request.track_id)?;
        if !track.kind.is_video() {
            return Err(Reject::invalid("track_id: not a video track"));
        }
        let codec = video_codec(request.codec)?;
        video_size(request.width, request.height)?;
        if request.height
            > self
                .limits_in_channel(track.user, track.channel)
                .max_video_height
        {
            return Err(Reject::limit("max_video_height"));
        }
        let id = track.id;
        if let Some(track) = self.tracks.get_mut(&id) {
            let before = (track.codec, track.width, track.height);
            (track.codec, track.width, track.height) = (codec, request.width, request.height);
            if before != (track.codec, track.width, track.height) {
                // The forwarders check frames against the announcement.
                self.routing_dirty = true;
                self.emit_track_updated(id);
            }
        }
        Ok(None)
    }

    /// `UnpublishTrack`: ends a track the session publishes.
    pub(super) fn unpublish_track(
        &mut self,
        auth: &Authorized,
        request: v2::UnpublishTrack,
    ) -> Result<Option<Payload>, Reject> {
        let id = self.own_track(auth, request.track_id)?.id;
        self.unpublish(id);
        Ok(None)
    }

    /// `Subscribe`: asks for the frames of a video track in the session's
    /// channel, and for the audio of the screen audio linked to it; with
    /// `audio_only`, for that audio alone. For a track the session
    /// subscribes to already it changes which of the two the subscription
    /// is: the publisher is not told, the session was and stays a
    /// subscriber.
    pub(super) fn subscribe(
        &mut self,
        auth: &Authorized,
        request: v2::Subscribe,
    ) -> Result<Option<Payload>, Reject> {
        let id = auth.session();
        let track = self
            .tracks
            .get(&TrackId(request.track_id))
            .filter(|track| Some(track.channel) == auth.channel())
            .ok_or_else(Reject::not_found)?;
        if !track.kind.is_video() {
            return Err(Reject::invalid(
                "track_id: only video tracks are subscribed to",
            ));
        }
        if track.session == id {
            return Err(Reject::invalid("track_id: the session's own track"));
        }
        let audio_only = request.audio_only;
        if track.subscribers.contains(&id) {
            if track.audio_only.contains(&id) != audio_only {
                let track = track.id;
                if let Some(track) = self.tracks.get_mut(&track) {
                    if audio_only {
                        track.audio_only.insert(id);
                    } else {
                        track.audio_only.remove(&id);
                    }
                }
                // The forwarders start or stop sending the frames; a
                // viewer that is sent them again begins at a keyframe.
                self.routing_dirty = true;
            }
            return Ok(None);
        }
        let held = self
            .sessions
            .get(&id)
            .map_or(0, |session| session.subscriptions.len());
        if held >= MAX_SUBSCRIPTIONS_PER_SESSION {
            return Err(Reject::limit(
                "the session is subscribed to as many tracks as it can",
            ));
        }
        let track = track.id;
        if let Some(track) = self.tracks.get_mut(&track) {
            track.subscribers.insert(id);
            if audio_only {
                track.audio_only.insert(id);
            }
        }
        if let Some(session) = self.sessions.get_mut(&id) {
            session.subscriptions.insert(track);
        }
        self.routing_dirty = true;
        self.emit_subscriber(track, id, true);
        Ok(None)
    }

    /// `Unsubscribe`: ends a subscription. One that does not exist is
    /// ended already.
    pub(super) fn unsubscribe(
        &mut self,
        auth: &Authorized,
        request: v2::Unsubscribe,
    ) -> Result<Option<Payload>, Reject> {
        self.drop_subscription(auth.session(), TrackId(request.track_id));
        Ok(None)
    }
}
