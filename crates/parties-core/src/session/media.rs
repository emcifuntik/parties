//! The voice of one session on the media plane
//! (`docs/architecture/03-protocol-v2.md` section 6).
//!
//! This is the session task's side of the audio path: plain state that the
//! task owns and drives. It holds no lock of its own and never waits.
//!
//! ```text
//! sending:   audio worker ─ queue ─▶ pump: gating ▶ header ▶ datagram backlog gate ▶ transport
//! receiving: transport ▶ received: decode ▶ route by track ▶ rate cap ▶ deafen, local mute ▶ queue ─▶ audio worker
//! ```
//!
//! # Sending
//!
//! The audio worker encodes; [`Media::pump`] takes its packets off the
//! queue when the worker says there are some. A packet leaves only while
//! the gating table says so ([`crate::voice::gating`]) and the datagram
//! backlog gate admits it ([`crate::voice::queue`]).
//!
//! The header is the worker's, with two fields written here
//! (`docs/architecture/03-protocol-v2.md` section 6.1):
//!
//! | Field | Value |
//! |---|---|
//! | `track` | The track the server gave the microphone in this room |
//! | `seq` | Starts at 0 with each track and grows by one for every packet that passed the gating. A packet the backlog gate refuses keeps its number: the receiver sees a gap, which is what loss is. A packet that never was to leave (muted, the key released) takes none, so a pause leaves no gap |
//! | `timestamp`, `flags`, `level` | As the capture chain of `parties-audio` wrote them: capture time in samples at 48 kHz, end of talkspurt, the level in -dBov |
//!
//! A packet comes off the worker's queue as a value of fixed size, and
//! its payload is copied once more, into the buffer the transport takes
//! ownership of (`Connection::send_audio`: the transport's interface asks
//! for an owned buffer, and allocates it). Nothing else is allocated per
//! packet in either direction; a unit test of this module holds both
//! paths to that with a counting allocator.
//!
//! # Receiving
//!
//! A datagram is decoded by `parties-proto`, which never panics. Its track
//! must be one the mirror lists in the user's room, published by a session
//! that is in that room: anything else is dropped and counted. So is a
//! track that delivers more than the protocol allows, what a locally muted
//! member sends, and everything while the user is deafened. A keyframe
//! request is handed on to the session's video ([`super::video`]).
//!
//! # The sound of streams
//!
//! The sound of a shared screen is a track like a voice
//! (`TrackKind::ScreenAudio`, linked to the screen's track) and takes the
//! same two paths:
//!
//! - **Received**, it is routed while the session watches the stream it
//!   belongs to, and only then: the server forwards it to nobody else, and
//!   a datagram of a stream that is not watched is dropped as of an
//!   unknown sender. It goes to the stream mix of the audio worker
//!   (`parties_audio::playback::MixKind::Stream`): stereo, no gain
//!   control, a jitter buffer of its own, in the reference of echo
//!   cancellation. Deafened, nothing of it is played; a stream the user
//!   muted is dropped here and never decoded.
//! - **Sent**, its packets come from the thread that encodes the share's
//!   sound ([`crate::video::sound`]) and pass the same datagram backlog
//!   gate ([`Media::send_stream_audio`]). The microphone's mute does not
//!   hold them.

use core::time::Duration;
use std::collections::BTreeMap;
use std::sync::Arc;

use parties_audio::playback::MixKind;
use parties_audio::ring::AudioPacket;
use parties_audio::worker::IncomingPacket;
use parties_proto::ids::TrackId;
use parties_proto::media::{AudioHeader, Datagram, KeyframeRequest};
use parties_proto::v2::{Track, TrackKind, VoiceState};
use parties_transport::Connection;
use tokio::time::Instant;

use crate::audio::service::{AudioService, Route};
use crate::diagnostics::TrackDiagnostics;
use crate::engine::SessionId;
use crate::limits::{
    DIAGNOSTICS_INTERVAL, MAX_ROUTED_TRACKS, SPEAKING_MAX_LEVEL_DBOV, VOICE_SEND_BACKLOG,
};
use crate::state::{SessionState, Table, VoiceDiagnostics};
use crate::voice::gating::{Conditions, Paths, paths};
use crate::voice::queue::DatagramGate;
use crate::voice::receive::{RateBucket, SequenceStats, SequenceTracker};
use crate::voice::speaking::Speaking;

/// Where the voice datagrams of a session go: its connection. It is a
/// trait so that the send path runs in a test without one.
pub(crate) trait DatagramSink {
    /// How many bytes the datagram send buffer has free.
    fn free_space(&self) -> usize;

    /// Hands one audio datagram over. `false` when it was not taken.
    fn send(&self, header: &AudioHeader, payload: &[u8]) -> bool;
}

impl DatagramSink for Connection {
    fn free_space(&self) -> usize {
        self.datagram_send_buffer_space()
    }

    fn send(&self, header: &AudioHeader, payload: &[u8]) -> bool {
        // The one copy of the payload on this path, into the buffer the
        // transport takes ownership of.
        self.send_audio(header, payload).is_ok()
    }
}

/// Where the request for the microphone's track stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Publishing {
    /// Not asked in this room.
    Idle,
    /// Asked; the answer is on its way.
    Pending,
    /// The server refused, or did not answer. The session listens; it
    /// asks again in the next room.
    Refused,
}

/// One track of the room, as the receive path needs it.
struct RouteEntry {
    /// The session that publishes the track.
    session_id: u64,
    /// The member it belongs to.
    user_id: u64,
    kind: MixKind,
    /// The user muted the member for themselves.
    muted: bool,
    bucket: RateBucket,
    sequence: SequenceTracker,
    /// What became of the track's datagrams, for a diagnostics view.
    counts: TrackCounts,
}

/// The datagrams of one track since it was first routed.
#[derive(Clone, Copy, Debug, Default)]
struct TrackCounts {
    /// Those that arrived within the rate cap.
    received: u64,
    /// Loss and order, from the sequence numbers.
    sequence: SequenceStats,
}

