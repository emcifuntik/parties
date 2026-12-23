//! A server with voice rooms, for the voice tests.
//!
//! [`TestServer`](super::TestServer) follows a script: a test reads each
//! request and answers it by hand. That is right for the control plane and
//! useless for voice, where several engines have to be in one room and
//! hear each other. [`RoomServer`] is the other kind of test server: it
//! keeps a small world and answers by itself.
//!
//! What it does of `docs/architecture/03-protocol-v2.md`:
//!
//! - **Admission.** Everyone is admitted. A user id belongs to an identity
//!   key, so a client that reconnects is the same member. The snapshot is
//!   the world at that moment.
//! - **Voice.** `JoinVoice`, `LeaveVoice`, `SetVoiceState` and
//!   `PublishTrack` change the world; every session is told with the
//!   events of the protocol. A `JoinVoice` of the room a session is in
//!   keeps its seat and replaces its flags and video codecs, as on the
//!   real server. Every other request is acknowledged.
//! - **Audio.** A datagram of a session is forwarded, as the same bytes,
//!   to every other session in its room that is not deafened, when its
//!   track is the sender's and the sender is neither muted nor
//!   server-muted (section 6.2).
//! - **Video.** A screen or a camera is published, announced
//!   (`UpdateTrack`) and unpublished like on a real server, and the
//!   tracks end with their room. Subscriptions are acknowledged and
//!   counted. No frame is forwarded: the frame streams of a publisher are
//!   read and dropped. The video tests that need pictures run against the
//!   real server; this one is for what a real server does not do.
//!
//! What it does for tests only: it counts what each member sent and what
//! was forwarded, it can mute and deafen members as a moderator would, it
//! can refuse changes of the voice state, leave the request for a video
//! track unanswered until the test says so, refuse the announcement of a
//! track's format, stop frame streams with `LIMIT_EXCEEDED`, forward audio
//! into rooms it does
//! not belong in ("leaky"), send any datagram to a member, hand out the
//! connection of a member so that a test opens frame streams on it, and
//! close every connection with a close code.
//!
//! `parties_testkit::ForwardingServer` was the other candidate. It
//! forwards audio and video for the transport spike, but it keeps no
//! rooms, sends no events and assigns no voice tracks, so an engine that
//! mirrors the server's state would see an empty world there.

use core::net::SocketAddr;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use parties_identity::{JoinLink, PublicKey};
use parties_proto::bytes::Bytes;
use parties_proto::codes::{CloseCode, StreamResetCode};
use parties_proto::media::Datagram;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::{
    self, AuthOk, ChannelKind, ChannelPermissions, ClientFrame, Event, JoinPolicy,
    JoinRequirements, Member, PublishTrackResult, Ready, Response, Role, ServerFrame,
    ServerSettings, Status, StatusCode, Track, TrackKind, VoiceState, event, response,
};
use parties_transport::handshake::server::{Admission, AdmissionRequest, ServerInfo};
use parties_transport::{
    Connection, FrameReader, FrameWriter, ReadyFrames, ServerConfig, ServerEndpoint, ServerIdentity,
};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::{EVERYONE, GENERAL, LOBBY, channel, key, member};

/// A second voice room.
pub const STAGE: u64 = 52;

/// The user id of the first member; the next ones follow.
pub const FIRST_USER: u64 = 1_000;

/// How many frames may wait for one session. A test never comes near it.
const OUTBOX: usize = 1_024;

fn lock(world: &Mutex<World>) -> MutexGuard<'_, World> {
    world.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The requests about video the server counted for one member.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VideoRequests {
    /// `PublishTrack` of a screen or a camera.
    pub published: u32,
    /// `UpdateTrack`.
    pub announced: u32,
    /// `UnpublishTrack`.
    pub unpublished: u32,
    /// `Subscribe`.
    pub subscribed: u32,
    /// `Unsubscribe`.
    pub unsubscribed: u32,
}

/// What the server counted for one member.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Traffic {
    /// Audio datagrams the member's sessions sent.
    pub received: u64,
    /// Of those, the ones that were forwarded to someone.
    pub forwarded: u64,
}

struct Session {
    user_id: u64,
    /// Set once the handshake is done.
    connection: Option<Connection>,
    outbox: mpsc::Sender<ServerFrame>,
    channel: Option<u64>,
    self_muted: bool,
    self_deafened: bool,
    /// The video codecs of the last `JoinVoice`.
    decode_codecs: Vec<i32>,
    track: Option<u32>,
}

