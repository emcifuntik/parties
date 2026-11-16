//! A codec only hardware decodes (H.265) against [`RoomServer`]: told to
//! the room only once a probe found a decoder, never probed before a
//! session is in a voice room, and withdrawn when a watched stream of it
//! cannot be decoded, after which the publisher switches
//! (`docs/rust-rewrite/08-client-design.md` section 5.3).
//!
//! No GPU is used. The viewer's "hardware" is a probe the test answers,
//! and its decoders are the software ones: none takes H.265, so an H.265
//! stream cannot be decoded, as on a machine whose hardware decoder went
//! away. The publisher's H.265 encoder is OpenH264 under another label.
//! The room server forwards no frame; the test sends the viewer frames on
//! its connection, as the server would.

mod support;

use core::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use parties_core::video::{Codec, Scale, SyntheticSources};
use parties_core::{
    SessionHandle, SessionId, SessionReader, SessionState, ShareKind, SharePhase, ShareSettings,
    ShareSource, SyntheticPattern, VideoControl, VideoHost,
};
use parties_encdec::backends::openh264::{OpenH264DecoderFactory, OpenH264EncoderFactory};
use parties_encdec::{
    Backend, CodecSet, CreateError, EncodeError, EncodedFrame, EncoderConfig, EncoderFactory,
    EncoderInfo, GpuFrame, Platform, Registry, VideoEncoder,
};
use parties_proto::bytes::Bytes;
use parties_proto::ids::TrackId;
use parties_proto::media::video::{
    VideoCodecId, VideoFlags, VideoFrameHeader, VideoLayer, VideoStreamHeader,
};
use parties_proto::v2::VideoCodec;
use parties_transport::Connection;
use parties_video::Codecs;
use support::room::RoomServer;
use support::{Client, LOBBY, soon, wait_for};

const H264: i32 = VideoCodec::H264 as i32;
const H265: i32 = VideoCodec::H265 as i32;

/// The probe of a viewer: what it answers, and how often it ran.
#[derive(Default)]
struct Probe {
    found: AtomicBool,
    runs: AtomicU32,
}

/// A viewer that decodes H.264 in software, H.265 nowhere, and is told by
/// `probe` whether it has a hardware H.265 decoder.
fn viewer_host(probe: &Arc<Probe>) -> VideoHost {
    let probe = Arc::clone(probe);
    VideoHost::new(
        Codecs::software(),
        CodecSet::of(Codec::H264),
        SyntheticSources,
    )
    .with_hardware_decode_probe(
        CodecSet::of(Codec::H265),
        Arc::new(move |codec| {
            assert_eq!(codec, Codec::H265, "only H.265 is governed");
            probe.runs.fetch_add(1, Ordering::SeqCst);
            probe.found.load(Ordering::SeqCst)
        }),
    )
}

/// How many encoders of each codec a publisher made.
#[derive(Default)]
struct Made {
    h264: AtomicU32,
    h265: AtomicU32,
}

/// OpenH264 under the label of whatever codec it is asked for: an
/// "H.265" encoder without a GPU. Registered under a vendor backend so
/// that the selection takes it for both codecs.
struct Relabelled {
    made: Arc<Made>,
}

impl EncoderFactory for Relabelled {
    fn backend(&self) -> Backend {
        Backend::Nvenc
    }

    fn codecs(&self) -> Option<CodecSet> {
        Some(CodecSet::of(Codec::H264).with(Codec::H265))
    }

    fn create(
        &self,
        config: &EncoderConfig,
        codec: Codec,
    ) -> Result<Box<dyn VideoEncoder>, CreateError> {
        let inner = OpenH264EncoderFactory.create(config, Codec::H264)?;
        match codec {
            Codec::H265 => self.made.h265.fetch_add(1, Ordering::SeqCst),
            _ => self.made.h264.fetch_add(1, Ordering::SeqCst),
        };
        Ok(Box::new(RelabelledEncoder { inner, codec }))
    }
}

struct RelabelledEncoder {
    inner: Box<dyn VideoEncoder>,
    codec: Codec,
}

impl VideoEncoder for RelabelledEncoder {
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        let mut encoded = self.inner.encode(frame, force_keyframe)?;
        if let Some(encoded) = &mut encoded {
            encoded.codec = self.codec;
        }
        Ok(encoded)
    }

    fn set_bitrate(&mut self, bits_per_second: u32) {
        self.inner.set_bitrate(bits_per_second);
    }

    fn needs_reinit(&self) -> bool {
        self.inner.needs_reinit()
    }

    fn info(&self) -> EncoderInfo {
        EncoderInfo {
            backend: Backend::Nvenc,
            codec: self.codec,
            ..self.inner.info()
        }
    }
}

