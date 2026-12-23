//! Music shared into a voice room, end to end: one engine shares what a
//! synthetic capture plays (a tone of its own on each channel), others
//! are in the room, and what their virtual speakers were handed is
//! checked for those tones.
//!
//! Most tests run against the real server, in process: it gives the
//! track, forwards the datagrams and holds the permission. The test of a
//! reconnect runs against the server that follows a script
//! (`support::room`), which closes every connection on demand.
//!
//! No device of the machine is opened: every engine runs on the virtual
//! devices of `parties-audio`, and the music comes from
//! `parties_video::stream_audio::SyntheticStreamAudio`.
//!
//! No test compares samples: between the capture and the speakers lie a
//! lossy codec, a jitter buffer and two clocks. What survives them is the
//! energy at the frequency that was sent, on the channel it was sent on.
//!
//! These run in real time, in debug builds and next to each other: the
//! bounds are generous.

mod support;

use core::f64::consts::TAU;
use core::time::Duration;
use std::sync::Arc;

use parties_audio::device::virtual_device::VirtualBackend;
use parties_core::{
    AudioControl, Change, ChangeStream, Connect, ConnectionState, Music, MusicEnd, MusicPhase,
    MusicSource, RequestError, ServerRef, SessionHandle, SessionId, SessionReader, SessionState,
    SoundProblem, Update, VideoControl, VideoCounters, VideoError, VideoHost,
};
use parties_perm::{LimitKind, Permissions};
use parties_proto::codes::CloseCode;
use parties_proto::v2::{self, ChannelKind, TrackKind};
use parties_video::stream_audio::{StreamAudioError, StreamAudioScope, SyntheticStreamAudio};
use support::real::RealServer;
use support::room::RoomServer;
use support::{Client, LOBBY, soon, wait_for};

/// The tone of the left channel of the music.
const LEFT_HZ: f64 = 440.0;
/// The tone of the right channel.
const RIGHT_HZ: f64 = 1_000.0;
/// The amplitude both are captured at.
const TONE: f32 = 0.25;
/// An amplitude at a tone's frequency above which the tone is played: a
/// good third of what was captured, so that gaps of a lossy path fit.
const HEARD: f64 = 0.09;
/// An amplitude below which there is nothing at a frequency.
const SILENT: f64 = 0.01;
/// How soon after music ends the speakers of the room are silent: the
/// rounds of the session's task and of the audio thread, the way of the
/// event, and what the worker had rendered ahead of the device.
const ENDS_WITHIN: Duration = Duration::from_millis(800);

/// The amplitude of the component of `hz` on one channel (0 left, 1
/// right) of what was played: interleaved stereo at 48 kHz.
fn level(stereo: &[f32], channel: usize, hz: f64) -> f64 {
    let frames = stereo.len() / 2;
    if frames == 0 {
        return 0.0;
    }
    let (mut sine, mut cosine) = (0.0_f64, 0.0_f64);
    for (n, frame) in stereo.chunks_exact(2).enumerate() {
        let phase = TAU * hz * n as f64 / 48_000.0;
        let sample = f64::from(frame[channel]);
        sine += sample * phase.sin();
        cosine += sample * phase.cos();
    }
    2.0 * sine.hypot(cosine) / frames as f64
}

/// The amplitude of the component of `hz` on one channel, as the mean
/// over pieces of 50 ms: unlike [`level`] it does not mind a tone whose
/// phase moved between two pieces (a frame was concealed or left out).
fn presence(stereo: &[f32], channel: usize, hz: f64) -> f64 {
    let pieces: Vec<f64> = stereo
        .chunks_exact(2 * 2_400)
        .map(|piece| level(piece, channel, hz))
        .collect();
    if pieces.is_empty() {
        return 0.0;
    }
    pieces.iter().sum::<f64>() / pieces.len() as f64
}

/// The largest sample of what was played.
fn peak(stereo: &[f32]) -> f32 {
    stereo
        .iter()
        .fold(0.0, |peak, sample| peak.max(sample.abs()))
}