/// What the routes were built from. They are built again when any of it
/// changes.
struct RouteSource {
    channel: Option<u64>,
    own_session: u64,
    tracks: Table<u32, Track>,
    voice_states: Table<u64, VoiceState>,
    users: u64,
    /// The number of the set of watched streams
    /// (`SessionVideo::watched`).
    watched: u64,
}

/// The voice of one session. See the module documentation.
pub(crate) struct Media {
    session: SessionId,
    /// The size of the transport's datagram send buffer.
    send_buffer: usize,
    /// The origin of the clock the pure parts are given.
    origin: Instant,
    /// The datagram send path of the current connection.
    gate: DatagramGate,
    /// The sequence number of the next packet of the microphone's track.
    seq: u16,
    /// The track the server gave the microphone in this room.
    track: Option<u32>,
    /// Whether the mirror has listed that track: one that is listed and
    /// then is not was unpublished by the server.
    track_listed: bool,
    publishing: Publishing,
    /// The tracks of the room by id: at most [`MAX_ROUTED_TRACKS`].
    routes: BTreeMap<u32, RouteEntry>,
    source: Option<RouteSource>,
    /// The voice tracks of the room with their members, for the volumes.
    voice_tracks: Arc<BTreeMap<u32, u64>>,
    /// The tracks of the sound of the streams the session watches, with
    /// the members who share them, for the volumes.
    stream_tracks: Arc<BTreeMap<u32, u64>>,
    /// The tracks of the music the members of the room share, with the
    /// members who share them, for the volumes.
    music_tracks: Arc<BTreeMap<u32, u64>>,
    paths: Paths,
    /// Whether the session is signed in and listed in a voice room.
    in_room: bool,
    /// Whether the session has the microphone.
    owner: bool,
    /// What the audio service was told.
    routed: Option<Route>,
    speaking: Speaking,
    /// Speaking rows that changed and are not in the state yet.
    spoken: Vec<(u64, bool)>,
    stats: VoiceDiagnostics,
    sequence: SequenceStats,
    sampled_at: Instant,
}

/// The level byte says the frame is audible.
const fn audible(header: &AudioHeader) -> bool {
    header.level_dbov() <= SPEAKING_MAX_LEVEL_DBOV
}

impl Media {
    pub(crate) fn new(session: SessionId, send_buffer: usize) -> Self {
        let now = Instant::now();
        Self {
            session,
            send_buffer,
            origin: now,
            gate: DatagramGate::new(send_buffer),
            seq: 0,
            track: None,
            track_listed: false,
            publishing: Publishing::Idle,
            routes: BTreeMap::new(),
            source: None,
            voice_tracks: Arc::default(),
            stream_tracks: Arc::default(),
            music_tracks: Arc::default(),
            paths: Paths::default(),
            in_room: false,
            owner: false,
            routed: None,
            speaking: Speaking::default(),
            spoken: Vec::new(),
            stats: VoiceDiagnostics::default(),
            sequence: SequenceStats::default(),
            sampled_at: now,
        }
    }

    /// The monotonic clock of the speaking rows and the rate caps.
    fn now(&self) -> Duration {
        self.origin.elapsed()
    }

    /// The same clock in microseconds, for the datagram gate.
    fn now_us(&self) -> i64 {
        i64::try_from(self.origin.elapsed().as_micros()).unwrap_or(i64::MAX)
    }

    /// Whether the session is in a voice room on a live connection: its
    /// speaking rows and diagnostics are kept up to date.
    pub(crate) const fn in_room(&self) -> bool {
        self.in_room
    }

    /// Whether this session takes the encoded packets off the worker's
    /// queue: it has the microphone and a room to send them to.
    pub(crate) const fn drains(&self) -> bool {
        self.owner && self.in_room
    }

    // -----------------------------------------------------------------
    // Following the mirror
    // -----------------------------------------------------------------

    /// Brings the voice in line with the mirror, the microphone's owner
    /// and what the user set. Returns whether the microphone's track is
    /// to be asked for now; the caller then calls
    /// [`Media::publish_requested`].
    ///
    /// `watched` are the streams the session watches, by the track of
    /// their pictures, and `watched_generation` a number that changes
    /// whenever that set does: the sound of those streams is routed, and
    /// of no other.
    pub(crate) fn sync(
        &mut self,
        state: &SessionState,
        audio: &AudioService,
        owner: bool,
        connected: bool,
        watched_generation: u64,
        watched: impl Iterator<Item = u32>,
    ) -> bool {
        let own = if connected {
            state.own_voice_state()
        } else {
            None
        };
        let channel = own.map(|own| own.channel_id);
        self.in_room = channel.is_some();
        self.owner = owner;

        // The microphone's track belongs to the room it was published
        // in, on the connection it was published on. After a move to
        // another room it stays only when the server moved it along.
        let moved = self
            .source
            .as_ref()
            .is_some_and(|source| source.channel != channel);
        let moved_along = self.track.is_some_and(|track| {
            state.tracks.get(track).is_some_and(|listed| {
                Some(listed.channel_id) == channel && listed.session_id == state.server_session_id
            })
        });
        if channel.is_none() || (moved && !moved_along) {
            self.track = None;
            self.track_listed = false;
            self.publishing = Publishing::Idle;
        } else if let Some(track) = self.track {
            if state.tracks.contains(track) {
                self.track_listed = true;
            } else if self.track_listed {
                // The server ended it: ask for a new one.
                self.track = None;
                self.track_listed = false;
                self.publishing = Publishing::Idle;
            }
        }

        self.route(state, audio, channel, watched_generation, watched);

        self.paths = paths(Conditions {
            owner,
            connected,
            in_room: self.in_room,
            track: self.track.is_some(),
            muted: state.voice.muted,
            deafened: state.voice.deafened,
            server_muted: state.me.server_muted,
            server_deafened: state.me.server_deafened,
            // The input gate is the audio service's: it knows the key and
            // the worker knows the voice.
            gate_open: true,
        });

        if owner && self.in_room {
            let route = Route {
                session: self.session,
                track: self.track,
                send: self.paths.send,
                play: self.paths.play,
                tracks: Arc::clone(&self.voice_tracks),
                streams: Arc::clone(&self.stream_tracks),
                music: Arc::clone(&self.music_tracks),
            };
            if self.routed.as_ref() != Some(&route) {
                audio.set_route(route.clone());
                self.routed = Some(route);
            }
        } else if self.routed.take().is_some() {
            audio.clear_route(self.session);
        }

        self.in_room && self.track.is_none() && self.publishing == Publishing::Idle
    }

