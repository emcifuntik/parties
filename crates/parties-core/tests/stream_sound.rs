//! The sound of a shared screen, end to end against the real server, in
//! process: one engine shares a test pattern with a synthetic sound (a
//! tone of its own on each channel), others are in the room, and what
//! their virtual speakers were handed is checked for those tones.
//!
//! No device of the machine is opened: every engine runs on the virtual
//! devices of `parties-audio`, the test patterns and the software codecs,
//! and the sound of the share comes from
//! `parties_video::stream_audio::SyntheticStreamAudio`.
//!
//! No test compares samples: between the capture and the speakers lie a
//! lossy codec, a jitter buffer and two clocks. What survives them is the
//! energy at the frequency that was sent, on the channel it was sent on.
//!
//! These run in real time, in debug builds, on machines that may be busy
//! with anything else: a thread may wake late, and then a tone has a gap
//! or a picture comes late. So nothing here asks a stretch of a fixed
//! length to be clean:
//!
//! - What has to happen (a tone is heard at its level, the speakers fall
//!   silent, a count stands still) is waited for, a stretch at a time,
//!   with a bound of seconds. A level is read as the middle of its pieces
//!   of 50 ms, which a gap here and there does not move.
//! - Where a picture is placed against its sound is read from the stamps
//!   the pipeline puts on the picture ([`parties_video::DisplayFrame`]):
//!   when it is meant to be shown, and when its sound is played. A
//!   picture is never shown before its sound; most are shown with it.
//!   How late they reach the slot on this machine is printed.
//!
//! They run one at a time ([`ALONE`]).

mod support;

use core::f64::consts::TAU;
use core::time::Duration;
use std::sync::Arc;

use parties_audio::device::virtual_device::VirtualBackend;
use parties_core::video::{Codec, Scale};
use parties_core::{
    AudioControl, Connect, ServerRef, SessionHandle, SessionId, SessionReader, SessionState,
    ShareKind, SharePhase, ShareSettings, ShareSound, ShareSource, SoundProblem, SyntheticPattern,
    VideoControl, VideoCounters, VideoHost, VoiceDiagnostics, WatchState,
};
use parties_identity::JoinLink;
use parties_proto::v2::{self, ChannelKind};
use parties_testkit::relay::{ImpairedRelay, LinkImpairment};
use parties_video::clock::{now_us, wire_ms};
use parties_video::stream_audio::{
    StreamAudioError, StreamAudioScope, SyntheticStreamAudio, SyntheticTone, TonePulse,
};
use support::real::RealServer;
use support::{Client, soon, wait_for};

/// The tone of the left channel of the shared sound.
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
/// phase moved between two pieces (a frame was concealed or left out),
/// and it falls with every piece that does not hold the tone.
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

/// The amplitude of the component of `hz` on one channel, as the middle
/// of the pieces of 50 ms: a piece that a late thread left silent, or
/// whose tone a concealed frame moved, does not change it while most
/// pieces hold the tone.
fn steady(stereo: &[f32], channel: usize, hz: f64) -> f64 {
    let mut pieces: Vec<f64> = stereo
        .chunks_exact(2 * 2_400)
        .map(|piece| level(piece, channel, hz))
        .collect();
    if pieces.is_empty() {
        return 0.0;
    }
    pieces.sort_by(f64::total_cmp);
    pieces[pieces.len() / 2]
}

/// Whether nothing of the shared sound is in what was played.
fn silent(stereo: &[f32]) -> bool {
    !stereo.is_empty()
        && [(0, LEFT_HZ), (1, RIGHT_HZ), (0, RIGHT_HZ), (1, LEFT_HZ)]
            .iter()
            .all(|&(channel, hz)| level(stereo, channel, hz) < SILENT)
        && peak(stereo) < 0.02
}

/// The largest sample of what was played.
fn peak(stereo: &[f32]) -> f32 {
    stereo
        .iter()
        .fold(0.0, |peak, sample| peak.max(sample.abs()))
}

fn pattern() -> ShareSource {
    ShareSource::Synthetic(SyntheticPattern {
        kind: ShareKind::Screen,
        width: 320,
        height: 180,
        fps: 30,
        detail: 0,
    })
}

fn settings(audio: bool) -> ShareSettings {
    ShareSettings {
        scale: Scale::Full,
        max_height: None,
        fps: 30,
        bitrate_bps: 1_000_000,
        codec: Codec::Av1,
        audio,
    }
}