struct World {
    name: String,
    /// Who is who: one user id per identity key.
    users: Vec<(PublicKey, u64)>,
    members: BTreeMap<u64, Member>,
    sessions: BTreeMap<u64, Session>,
    traffic: BTreeMap<u64, Traffic>,
    /// The video tracks, by id.
    video: BTreeMap<u32, Track>,
    /// The tracks of the sound of screens, by id: each is linked to a
    /// screen track of `video` and ends with it.
    sound: BTreeMap<u32, Track>,
    /// Who watches each video track, by session.
    subscribers: BTreeMap<u32, BTreeSet<u64>>,
    video_requests: BTreeMap<u64, VideoRequests>,
    /// The video codecs of each `JoinVoice`, by member, in order.
    joins: BTreeMap<u64, Vec<Vec<i32>>>,
    next_session: u64,
    next_track: u32,
    /// The sequence number of the last event.
    seq: u64,
    /// Forward audio to every session, whatever room it is in and
    /// deafened or not.
    leaky: bool,
    /// Answer `SetVoiceState` with this instead of carrying it out.
    refuse_voice_state: Option<StatusCode>,
    /// Answer `PublishTrack` with this instead of carrying it out.
    refuse_tracks: Option<StatusCode>,
    /// Do not answer the `PublishTrack` of a screen or a camera yet: keep
    /// it in `held_tracks`.
    hold_tracks: bool,
    /// The `PublishTrack` requests that wait for their answer, with their
    /// sessions.
    held_tracks: Vec<(u64, ClientFrame)>,
    /// Answer this many more `UpdateTrack` with this code instead of
    /// carrying them out.
    refuse_announcements: Option<(u32, StatusCode)>,
    /// Stop this many more frame streams with `LIMIT_EXCEEDED` when their
    /// header has arrived.
    stop_frames: u32,
}

impl World {
    /// Queues a frame for one session. A session that does not read is a
    /// defect of the test.
    fn send(&self, session_id: u64, frame: ServerFrame) {
        if let Some(session) = self.sessions.get(&session_id) {
            session
                .outbox
                .try_send(frame)
                .expect("the session reads its frames");
        }
    }

    /// Tells every session about something that happened.
    fn broadcast(&mut self, body: event::Body) {
        self.seq += 1;
        let frame: ServerFrame = Event {
            seq: self.seq,
            body: Some(body),
        }
        .into();
        for session in self.sessions.values() {
            // A session that is gone and not yet removed misses nothing.
            let _ = session.outbox.try_send(frame.clone());
        }
    }

    fn respond(&self, session_id: u64, request_id: u32, payload: Option<response::Payload>) {
        self.send(
            session_id,
            Response {
                request_id,
                status: None,
                payload,
            }
            .into(),
        );
    }

    fn refuse(&self, session_id: u64, request_id: u32, code: StatusCode) {
        self.send(
            session_id,
            Response {
                request_id,
                status: Some(Status {
                    code: code as i32,
                    ..Status::default()
                }),
                payload: None,
            }
            .into(),
        );
    }

    fn voice_state(&self, session_id: u64) -> Option<VoiceState> {
        let session = self.sessions.get(&session_id)?;
        Some(VoiceState {
            session_id,
            user_id: session.user_id,
            channel_id: session.channel?,
            self_muted: session.self_muted,
            self_deafened: session.self_deafened,
            decode_codecs: session.decode_codecs.clone(),
            ..VoiceState::default()
        })
    }

    fn track_of(&self, session_id: u64) -> Option<Track> {
        let session = self.sessions.get(&session_id)?;
        Some(Track {
            id: session.track?,
            kind: TrackKind::Voice as i32,
            session_id,
            user_id: session.user_id,
            channel_id: session.channel?,
            ..Track::default()
        })
    }

    /// The snapshot a session gets when it is admitted.
    fn ready(&self, user_id: u64) -> Ready {
        Ready {
            seq: self.seq,
            settings: Some(ServerSettings {
                revision: 1,
                name: self.name.clone(),
                ..ServerSettings::default()
            }),
            owner_id: 1,
            everyone_role_id: EVERYONE,
            me: self.members.get(&user_id).cloned(),
            roles: vec![Role {
                id: EVERYONE,
                name: "@everyone".to_owned(),
                ..Role::default()
            }],
            channels: vec![
                channel(LOBBY, ChannelKind::Voice, "Lobby"),
                channel(GENERAL, ChannelKind::Text, "general"),
                channel(STAGE, ChannelKind::Voice, "Stage"),
            ],
            channel_permissions: vec![ChannelPermissions {
                channel_id: LOBBY,
                permissions: 0x3,
            }],
            members: self.members.values().cloned().collect(),
            member_count: self.members.len() as u32,
            voice_states: self
                .sessions
                .keys()
                .filter_map(|session_id| self.voice_state(*session_id))
                .collect(),
            tracks: self
                .sessions
                .keys()
                .filter_map(|session_id| self.track_of(*session_id))
                .chain(self.video.values().cloned())
                .collect(),
            // What a member may share: the defaults of a new server.
            limits: Some(v2::RoleLimits {
                max_video_bitrate: 8_000,
                max_video_height: 1_080,
                max_video_fps: 60,
                max_aux_audio_bitrate: 128,
                max_upload_size: 50,
                daily_upload_quota: 500,
                max_published_video_tracks: 2,
            }),
            ..Ready::default()
        }
    }