    /// Builds the routes of the room again when what they were built from
    /// changed: the room, the tracks, the voice states, the local mutes,
    /// the streams the session watches.
    fn route(
        &mut self,
        state: &SessionState,
        audio: &AudioService,
        channel: Option<u64>,
        watched_generation: u64,
        watched: impl Iterator<Item = u32>,
    ) {
        let users = audio.users_generation();
        let current = self.source.as_ref().is_some_and(|source| {
            source.channel == channel
                && source.own_session == state.server_session_id
                && source.users == users
                && source.watched == watched_generation
                && source.tracks.same(&state.tracks)
                && source.voice_states.same(&state.voice_states)
        });
        if current {
            return;
        }
        self.source = Some(RouteSource {
            channel,
            own_session: state.server_session_id,
            tracks: state.tracks.clone(),
            voice_states: state.voice_states.clone(),
            users,
            watched: watched_generation,
        });

        let mut routes = BTreeMap::new();
        let mut voice_tracks = BTreeMap::new();
        let mut stream_tracks = BTreeMap::new();
        let mut music_tracks = BTreeMap::new();
        if let Some(channel) = channel {
            let muted = audio.muted_users(self.session);
            let muted_streams = audio.muted_streams(self.session);
            let muted_music = audio.muted_music(self.session);
            // At most `MAX_WATCHED_STREAMS`.
            let watched: Vec<u32> = watched.collect();
            for (id, track) in state.tracks.iter() {
                if routes.len() >= MAX_ROUTED_TRACKS {
                    break;
                }
                // The user's own tracks are not played back to them.
                if track.channel_id != channel || track.session_id == state.server_session_id {
                    continue;
                }
                let kind = match TrackKind::try_from(track.kind) {
                    Ok(TrackKind::Voice) => MixKind::Voice,
                    Ok(TrackKind::AuxAudio) => MixKind::Aux,
                    // The sound of a stream the session watches. That of
                    // any other stream is nobody's here: the server does
                    // not forward it, and a datagram of it is dropped.
                    Ok(TrackKind::ScreenAudio) if watched.contains(&track.linked_track_id) => {
                        MixKind::Stream
                    }
                    // Video goes its own way (`session::video`).
                    _ => continue,
                };
                // Whoever publishes it must be in the room too.
                let in_room = state
                    .voice_states
                    .get(track.session_id)
                    .is_some_and(|voice| voice.channel_id == channel);
                if !in_room {
                    continue;
                }
                let (bucket, sequence, counts) = self
                    .routes
                    .remove(&id)
                    .map(|entry| (entry.bucket, entry.sequence, entry.counts))
                    .unwrap_or_default();
                match kind {
                    MixKind::Voice => {
                        voice_tracks.insert(id, track.user_id);
                    }
                    MixKind::Stream => {
                        stream_tracks.insert(id, track.user_id);
                    }
                    MixKind::Aux => {
                        music_tracks.insert(id, track.user_id);
                    }
                }
                routes.insert(
                    id,
                    RouteEntry {
                        session_id: track.session_id,
                        user_id: track.user_id,
                        kind,
                        // A stream is muted by itself, and so is music:
                        // muting what a member says leaves what they
                        // share.
                        muted: match kind {
                            MixKind::Stream => muted_streams.contains(&track.user_id),
                            MixKind::Aux => muted_music.contains(&track.user_id),
                            MixKind::Voice => muted.contains(&track.user_id),
                        },
                        bucket,
                        sequence,
                        counts,
                    },
                );
            }
        }
        self.routes = routes;
        if *self.voice_tracks != voice_tracks {
            self.voice_tracks = Arc::new(voice_tracks);
        }
        if *self.stream_tracks != stream_tracks {
            self.stream_tracks = Arc::new(stream_tracks);
        }
        if *self.music_tracks != music_tracks {
            self.music_tracks = Arc::new(music_tracks);
        }

        // Whoever left the room is not speaking in it.
        let own_session = state.server_session_id;
        let spoken = &mut self.spoken;
        self.speaking.retain(
            |session_id| {
                channel.is_some()
                    && (session_id == own_session
                        || state
                            .voice_states
                            .get(session_id)
                            .is_some_and(|voice| Some(voice.channel_id) == channel))
            },
            |session_id, speaking| spoken.push((session_id, speaking)),
        );
    }

    /// The request for the microphone's track was sent.
    pub(crate) const fn publish_requested(&mut self) {
        self.publishing = Publishing::Pending;
    }

    /// The server answered the request for the microphone's track.
    pub(crate) fn published(&mut self, track: Option<u32>) {
        if self.publishing != Publishing::Pending {
            // The room changed while the request was under way.
            return;
        }
        match track {
            Some(track) => {
                self.publishing = Publishing::Idle;
                self.track = Some(track);
                self.track_listed = false;
                self.seq = 0;
            }
            None => self.publishing = Publishing::Refused,
        }
    }