/// A member with virtual speakers, and a capture of what it shares as
/// music when it has one.
struct Seat {
    client: Client,
    devices: VirtualBackend,
    session: SessionId,
    handle: SessionHandle,
    reader: SessionReader,
    user_id: u64,
}

impl Seat {
    async fn connect(seed: u8, reference: ServerRef, sound: Option<SyntheticStreamAudio>) -> Self {
        let devices = VirtualBackend::null();
        devices.record_playback(true);
        let mut video = VideoHost::synthetic();
        if let Some(sound) = sound {
            video = video.with_stream_audio(Arc::new(sound));
        }
        let client = Client::with_audio_and_video(seed, devices.clone(), video);
        let session = match soon(client.engine.connect(reference))
            .await
            .expect("the server admits the session")
        {
            Connect::Connected(session) => session,
            Connect::TrustNeeded(_) => panic!("a link vouches for the key"),
        };
        let handle = client.engine.session(session).expect("the session");
        let reader = client.reader(session);
        let user_id = handle.state().user_id;
        Self {
            client,
            devices,
            session,
            handle,
            reader,
            user_id,
        }
    }

    fn video(&self) -> VideoControl {
        self.client.engine.video()
    }

    fn audio(&self) -> AudioControl {
        self.client.engine.audio()
    }

    /// Joins a voice room and waits until the devices run: this session
    /// has the microphone, and what it receives is played.
    async fn join(&mut self, room: u64) {
        let codecs = self.video().decode_codecs();
        soon(self.handle.join_voice(room, &codecs))
            .await
            .expect("joined");
        self.in_room(room).await;
    }

    /// Waits until the session is in `room` and its devices run.
    async fn in_room(&mut self, room: u64) {
        self.wait(|state| {
            state.connection.is_connected()
                && state
                    .own_voice_state()
                    .is_some_and(|voice| voice.channel_id == room)
        })
        .await;
        let mut audio = self.audio();
        soon(audio.wait_for(|state| state.running && state.output.active.is_some())).await;
    }

    async fn wait(&mut self, wanted: impl FnMut(&SessionState) -> bool) -> Arc<SessionState> {
        wait_for(&mut self.reader, wanted).await
    }

    /// Shares music and returns its row, which is live.
    async fn share(&mut self, source: MusicSource) -> Arc<Music> {
        soon(self.video().share_music(self.session, source))
            .await
            .expect("the music goes live");
        let state = self.handle.state();
        let music = state.music.clone().expect("the row of the music");
        assert_eq!(music.phase, MusicPhase::Live);
        assert_eq!(music.source, source);
        assert!(music.track_id.is_some(), "live music has its track");
        music
    }

    /// The tracks of music the session sees in its room, with the members
    /// who share them.
    fn music_in_room(&self) -> Vec<(u32, u64)> {
        music_of(&self.handle.state())
    }

    /// Waits until the room lists music of `user_id`, and returns its
    /// track.
    async fn sees_music_of(&mut self, user_id: u64) -> u32 {
        let state = self
            .wait(|state| music_of(state).iter().any(|(_, owner)| *owner == user_id))
            .await;
        music_of(&state)
            .into_iter()
            .find(|(_, owner)| *owner == user_id)
            .map(|(track, _)| track)
            .expect("the track")
    }

    /// Waits until the room lists no music.
    async fn sees_no_music(&mut self) {
        self.wait(|state| music_of(state).is_empty()).await;
    }

    /// What the virtual speakers are handed during `time`, from now.
    async fn listen(&self, time: Duration) -> Vec<f32> {
        let _ = self.devices.take_played();
        tokio::time::sleep(time).await;
        self.devices.take_played()
    }

    /// Waits until the speakers play both tones of the music.
    async fn hears(&self) {
        soon(async {
            loop {
                let played = self.listen(Duration::from_millis(300)).await;
                if level(&played, 0, LEFT_HZ) > HEARD && level(&played, 1, RIGHT_HZ) > HEARD {
                    return;
                }
            }
        })
        .await;
    }