/// A publisher whose encoders make "H.265" and H.264.
fn publisher_host() -> (VideoHost, Arc<Made>) {
    let made = Arc::new(Made::default());
    let mut primary = Registry::new(Platform::Windows);
    primary
        .register_encoder(Box::new(Relabelled {
            made: Arc::clone(&made),
        }))
        .expect("the vendor backend is in the chain");
    primary
        .register_decoder(Box::new(OpenH264DecoderFactory))
        .expect("OpenH264 is in the chain");
    let host = VideoHost::new(
        Codecs::new(Arc::new(primary), Arc::new(Registry::with_software())),
        CodecSet::of(Codec::H264),
        SyntheticSources,
    );
    (host, made)
}

struct Seat {
    client: Client,
    session: SessionId,
    handle: SessionHandle,
    reader: SessionReader,
    user_id: u64,
}

impl Seat {
    /// A member connected to `server`, in no voice room.
    async fn connected(client: Client, server: &RoomServer) -> Self {
        let session = client.join_link(&server.link()).await;
        let handle = client.engine.session(session).expect("the session");
        let reader = client.reader(session);
        let user_id = handle.state().user_id;
        Self {
            client,
            session,
            handle,
            reader,
            user_id,
        }
    }

    fn video(&self) -> VideoControl {
        self.client.engine.video()
    }

    /// Joins the lobby with what the engine says it decodes, as a shell
    /// does.
    async fn join(&mut self) {
        let codecs = self.video().decode_codecs();
        soon(self.handle.join_voice(LOBBY, &codecs))
            .await
            .expect("joined");
        wait_for(&mut self.reader, in_lobby).await;
    }
}

fn in_lobby(state: &SessionState) -> bool {
    state.connection.is_connected()
        && state
            .own_voice_state()
            .is_some_and(|own| own.channel_id == LOBBY)
}

