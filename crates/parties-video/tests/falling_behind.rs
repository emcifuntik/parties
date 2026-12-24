//! What a send pipeline says of a share whose computer is too slow for
//! it, and of one whose connection is: the time from capture to hand-over
//! and the reasons its frames were dropped for tell the two apart.
//!
//! The slow computer is an encoder that sleeps, so nothing here loads the
//! machine. Real time, in debug builds: a test runs until it has seen what
//! it needs, and its bounds are lower ones where a busy machine could only
//! make the numbers larger.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use parties_encdec::backends::openh264::OpenH264EncoderFactory;
use parties_encdec::{
    Backend, Codec, CodecSet, CreateError, EncodeError, EncodedFrame, EncoderConfig,
    EncoderFactory, EncoderInfo, GpuFrame, VideoEncoder,
};
use parties_proto::ids::TrackId;
use parties_video::limits::HANDOVER_STALL_US;
use parties_video::{SendDrop, SendStats};
use support::{LinkConfig, Session, codecs_with, collecting_receive, h264_send, software_codecs};

/// How long a test may take on a busy machine to see what it needs.
const LIMIT: Duration = Duration::from_secs(60);

/// How long each encode waits first, in milliseconds: the test changes it.
type Wait = Arc<AtomicU64>;

/// OpenH264 (as NVENC) that waits before it encodes, as a hardware encoder
/// does on a card something else keeps busy.
struct WaitingEncoderFactory(Wait);

impl EncoderFactory for WaitingEncoderFactory {
    fn backend(&self) -> Backend {
        Backend::Nvenc
    }

    fn codecs(&self) -> Option<CodecSet> {
        Some(CodecSet::of(Codec::H264))
    }

    fn create(
        &self,
        config: &EncoderConfig,
        codec: Codec,
    ) -> Result<Box<dyn VideoEncoder>, CreateError> {
        Ok(Box::new(WaitingEncoder {
            inner: OpenH264EncoderFactory.create(config, codec)?,
            wait: Arc::clone(&self.0),
        }))
    }
}

struct WaitingEncoder {
    inner: Box<dyn VideoEncoder>,
    wait: Wait,
}

impl VideoEncoder for WaitingEncoder {
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        std::thread::sleep(Duration::from_millis(self.wait.load(Ordering::Acquire)));
        self.inner.encode(frame, force_keyframe)
    }

    fn set_bitrate(&mut self, bits_per_second: u32) {
        self.inner.set_bitrate(bits_per_second);
    }

    fn info(&self) -> EncoderInfo {
        EncoderInfo {
            backend: Backend::Nvenc,
            ..self.inner.info()
        }
    }
}

/// Of the frames the pacer let through between two snapshots, the percent
/// that were dropped for `reason`.
fn percent(before: &SendStats, after: &SendStats, reason: SendDrop) -> u64 {
    let dropped = after.drops.get(reason) - before.drops.get(reason);
    dropped * 100 / (after.frames_paced - before.frames_paced).max(1)
}

#[test]
fn a_slow_encoder_shows_in_the_time_to_hand_over_and_in_what_is_superseded() {
    const WAIT_MS: u64 = 150;
    let wait = Wait::default();
    let track = TrackId(31);
    let mut session = Session::start(
        h264_send(track, 30, 1_000_000),
        codecs_with(|registry| {
            registry
                .register_encoder(Box::new(WaitingEncoderFactory(Arc::clone(&wait))))
                .expect("NVENC is in the chain");
        }),
        collecting_receive(track),
        software_codecs(),
        LinkConfig::clean(31, 5_000),
        (320, 180),
        30,
    );
    assert!(session.run_until_with(LIMIT, |session| session.send.stats().frames_sent >= 30));

    // The computer is busy: five frames in six find the encoder taken.
    wait.store(WAIT_MS, Ordering::Release);
    session.run_for(Duration::from_millis(400));
    let busy = session.send.stats();
    assert!(session.run_until_with(LIMIT, |session| {
        session.send.stats().frames_sent >= busy.frames_sent + 20
    }));
    let after = session.send.stats();
    println!("slow encoder: {busy:?} -> {after:?}");
    assert!(percent(&busy, &after, SendDrop::Superseded) >= 50);
    assert_eq!(after.drops.get(SendDrop::Admission), 0);
    assert_eq!(after.drops.get(SendDrop::Refused), 0);
    let wait_us = i64::try_from(WAIT_MS * 1000).unwrap();
    assert!(after.handover.mean_since(&busy.handover) >= wait_us);
    assert!(after.handover.mean_us >= wait_us);
    assert!(after.handover.max_us >= after.handover.mean_us);
    let stalls = after.handover.stalls;

    // One frame of over two seconds: the statistics stand still while it
    // is encoded, and count it when it is out.
    let stall_us = HANDOVER_STALL_US + 200_000;
    wait.store(u64::try_from(stall_us / 1000).unwrap(), Ordering::Release);
    session.run_for(Duration::from_millis(400));
    wait.store(0, Ordering::Release);
    assert!(session.run_until_with(LIMIT, |session| {
        session.send.stats().handover.stalls > stalls
    }));

    // The computer has room again, and the times say so.
    assert!(session.run_until_with(LIMIT, |session| {
        let stats = session.send.stats();
        stats.fps_sent >= 24.0 && (1..60_000).contains(&stats.handover.mean_us)
    }));
    session.stop();
}

#[test]
fn a_slow_connection_shows_in_what_admission_holds_back_and_not_in_the_time() {
    let track = TrackId(32);
    let mut config = h264_send(track, 30, 2_000_000);
    config.min_bitrate_bps = 200_000;
    // A textured picture, so that the encoder spends what it is given.
    let mut session = Session::start_detailed(
        config,
        software_codecs(),
        collecting_receive(track),
        software_codecs(),
        LinkConfig::clean(32, 10_000),
        (640, 360),
        60,
        16,
    );
    assert!(session.run_until_with(LIMIT, |session| {
        let stats = session.send.stats();
        stats.frames_sent >= 90 && stats.fps_sent >= 24.0
    }));
    let before = session.send.stats();
    // A tenth of what the share sends: more than any bitrate it may go
    // down to.
    session
        .link
        .set_bandwidth(Some((before.bitrate_sent_bps * 0.1) as u64));
    assert!(session.run_until_with(LIMIT, |session| {
        let held = session.send.stats().drops.get(SendDrop::Admission);
        held >= before.drops.get(SendDrop::Admission) + 30
    }));
    let after = session.send.stats();
    session.stop();
    println!("slow connection: {before:?} -> {after:?}");
    assert!(after.controller.bitrate_bps < after.target_bitrate_bps);
    // The frames that did go out waited for nothing on this computer.
    assert!(percent(&before, &after, SendDrop::Superseded) < 20);
    assert!(after.handover.mean_since(&before.handover) < 100_000);
    assert_eq!(after.handover.stalls, 0);
}