    /// Takes a session out of its voice room and says so.
    fn leave(&mut self, session_id: u64) {
        let Some(session) = self.sessions.get_mut(&session_id) else {
            return;
        };
        let track = session.track.take();
        let Some(_) = session.channel.take() else {
            return;
        };
        let user_id = session.user_id;
        if let Some(track_id) = track {
            self.broadcast(event::Body::TrackUnpublished(v2::TrackUnpublished {
                track_id,
            }));
        }
        // The video of the session ends with its room, and so do its
        // subscriptions.
        let shared: Vec<u32> = self
            .video
            .values()
            .filter(|track| track.session_id == session_id)
            .map(|track| track.id)
            .collect();
        for track_id in shared {
            self.unpublish(track_id);
        }
        // So does its music.
        let music: Vec<u32> = self
            .sound
            .values()
            .filter(|track| {
                track.session_id == session_id && track.kind == TrackKind::AuxAudio as i32
            })
            .map(|track| track.id)
            .collect();
        for track_id in music {
            self.unpublish(track_id);
        }
        for watchers in self.subscribers.values_mut() {
            watchers.remove(&session_id);
        }
        self.broadcast(event::Body::VoiceStateUpdated(v2::VoiceStateUpdated {
            state: Some(VoiceState {
                session_id,
                user_id,
                channel_id: 0,
                ..VoiceState::default()
            }),
        }));
    }

    /// Ends a video track, and the sound that belongs to it, and says so.
    /// The track of a screen's sound ends alone.
    fn unpublish(&mut self, track_id: u32) {
        if self.sound.remove(&track_id).is_some() {
            self.broadcast(event::Body::TrackUnpublished(v2::TrackUnpublished {
                track_id,
            }));
            return;
        }
        if self.video.remove(&track_id).is_some() {
            let linked: Vec<u32> = self
                .sound
                .values()
                .filter(|sound| sound.linked_track_id == track_id)
                .map(|sound| sound.id)
                .collect();
            for sound in linked {
                self.unpublish(sound);
            }
            self.subscribers.remove(&track_id);
            self.broadcast(event::Body::TrackUnpublished(v2::TrackUnpublished {
                track_id,
            }));
        }
    }

    /// Counts a request about video of a session's member.
    fn count_video(&mut self, session_id: u64, count: impl FnOnce(&mut VideoRequests)) {
        if let Some(session) = self.sessions.get(&session_id) {
            count(self.video_requests.entry(session.user_id).or_default());
        }
    }

    /// The video track with this id, when it is the session's.
    fn own_video(&self, session_id: u64, track_id: u32) -> Option<&Track> {
        self.video
            .get(&track_id)
            .filter(|track| track.session_id == session_id)
    }

    fn say_voice_state(&mut self, session_id: u64) {
        if let Some(state) = self.voice_state(session_id) {
            self.broadcast(event::Body::VoiceStateUpdated(v2::VoiceStateUpdated {
                state: Some(state),
            }));
        }
    }