/// Polls `check` until it holds.
async fn until(mut check: impl FnMut() -> bool) {
    soon(async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

/// One keyframe of `codec`, as the server sends it; its payload is no
/// picture.
async fn send_keyframe(connection: &Connection, track: u32, seq: u32, codec: VideoCodecId) {
    let header = VideoStreamHeader {
        track: TrackId(track),
        frame: VideoFrameHeader {
            frame_seq: seq,
            capture_ts_ms: seq * 33,
            flags: VideoFlags::KEYFRAME,
            layer: VideoLayer::BASE,
            codec,
            width: 320,
            height: 180,
        },
    };
    if let Ok(mut writer) = soon(connection.open_video_frame(&header)).await
        && soon(writer.write(Bytes::from(vec![0x5A_u8; 2_000])))
            .await
            .is_ok()
    {
        let _ = writer.finish();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn h265_is_probed_in_a_voice_room_and_told_only_when_found() {
    let server = RoomServer::start(90, "Night Shift");
    let found = Arc::new(Probe::default());
    found.found.store(true, Ordering::SeqCst);
    let missing = Arc::new(Probe::default());
    let mut vik = Seat::connected(Client::with_video(91, viewer_host(&found)), &server).await;
    let mut ada = Seat::connected(Client::with_video(92, viewer_host(&missing)), &server).await;

    // Connected, in no voice room: nothing is probed, and only what the
    // software decodes is offered.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(found.runs.load(Ordering::SeqCst), 0, "idle probes nothing");
    assert_eq!(
        missing.runs.load(Ordering::SeqCst),
        0,
        "idle probes nothing"
    );
    assert_eq!(vik.video().decode_codecs(), [VideoCodec::H264]);

    // In the room: probed once. Where it found a decoder the room is told
    // again with H.265, in the same seat; where not, never.
    vik.join().await;
    ada.join().await;
    until(|| server.joins(vik.user_id).len() == 2).await;
    assert_eq!(server.joins(vik.user_id), [vec![H264], vec![H265, H264]]);
    assert_eq!(
        vik.video().decode_codecs(),
        [VideoCodec::H265, VideoCodec::H264]
    );
    until(|| missing.runs.load(Ordering::SeqCst) == 1).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(server.joins(ada.user_id), [vec![H264]]);
    assert_eq!(ada.video().decode_codecs(), [VideoCodec::H264]);
    assert_eq!(found.runs.load(Ordering::SeqCst), 1);
    assert_eq!(missing.runs.load(Ordering::SeqCst), 1);
    // The room sees the codecs of the last join.
    let state = vik.handle.state();
    let own = state.own_voice_state().expect("in the room");
    assert_eq!(own.decode_codecs, [H265, H264]);
    assert!(server.in_voice().contains(&(vik.user_id, LOBBY)));

    // Leaving and joining again probes nothing more: the answer holds for
    // the run.
    soon(vik.handle.leave_voice()).await.expect("left");
    vik.join().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(found.runs.load(Ordering::SeqCst), 1);
    assert_eq!(
        server.joins(vik.user_id).last(),
        Some(&vec![H265, H264]),
        "the shell's join carries H.265 now"
    );
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stream_that_cannot_be_decoded_withdraws_h265_and_the_publisher_switches() {
    let server = RoomServer::start(93, "Night Shift");
    let probe = Arc::new(Probe::default());
    probe.found.store(true, Ordering::SeqCst);
    let mut vik = Seat::connected(Client::with_video(94, viewer_host(&probe)), &server).await;
    vik.join().await;
    until(|| server.joins(vik.user_id).len() == 2).await;

    // Mila forces H.265: the room decodes it, so she sends it.
    let (host, made) = publisher_host();
    let mut mila = Seat::connected(Client::with_video(95, host), &server).await;
    mila.join().await;
    let settings = ShareSettings {
        scale: Scale::Full,
        max_height: None,
        fps: 30,
        bitrate_bps: 1_000_000,
        codec: Codec::H265,
        audio: false,
    };
    let pattern = ShareSource::Synthetic(SyntheticPattern {
        kind: ShareKind::Screen,
        width: 320,
        height: 180,
        fps: 30,
        detail: 0,
    });
    soon(mila.video().share(mila.session, pattern, settings))
        .await
        .expect("shared");
    let track = {
        let state = mila.handle.state();
        let share = state.shares.get(ShareKind::Screen).expect("the share");
        assert_eq!(share.phase, SharePhase::Live);
        share.track_id.expect("a live share has its track")
    };
    let announced = |codec| {
        let server = &server;
        move || {
            server
                .video_tracks(mila.user_id)
                .first()
                .is_some_and(|listed| listed.codec == codec)
        }
    };
    until(announced(H265)).await;
    assert_eq!(made.h265.load(Ordering::SeqCst), 1);

    // Vik watches; the stream is H.265 and his machine can no longer
    // decode it: it cannot be shown.
    wait_for(&mut vik.reader, |state| state.streams.contains(track)).await;
    soon(vik.video().watch(vik.session, track))
        .await
        .expect("watched");
    let connection = server.connection(vik.user_id).expect("his connection");
    send_keyframe(&connection, track, 0, VideoCodecId::H265).await;
    soon(async {
        loop {
            let diagnostics = vik.handle.video_diagnostics();
            if diagnostics
                .watched
                .iter()
                .any(|watched| watched.cannot_be_shown() == Some(Codec::H265))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;

    // He tells the room he no longer decodes H.265, and Mila goes on in
    // H.264 with a new encoder.
    until(|| server.joins(vik.user_id).len() == 3).await;
    assert_eq!(server.joins(vik.user_id)[2], [H264]);
    assert_eq!(vik.video().decode_codecs(), [VideoCodec::H264]);
    until(announced(H264)).await;
    assert!(made.h264.load(Ordering::SeqCst) >= 1);
    // The share went on: the same track, live.
    let state = mila.handle.state();
    let share = state.shares.get(ShareKind::Screen).expect("the share");
    assert_eq!(
        (share.phase, share.track_id),
        (SharePhase::Live, Some(track))
    );
    assert_eq!(server.subscribers(track), 1, "his subscription stays");

    // The first keyframe of H.264 makes a decoder: the stream can be
    // shown again. (Its payload is no picture, so the decoder fails on it
    // and is made again at the next keyframe; a real one decodes.)
    send_keyframe(&connection, track, 1, VideoCodecId::H264).await;
    soon(async {
        loop {
            let diagnostics = vik.handle.video_diagnostics();
            if diagnostics.watched.iter().any(|watched| {
                watched.track_id == track
                    && watched.cannot_be_shown().is_none()
                    && watched.stats.decoders_created == 1
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;

    // No flapping: more H.265 frames in the meantime change nothing, the
    // codec is not probed again before its wait, and the room is told
    // nothing more.
    for seq in 2..6 {
        send_keyframe(&connection, track, seq, VideoCodecId::H265).await;
    }
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    assert_eq!(server.joins(vik.user_id).len(), 3);
    assert_eq!(probe.runs.load(Ordering::SeqCst), 1);
    assert_eq!(made.h265.load(Ordering::SeqCst), 1);
    server.shutdown().await;
}