    /// Checks that nothing of the music is played for `time`.
    async fn hears_nothing(&self, time: Duration) {
        let played = self.listen(time).await;
        assert!(!played.is_empty(), "the speakers run");
        for (channel, hz) in [(0, LEFT_HZ), (1, RIGHT_HZ), (0, RIGHT_HZ), (1, LEFT_HZ)] {
            let level = level(&played, channel, hz);
            assert!(level < SILENT, "{hz} Hz on channel {channel}: {level:.4}");
        }
        assert!(peak(&played) < 0.02, "a peak of {}", peak(&played));
    }

    /// Lets what is on its way run out, then checks that the speakers
    /// stay silent.
    async fn goes_silent(&self) {
        tokio::time::sleep(ENDS_WITHIN).await;
        self.hears_nothing(Duration::from_millis(500)).await;
    }

    /// Waits for counters of the video that satisfy `wanted`.
    async fn counters(&self, wanted: impl Fn(&VideoCounters) -> bool) -> VideoCounters {
        soon(async {
            loop {
                let counters = self.handle.video_diagnostics().counters;
                if wanted(&counters) {
                    return counters;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
    }
}

/// The tracks of music among the tracks of a state, with their members.
fn music_of(state: &SessionState) -> Vec<(u32, u64)> {
    state
        .tracks
        .iter()
        .filter(|(_, track)| track.kind == TrackKind::AuxAudio as i32)
        .map(|(id, track)| (id, track.user_id))
        .collect()
}

/// Waits until no capture of `sound` runs: the engine stopped them.
async fn captures_stop(sound: &SyntheticStreamAudio) {
    soon(async {
        while sound.running() != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

/// Waits until the row of the music is gone, and returns the reasons
/// that were given up to and with the batch it left in: none when the
/// user stopped it.
async fn gone(changes: &mut ChangeStream) -> Vec<MusicEnd> {
    soon(async {
        let mut reasons = Vec::new();
        loop {
            match changes.next().await {
                Some(Update::Batch(batch)) => {
                    let mut left = false;
                    for change in batch.changes.iter() {
                        match change {
                            Change::MusicEnded { reason } => reasons.push(reason.clone()),
                            Change::Music(None) => left = true,
                            _ => {}
                        }
                    }
                    if left {
                        return reasons;
                    }
                }
                Some(_) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await
}

/// Waits for the reason the music of a session ended for.
async fn ended_for(changes: &mut ChangeStream) -> MusicEnd {
    soon(async {
        loop {
            match changes.next().await {
                Some(Update::Batch(batch)) => {
                    for change in batch.changes.iter() {
                        if let Change::MusicEnded { reason } = change {
                            return reason.clone();
                        }
                    }
                }
                Some(_) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await
}

/// A real server with an owner, and a voice room.
struct Party {
    server: RealServer,
    room: u64,
    code: String,
}

impl Party {
    /// Starts a server; the owner comes in with the claim, makes a voice
    /// room and a join code for the others. The owner's host captures
    /// `sound` for the music it shares.
    async fn start(seed: u8, owner_seed: u8, sound: Option<SyntheticStreamAudio>) -> (Self, Seat) {
        let server = RealServer::start(seed);
        let link = ServerRef::link(&server.link(None)).expect("a link");
        let owner = Seat::connect(
            owner_seed,
            link.with_display_name("Mila")
                .with_join_code(server.owner_code()),
            sound,
        )
        .await;
        let room = Self::room(&owner, "stage").await;
        let code = soon(owner.handle.request(v2::CreateJoinCode {
            max_uses: 8,
            ..v2::CreateJoinCode::default()
        }))
        .await
        .expect("a join code")
        .code;
        (Self { server, room, code }, owner)
    }

    /// Makes one more voice room.
    async fn room(owner: &Seat, name: &str) -> u64 {
        soon(owner.handle.request(v2::CreateChannel {
            kind: ChannelKind::Voice as i32,
            name: name.to_owned(),
            ..v2::CreateChannel::default()
        }))
        .await
        .expect("a voice room")
        .id
    }

    /// A member who comes in with the join code.
    async fn member(&self, seed: u8, name: &str, sound: Option<SyntheticStreamAudio>) -> Seat {
        let mut seat = Seat::connect(
            seed,
            ServerRef::link(&self.server.link(None))
                .expect("a link")
                .with_display_name(name)
                .with_join_code(support::real::secret(&self.code)),
            sound,
        )
        .await;
        seat.wait(|state| state.channels.contains(self.room)).await;
        seat
    }
}

/// Replaces what the `@everyone` role grants and allows.
async fn set_everyone(
    owner: &Seat,
    permissions: impl FnOnce(Permissions) -> Permissions,
    limits: impl FnOnce(&mut v2::RoleLimits),
) {
    let state = owner.handle.state();
    let role = state
        .roles
        .get(state.everyone_role_id)
        .expect("the role every member has");
    let mut new_limits = role.limits.unwrap_or_default();
    limits(&mut new_limits);
    let granted = permissions(Permissions::from_bits_truncate(role.permissions));
    soon(owner.handle.request(v2::UpdateRole {
        role_id: role.id,
        base_revision: role.revision,
        permissions: Some(granted.bits()),
        limits: Some(new_limits),
        ..v2::UpdateRole::default()
    }))
    .await
    .expect("the owner changes the role");
}

/// One test of this file runs at a time: each plays and measures sound in
/// real time, and side by side they take the processor from each other
/// (see the same lock in `stream_sound.rs`).
static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn music_reaches_the_room_each_side_on_its_own_and_stops_when_asked() {
    let _alone = ALONE.lock().await;
    let sound = SyntheticStreamAudio::default();
    let (party, mut mila) = Party::start(230, 51, Some(sound.clone())).await;
    let side = Party::room(&mila, "side").await;
    let mut jonas = party.member(52, "Jonas", None).await;
    let mut ada = party.member(53, "Ada", None).await;
    ada.wait(|state| state.channels.contains(side)).await;
    mila.join(party.room).await;
    jonas.join(party.room).await;
    ada.join(side).await;

    // What can be shared as music: the system first. A client that lists
    // test patterns has no windows, and so no applications.
    let targets = soon(mila.video().music_targets()).await;
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].source, MusicSource::System);

    // Nothing to stop yet.
    assert_eq!(
        soon(mila.video().stop_music(mila.session)).await,
        Err(VideoError::NotSharing)
    );
    assert_eq!(sound.started(), 0);

    let mut changes = mila.reader.changes();
    let music = mila.share(MusicSource::System).await;
    assert_eq!(music.bitrate_bps, 96_000, "what the default limit leaves");
    assert_eq!(sound.last_scope(), Some(StreamAudioScope::System));
    assert_eq!((sound.started(), sound.running()), (1, 1));
    // A second one is refused: a session shares one.
    assert_eq!(
        soon(
            mila.video()
                .share_music(mila.session, MusicSource::Application { process_id: 4 })
        )
        .await,
        Err(VideoError::Busy)
    );
    assert_eq!(sound.started(), 1);

    // The room sees it as a track of its own kind, of Mila, linked to
    // nothing.
    let track = jonas.sees_music_of(mila.user_id).await;
    assert_eq!(Some(track), music.track_id);
    let listed = jonas.handle.state();
    let listed = listed.tracks.get(track).expect("the track is listed");
    assert_eq!(listed.kind, TrackKind::AuxAudio as i32);
    assert_eq!(listed.linked_track_id, 0);
    assert_eq!(listed.channel_id, party.room);

    // Jonas hears each tone on its own side, about as loud as it was
    // captured: no make-up gain and no gain control.
    jonas.hears().await;
    let played = jonas.listen(Duration::from_secs(1)).await;
    let (left, right) = (level(&played, 0, LEFT_HZ), level(&played, 1, RIGHT_HZ));
    for heard in [left, right] {
        assert!(
            (heard / f64::from(TONE) - 1.0).abs() < 0.3,
            "{left:.3} left, {right:.3} right, captured at {TONE}"
        );
    }
    let (left_leak, right_leak) = (level(&played, 0, RIGHT_HZ), level(&played, 1, LEFT_HZ));
    assert!(
        left_leak < 0.02 && right_leak < 0.02,
        "{left_leak:.4} of the right tone on the left, {right_leak:.4} of the left on the right"
    );
    // Music is not somebody speaking.
    assert!(jonas.handle.state().speaking.is_empty());
    // The one who shares does not hear it from the client, and the other
    // room does not hear it at all.
    mila.hears_nothing(Duration::from_millis(500)).await;
    ada.hears_nothing(Duration::from_millis(500)).await;
    let sent = mila
        .counters(|counters| counters.sound_packets_sent > 50)
        .await;
    assert_eq!(sent.sound_packets_unsent, 0);

    // Stopped: the capture ends, the track goes back, the room is silent,
    // and nothing says that it ended by itself.
    assert_eq!(soon(mila.video().stop_music(mila.session)).await, Ok(()));
    assert_eq!(gone(&mut changes).await, []);
    assert!(mila.handle.state().music.is_none());
    captures_stop(&sound).await;
    jonas.sees_no_music().await;
    ada.sees_no_music().await;
    jonas.goes_silent().await;
    assert_eq!(
        soon(mila.video().stop_music(mila.session)).await,
        Err(VideoError::NotSharing)
    );

    // And it starts again, from an application this time.
    let music = mila
        .share(MusicSource::Application { process_id: 77 })
        .await;
    assert_eq!(
        sound.last_scope(),
        Some(StreamAudioScope::ProcessTree { process_id: 77 })
    );
    assert_ne!(music.track_id, Some(track), "a new track");
    jonas.hears().await;
    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_listener_sets_the_music_of_a_member_apart_from_the_voice() {
    let _alone = ALONE.lock().await;
    let sound = SyntheticStreamAudio::default();
    let (party, mut mila) = Party::start(231, 54, Some(sound.clone())).await;
    let mut jonas = party.member(55, "Jonas", None).await;
    mila.join(party.room).await;
    jonas.join(party.room).await;
    mila.share(MusicSource::System).await;
    jonas.hears().await;
    let full = presence(&jonas.listen(Duration::from_secs(1)).await, 0, LEFT_HZ);
    let audio = jonas.audio();

    // Muting what Mila says leaves her music.
    audio
        .set_user_muted(jonas.session, mila.user_id, true)
        .expect("muted");
    tokio::time::sleep(ENDS_WITHIN).await;
    let played = jonas.listen(Duration::from_millis(600)).await;
    assert!(presence(&played, 0, LEFT_HZ) > HEARD, "the music goes on");
    audio
        .set_user_muted(jonas.session, mila.user_id, false)
        .expect("unmuted");

    // Her music is muted by itself, for Jonas only.
    assert!(!audio.state().music(jonas.session, mila.user_id).muted);
    audio
        .set_music_muted(jonas.session, mila.user_id, true)
        .expect("muted");
    assert!(audio.state().music(jonas.session, mila.user_id).muted);
    assert!(!audio.state().user(jonas.session, mila.user_id).muted);
    jonas.goes_silent().await;
    audio
        .set_music_muted(jonas.session, mila.user_id, false)
        .expect("unmuted");
    jonas.hears().await;

    // And turned down by itself: the slider at a half is well under half
    // as loud, and not silent.
    audio
        .set_music_volume(jonas.session, mila.user_id, 0.5)
        .expect("set");
    assert_eq!(audio.state().music(jonas.session, mila.user_id).volume, 0.5);
    tokio::time::sleep(ENDS_WITHIN).await;
    let quiet = presence(&jonas.listen(Duration::from_secs(1)).await, 0, LEFT_HZ);
    assert!(
        quiet > SILENT && quiet < full * 0.6,
        "{quiet:.4} at a half, {full:.4} at full volume"
    );
    // Not a number is refused.
    assert!(
        audio
            .set_music_volume(jonas.session, mila.user_id, f32::NAN)
            .is_err()
    );
    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn music_needs_the_right_keeps_to_the_limit_and_ends_when_the_right_is_taken() {
    let _alone = ALONE.lock().await;
    let sound = SyntheticStreamAudio::default();
    let (party, mut mila) = Party::start(232, 56, None).await;
    let mut jonas = party.member(57, "Jonas", Some(sound.clone())).await;
    mila.join(party.room).await;
    jonas.join(party.room).await;

    // Without the permission the server gives no track: nothing is
    // shared, nothing is captured any more, and nobody hears a thing.
    set_everyone(
        &mila,
        |granted| granted.difference(Permissions::USE_AUX_AUDIO),
        |_| {},
    )
    .await;
    jonas
        .wait(|state| {
            state.roles.get(state.everyone_role_id).is_some_and(|role| {
                !Permissions::from_bits_truncate(role.permissions)
                    .contains(Permissions::USE_AUX_AUDIO)
            })
        })
        .await;
    let refused = soon(
        jonas
            .video()
            .share_music(jonas.session, MusicSource::System),
    )
    .await;
    assert!(
        matches!(
            refused,
            Err(VideoError::Request(RequestError::PermissionDenied { .. }))
        ),
        "{refused:?}"
    );
    assert!(jonas.handle.state().music.is_none());
    captures_stop(&sound).await;
    assert!(mila.music_in_room().is_empty());
    mila.hears_nothing(Duration::from_millis(500)).await;

    // A limit that leaves too little for music leaves none.
    set_everyone(
        &mila,
        |granted| granted.union(Permissions::USE_AUX_AUDIO),
        |limits| limits.max_aux_audio_bitrate = 8,
    )
    .await;
    jonas
        .wait(|state| state.limits_in(party.room).max_aux_audio_bitrate == 8)
        .await;
    let started = sound.started();
    assert_eq!(
        soon(
            jonas
                .video()
                .share_music(jonas.session, MusicSource::System)
        )
        .await,
        Err(VideoError::Limit(LimitKind::MaxAuxAudioBitrate))
    );
    assert_eq!(sound.started(), started, "nothing was captured for it");

    // With the right, at what the limit leaves.
    set_everyone(
        &mila,
        |granted| granted,
        |limits| limits.max_aux_audio_bitrate = 32,
    )
    .await;
    jonas
        .wait(|state| state.limits_in(party.room).max_aux_audio_bitrate == 32)
        .await;
    let music = jonas.share(MusicSource::System).await;
    assert_eq!(music.bitrate_bps, 32_000);
    mila.sees_music_of(jonas.user_id).await;
    mila.hears().await;

    // The limit falls under what is sent: the music ends and says why.
    let mut changes = jonas.reader.changes();
    set_everyone(
        &mila,
        |granted| granted,
        |limits| limits.max_aux_audio_bitrate = 24,
    )
    .await;
    assert_eq!(
        ended_for(&mut changes).await,
        MusicEnd::Limit(LimitKind::MaxAuxAudioBitrate)
    );
    captures_stop(&sound).await;
    mila.sees_no_music().await;
    mila.goes_silent().await;

    // Shared again, and the right is taken: the server ends the track,
    // and the music ends with it.
    jonas.share(MusicSource::System).await;
    mila.hears().await;
    let mut changes = jonas.reader.changes();
    set_everyone(
        &mila,
        |granted| granted.difference(Permissions::USE_AUX_AUDIO),
        |_| {},
    )
    .await;
    assert_eq!(ended_for(&mut changes).await, MusicEnd::Unpublished);
    assert!(jonas.handle.state().music.is_none());
    captures_stop(&sound).await;
    mila.sees_no_music().await;
    mila.goes_silent().await;
    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn music_ends_with_its_room_and_with_what_it_was_taken_from() {
    let _alone = ALONE.lock().await;
    let sound = SyntheticStreamAudio::default();
    let (party, mut mila) = Party::start(233, 58, Some(sound.clone())).await;
    let mut jonas = party.member(59, "Jonas", None).await;
    mila.join(party.room).await;
    jonas.join(party.room).await;

    // A capture that does not start: nothing is shared, and the caller
    // hears why.
    sound.set_failing(Some(StreamAudioError::Unsupported));
    assert_eq!(
        soon(mila.video().share_music(mila.session, MusicSource::System)).await,
        Err(VideoError::Sound(SoundProblem::Capture(
            StreamAudioError::Unsupported
        )))
    );
    assert!(mila.handle.state().music.is_none());
    assert!(jonas.music_in_room().is_empty());
    sound.set_failing(None);

    // The application that played exits: the music ends by itself.
    mila.share(MusicSource::Application { process_id: 9 }).await;
    jonas.hears().await;
    let mut changes = mila.reader.changes();
    sound.end_running();
    assert_eq!(ended_for(&mut changes).await, MusicEnd::SourceEnded);
    assert!(mila.handle.state().music.is_none());
    captures_stop(&sound).await;
    jonas.sees_no_music().await;
    jonas.goes_silent().await;

    // Mila leaves the room: the music does not stay there without her.
    mila.share(MusicSource::System).await;
    jonas.hears().await;
    let mut changes = mila.reader.changes();
    soon(mila.handle.leave_voice()).await.expect("left");
    assert_eq!(ended_for(&mut changes).await, MusicEnd::LeftRoom);
    assert!(mila.handle.state().music.is_none());
    captures_stop(&sound).await;
    jonas.sees_no_music().await;
    jonas.goes_silent().await;
    // Outside a room there is nowhere to share it.
    assert_eq!(
        soon(mila.video().share_music(mila.session, MusicSource::System)).await,
        Err(VideoError::NotInRoom)
    );
    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn music_does_not_come_back_with_the_connection_and_starts_again_when_asked() {
    let _alone = ALONE.lock().await;
    let server = RoomServer::start(63, "Night Shift");
    let sound = SyntheticStreamAudio::default();
    let link = || ServerRef::link(&server.link()).expect("a link");
    let mut mila = Seat::connect(64, link(), Some(sound.clone())).await;
    let mut jonas = Seat::connect(65, link(), None).await;
    mila.join(LOBBY).await;
    jonas.join(LOBBY).await;

    mila.share(MusicSource::System).await;
    jonas.hears().await;

    // A member the server muted sends nothing, music included: the
    // packets stay here.
    server.server_mute(mila.user_id, true);
    mila.wait(|state| state.me.server_muted).await;
    let before = mila.counters(|_| true).await;
    mila.counters(|counters| counters.sound_packets_unsent > before.sound_packets_unsent + 20)
        .await;
    let held = mila.counters(|_| true).await.sound_packets_sent;
    jonas.goes_silent().await;
    assert_eq!(mila.counters(|_| true).await.sound_packets_sent, held);
    server.server_mute(mila.user_id, false);
    jonas.hears().await;

    // Every connection is closed with a code that asks to come back.
    let mut changes = mila.reader.changes();
    let first_session = mila.handle.state().server_session_id;
    server.close_all(CloseCode::ServerShutdown);
    assert_eq!(ended_for(&mut changes).await, MusicEnd::Disconnected);
    captures_stop(&sound).await;

    // Both are back in the room, and nobody shares music: the row is
    // gone, the capture is stopped, and the server was asked for nothing.
    mila.wait(|state| state.server_session_id != first_session)
        .await;
    mila.in_room(LOBBY).await;
    jonas.in_room(LOBBY).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    for seat in [&mila, &jonas] {
        let state = seat.handle.state();
        assert_eq!(state.connection, ConnectionState::Connected);
        assert!(state.music.is_none(), "no music came back");
        assert!(music_of(&state).is_empty(), "the room lists none");
    }
    assert!(server.sound_tracks(mila.user_id).is_empty());
    assert_eq!((sound.started(), sound.running()), (1, 0));
    jonas.hears_nothing(Duration::from_millis(500)).await;

    // Asked again, it plays as before.
    mila.share(MusicSource::System).await;
    assert_eq!((sound.started(), sound.running()), (2, 1));
    jonas.sees_music_of(mila.user_id).await;
    jonas.hears().await;
    assert_eq!(soon(mila.video().stop_music(mila.session)).await, Ok(()));
    captures_stop(&sound).await;
    server.shutdown().await;
}