    /// Carries out one request.
    fn request(&mut self, session_id: u64, frame: ClientFrame) {
        let id = frame.request_id;
        match frame.body {
            Some(Body::JoinVoice(join)) => {
                if ![LOBBY, STAGE].contains(&join.channel_id) {
                    self.refuse(session_id, id, StatusCode::NotFound);
                    return;
                }
                // A join of the room the session is in keeps its seat, its
                // tracks and its subscriptions, and replaces its flags and
                // codecs, as the real server does.
                let here = self
                    .sessions
                    .get(&session_id)
                    .is_some_and(|session| session.channel == Some(join.channel_id));
                if !here {
                    self.leave(session_id);
                }
                if let Some(session) = self.sessions.get_mut(&session_id) {
                    session.channel = Some(join.channel_id);
                    session.self_muted = join.self_muted;
                    session.self_deafened = join.self_deafened;
                    session.decode_codecs.clone_from(&join.decode_codecs);
                    let user_id = session.user_id;
                    self.joins
                        .entry(user_id)
                        .or_default()
                        .push(join.decode_codecs);
                }
                self.respond(session_id, id, None);
                self.say_voice_state(session_id);
            }
            Some(Body::LeaveVoice(_)) => {
                self.leave(session_id);
                self.respond(session_id, id, None);
            }
            Some(Body::SetVoiceState(flags)) => {
                if let Some(code) = self.refuse_voice_state {
                    self.refuse(session_id, id, code);
                    return;
                }
                if let Some(session) = self.sessions.get_mut(&session_id) {
                    session.self_muted = flags.self_muted.unwrap_or(session.self_muted);
                    session.self_deafened = flags.self_deafened.unwrap_or(session.self_deafened);
                }
                self.respond(session_id, id, None);
                self.say_voice_state(session_id);
            }
            Some(Body::PublishTrack(publish)) => {
                let video = publish.kind == TrackKind::Screen as i32
                    || publish.kind == TrackKind::Camera as i32;
                if video && self.hold_tracks {
                    // Answered when the test says so.
                    self.held_tracks.push((
                        session_id,
                        ClientFrame {
                            request_id: id,
                            body: Some(Body::PublishTrack(publish)),
                            ..ClientFrame::default()
                        },
                    ));
                    return;
                }
                if let Some(code) = self.refuse_tracks {
                    self.refuse(session_id, id, code);
                    return;
                }
                let seat = self
                    .sessions
                    .get(&session_id)
                    .and_then(|session| Some((session.user_id, session.channel?)));
                if let (true, Some((user_id, channel_id))) = (video, seat) {
                    self.count_video(session_id, |counted| counted.published += 1);
                    self.next_track += 1;
                    let track = Track {
                        id: self.next_track,
                        kind: publish.kind,
                        session_id,
                        user_id,
                        channel_id,
                        codec: publish.codec,
                        width: publish.width,
                        height: publish.height,
                        ..Track::default()
                    };
                    self.video.insert(track.id, track);
                    // The event before the answer, as the real server.
                    self.broadcast(event::Body::TrackPublished(v2::TrackPublished {
                        track: Some(track),
                    }));
                    self.respond(
                        session_id,
                        id,
                        Some(response::Payload::PublishTrack(PublishTrackResult {
                            track: Some(track),
                        })),
                    );
                    return;
                }
                if publish.kind == TrackKind::AuxAudio as i32 {
                    // The music of a session in a room, once. It is kept
                    // with the sound of the screens, linked to nothing.
                    let Some((user_id, channel_id)) = seat else {
                        self.refuse(session_id, id, StatusCode::FailedPrecondition);
                        return;
                    };
                    if self
                        .sound
                        .values()
                        .any(|sound| sound.session_id == session_id && sound.kind == publish.kind)
                    {
                        self.refuse(session_id, id, StatusCode::Conflict);
                        return;
                    }
                    self.next_track += 1;
                    let track = Track {
                        id: self.next_track,
                        kind: publish.kind,
                        session_id,
                        user_id,
                        channel_id,
                        ..Track::default()
                    };
                    self.sound.insert(track.id, track);
                    self.broadcast(event::Body::TrackPublished(v2::TrackPublished {
                        track: Some(track),
                    }));
                    self.respond(
                        session_id,
                        id,
                        Some(response::Payload::PublishTrack(PublishTrackResult {
                            track: Some(track),
                        })),
                    );
                    return;
                }
                if publish.kind == TrackKind::ScreenAudio as i32 {
                    // The sound of a screen the session shares, once.
                    let screen = self
                        .own_video(session_id, publish.linked_track_id)
                        .filter(|track| track.kind == TrackKind::Screen as i32)
                        .map(|track| track.id);
                    let (Some(screen), Some((user_id, channel_id))) = (screen, seat) else {
                        self.refuse(session_id, id, StatusCode::Invalid);
                        return;
                    };
                    if self
                        .sound
                        .values()
                        .any(|sound| sound.linked_track_id == screen)
                    {
                        self.refuse(session_id, id, StatusCode::Conflict);
                        return;
                    }
                    self.next_track += 1;
                    let track = Track {
                        id: self.next_track,
                        kind: publish.kind,
                        session_id,
                        user_id,
                        channel_id,
                        linked_track_id: screen,
                        ..Track::default()
                    };
                    self.sound.insert(track.id, track);
                    self.broadcast(event::Body::TrackPublished(v2::TrackPublished {
                        track: Some(track),
                    }));
                    self.respond(
                        session_id,
                        id,
                        Some(response::Payload::PublishTrack(PublishTrackResult {
                            track: Some(track),
                        })),
                    );
                    return;
                }
                if seat.is_none() || publish.kind != TrackKind::Voice as i32 {
                    self.refuse(session_id, id, StatusCode::FailedPrecondition);
                    return;
                }
                self.next_track += 1;
                let track_id = self.next_track;
                if let Some(session) = self.sessions.get_mut(&session_id) {
                    session.track = Some(track_id);
                }
                let track = self.track_of(session_id);
                self.respond(
                    session_id,
                    id,
                    Some(response::Payload::PublishTrack(PublishTrackResult {
                        track,
                    })),
                );
                self.broadcast(event::Body::TrackPublished(v2::TrackPublished { track }));
            }
            Some(Body::UpdateTrack(update)) => {
                self.count_video(session_id, |counted| counted.announced += 1);
                if self.own_video(session_id, update.track_id).is_none() {
                    self.refuse(session_id, id, StatusCode::NotFound);
                    return;
                }
                if let Some((left, code)) = &mut self.refuse_announcements
                    && *left > 0
                {
                    *left -= 1;
                    let code = *code;
                    self.refuse(session_id, id, code);
                    return;
                }
                let track = self.video.get_mut(&update.track_id).map(|track| {
                    track.codec = update.codec;
                    track.width = update.width;
                    track.height = update.height;
                    *track
                });
                self.broadcast(event::Body::TrackUpdated(v2::TrackUpdated { track }));
                self.respond(session_id, id, None);
            }
            Some(Body::UnpublishTrack(unpublish)) => {
                let own_sound = self
                    .sound
                    .get(&unpublish.track_id)
                    .is_some_and(|sound| sound.session_id == session_id);
                if own_sound {
                    self.unpublish(unpublish.track_id);
                    self.respond(session_id, id, None);
                    return;
                }
                self.count_video(session_id, |counted| counted.unpublished += 1);
                if self.own_video(session_id, unpublish.track_id).is_none() {
                    self.refuse(session_id, id, StatusCode::NotFound);
                    return;
                }
                self.unpublish(unpublish.track_id);
                self.respond(session_id, id, None);
            }
            Some(Body::Subscribe(subscribe)) => {
                self.count_video(session_id, |counted| counted.subscribed += 1);
                if !self.video.contains_key(&subscribe.track_id) {
                    self.refuse(session_id, id, StatusCode::NotFound);
                    return;
                }
                self.subscribers
                    .entry(subscribe.track_id)
                    .or_default()
                    .insert(session_id);
                self.respond(session_id, id, None);
            }
            Some(Body::Unsubscribe(unsubscribe)) => {
                self.count_video(session_id, |counted| counted.unsubscribed += 1);
                if let Some(watchers) = self.subscribers.get_mut(&unsubscribe.track_id) {
                    watchers.remove(&session_id);
                }
                self.respond(session_id, id, None);
            }
            // Everything else is acknowledged.
            _ => self.respond(session_id, id, None),
        }
    }