    /// The connection is gone: nothing of it is of use for the next one.
    pub(crate) fn disconnected(&mut self, audio: &AudioService) {
        // The counters of the diagnostics run over every connection.
        self.stats.gate_dropped = self.stats.gate_dropped.saturating_add(self.gate.refused());
        self.stats.evicted = self.stats.evicted.saturating_add(self.gate.evicted());
        self.gate = DatagramGate::new(self.send_buffer);
        self.seq = 0;
        self.track = None;
        self.track_listed = false;
        self.publishing = Publishing::Idle;
        self.routes.clear();
        self.source = None;
        self.voice_tracks = Arc::default();
        self.stream_tracks = Arc::default();
        self.music_tracks = Arc::default();
        self.paths = Paths::default();
        self.in_room = false;
        if self.routed.take().is_some() {
            audio.clear_route(self.session);
        }
        let spoken = &mut self.spoken;
        self.speaking
            .clear(|session_id, speaking| spoken.push((session_id, speaking)));
    }

    // -----------------------------------------------------------------
    // Receiving
    // -----------------------------------------------------------------

    /// Takes a datagram of the server, as its bytes. Nothing in it is
    /// trusted. A keyframe request is not the voice's: it is handed back
    /// for the session's video.
    pub(crate) fn received(
        &mut self,
        datagram: &[u8],
        audio: &AudioService,
    ) -> Option<KeyframeRequest> {
        let audio_datagram = match Datagram::decode(datagram) {
            Ok(Datagram::Audio(audio_datagram)) => audio_datagram,
            Ok(Datagram::KeyframeRequest(request)) => return Some(request),
            // A type this version does not know is ignored (section 6.1).
            Ok(Datagram::Unknown(_)) => {
                self.stats.ignored = self.stats.ignored.saturating_add(1);
                return None;
            }
            // Cut short, or longer than the protocol allows.
            Err(_) => {
                self.stats.malformed = self.stats.malformed.saturating_add(1);
                return None;
            }
        };
        let header = audio_datagram.header;
        let now = self.now();
        let Some(entry) = self.routes.get_mut(&header.track.0) else {
            self.stats.unknown_sender = self.stats.unknown_sender.saturating_add(1);
            return None;
        };
        if !entry.bucket.take(now) {
            self.stats.rate_limited = self.stats.rate_limited.saturating_add(1);
            return None;
        }
        self.stats.received = self.stats.received.saturating_add(1);
        let arrival = entry.sequence.observe(header.seq);
        self.sequence.count(arrival);
        entry.counts.received = entry.counts.received.saturating_add(1);
        entry.counts.sequence.count(arrival);
        if entry.kind == MixKind::Voice && audible(&header) {
            self.speaking.heard(entry.session_id, now);
        }
        if !self.paths.play {
            self.stats.unplayed = self.stats.unplayed.saturating_add(1);
            return None;
        }
        if entry.muted {
            self.stats.muted = self.stats.muted.saturating_add(1);
            return None;
        }
        // A payload within the protocol's limit fits the packet of the
        // queue; one that does not was refused by the decoder above.
        let queued = AudioPacket::new(header, audio_datagram.payload).is_some_and(|packet| {
            audio.push_incoming(IncomingPacket {
                kind: entry.kind,
                packet,
            })
        });
        if queued {
            self.stats.played = self.stats.played.saturating_add(1);
        } else {
            self.stats.overflowed = self.stats.overflowed.saturating_add(1);
        }
        None
    }

    // -----------------------------------------------------------------
    // Sending
    // -----------------------------------------------------------------

    /// Takes the encoded packets off the worker's queue and sends what
    /// may be sent. `own_session` is the session's id on the server, for
    /// the user's own speaking row.
    pub(crate) fn pump(
        &mut self,
        connection: &impl DatagramSink,
        audio: &AudioService,
        own_session: u64,
    ) {
        let now = self.now();
        let now_us = self.now_us();
        let sending = self.paths.send && audio.may_send();
        let track = self.track.unwrap_or_default();
        audio.with_outgoing(|queue| {
            // Fallen behind: what is old is not worth sending late.
            let waiting = queue.len();
            for _ in VOICE_SEND_BACKLOG..waiting {
                if queue.pop().is_some() {
                    self.stats.stale = self.stats.stale.saturating_add(1);
                }
            }
            while let Some(packet) = queue.pop() {
                if !sending {
                    // Encoded just before a gate closed.
                    self.stats.withheld = self.stats.withheld.saturating_add(1);
                    continue;
                }
                let header = AudioHeader {
                    track: TrackId(track),
                    seq: self.seq,
                    ..packet.header
                };
                self.seq = self.seq.wrapping_add(1);
                if audible(&header) {
                    self.speaking.heard(own_session, now);
                }
                if !self.gate.admit(connection.free_space(), now_us) {
                    continue;
                }
                let payload = packet.payload();
                if connection.send(&header, payload) {
                    self.gate.sent(header.encoded_len() + payload.len(), now_us);
                    self.stats.sent = self.stats.sent.saturating_add(1);
                } else {
                    self.gate.failed();
                    self.stats.send_failed = self.stats.send_failed.saturating_add(1);
                }
            }
        });
    }

    /// Sends one packet of the sound of a share: its header is whole as
    /// its encoder wrote it (`video::sound`), with the track of the sound
    /// and a sequence number that counts every frame encoded. It passes
    /// the datagram backlog gate the voice passes; the microphone's mute
    /// and the input gate are not asked. Returns whether the transport
    /// took it: one that it did not take leaves a gap in the numbers,
    /// which is what loss is.
    pub(crate) fn send_stream_audio(
        &mut self,
        connection: &impl DatagramSink,
        packet: &AudioPacket,
    ) -> bool {
        let now_us = self.now_us();
        if !self.gate.admit(connection.free_space(), now_us) {
            return false;
        }
        let payload = packet.payload();
        if connection.send(&packet.header, payload) {
            self.gate
                .sent(packet.header.encoded_len() + payload.len(), now_us);
            true
        } else {
            self.gate.failed();
            false
        }
    }