/// A member with virtual speakers, and a capture of the sound of what it
/// shares when it has one.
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
        let own = self.handle.state().server_session_id;
        self.wait(|state| {
            state
                .voice_states
                .get(own)
                .is_some_and(|voice| voice.channel_id == room)
        })
        .await;
        let mut audio = self.audio();
        soon(audio.wait_for(|state| state.running && state.output.active.is_some())).await;
    }

    async fn wait(&mut self, wanted: impl FnMut(&SessionState) -> bool) -> Arc<SessionState> {
        wait_for(&mut self.reader, wanted).await
    }

    /// Shares the pattern and returns its track. With `audio` the share
    /// has the sound of its capture.
    async fn share(&mut self, audio: bool) -> u32 {
        soon(self.video().share(self.session, pattern(), settings(audio)))
            .await
            .expect("the share goes live");
        let state = self.handle.state();
        let share = state.shares.get(ShareKind::Screen).expect("the share");
        assert_eq!(share.phase, SharePhase::Live);
        share.track_id.expect("a live share has its track")
    }

    /// Waits until the sound of the share is sent, and returns its track.
    async fn sound_is_on(&mut self, screen: u32) -> u32 {
        let state = self
            .wait(|state| {
                state
                    .shares
                    .get(ShareKind::Screen)
                    .is_some_and(|share| share.sound == ShareSound::On)
                    && state
                        .streams
                        .get(screen)
                        .is_some_and(|stream| stream.audio_track.is_some())
            })
            .await;
        state
            .streams
            .get(screen)
            .and_then(|stream| stream.audio_track)
            .expect("the stream has its sound")
    }

    /// Watches a stream, once it lists its sound.
    async fn watch(&mut self, screen: u32) {
        self.wait(|state| {
            state
                .streams
                .get(screen)
                .is_some_and(|stream| stream.audio_track.is_some())
        })
        .await;
        soon(self.video().watch(self.session, screen))
            .await
            .expect("the server confirms the subscription");
        self.wait(|state| {
            state
                .streams
                .get(screen)
                .is_some_and(|stream| stream.watch == WatchState::Watching)
        })
        .await;
    }

    /// What the virtual speakers are handed during `time`, from now.
    async fn listen(&self, time: Duration) -> Vec<f32> {
        let _ = self.devices.take_played();
        tokio::time::sleep(time).await;
        self.devices.take_played()
    }

    /// Waits until the speakers play both tones of the shared sound.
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

    /// Waits for a second of what the speakers play that satisfies
    /// `wanted`, and returns it.
    async fn hears_a_second(&self, wanted: impl Fn(&[f32]) -> bool) -> Vec<f32> {
        soon(async {
            loop {
                let played = self.listen(Duration::from_secs(1)).await;
                if wanted(&played) {
                    return played;
                }
            }
        })
        .await
    }

    /// Waits until the speakers play nothing of the shared sound for
    /// `time`: what was on its way has run out.
    async fn falls_silent(&self, time: Duration) {
        soon(async { while !silent(&self.listen(time).await) {} }).await;
    }

    /// Checks that nothing of the shared sound is played for `time`.
    async fn hears_nothing(&self, time: Duration) {
        let played = self.listen(time).await;
        assert!(!played.is_empty(), "the speakers run");
        for (channel, hz) in [(0, LEFT_HZ), (1, RIGHT_HZ), (0, RIGHT_HZ), (1, LEFT_HZ)] {
            let level = level(&played, channel, hz);
            assert!(level < SILENT, "{hz} Hz on channel {channel}: {level:.4}");
        }
        assert!(peak(&played) < 0.02, "a peak of {}", peak(&played));
    }

    fn voice(&self) -> VoiceDiagnostics {
        self.client.reader(self.session).voice_diagnostics()
    }

    /// Waits for a sample of the voice diagnostics that satisfies
    /// `wanted`.
    async fn voice_when(&self, wanted: impl Fn(&VoiceDiagnostics) -> bool) -> VoiceDiagnostics {
        let mut reader = self.client.reader(self.session);
        soon(async {
            loop {
                let sample = reader.voice_diagnostics();
                if wanted(&sample) {
                    return sample;
                }
                reader
                    .voice_diagnostics_changed()
                    .await
                    .expect("the session is alive");
            }
        })
        .await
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

    /// Waits until the frames this session got stand still: what was on
    /// its way has arrived.
    async fn frames_settle(&self) -> VideoCounters {
        let counts =
            |counters: &VideoCounters| (counters.frames_received, counters.frames_unsubscribed);
        soon(async {
            let mut last = self.handle.video_diagnostics().counters;
            loop {
                tokio::time::sleep(Duration::from_millis(400)).await;
                let now = self.handle.video_diagnostics().counters;
                if counts(&now) == counts(&last) {
                    return now;
                }
                last = now;
            }
        })
        .await
    }

    /// How many sessions watch the user's share, as the server says.
    async fn viewers(&mut self, screen: u32, wanted: u32) {
        self.wait(|state| {
            state
                .streams
                .get(screen)
                .is_some_and(|stream| stream.viewers == Some(wanted))
        })
        .await;
    }
}

/// A server with an owner who shares, and a voice room.
struct Party {
    server: RealServer,
    room: u64,
    code: String,
}

impl Party {
    /// Starts a server; the owner comes in with the claim, makes a voice
    /// room and a join code for the others. The owner's host captures
    /// `sound` for what it shares.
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
        let room = soon(owner.handle.request(v2::CreateChannel {
            kind: ChannelKind::Voice as i32,
            name: "stage".to_owned(),
            ..v2::CreateChannel::default()
        }))
        .await
        .expect("a voice room")
        .id;
        let code = soon(owner.handle.request(v2::CreateJoinCode {
            max_uses: 8,
            ..v2::CreateJoinCode::default()
        }))
        .await
        .expect("a join code")
        .code;
        (Self { server, room, code }, owner)
    }

    /// A member who comes in with the join code, through `link`.
    async fn member_through(&self, seed: u8, name: &str, link: &JoinLink) -> Seat {
        let mut seat = Seat::connect(
            seed,
            ServerRef::link(link)
                .expect("a link")
                .with_display_name(name)
                .with_join_code(support::real::secret(&self.code)),
            None,
        )
        .await;
        seat.wait(|state| state.channels.contains(self.room)).await;
        seat
    }

    async fn member(&self, seed: u8, name: &str) -> Seat {
        self.member_through(seed, name, &self.server.link(None))
            .await
    }

    /// A link to the server by way of a relay in front of it.
    fn link_through(&self, relay: &ImpairedRelay) -> JoinLink {
        format!(
            "parties://{}#h={}",
            relay.front_addr(),
            parties_identity::KeyHash::of(&self.server.key.public_key())
        )
        .parse()
        .expect("a join link")
    }
}

/// A share with sound, a viewer of it, and a member of the room who does
/// not watch.
async fn shared(seed: u8) -> (Party, Seat, Seat, Seat, u32, SyntheticStreamAudio) {
    let sound = SyntheticStreamAudio::default();
    let (party, mut mila) = Party::start(seed, 41, Some(sound.clone())).await;
    let mut jonas = party.member(42, "Jonas").await;
    let mut ada = party.member(43, "Ada").await;
    for seat in [&mut mila, &mut jonas, &mut ada] {
        seat.join(party.room).await;
    }
    let screen = mila.share(true).await;
    mila.sound_is_on(screen).await;
    (party, mila, jonas, ada, screen, sound)
}