    /// Decides who gets a datagram of a session.
    fn forward(&mut self, session_id: u64, datagram: &[u8]) -> Vec<Connection> {
        let Some(sender) = self.sessions.get(&session_id) else {
            return Vec::new();
        };
        let Ok(Datagram::Audio(audio)) = Datagram::decode(datagram) else {
            return Vec::new();
        };
        let user_id = sender.user_id;
        let traffic = self.traffic.entry(user_id).or_default();
        traffic.received += 1;
        let server_muted = self
            .members
            .get(&user_id)
            .is_some_and(|member| member.server_muted);
        // The music of the session: the microphone's mute leaves it.
        let music = self.sound.get(&audio.header.track.0).is_some_and(|track| {
            track.session_id == session_id && track.kind == TrackKind::AuxAudio as i32
        });
        let voice = sender.track == Some(audio.header.track.0) && !sender.self_muted;
        let allowed = (voice || music) && sender.channel.is_some() && !server_muted;
        if !allowed {
            return Vec::new();
        }
        let recipients: Vec<Connection> = self
            .sessions
            .iter()
            .filter(|(other, recipient)| {
                let deafened = recipient.self_deafened
                    || self
                        .members
                        .get(&recipient.user_id)
                        .is_some_and(|member| member.server_deafened);
                **other != session_id
                    && (self.leaky || (recipient.channel == sender.channel && !deafened))
            })
            .filter_map(|(_, recipient)| recipient.connection.clone())
            .collect();
        if !recipients.is_empty() {
            traffic.forwarded += 1;
        }
        recipients
    }

    /// A session is gone: its voice goes with it.
    fn gone(&mut self, session_id: u64) {
        self.leave(session_id);
        self.sessions.remove(&session_id);
    }