    // -----------------------------------------------------------------
    // Reporting
    // -----------------------------------------------------------------

    /// Brings the speaking rows up to date.
    pub(crate) fn tick(&mut self) {
        let now = self.now();
        let spoken = &mut self.spoken;
        self.speaking.tick(now, |session_id, speaking| {
            spoken.push((session_id, speaking))
        });
    }

    /// Whether the speaking rows still have something to wait for.
    pub(crate) fn speaking_pending(&self) -> bool {
        !self.speaking.is_empty()
    }

    /// The speaking rows that changed since the last call.
    pub(crate) fn take_spoken(&mut self) -> impl Iterator<Item = (u64, bool)> + '_ {
        self.spoken.drain(..)
    }

    /// Voice datagrams believed to wait in the transport's send queue.
    pub(crate) fn datagrams_queued(&self) -> u32 {
        u32::try_from(self.gate.queued()).unwrap_or(u32::MAX)
    }

    /// What became of the audio datagrams of each track of the room, by
    /// track id: for a diagnostics view, which asks only while it is on
    /// show.
    pub(crate) fn track_diagnostics(&self) -> Vec<TrackDiagnostics> {
        self.routes
            .iter()
            .map(|(&track_id, entry)| TrackDiagnostics {
                track_id,
                user_id: entry.user_id,
                stream: entry.kind == MixKind::Stream,
                received: entry.counts.received,
                lost: entry.counts.sequence.lost,
                late: entry.counts.sequence.late,
            })
            .collect()
    }

    /// The diagnostics, when they are due: at most every
    /// [`DIAGNOSTICS_INTERVAL`], or at once with `force`.
    pub(crate) fn diagnostics(
        &mut self,
        connection: Option<&Connection>,
        audio: &AudioService,
        force: bool,
    ) -> Option<VoiceDiagnostics> {
        let now = Instant::now();
        if !force && now.saturating_duration_since(self.sampled_at) < DIAGNOSTICS_INTERVAL {
            return None;
        }
        self.sampled_at = now;
        Some(VoiceDiagnostics {
            rtt: connection.map(Connection::rtt),
            track: self.track,
            gate_dropped: self.stats.gate_dropped.saturating_add(self.gate.refused()),
            evicted: self.stats.evicted.saturating_add(self.gate.evicted()),
            queued: u32::try_from(self.gate.queued()).unwrap_or(u32::MAX),
            lost: self.sequence.lost,
            late: self.sequence.late,
            unsent: if self.owner { audio.unsent() } else { 0 },
            ..self.stats
        })
    }
}

#[cfg(test)]
mod tests {
    use core::cell::{Cell, RefCell};

    use parties_audio::ring::{QueueConsumer, QueueProducer};
    use parties_identity::{Host, SigningKey};
    use parties_proto::bytes::BufMut;
    use parties_proto::media::AudioFlags;
    use parties_proto::v2::{self, AuthOk, Channel, ChannelKind, Event, Member, Ready, event};
    use parties_store::PartyAddress;
    use parties_store::settings::VoiceSettings;

    use super::*;
    use crate::audio::{AudioHost, InputMode};
    use crate::voice::queue::DATAGRAM_QUEUE_OVERHEAD;

    const SESSION: SessionId = SessionId(1);
    const ME: u64 = 7;
    const MY_SESSION: u64 = 70;
    const MY_TRACK: u32 = 7;
    const LOBBY: u64 = 50;
    const STAGE: u64 = 52;
    /// Alice is in the lobby with the user.
    const ALICE: u64 = 8;
    const ALICE_SESSION: u64 = 80;
    const ALICE_TRACK: u32 = 5;
    /// Carol is on the stage.
    const CAROL_TRACK: u32 = 6;
    const SEND_BUFFER: usize = 32 * 1024;

    fn voice(session_id: u64, user_id: u64, channel_id: u64) -> VoiceState {
        VoiceState {
            session_id,
            user_id,
            channel_id,
            ..VoiceState::default()
        }
    }

    fn track(id: u32, session_id: u64, user_id: u64, channel_id: u64) -> Track {
        Track {
            id,
            kind: TrackKind::Voice as i32,
            session_id,
            user_id,
            channel_id,
            ..Track::default()
        }
    }