/// One test of this file runs at a time. Each plays and measures sound in
/// real time, and most of them encode and decode video in software beside
/// it: side by side they take the processor from each other, and what is
/// measured then is the machine, not the path (the tones under loss are
/// held at 67% to 97% of their level alone, and fell to 55% beside the
/// others on a busy machine, under the 60% the test asks for).
static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_sound_of_a_share_reaches_who_watches_it_each_side_on_its_own() {
    let _alone = ALONE.lock().await;
    let (party, mila, mut jonas, ada, screen, sound) = shared(220).await;
    // The capture is that of the screen: the system mix.
    assert_eq!(sound.last_scope(), Some(StreamAudioScope::System));
    assert_eq!((sound.started(), sound.running()), (1, 1));

    // The sound is a track of its own, linked to the share's, and the
    // stream says so to everybody in the room.
    let state = jonas
        .wait(|state| {
            state
                .streams
                .get(screen)
                .is_some_and(|stream| stream.audio_track.is_some())
        })
        .await;
    let audio_track = state
        .streams
        .get(screen)
        .and_then(|stream| stream.audio_track)
        .expect("the sound");
    let track = state.tracks.get(audio_track).expect("the track is listed");
    assert_eq!(track.kind, v2::TrackKind::ScreenAudio as i32);
    assert_eq!(track.linked_track_id, screen);

    // Nobody watches: the sound is sent and reaches nobody.
    mila.counters(|counters| counters.sound_packets_sent > 25)
        .await;
    jonas.hears_nothing(Duration::from_millis(500)).await;
    assert_eq!(jonas.voice().received, 0);

    // Jonas watches: his speakers get each tone on its own side.
    jonas.watch(screen).await;
    jonas.hears().await;
    // No make-up gain and no gain control: what was captured, give or
    // take the codec. Stereo stays stereo: next to nothing of the other
    // side's tone.
    let as_captured = |played: &[f32]| {
        let (left, right) = (steady(played, 0, LEFT_HZ), steady(played, 1, RIGHT_HZ));
        let (left_leak, right_leak) = (steady(played, 0, RIGHT_HZ), steady(played, 1, LEFT_HZ));
        println!(
            "{left:.3} left, {right:.3} right, captured at {TONE}; {left_leak:.4} and \
             {right_leak:.4} of the other side's tone"
        );
        [left, right]
            .iter()
            .all(|side| (side / f64::from(TONE) - 1.0).abs() < 0.25)
            && left_leak < 0.02
            && right_leak < 0.02
    };
    jonas.hears_a_second(as_captured).await;
    let heard = jonas.voice_when(|sample| sample.played > 50).await;
    assert_eq!(heard.unknown_sender, 0);

    // Ada is in the room and does not watch: the server sends her no
    // datagram of the sound, and her speakers stay silent.
    ada.hears_nothing(Duration::from_millis(500)).await;
    let unheard = ada.voice();
    assert_eq!(
        (unheard.received, unheard.unknown_sender, unheard.played),
        (0, 0, 0),
        "{unheard:?}"
    );

    // Mila shares it and does not hear it from the client.
    mila.hears_nothing(Duration::from_millis(500)).await;
    let own = mila.voice();
    assert_eq!((own.received, own.unknown_sender), (0, 0), "{own:?}");
    let sent = mila.handle.video_diagnostics().counters;
    assert!(sent.sound_packets_sent > 100, "{sent:?}");
    assert_eq!(sent.sound_frames_dropped, 0, "{sent:?}");
    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_sound_goes_on_while_the_pictures_are_off_and_stops_with_the_watching() {
    let _alone = ALONE.lock().await;
    let (party, mut mila, mut jonas, _ada, screen, sound) = shared(221).await;
    jonas.watch(screen).await;
    jonas.hears().await;
    mila.viewers(screen, 1).await;
    let frames = jonas
        .video()
        .frames(jonas.session, screen)
        .expect("a watched stream has a picture slot");
    soon(async {
        while frames.latest().is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;

    // The window shows something else: the pictures go, the sound stays.
    soon(jonas.video().set_pictures(jonas.session, screen, false))
        .await
        .expect("the pictures are off");
    assert!(jonas.video().frames(jonas.session, screen).is_none());
    let state = jonas
        .wait(|state| {
            state
                .streams
                .get(screen)
                .is_some_and(|stream| !stream.pictures)
        })
        .await;
    assert_eq!(
        state.streams.get(screen).map(|stream| stream.watch),
        Some(WatchState::Watching),
        "the stream is watched as before"
    );
    // What was on its way is let through, however long that takes here;
    // then no frame arrives, whole or turned away, while the sound is
    // played on.
    let before = jonas.frames_settle().await;
    let played_before = jonas.voice().played;
    jonas
        .hears_a_second(|played| {
            steady(played, 0, LEFT_HZ) > HEARD && steady(played, 1, RIGHT_HZ) > HEARD
        })
        .await;
    let after = jonas.handle.video_diagnostics().counters;
    assert_eq!(
        (after.frames_received, after.frames_unsubscribed),
        (before.frames_received, before.frames_unsubscribed),
        "no frame is sent to a viewer that only listens"
    );
    jonas
        .voice_when(|sample| sample.played > played_before + 30)
        .await;
    // The one who shares still counts the viewer.
    assert_eq!(
        mila.handle
            .state()
            .streams
            .get(screen)
            .and_then(|stream| stream.viewers),
        Some(1)
    );

    // Back in view: the pictures come back in a new slot, from a
    // keyframe, and the sound never stopped.
    soon(jonas.video().set_pictures(jonas.session, screen, true))
        .await
        .expect("the pictures are on");
    let frames = jonas
        .video()
        .frames(jonas.session, screen)
        .expect("the picture slot is back");
    soon(async {
        while frames.latest().is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let received = jonas.handle.video_diagnostics().counters.frames_received;
    jonas
        .counters(|counters| counters.frames_received > received + 10)
        .await;
    jonas.hears().await;

    // Jonas stops watching: the sound stops.
    soon(jonas.video().unwatch(jonas.session, screen))
        .await
        .expect("unwatched");
    jonas.falls_silent(Duration::from_millis(600)).await;
    mila.viewers(screen, 0).await;

    // He watches again, and the share ends: the sound ends with it.
    jonas.watch(screen).await;
    jonas.hears().await;
    soon(mila.video().stop_share(mila.session, ShareKind::Screen))
        .await
        .expect("stopped");
    jonas.falls_silent(Duration::from_millis(600)).await;
    jonas.wait(|state| state.streams.is_empty()).await;
    // The capture ended with the share.
    soon(async {
        while sound.running() != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_volume_scales_the_sound_and_mute_and_deafen_silence_it() {
    let _alone = ALONE.lock().await;
    let (party, mila, mut jonas, _ada, screen, _sound) = shared(222).await;
    jonas.watch(screen).await;
    jonas.hears().await;
    let unity = steady(
        &jonas
            .hears_a_second(|played| steady(played, 0, LEFT_HZ) > HEARD)
            .await,
        0,
        LEFT_HZ,
    );

    // Half the slider: the curve of the volume, which follows loudness.
    jonas
        .audio()
        .set_stream_volume(jonas.session, mila.user_id, 0.5)
        .expect("a volume");
    assert!(
        (jonas
            .audio()
            .state()
            .stream(jonas.session, mila.user_id)
            .volume
            - 0.5)
            .abs()
            < 1e-6
    );
    let gain = f64::from(parties_audio::constants::volume_position_to_gain(0.5));
    jonas
        .hears_a_second(|played| {
            let half = steady(played, 0, LEFT_HZ);
            println!("{half:.4} at half, {unity:.4} at unity, a gain of {gain:.3}");
            (half / (unity * gain) - 1.0).abs() < 0.2
        })
        .await;
    // The voice of the member is another matter: its volume is untouched.
    assert!(
        (jonas
            .audio()
            .state()
            .user(jonas.session, mila.user_id)
            .volume
            - 1.0)
            .abs()
            < 1e-6
    );
    // And twice as loud as unity allows.
    jonas
        .audio()
        .set_stream_volume(jonas.session, mila.user_id, 2.0)
        .expect("a volume");
    jonas
        .hears_a_second(|played| steady(played, 0, LEFT_HZ) > unity * 1.6)
        .await;
    jonas
        .audio()
        .set_stream_volume(jonas.session, mila.user_id, 1.0)
        .expect("a volume");

    // Muted for this user: silent, and the datagrams are not decoded.
    jonas
        .audio()
        .set_stream_muted(jonas.session, mila.user_id, true)
        .expect("muted");
    let muted_before = jonas.voice().muted;
    jonas
        .voice_when(|sample| sample.muted > muted_before + 20)
        .await;
    jonas.falls_silent(Duration::from_millis(500)).await;
    jonas
        .audio()
        .set_stream_muted(jonas.session, mila.user_id, false)
        .expect("unmuted");
    jonas.hears().await;

    // Deafened: no stream either. The server stops sending the sound.
    assert_eq!(soon(jonas.handle.set_deafened(true)).await, Ok(()));
    jonas.falls_silent(Duration::from_millis(600)).await;
    let deafened = jonas.voice();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        jonas.voice().received,
        deafened.received,
        "a deafened viewer is sent no sound"
    );
    assert_eq!(soon(jonas.handle.set_deafened(false)).await, Ok(()));
    jonas.hears().await;
    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stream_that_is_neither_seen_nor_heard_costs_nothing() {
    let _alone = ALONE.lock().await;
    let sound = SyntheticStreamAudio::default();
    let (party, mut mila) = Party::start(223, 41, Some(sound.clone())).await;
    let mut jonas = party.member(42, "Jonas").await;
    for seat in [&mut mila, &mut jonas] {
        seat.join(party.room).await;
    }

    // A share without sound: no capture, and no track of it.
    let screen = mila.share(false).await;
    assert_eq!(sound.started(), 0);
    let state = jonas.wait(|state| state.streams.contains(screen)).await;
    assert_eq!(
        state
            .streams
            .get(screen)
            .and_then(|stream| stream.audio_track),
        None
    );
    soon(jonas.video().watch(jonas.session, screen))
        .await
        .expect("watched");
    mila.viewers(screen, 1).await;

    // Its pictures go off: there is nothing left to send, and the
    // subscription is given back. The stream is watched all the same.
    soon(jonas.video().set_pictures(jonas.session, screen, false))
        .await
        .expect("the pictures are off");
    mila.viewers(screen, 0).await;
    let state = jonas.handle.state();
    assert_eq!(
        state.streams.get(screen).map(|stream| stream.watch),
        Some(WatchState::Watching)
    );
    let before = jonas.frames_settle().await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    let after = jonas.handle.video_diagnostics().counters;
    assert_eq!(
        (after.frames_received, after.frames_unsubscribed),
        (before.frames_received, before.frames_unsubscribed)
    );
    assert_eq!(jonas.voice().received, 0);

    // The next share has its sound: the viewer who watches it with the
    // pictures off is subscribed for the sound alone, and hears it.
    soon(mila.video().stop_share(mila.session, ShareKind::Screen))
        .await
        .expect("stopped");
    mila.wait(|state| state.shares.is_empty()).await;
    // At once: the server's budget for joins (one a second, five at
    // once) may refuse the sound's track for now, and it is asked for
    // again, not given up.
    let screen = mila.share(true).await;
    mila.sound_is_on(screen).await;
    assert_eq!((sound.started(), sound.running()), (1, 1));
    jonas.watch(screen).await;
    mila.viewers(screen, 1).await;
    soon(jonas.video().set_pictures(jonas.session, screen, false))
        .await
        .expect("the pictures are off");
    jonas.hears().await;
    mila.viewers(screen, 1).await;
    let before = jonas.frames_settle().await;
    jonas.hears().await;
    let listening = jonas.handle.video_diagnostics().counters;
    assert_eq!(
        (listening.frames_received, listening.frames_unsubscribed),
        (before.frames_received, before.frames_unsubscribed),
        "the sound alone"
    );

    // Muted, with the pictures off: again nothing is asked for.
    jonas
        .audio()
        .set_stream_muted(jonas.session, mila.user_id, true)
        .expect("muted");
    mila.viewers(screen, 0).await;
    jonas
        .audio()
        .set_stream_muted(jonas.session, mila.user_id, false)
        .expect("unmuted");
    mila.viewers(screen, 1).await;
    jonas.hears().await;
    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_goes_on_without_the_sound_it_cannot_have() {
    let _alone = ALONE.lock().await;
    // A capture that does not start.
    let broken = SyntheticStreamAudio::failing(StreamAudioError::Failed("no device".into()));
    let (party, mut mila) = Party::start(224, 41, Some(broken.clone())).await;
    let mut jonas = party.member(42, "Jonas").await;
    for seat in [&mut mila, &mut jonas] {
        seat.join(party.room).await;
    }
    let screen = mila.share(true).await;
    let state = mila
        .wait(|state| {
            state
                .shares
                .get(ShareKind::Screen)
                .is_some_and(|share| matches!(share.sound, ShareSound::Unavailable(_)))
        })
        .await;
    let share = state.shares.get(ShareKind::Screen).expect("the share");
    assert_eq!(
        share.sound,
        ShareSound::Unavailable(SoundProblem::Capture(StreamAudioError::Failed(
            "no device".into()
        )))
    );
    assert_eq!(share.phase, SharePhase::Live);
    assert!(!share.audio());
    // The pictures flow, and the room has no track of a sound. Jonas
    // watches once his session knows of the stream: the server tells the
    // room of a share after it told the one who shares.
    jonas.wait(|state| state.streams.contains(screen)).await;
    soon(jonas.video().watch(jonas.session, screen))
        .await
        .expect("watched");
    jonas
        .counters(|counters| counters.frames_received > 10)
        .await;
    let state = jonas.handle.state();
    assert_eq!(
        state
            .streams
            .get(screen)
            .and_then(|stream| stream.audio_track),
        None
    );
    assert!(
        state
            .tracks
            .iter()
            .all(|(_, track)| track.kind != v2::TrackKind::ScreenAudio as i32)
    );

    // The capture works again: the next share has its sound.
    broken.set_failing(None);
    soon(mila.video().stop_share(mila.session, ShareKind::Screen))
        .await
        .expect("stopped");
    mila.wait(|state| state.shares.is_empty()).await;
    // At once: the server's budget for joins (one a second, five at
    // once) may refuse the sound's track for now, and it is asked for
    // again, not given up.
    let screen = mila.share(true).await;
    mila.sound_is_on(screen).await;
    jonas.watch(screen).await;
    jonas.hears().await;
    soon(mila.video().stop_share(mila.session, ShareKind::Screen))
        .await
        .expect("stopped");

    // A client without a capture at all says so, and shares.
    let mut ada = party.member(43, "Ada").await;
    ada.join(party.room).await;
    let screen = ada.share(true).await;
    let state = ada
        .wait(|state| {
            state
                .shares
                .get(ShareKind::Screen)
                .is_some_and(|share| matches!(share.sound, ShareSound::Unavailable(_)))
        })
        .await;
    assert_eq!(
        state
            .shares
            .get(ShareKind::Screen)
            .map(|share| share.sound.clone()),
        Some(ShareSound::Unavailable(SoundProblem::NoCapture))
    );
    assert!(state.streams.contains(screen));
    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn loss_and_reordering_leave_the_sound_of_a_stream_flowing() {
    let _alone = ALONE.lock().await;
    let sound = SyntheticStreamAudio::default();
    let (party, mut mila) = Party::start(225, 41, Some(sound.clone())).await;
    // Jonas reaches the server through a relay that loses a twentieth of
    // the packets in each direction and delays the rest by 20 to 60 ms,
    // which puts packets that are 20 ms apart out of order.
    let relay = ImpairedRelay::start(party.server.address, 9).expect("a relay on loopback");
    let mut jonas = party
        .member_through(42, "Jonas", &party.link_through(&relay))
        .await;
    for seat in [&mut mila, &mut jonas] {
        seat.join(party.room).await;
    }
    let screen = mila.share(true).await;
    mila.sound_is_on(screen).await;
    jonas.watch(screen).await;
    jonas.hears().await;
    relay.set_both(LinkImpairment::impair(0.05, 20, 40, 0.0));

    // For a while, not for a moment: the tones are held, each on its
    // side. Frames that were lost or came too late are concealed, which
    // moves the phase of a tone: so the tone is looked for in pieces of
    // 50 ms, and a piece holds it when both sides have it at its level.
    // Five seconds' worth of such pieces within thirty seconds: a piece
    // this machine left without sound says nothing of the path, and the
    // pieces that hold the tone say that it flows on. The sides never
    // mix.
    const WANTED: usize = 100;
    let mut held = 0;
    let mut listened = 0;
    while held < WANTED {
        assert!(
            listened < 30,
            "the tones were held in {held} pieces of 50 ms in {listened} seconds"
        );
        listened += 1;
        let played = jonas.listen(Duration::from_secs(1)).await;
        assert!(
            presence(&played, 0, RIGHT_HZ) < 0.03 && presence(&played, 1, LEFT_HZ) < 0.03,
            "the sides mixed"
        );
        held += played
            .chunks_exact(2 * 2_400)
            .filter(|piece| {
                level(piece, 0, LEFT_HZ) > 0.6 * f64::from(TONE)
                    && level(piece, 1, RIGHT_HZ) > 0.6 * f64::from(TONE)
            })
            .count();
    }
    println!(
        "under loss and reordering the tones were held in {held} pieces of 50 ms in {listened} \
         seconds"
    );
    // The network did what it was told, and the receiver saw it.
    assert!(relay.downlink_stats().dropped() > 0);
    let seen = jonas
        .voice_when(|sample| sample.lost > 0 && sample.late > 0 && sample.played > 200)
        .await;
    assert!(seen.lost < seen.received / 4, "{seen:?}");
    assert!(jonas.handle.state().connection.is_connected());

    // The buffer did not grow: when the share ends, what is left to play
    // is the delay of the path and of a jitter buffer that is at most
    // 320 ms deep, not seconds of sound that piled up. The speakers fall
    // silent well within two seconds and a half on any machine.
    let stopped = tokio::time::Instant::now();
    soon(mila.video().stop_share(mila.session, ShareKind::Screen))
        .await
        .expect("stopped");
    jonas.falls_silent(Duration::from_millis(600)).await;
    let silent_after = stopped.elapsed();
    assert!(
        silent_after < Duration::from_millis(3_100),
        "silent {silent_after:?} after the share ended"
    );
    party.server.shutdown().await;
}

/// The middle value of `values`.
fn median(mut values: Vec<i64>) -> i64 {
    assert!(!values.is_empty(), "nothing to take the middle of");
    values.sort_unstable();
    values[values.len() / 2]
}

/// The period of the pulsed tone: it sounds for the first 100 ms of every
/// second of the clock the capture time of a picture is read from, so the
/// start of a burst in what a viewer played says when it was captured.
const PERIOD_US: i64 = 1_000_000;

fn pulsed() -> SyntheticStreamAudio {
    SyntheticStreamAudio::new(SyntheticTone {
        pulse: Some(TonePulse {
            period_us: PERIOD_US,
            on_us: 100_000,
        }),
        ..SyntheticTone::DEFAULT
    })
}

/// What a viewer got of a stream while it was measured.
#[derive(Debug, Default)]
struct Measured {
    /// For every burst of the tone: the milliseconds from its capture to
    /// the output device.
    sound_ms: Vec<i64>,
    /// For every picture: the milliseconds from its capture to the picture
    /// slot the window reads, as the pipeline stamped it when it put the
    /// picture there.
    picture_ms: Vec<i64>,
    /// For every picture: the milliseconds from its capture to the moment
    /// the pipeline meant it to be shown from (its stamp `due_us`): what
    /// the pipeline decided, before a busy machine made it late.
    due_ms: Vec<i64>,
    /// For every picture that keeps time with its sound: the
    /// milliseconds from the moment its sound is handed to the output
    /// device to the moment it is meant to be shown, both as the pipeline
    /// stamped them. Negative: meant to be shown before its sound.
    placed_ms: Vec<i64>,
    /// For every burst: how long after the pictures captured with it
    /// reached the slot it reached the output device, in milliseconds.
    /// Negative: the sound was first.
    offsets_ms: Vec<i64>,
}

/// The middle of `values` and the two ends, as text.
fn spread(values: &[i64]) -> String {
    if values.is_empty() {
        return "none".to_owned();
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    format!(
        "median {} (from {} to {}, {} values)",
        sorted[sorted.len() / 2],
        sorted[0],
        sorted[sorted.len() - 1],
        sorted.len()
    )
}

impl Measured {
    fn report(&self, what: &str) {
        println!(
            "{what}: sound {} ms from capture to the output device; pictures {} ms from capture \
             to the slot, meant for {} ms; meant to be shown {} ms after their sound; the sound \
             after its pictures by {} ms: {:?}",
            spread(&self.sound_ms),
            spread(&self.picture_ms),
            spread(&self.due_ms),
            spread(&self.placed_ms),
            spread(&self.offsets_ms),
            self.offsets_ms
        );
    }
}

/// Measures what `seat` gets of a watched stream for `seconds`: what its
/// virtual speakers are handed, with the time each piece was handed over,
/// and the pictures that reach the slot the window reads, with the times
/// the pipeline stamped on them. The capture times are read from the
/// clock of this process, which the sharer's engine stamps with too: a
/// test can know them, a viewer cannot.
async fn measure(seat: &Seat, slot: &parties_video::LatestFrame, seconds: i64) -> Measured {
    let _ = seat.devices.take_played();
    let mut pieces: Vec<(i64, Vec<f32>)> = Vec::new();
    // The pictures that were seen in the slot: a picture this loop did
    // not look at in time is passed over, which changes no stamp.
    let mut pictures: Vec<Arc<parties_video::DisplayFrame>> = Vec::new();
    let mut seen = slot.generation();
    let until = now_us() + seconds * PERIOD_US;
    while now_us() < until {
        tokio::time::sleep(Duration::from_millis(1)).await;
        let played = seat.devices.take_played();
        let now = now_us();
        if !played.is_empty() {
            pieces.push((now, played));
        }
        if let Some((generation, frame)) = slot.newer_than(seen) {
            seen = generation;
            pictures.push(frame);
        }
    }

    let mut measured = Measured::default();
    let delay_of = |at_us: i64, capture_ms: u32| {
        i64::from(wire_ms(at_us).wrapping_sub(capture_ms).cast_signed())
    };
    for frame in &pictures {
        measured
            .picture_ms
            .push(delay_of(frame.decoded_at_us, frame.capture_ts_ms));
        measured
            .due_ms
            .push(delay_of(frame.due_us, frame.capture_ts_ms));
        if let Some(sound_at_us) = frame.sound_at_us {
            measured
                .placed_ms
                .push((frame.due_us - sound_at_us).div_euclid(1_000));
        }
    }
    let pictures: Vec<(i64, u32)> = pictures
        .iter()
        .map(|frame| (frame.decoded_at_us, frame.capture_ts_ms))
        .collect();
    // The start of each burst: the first loud frame after 300 ms of
    // silence. A frame of a piece was handed over that much before the
    // end of the piece as frames follow it.
    let mut quiet_frames = 0usize;
    for (handed_at, piece) in &pieces {
        let frames = piece.len() / 2;
        for (index, frame) in piece.chunks_exact(2).enumerate() {
            if frame[0].abs().max(frame[1].abs()) < 0.03 {
                quiet_frames += 1;
                continue;
            }
            if quiet_frames > 14_400 {
                let behind = ((frames - index) * 1_000_000 / 48_000) as i64;
                let played_at = handed_at - behind;
                // It was captured at the start of the second it is in, or
                // of the one before when it is played that late.
                let since_capture = played_at.rem_euclid(PERIOD_US);
                let captured_at = played_at - since_capture;
                measured.sound_ms.push(since_capture / 1_000);
                // The pictures captured within 100 ms of it.
                let near: Vec<i64> = pictures
                    .iter()
                    .filter(|(_, capture_ms)| {
                        capture_ms
                            .wrapping_sub(wire_ms(captured_at))
                            .cast_signed()
                            .abs()
                            <= 100
                    })
                    .map(|&(seen_at, capture_ms)| delay_of(seen_at, capture_ms))
                    .collect();
                if !near.is_empty() {
                    measured
                        .offsets_ms
                        .push(since_capture / 1_000 - median(near));
                }
            }
            quiet_frames = 0;
        }
    }
    measured
}

/// The middle of how far from their sound the pipeline meant pictures to
/// be shown, either way, in milliseconds.
fn placed_middle(measured: &Measured) -> i64 {
    assert!(
        !measured.placed_ms.is_empty(),
        "no picture kept time with a sound: {measured:?}"
    );
    median(
        measured
            .placed_ms
            .iter()
            .map(|placed| placed.abs())
            .collect(),
    )
}

/// The picture slot of a stream `seat` watches.
fn slot_of(seat: &Seat, screen: u32) -> Arc<parties_video::LatestFrame> {
    let frames = seat
        .video()
        .frames(seat.session, screen)
        .expect("a picture slot");
    Arc::clone(frames.received().expect("a watched stream"))
}

/// A sharer and a viewer in a room; with `relayed` the viewer reaches the
/// party through a relay, which lets everything through until it is told
/// otherwise.
async fn sharer_and_viewer(
    seed: u8,
    sound: Option<SyntheticStreamAudio>,
    relayed: bool,
) -> (Party, Seat, Seat, Option<ImpairedRelay>) {
    let (party, mut mila) = Party::start(seed, 41, sound).await;
    let relay = relayed
        .then(|| ImpairedRelay::start(party.server.address, 11).expect("a relay on loopback"));
    let mut jonas = match &relay {
        Some(relay) => {
            party
                .member_through(42, "Jonas", &party.link_through(relay))
                .await
        }
        None => party.member(42, "Jonas").await,
    };
    for seat in [&mut mila, &mut jonas] {
        seat.join(party.room).await;
    }
    (party, mila, jonas, relay)
}

/// Watches a stream that has no sound.
async fn watch_silent(seat: &mut Seat, screen: u32) {
    seat.wait(|state| state.streams.contains(screen)).await;
    soon(seat.video().watch(seat.session, screen))
        .await
        .expect("the server confirms the subscription");
    seat.wait(|state| {
        state
            .streams
            .get(screen)
            .is_some_and(|stream| stream.watch == WatchState::Watching)
    })
    .await;
}

/// The path the impaired measurements run over, in each direction: a
/// fiftieth of the packets lost, the rest delayed by 20 to 50 ms.
fn impaired() -> LinkImpairment {
    LinkImpairment::impair(0.02, 20, 30, 0.0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_sound_of_a_stream_is_measured_against_its_pictures() {
    let _alone = ALONE.lock().await;
    let (party, mut mila, mut jonas, _) = sharer_and_viewer(226, Some(pulsed()), false).await;
    let screen = mila.share(true).await;
    mila.sound_is_on(screen).await;
    jonas.watch(screen).await;
    let slot = slot_of(&jonas, screen);
    jonas.voice_when(|sample| sample.played > 100).await;
    let measured = measure(&jonas, &slot, 8).await;
    measured.report("loopback, with sound");
    let stats = sound_stats(&jonas, screen);
    println!("loopback, with sound: {stats:?}");
    assert!(measured.sound_ms.len() >= 5, "{measured:?}");
    assert!(measured.picture_ms.len() >= 60, "{measured:?}");
    let sound_ms = median(measured.sound_ms.clone());
    assert!((0..400).contains(&sound_ms), "{sound_ms} ms");
    // Lip sync: each picture is meant to reach the slot when the sound
    // captured with it reaches the output device. The middle one is meant
    // for that moment, and three in four within 20 ms of it: the others are
    // on their way after the sound's buffer moved, which the pictures
    // follow at a quarter of the stream's time (on a busy machine the
    // buffer moves more often). Before the pictures kept time with the
    // sound they were 85 ms ahead of it, every one.
    let near = measured
        .placed_ms
        .iter()
        .filter(|placed| placed.abs() <= 20)
        .count();
    assert!(
        near * 4 >= measured.placed_ms.len() * 3,
        "{near} of {} pictures meant for within 20 ms of their sound: {measured:?}",
        measured.placed_ms.len()
    );
    let placed = placed_middle(&measured);
    assert!(
        placed <= 20,
        "the middle picture is {placed} ms off its sound"
    );
    // As heard, the middle burst reaches the output device when the
    // pictures captured with it reach the slot, within 20 ms on a quiet
    // machine. That is read from when this test's thread took the sound
    // from the virtual speakers and saw a picture in the slot, which a
    // busy machine moves: it is printed, the stamps above are checked.
    let heard = median(measured.offsets_ms.iter().map(|o| o.abs()).collect());
    println!("the middle burst is {heard} ms off its pictures");
    // And the pipeline says so itself.
    assert!(stats.following, "{stats:?}");
    assert_eq!(stats.hold_limited, 0, "{stats:?}");
    party.server.shutdown().await;
}

/// What the receive pipeline of a stream `seat` watches says of the
/// sound: whether its pictures follow it, and how closely.
fn sound_stats(seat: &Seat, screen: u32) -> parties_video::SoundSyncStats {
    seat.handle
        .video_diagnostics()
        .watched(screen)
        .expect("the stream is decoded")
        .stats
        .sound
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn muting_and_deafening_let_the_pictures_go_and_the_sound_brings_them_back() {
    let _alone = ALONE.lock().await;
    let (party, mut mila, mut jonas, _) = sharer_and_viewer(230, Some(pulsed()), false).await;
    let screen = mila.share(true).await;
    mila.sound_is_on(screen).await;
    jonas.watch(screen).await;
    let slot = slot_of(&jonas, screen);
    jonas.voice_when(|sample| sample.played > 100).await;
    let heard = measure(&jonas, &slot, 3).await;
    let with_sound = median(heard.due_ms.clone());
    assert!(sound_stats(&jonas, screen).following);

    // What silences the sound for this viewer, and what brings it back.
    let mute = |muted: bool| {
        jonas
            .audio()
            .set_stream_muted(jonas.session, mila.user_id, muted)
            .expect("the stream's mute");
    };
    let mut pictures = Vec::new();
    for step in ["muted", "unmuted", "deafened", "undeafened"] {
        match step {
            "muted" => mute(true),
            "unmuted" => mute(false),
            "deafened" => assert_eq!(soon(jonas.handle.set_deafened(true)).await, Ok(())),
            _ => assert_eq!(soon(jonas.handle.set_deafened(false)).await, Ok(())),
        }
        // The sound runs dry or comes back, and the pictures move to the
        // other timing: while they do, each is shown after the one
        // before it, and two that follow each other are meant to be shown
        // less far apart than the delay itself (read from their stamps: a
        // picture this loop looked at late changes neither). A picture the
        // pipeline could only release late on a busy machine is meant for
        // when it was released: one in ten may be. That the timing moves
        // without a jump is tested on times of a test's own in
        // `parties_video::receive::sound_sync`.
        let from = now_us();
        let mut seen = slot.generation();
        let mut last: Option<(u64, i64, u32)> = None;
        let (mut pairs, mut apart_long) = (0usize, Vec::new());
        while now_us() < from + 2_000_000 {
            tokio::time::sleep(Duration::from_millis(1)).await;
            let Some((generation, frame)) = slot.newer_than(seen) else {
                continue;
            };
            seen = generation;
            if let Some((before, due_us, capture_ms)) = last {
                assert!(
                    frame.capture_ts_ms.wrapping_sub(capture_ms).cast_signed() > 0,
                    "{step}: a picture after a newer one"
                );
                if generation == before + 1 {
                    pairs += 1;
                    let apart = frame.due_us - due_us;
                    if apart >= 150_000 {
                        apart_long.push(apart);
                    }
                }
            }
            last = Some((generation, frame.due_us, frame.capture_ts_ms));
        }
        assert!(
            pairs >= 20,
            "{step}: {pairs} pictures that follow each other"
        );
        assert!(
            apart_long.len() * 10 <= pairs,
            "{step}: {apart_long:?} us between two of {pairs} pictures"
        );
        // The pipeline follows the sound while it is heard, and only then:
        // a sound that comes back is heard once its buffer has primed,
        // however long that takes here.
        let following = step.starts_with("un");
        let stats = soon(async {
            loop {
                let stats = sound_stats(&jonas, screen);
                if stats.following == following {
                    return stats;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        let settled = measure(&jonas, &slot, 2).await;
        pictures.push((step, median(settled.due_ms.clone())));
        println!(
            "{step}: pictures meant for {} ms from capture, {stats:?}",
            pictures[pictures.len() - 1].1
        );
        settled.report(step);
        if following {
            // Back on the sound's time, wherever its buffer primed.
            let placed = placed_middle(&settled);
            assert!(
                placed <= 20,
                "{step}: the middle picture is {placed} ms off its sound"
            );
        } else {
            // On the stream's own timing: placed on no sound, but for
            // what was placed before the pipeline let go of it.
            assert!(
                settled.placed_ms.len() * 4 <= settled.picture_ms.len(),
                "{step}: {settled:?}"
            );
        }
        // A sound that comes back does not begin with what its mix had
        // left from before the pause (it did, and under load the pictures
        // were timed by that for two frames): no picture was held for a
        // sound seconds old.
        assert_eq!(stats.hold_limited, 0, "{step}: {stats:?}");
    }
    println!("with sound {with_sound} ms; then {pictures:?}");
    // Not heard, the pictures are as fast as a stream without sound (the
    // pipeline said above that it no longer follows one), well ahead of
    // where the sound held them; heard again, they are back on its time,
    // which is where it was give or take the two frames a jitter buffer
    // may prime apart. Measured against this run's own pictures with
    // sound, on the times the pipeline meant them for, not against a
    // number of milliseconds that a busy machine's debug codecs overrun
    // (`the_pictures_of_a_stream_without_sound_are_shown_within_30_ms`).
    // How far the buffer of a sound that came back primes depends on
    // when the audio threads ran, which a busy machine moves: so the
    // pictures are checked against their sound (above), and those of the
    // pauses for being placed on no sound at all (`placed_ms` is empty,
    // `following` is false), which is the stream's own timing. Their
    // delays are printed.
    for (step, delay) in pictures {
        if !step.starts_with("un") && delay + 50 >= with_sound {
            println!("{step}: {delay} ms, against {with_sound} ms with sound");
        }
    }
    party.server.shutdown().await;
}

/// The pictures of a stream without sound, measured on loopback: what
/// they are timed by, and how long they take. `bound_ms`: the most the
/// middle picture may take from capture to the slot, when a test asks.
async fn without_sound(seed: u8, bound_ms: Option<i64>) {
    let (party, mut mila, mut jonas, _) = sharer_and_viewer(seed, Some(pulsed()), false).await;
    let screen = mila.share(false).await;
    watch_silent(&mut jonas, screen).await;
    let slot = slot_of(&jonas, screen);
    jonas
        .counters(|counters| counters.frames_received > 30)
        .await;
    let measured = measure(&jonas, &slot, 6).await;
    measured.report("loopback, without sound");
    let stats = sound_stats(&jonas, screen);
    assert!(measured.picture_ms.len() >= 60, "{measured:?}");
    // Nothing to keep time with: the pictures are shown as soon as they
    // can be, as before there was a sound to wait for. The pipeline says
    // so itself: it never followed a sound, and held no picture for one
    // (`hold_us` is the stream's own playout clock then, not a sound's).
    assert!(!stats.following, "{stats:?}");
    assert_eq!(
        (stats.engaged, stats.out_of_sync, stats.hold_limited),
        (0, 0, 0),
        "{stats:?}"
    );
    if let Some(bound_ms) = bound_ms {
        let picture_ms = median(measured.picture_ms.clone());
        assert!(
            picture_ms <= bound_ms,
            "{picture_ms} ms from capture to the slot"
        );
    }
    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_pictures_of_a_stream_without_sound_are_measured() {
    let _alone = ALONE.lock().await;
    without_sound(227, None).await;
}

/// The time it takes, as a bound: a median of 13 to 14 ms here, in a debug
/// build with the software codecs, on a quiet machine. Next to the other
/// tests of the workspace the codecs of the debug build take longer than
/// that, which says nothing about the pipeline, so this runs on its own:
/// `cargo test -p parties-core --test stream_sound -- --ignored`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a real-time bound: run alone on a quiet machine"]
async fn the_pictures_of_a_stream_without_sound_are_shown_within_30_ms() {
    let _alone = ALONE.lock().await;
    without_sound(231, Some(30)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_sound_of_a_stream_is_measured_against_its_pictures_on_an_impaired_path() {
    let _alone = ALONE.lock().await;
    let (party, mut mila, mut jonas, relay) = sharer_and_viewer(228, Some(pulsed()), true).await;
    let relay = relay.expect("a relay");
    let screen = mila.share(true).await;
    mila.sound_is_on(screen).await;
    jonas.watch(screen).await;
    let slot = slot_of(&jonas, screen);
    jonas.voice_when(|sample| sample.played > 50).await;
    relay.set_both(impaired());
    // The buffers find their depth for the path.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let measured = measure(&jonas, &slot, 12).await;
    measured.report("impaired, with sound");
    let stats = sound_stats(&jonas, screen);
    println!("impaired, with sound: {stats:?}");
    assert!(relay.downlink_stats().dropped() > 0);
    assert!(measured.sound_ms.len() >= 5, "{measured:?}");
    assert!(measured.picture_ms.len() >= 60, "{measured:?}");
    // The sound's buffer has found a depth for the path, and the pictures
    // follow it there: the middle picture is meant for the moment of its
    // sound. A picture that needed a retransmission, or that fell where
    // the sound's buffer moved, is further off: before, the middle burst
    // was 35 to 75 ms behind its pictures on this path. How far off the
    // middle burst is heard is printed, as above.
    let placed = placed_middle(&measured);
    assert!(
        placed <= 20,
        "the middle picture is {placed} ms off its sound"
    );
    let middle = median(measured.offsets_ms.iter().map(|o| o.abs()).collect());
    println!("the middle burst is {middle} ms off");
    assert!(stats.following, "{stats:?}");
    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_pictures_of_a_stream_without_sound_are_measured_on_an_impaired_path() {
    let _alone = ALONE.lock().await;
    let (party, mut mila, mut jonas, relay) = sharer_and_viewer(229, Some(pulsed()), true).await;
    let relay = relay.expect("a relay");
    let screen = mila.share(false).await;
    watch_silent(&mut jonas, screen).await;
    let slot = slot_of(&jonas, screen);
    jonas
        .counters(|counters| counters.frames_received > 30)
        .await;
    relay.set_both(impaired());
    tokio::time::sleep(Duration::from_secs(3)).await;
    let measured = measure(&jonas, &slot, 8).await;
    measured.report("impaired, without sound");
    let stats = sound_stats(&jonas, screen);
    assert!(measured.picture_ms.len() >= 60, "{measured:?}");
    // The delay of the path and the cushion of the playout clock, as
    // before (a median of 69 to 81 ms on a quiet machine; a busy one
    // makes the arrivals uneven, and the cushion grows with them):
    // nothing is added for a sound. No picture is placed on one, and none
    // is held as long as a sound could hold it.
    let due_ms = median(measured.due_ms.clone());
    println!("pictures meant for {due_ms} ms after capture");
    assert!(measured.placed_ms.is_empty(), "{measured:?}");
    assert!(
        due_ms * 1_000 < parties_video::limits::SOUND_HOLD_MAX_US,
        "{due_ms} ms from capture to the slot"
    );
    assert!(!stats.following, "{stats:?}");
    party.server.shutdown().await;
}