    fn update_member(&mut self, user_id: u64, change: impl FnOnce(&mut Member)) {
        let Some(member) = self.members.get_mut(&user_id) else {
            panic!("there is no member {user_id}");
        };
        change(member);
        let member = member.clone();
        self.broadcast(event::Body::MemberUpdated(v2::MemberUpdated {
            member: Some(member),
        }));
    }
}

/// A server with voice rooms. See the module documentation.
pub struct RoomServer {
    endpoint: Arc<ServerEndpoint>,
    pub address: SocketAddr,
    pub key: PublicKey,
    world: Arc<Mutex<World>>,
    accepting: JoinHandle<()>,
}

impl RoomServer {
    /// Starts a server with the identity key of `seed`.
    pub fn start(seed: u8, name: &str) -> Self {
        let identity =
            ServerIdentity::self_signed(Arc::new(key(seed))).expect("a certificate of the key");
        let public_key = *identity.public_key();
        let endpoint = Arc::new(
            ServerEndpoint::bind(
                SocketAddr::from(([127, 0, 0, 1], 0)),
                identity,
                ServerConfig::default(),
            )
            .expect("a loopback socket"),
        );
        let address = endpoint.local_addr().expect("the bound address");
        let world = Arc::new(Mutex::new(World {
            name: name.to_owned(),
            users: Vec::new(),
            members: BTreeMap::new(),
            sessions: BTreeMap::new(),
            traffic: BTreeMap::new(),
            video: BTreeMap::new(),
            sound: BTreeMap::new(),
            subscribers: BTreeMap::new(),
            video_requests: BTreeMap::new(),
            joins: BTreeMap::new(),
            next_session: 70,
            next_track: 0,
            seq: 10,
            leaky: false,
            refuse_voice_state: None,
            refuse_tracks: None,
            hold_tracks: false,
            held_tracks: Vec::new(),
            refuse_announcements: None,
            stop_frames: 0,
        }));
        let open = JoinRequirements {
            policy: JoinPolicy::Open.into(),
            ..JoinRequirements::default()
        };
        let info = ServerInfo::new(name, open).expect("a short name fits HelloAck");
        let accepting = tokio::spawn(accept(Arc::clone(&endpoint), Arc::clone(&world), info));
        Self {
            endpoint,
            address,
            key: public_key,
            world,
            accepting,
        }
    }

    /// A join link to the server.
    pub fn link(&self) -> JoinLink {
        self.link_at(self.address)
    }

    /// A join link to the server by way of another address: a relay in
    /// front of it.
    pub fn link_at(&self, address: SocketAddr) -> JoinLink {
        format!(
            "parties://{address}#h={}",
            parties_identity::KeyHash::of(&self.key)
        )
        .parse()
        .expect("a join link")
    }

    /// What the server counted for a member.
    pub fn traffic(&self, user_id: u64) -> Traffic {
        lock(&self.world)
            .traffic
            .get(&user_id)
            .copied()
            .unwrap_or_default()
    }

    /// The members that are in a voice room, with the room.
    pub fn in_voice(&self) -> Vec<(u64, u64)> {
        let world = lock(&self.world);
        let mut rooms: Vec<(u64, u64)> = world
            .sessions
            .values()
            .filter_map(|session| Some((session.user_id, session.channel?)))
            .collect();
        rooms.sort_unstable();
        rooms
    }

    /// Mutes a member as a moderator would, or ends that.
    pub fn server_mute(&self, user_id: u64, muted: bool) {
        lock(&self.world).update_member(user_id, |member| member.server_muted = muted);
    }

    /// Deafens a member as a moderator would, or ends that.
    pub fn server_deafen(&self, user_id: u64, deafened: bool) {
        lock(&self.world).update_member(user_id, |member| member.server_deafened = deafened);
    }

    /// Forwards audio to every session, whatever room it is in and
    /// deafened or not: a server that gets its rooms wrong. What a client
    /// does with audio it should not have got is then the client's to
    /// show.
    pub fn set_leaky(&self, leaky: bool) {
        lock(&self.world).leaky = leaky;
    }

    /// Answers every `SetVoiceState` with `code` instead of carrying it
    /// out, or stops doing so.
    pub fn refuse_voice_state(&self, code: Option<StatusCode>) {
        lock(&self.world).refuse_voice_state = code;
    }

    /// Answers every `PublishTrack` with `code`, or stops doing so.
    pub fn refuse_tracks(&self, code: Option<StatusCode>) {
        lock(&self.world).refuse_tracks = code;
    }