    /// The mirror of a server on which the user is in the lobby with
    /// Alice, and Carol is on the stage.
    fn state() -> SessionState {
        let room = |id: u64| Channel {
            id,
            kind: ChannelKind::Voice as i32,
            ..Channel::default()
        };
        let ready = Ready {
            seq: 10,
            me: Some(Member {
                user_id: ME,
                ..Member::default()
            }),
            channels: vec![room(LOBBY), room(STAGE)],
            voice_states: vec![
                voice(MY_SESSION, ME, LOBBY),
                voice(ALICE_SESSION, ALICE, LOBBY),
                voice(90, 9, STAGE),
            ],
            tracks: vec![
                track(ALICE_TRACK, ALICE_SESSION, ALICE, LOBBY),
                track(CAROL_TRACK, 90, 9, STAGE),
                track(MY_TRACK, MY_SESSION, ME, LOBBY),
            ],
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

    /// A connection that takes everything and drains at once.
    #[derive(Default)]
    struct Sink {
        taken: RefCell<Vec<(AudioHeader, Vec<u8>)>>,
        count: Cell<u64>,
        refuses: Cell<bool>,
        /// Count only: for the test that allows no allocation.
        counting: bool,
    }

    impl DatagramSink for Sink {
        fn free_space(&self) -> usize {
            // An empty queue, as the transport reports it.
            SEND_BUFFER - DATAGRAM_QUEUE_OVERHEAD
        }

        fn send(&self, header: &AudioHeader, payload: &[u8]) -> bool {
            if self.refuses.get() {
                return false;
            }
            self.count.set(self.count.get() + 1);
            if !self.counting {
                self.taken.borrow_mut().push((*header, payload.to_vec()));
            }
            true
        }
    }

    /// A session's voice, in the lobby with the microphone and a track,
    /// and the audio worker's ends of the two queues.
    struct Fixture {
        media: Media,
        audio: AudioService,
        state: SessionState,
        received: QueueConsumer<IncomingPacket>,
        encoded: QueueProducer<AudioPacket>,
    }

    impl Fixture {
        fn new() -> Self {
            let audio = AudioService::new(&VoiceSettings::default(), Box::new(AudioHost::silent));
            let (received, encoded) = audio.test_queues();
            let mut media = Media::new(SESSION, SEND_BUFFER);
            let state = state();
            // In a room without a track: the track is to be asked for.
            assert!(media.sync(&state, &audio, true, true, 0, core::iter::empty()));
            media.publish_requested();
            assert!(
                !media.sync(&state, &audio, true, true, 0, core::iter::empty()),
                "asked once"
            );
            media.published(Some(MY_TRACK));
            let mut fixture = Self {
                media,
                audio,
                state,
                received,
                encoded,
            };
            assert!(!fixture.sync());
            assert!(fixture.media.drains() && fixture.media.in_room());
            fixture
        }

        fn sync(&mut self) -> bool {
            self.media
                .sync(&self.state, &self.audio, true, true, 0, core::iter::empty())
        }

        fn stats(&mut self) -> VoiceDiagnostics {
            self.media
                .diagnostics(None, &self.audio, true)
                .expect("forced")
        }

        /// Applies an event of the server to the mirror and brings the
        /// voice in line.
        fn event(&mut self, body: event::Body) {
            let event = Event {
                seq: self.state.seq + 1,
                body: Some(body),
            };
            self.state
                .apply(event, &mut Vec::new())
                .expect("the event applies");
            self.sync();
        }

        fn spoken(&mut self) -> Vec<(u64, bool)> {
            self.media.tick();
            self.media.take_spoken().collect()
        }
    }

    /// A packet as the audio worker queues it: its own track and its own
    /// numbering, which are not the wire's.
    fn encoded(n: u32) -> AudioPacket {
        let header = AudioHeader {
            track: TrackId(0),
            seq: 500 + n as u16,
            timestamp: n * 960,
            flags: AudioFlags::EMPTY,
            level: 20,
        };
        AudioPacket::new(header, &[n as u8; 40]).expect("a short payload")
    }

    /// An audio datagram as a server sends it.
    fn datagram(track: u32, seq: u16, level: u8, payload_len: usize) -> Vec<u8> {
        let header = AudioHeader {
            track: TrackId(track),
            seq,
            timestamp: u32::from(seq) * 960,
            flags: AudioFlags::EMPTY,
            level,
        };
        let mut bytes = Vec::new();
        header.encode(&mut bytes);
        bytes.put_bytes(0x5A, payload_len);
        bytes
    }

    #[test]
    fn the_send_path_writes_the_track_and_the_sequence() {
        let mut fixture = Fixture::new();
        let sink = Sink::default();
        for n in 0..3 {
            fixture.encoded.push(encoded(n)).expect("room");
        }
        fixture.media.pump(&sink, &fixture.audio, MY_SESSION);
        {
            let taken = sink.taken.borrow();
            assert_eq!(taken.len(), 3);
            for (n, (header, payload)) in taken.iter().enumerate() {
                // The server's track and a sequence from 0; the capture
                // time, the flags and the level as the worker wrote them.
                assert_eq!(header.track, TrackId(MY_TRACK));
                assert_eq!(usize::from(header.seq), n);
                assert_eq!(header.timestamp, n as u32 * 960);
                assert_eq!((header.flags, header.level), (AudioFlags::EMPTY, 20));
                assert_eq!(payload, &[n as u8; 40]);
            }
        }
        assert_eq!(fixture.stats().sent, 3);
        // The user's own row: speaking, because audible packets left.
        assert_eq!(fixture.spoken(), [(MY_SESSION, true)]);

        // A datagram the transport does not take keeps its number: for the
        // receiver it is lost, and a gap says so.
        sink.refuses.set(true);
        fixture.encoded.push(encoded(3)).expect("room");
        fixture.media.pump(&sink, &fixture.audio, MY_SESSION);
        sink.refuses.set(false);
        fixture.encoded.push(encoded(4)).expect("room");
        fixture.media.pump(&sink, &fixture.audio, MY_SESSION);
        assert_eq!(
            sink.taken.borrow().last().map(|(header, _)| header.seq),
            Some(4)
        );
        let stats = fixture.stats();
        assert_eq!((stats.sent, stats.send_failed), (4, 1));

        // A new track starts over at 0: the server ended the old one.
        fixture.event(event::Body::TrackUnpublished(v2::TrackUnpublished {
            track_id: MY_TRACK,
        }));
        assert_eq!(fixture.stats().track, None);
        assert!(fixture.sync(), "the track is asked for again");
        fixture.media.publish_requested();
        fixture.media.published(Some(31));
        fixture.sync();
        fixture.encoded.push(encoded(5)).expect("room");
        fixture.media.pump(&sink, &fixture.audio, MY_SESSION);
        let taken = sink.taken.borrow();
        let (header, _) = taken.last().expect("a datagram");
        assert_eq!((header.track, header.seq), (TrackId(31), 0));
    }

    #[test]
    fn a_session_that_fell_behind_drops_the_oldest_packets() {
        let mut fixture = Fixture::new();
        let sink = Sink::default();
        // Twelve packets wait: 240 ms. Five are worth sending.
        for n in 0..12 {
            fixture.encoded.push(encoded(n)).expect("room");
        }
        fixture.media.pump(&sink, &fixture.audio, MY_SESSION);
        let stats = fixture.stats();
        assert_eq!((stats.stale, stats.sent), (7, VOICE_SEND_BACKLOG as u64));
        let taken = sink.taken.borrow();
        // The newest five, in order, numbered without a gap: what was
        // never to be sent takes no number.
        let times: Vec<u32> = taken.iter().map(|(header, _)| header.timestamp).collect();
        assert_eq!(times, [7 * 960, 8 * 960, 9 * 960, 10 * 960, 11 * 960]);
        let numbers: Vec<u16> = taken.iter().map(|(header, _)| header.seq).collect();
        assert_eq!(numbers, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn nothing_leaves_while_a_gate_is_closed() {
        let mut fixture = Fixture::new();
        let sink = Sink::default();
        let mut withheld = 0;
        let mut closed = |fixture: &mut Fixture, why: &str| {
            fixture.sync();
            fixture.encoded.push(encoded(0)).expect("room");
            fixture.encoded.push(encoded(1)).expect("room");
            fixture.media.pump(&sink, &fixture.audio, MY_SESSION);
            withheld += 2;
            assert_eq!(sink.count.get(), 0, "{why}");
            assert_eq!(fixture.stats().withheld, withheld, "{why}");
        };

        fixture.state.voice.muted = true;
        closed(&mut fixture, "muted");
        fixture.state.voice.muted = false;

        fixture.state.voice.deafened = true;
        closed(&mut fixture, "deafened");
        fixture.state.voice.deafened = false;

        Arc::make_mut(&mut fixture.state.me).server_muted = true;
        closed(&mut fixture, "server-muted");
        Arc::make_mut(&mut fixture.state.me).server_muted = false;

        // Push-to-talk with the key up.
        fixture.audio.set_settings(crate::audio::AudioSettings {
            input_mode: InputMode::PushToTalk,
            ..crate::audio::AudioSettings::default()
        });
        closed(&mut fixture, "the key is up");
        fixture.audio.set_talking(true);

        // Every gate is open again: the next packet leaves, with the
        // first number. Nothing that was withheld used one.
        fixture.sync();
        fixture.encoded.push(encoded(2)).expect("room");
        fixture.media.pump(&sink, &fixture.audio, MY_SESSION);
        assert_eq!(sink.taken.borrow()[0].0.seq, 0);
        assert_eq!(sink.count.get(), 1);

        // The microphone goes to another session: this one does not take
        // packets off the queue any more, and may not send.
        assert!(fixture.audio.may_send());
        fixture.media.sync(
            &fixture.state,
            &fixture.audio,
            false,
            true,
            0,
            core::iter::empty(),
        );
        assert!(!fixture.media.drains());
        assert!(!fixture.audio.may_send());

        // Not connected: not in a room.
        fixture.media.disconnected(&fixture.audio);
        assert!(!fixture.media.in_room());
        assert_eq!(fixture.stats().track, None);
    }

    #[test]
    fn the_receive_path_plays_the_room_and_counts_the_rest() {
        let mut fixture = Fixture::new();
        // Alice, in the room: handed to the mixer as it came.
        let _ = fixture
            .media
            .received(&datagram(ALICE_TRACK, 0, 20, 3), &fixture.audio);
        let played = fixture.received.pop().expect("a packet for the mixer");
        assert_eq!(played.kind, MixKind::Voice);
        assert_eq!(played.packet.header.track, TrackId(ALICE_TRACK));
        assert_eq!(played.packet.payload(), [0x5A; 3]);
        assert_eq!(fixture.spoken(), [(ALICE_SESSION, true)]);

        // Carol is in another room, track 999 is nobody's, and the user's
        // own track is not played back.
        for other in [CAROL_TRACK, 999, MY_TRACK] {
            let _ = fixture
                .media
                .received(&datagram(other, 0, 20, 3), &fixture.audio);
        }
        // A keyframe request is handed back for the session's video; it is
        // nothing of the voice's.
        let request = fixture.media.received(&[0x02, 0x05, 0x01], &fixture.audio);
        assert_eq!(
            request,
            Some(KeyframeRequest {
                track: TrackId(5),
                reason: parties_proto::media::KeyframeReason::LOSS,
            })
        );
        // What is not audio, and what is not a datagram of the protocol.
        let _ = fixture.media.received(&[0x7F, 1, 2], &fixture.audio);
        let _ = fixture.media.received(&[], &fixture.audio);
        let _ = fixture.media.received(&[0x01, 0x05, 0x00], &fixture.audio);
        let _ = fixture
            .media
            .received(&datagram(ALICE_TRACK, 1, 20, 1_001), &fixture.audio);
        assert!(fixture.received.pop().is_none());
        let stats = fixture.stats();
        assert_eq!(
            (
                stats.received,
                stats.played,
                stats.unknown_sender,
                stats.ignored,
                stats.malformed
            ),
            (1, 1, 3, 1, 3)
        );

        // Loss and order, from the sequence numbers.
        for seq in [1, 4, 3] {
            let _ = fixture
                .media
                .received(&datagram(ALICE_TRACK, seq, 20, 3), &fixture.audio);
        }
        let stats = fixture.stats();
        assert_eq!((stats.lost, stats.late, stats.played), (1, 1, 4));
        while fixture.received.pop().is_some() {}

        // Deafened: counted, not played.
        fixture.state.voice.deafened = true;
        fixture.sync();
        let _ = fixture
            .media
            .received(&datagram(ALICE_TRACK, 5, 20, 3), &fixture.audio);
        assert!(fixture.received.pop().is_none());
        assert_eq!(fixture.stats().unplayed, 1);
        fixture.state.voice.deafened = false;

        // Muted by the user for themselves: the same, on its own counter.
        fixture
            .audio
            .set_user(SESSION, ALICE, |user| user.muted = true)
            .expect("room for a member");
        fixture.sync();
        let _ = fixture
            .media
            .received(&datagram(ALICE_TRACK, 6, 20, 3), &fixture.audio);
        assert!(fixture.received.pop().is_none());
        assert_eq!(fixture.stats().muted, 1);
        fixture
            .audio
            .set_user(SESSION, ALICE, |user| user.muted = false)
            .expect("the default");
        fixture.sync();

        // Alice goes to the stage: she is not heard here any more, and
        // her speaking row goes off with her.
        fixture.event(event::Body::VoiceStateUpdated(v2::VoiceStateUpdated {
            state: Some(voice(ALICE_SESSION, ALICE, STAGE)),
        }));
        assert_eq!(fixture.spoken(), [(ALICE_SESSION, false)]);
        let _ = fixture
            .media
            .received(&datagram(ALICE_TRACK, 7, 20, 3), &fixture.audio);
        assert!(fixture.received.pop().is_none());
        assert_eq!(fixture.stats().unknown_sender, 4);
    }

    #[test]
    fn a_packet_that_is_not_audible_is_not_speech() {
        let mut fixture = Fixture::new();
        // Level 127 is silence, and 61 is below the floor of the meters.
        for (seq, level) in [(0, 127), (1, 61)] {
            let _ = fixture
                .media
                .received(&datagram(ALICE_TRACK, seq, level, 3), &fixture.audio);
        }
        assert!(fixture.spoken().is_empty());
        assert_eq!(fixture.stats().played, 2);
        let _ = fixture
            .media
            .received(&datagram(ALICE_TRACK, 2, 60, 3), &fixture.audio);
        assert_eq!(fixture.spoken(), [(ALICE_SESSION, true)]);
    }

    #[test]
    fn a_track_that_floods_is_capped() {
        let mut fixture = Fixture::new();
        // A thousand packets of one track at once.
        for seq in 0..1_000 {
            let _ = fixture
                .media
                .received(&datagram(ALICE_TRACK, seq, 20, 3), &fixture.audio);
            // The worker keeps up.
            fixture.received.pop();
        }
        let stats = fixture.stats();
        // The burst, and what a few milliseconds of the rate add.
        assert!(
            (30..=40).contains(&stats.received),
            "{} got through",
            stats.received
        );
        assert_eq!(stats.received + stats.rate_limited, 1_000);
        assert_eq!(stats.played, stats.received);
    }

    #[test]
    fn a_worker_that_does_not_keep_up_costs_packets_not_memory() {
        let mut fixture = Fixture::new();
        // Five more members come into the lobby, each with a track.
        let mut tracks = vec![ALICE_TRACK];
        for n in 0..5u32 {
            let (session_id, user_id) = (100 + u64::from(n), 200 + u64::from(n));
            fixture.event(event::Body::VoiceStateUpdated(v2::VoiceStateUpdated {
                state: Some(voice(session_id, user_id, LOBBY)),
            }));
            fixture.event(event::Body::TrackPublished(v2::TrackPublished {
                track: Some(track(20 + n, session_id, user_id, LOBBY)),
            }));
            tracks.push(20 + n);
        }
        // Each of the six sends as much as the rate cap lets through at
        // once, and nobody reads the queue to the worker.
        for track_id in tracks {
            for seq in 0..30 {
                let _ = fixture
                    .media
                    .received(&datagram(track_id, seq, 20, 3), &fixture.audio);
            }
        }
        // The queue holds what it holds; the rest is counted and gone.
        let capacity = parties_audio::worker::INCOMING_QUEUE_PACKETS as u64;
        let stats = fixture.stats();
        assert_eq!(
            (stats.received, stats.played, stats.overflowed),
            (180, capacity, 180 - capacity)
        );
        let mut queued = 0;
        while fixture.received.pop().is_some() {
            queued += 1;
        }
        assert_eq!(queued, capacity);
    }

    /// The budget of `docs/architecture/08-client-design.md` section 9:
    /// no allocation per audio frame in steady state. This covers the
    /// session's part of both directions, from the worker's queue to the
    /// call that hands the datagram to the transport and from the
    /// datagram's bytes to the worker's queue. The transport's call
    /// itself copies the payload into a buffer of its own; that is its
    /// interface, and it is not in this count.
    #[cfg(debug_assertions)]
    #[test]
    fn a_packet_in_either_direction_allocates_nothing() {
        use assert_no_alloc::{assert_no_alloc, reset_violation_count, violation_count};

        let mut fixture = Fixture::new();
        let sink = Sink {
            counting: true,
            ..Sink::default()
        };
        // Within the burst of the rate cap: time does not pass here.
        const PACKETS: u16 = 25;
        let incoming: Vec<Vec<u8>> = (0..=PACKETS)
            .map(|seq| datagram(ALICE_TRACK, seq, 20, 80))
            .collect();
        // The first packet each way makes the speaking rows and the room
        // for their changes.
        let _ = fixture.media.received(&incoming[0], &fixture.audio);
        fixture.received.pop();
        fixture.encoded.push(encoded(0)).expect("room");
        fixture.media.pump(&sink, &fixture.audio, MY_SESSION);
        assert_eq!(fixture.spoken().len(), 2);

        // The check checks: an allocation inside a region is counted.
        reset_violation_count();
        assert_no_alloc(|| drop(std::hint::black_box(Box::new(1u64))));
        assert!(violation_count() > 0, "the allocator does not count");

        reset_violation_count();
        assert_no_alloc(|| {
            for n in 1..=PACKETS {
                let _ = fixture
                    .media
                    .received(&incoming[usize::from(n)], &fixture.audio);
                let played = fixture.received.pop();
                assert!(played.is_some());
                let queued = fixture.encoded.push(encoded(u32::from(n)));
                assert!(queued.is_ok());
                fixture.media.pump(&sink, &fixture.audio, MY_SESSION);
                fixture.media.tick();
            }
        });
        assert_eq!(violation_count(), 0, "allocations per packet");
        let stats = fixture.stats();
        assert_eq!(
            (stats.played, stats.sent),
            (u64::from(PACKETS) + 1, u64::from(PACKETS) + 1)
        );
    }
}