    /// Leaves the `PublishTrack` requests of screens and cameras without
    /// an answer from now on: a server that takes its time. With `false`
    /// the ones that wait are carried out, in the order they came, and the
    /// ones that follow are answered at once again.
    pub fn hold_tracks(&self, hold: bool) {
        let mut world = lock(&self.world);
        world.hold_tracks = hold;
        if !hold {
            for (session_id, frame) in core::mem::take(&mut world.held_tracks) {
                world.request(session_id, frame);
            }
        }
    }

    /// How many `PublishTrack` requests wait for their answer.
    pub fn held_tracks(&self) -> usize {
        lock(&self.world).held_tracks.len()
    }

    /// Answers the next `count` `UpdateTrack` requests with `code` instead
    /// of carrying them out. They are counted as announcements.
    pub fn refuse_announcements(&self, count: u32, code: StatusCode) {
        lock(&self.world).refuse_announcements = Some((count, code));
    }

    /// The voice track of a member, once it has one.
    pub fn track(&self, user_id: u64) -> Option<u32> {
        lock(&self.world)
            .sessions
            .values()
            .find(|session| session.user_id == user_id)
            .and_then(|session| session.track)
    }

    /// Sends a datagram, whatever it holds, to the sessions of a member.
    /// Returns whether the transport took it.
    pub fn inject(&self, user_id: u64, datagram: Bytes) -> bool {
        let connections: Vec<Connection> = lock(&self.world)
            .sessions
            .values()
            .filter(|session| session.user_id == user_id)
            .filter_map(|session| session.connection.clone())
            .collect();
        let mut taken = !connections.is_empty();
        for connection in connections {
            taken &= connection.send_datagram(datagram.clone()).is_ok();
        }
        taken
    }

    /// Stops the next `count` frame streams with `LIMIT_EXCEEDED` when
    /// their header has arrived, as a server does that holds a publisher
    /// to a limit, and says nothing else about it: a server from before
    /// the `FramesRefused` event.
    pub fn stop_frames(&self, count: u32) {
        lock(&self.world).stop_frames = count;
    }

    /// The requests about video a member made.
    pub fn video_requests(&self, user_id: u64) -> VideoRequests {
        lock(&self.world)
            .video_requests
            .get(&user_id)
            .copied()
            .unwrap_or_default()
    }

    /// The video codecs of each `JoinVoice` a member sent, in order.
    pub fn joins(&self, user_id: u64) -> Vec<Vec<i32>> {
        lock(&self.world)
            .joins
            .get(&user_id)
            .cloned()
            .unwrap_or_default()
    }

    /// The video tracks of a member, in the order they were published.
    pub fn video_tracks(&self, user_id: u64) -> Vec<Track> {
        lock(&self.world)
            .video
            .values()
            .filter(|track| track.user_id == user_id)
            .cloned()
            .collect()
    }

    /// The tracks of the sound of a member's screens, in the order they
    /// were published.
    pub fn sound_tracks(&self, user_id: u64) -> Vec<Track> {
        lock(&self.world)
            .sound
            .values()
            .filter(|track| track.user_id == user_id)
            .cloned()
            .collect()
    }

    /// The sessions that are subscribed to a video track.
    pub fn subscribers(&self, track_id: u32) -> usize {
        lock(&self.world)
            .subscribers
            .get(&track_id)
            .map_or(0, BTreeSet::len)
    }

    /// Sends an event to the sessions of a member, and to nobody else,
    /// whatever it says: what a server tells one session only, or a
    /// server that tells the wrong one.
    pub fn tell(&self, user_id: u64, body: event::Body) {
        let mut world = lock(&self.world);
        world.seq += 1;
        let frame: ServerFrame = Event {
            seq: world.seq,
            body: Some(body),
        }
        .into();
        for session in world.sessions.values() {
            if session.user_id == user_id {
                let _ = session.outbox.try_send(frame.clone());
            }
        }
    }

    /// The connection of a member's session: a test opens frame streams
    /// on it, as a server that forwards would, or as one that gets it
    /// wrong.
    pub fn connection(&self, user_id: u64) -> Option<Connection> {
        lock(&self.world)
            .sessions
            .values()
            .find(|session| session.user_id == user_id)
            .and_then(|session| session.connection.clone())
    }

    /// Closes every connection with a close code.
    pub fn close_all(&self, code: CloseCode) {
        let connections: Vec<Connection> = lock(&self.world)
            .sessions
            .values()
            .filter_map(|session| session.connection.clone())
            .collect();
        for connection in connections {
            connection.close(code);
        }
    }

    /// Stops the server.
    pub async fn shutdown(self) {
        self.accepting.abort();
        self.endpoint.shutdown().await;
    }
}

/// What an admission made: the id of the session and the reading end of
/// its outbox.
type Admitted = (u64, mpsc::Receiver<ServerFrame>);

/// Admits connections until the endpoint is closed.
async fn accept(endpoint: Arc<ServerEndpoint>, world: Arc<Mutex<World>>, info: ServerInfo) {
    while let Some(incoming) = endpoint.accept().await {
        let world = Arc::clone(&world);
        let info = info.clone();
        tokio::spawn(async move {
            let admitted: Arc<Mutex<Option<Admitted>>> = Arc::default();
            let mut policy = {
                let world = Arc::clone(&world);
                let admitted = Arc::clone(&admitted);
                move |request: AdmissionRequest| {
                    let world = Arc::clone(&world);
                    let admitted = Arc::clone(&admitted);
                    async move {
                        let mut world = lock(&world);
                        let known = world
                            .users
                            .iter()
                            .find(|(key, _)| *key == request.user_key)
                            .map(|(_, user_id)| *user_id);
                        let user_id = known.unwrap_or_else(|| {
                            let user_id = FIRST_USER + world.users.len() as u64;
                            world.users.push((request.user_key, user_id));
                            let name = request.authenticate.display_name.clone();
                            world.members.insert(user_id, member(user_id, &name));
                            user_id
                        });
                        world.next_session += 1;
                        let session_id = world.next_session;
                        let ok = AuthOk {
                            user_id,
                            session_id,
                            picture_wanted: false,
                        };
                        let ready = ReadyFrames::split(world.ready(user_id))
                            .expect("the snapshot fits its frames");
                        // Listed from now on, so that no event between the
                        // snapshot and the end of the handshake is missed.
                        let (outbox, frames) = mpsc::channel(OUTBOX);
                        world.sessions.insert(
                            session_id,
                            Session {
                                user_id,
                                connection: None,
                                outbox,
                                channel: None,
                                self_muted: false,
                                self_deafened: false,
                                decode_codecs: Vec::new(),
                                track: None,
                            },
                        );
                        *admitted.lock().expect("the admission") = Some((session_id, frames));
                        if known.is_none() {
                            let joined = world.members.get(&user_id).cloned();
                            world.broadcast(event::Body::MemberJoined(v2::MemberJoined {
                                member: joined,
                            }));
                        }
                        Admission::admit(ok, ready)
                    }
                }
            };
            let handshake = incoming.accept().handshake(&info, &mut policy).await;
            let taken = admitted.lock().expect("the admission").take();
            let (Ok(session), Some((session_id, frames))) = (handshake, taken) else {
                return;
            };
            if let Some(listed) = lock(&world).sessions.get_mut(&session_id) {
                listed.connection = Some(session.connection.clone());
            }
            serve(
                &world,
                session_id,
                session.connection,
                session.control_tx,
                session.control_rx,
                frames,
            )
            .await;
            lock(&world).gone(session_id);
        });
    }
}

/// Serves one session until its connection ends.
async fn serve(
    world: &Mutex<World>,
    session_id: u64,
    connection: Connection,
    mut tx: FrameWriter<ServerFrame>,
    mut rx: FrameReader<ClientFrame>,
    mut frames: mpsc::Receiver<ServerFrame>,
) {
    loop {
        tokio::select! {
            frame = rx.next() => match frame {
                Ok(Some(frame)) => lock(world).request(session_id, frame),
                Ok(None) | Err(_) => return,
            },
            // The frames of a publisher are read and dropped: nothing is
            // forwarded here.
            Ok(incoming) = connection.accept_video_frame() => {
                let stop = {
                    let mut world = lock(world);
                    let stop = world.stop_frames > 0;
                    world.stop_frames = world.stop_frames.saturating_sub(1);
                    stop
                };
                tokio::spawn(async move {
                    if let Ok(reader) = incoming.read_header().await {
                        if stop {
                            reader.reject(StreamResetCode::LimitExceeded);
                        } else {
                            let _ = reader.read_payload().await;
                        }
                    }
                });
            }
            Some(frame) = frames.recv() => {
                if tx.send(&frame).await.is_err() {
                    return;
                }
            }
            datagram = connection.read_datagram() => match datagram {
                Ok(datagram) => {
                    let recipients = lock(world).forward(session_id, datagram.bytes());
                    // The same bytes to everyone: one buffer, shared.
                    let bytes = datagram.into_bytes();
                    for recipient in recipients {
                        let _ = recipient.send_datagram(bytes.clone());
                    }
                }
                Err(_) => return,
            },
        }
    }
}
