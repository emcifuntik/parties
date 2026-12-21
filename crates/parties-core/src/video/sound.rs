//! The sound of a share on its way out: the thread that encodes what the
//! capture hands over (`docs/rust-rewrite/03-protocol-v2.md` section 6.2,
//! `docs/rust-rewrite/08-client-design.md` section 5.1).
//!
//! ```text
//! capture thread ─ queue of parties-video, 200 ms ─▶ this thread: 20 ms frames ▶ Opus ─ [STREAM_AUDIO_SEND_QUEUE] ─▶ session task ▶ datagrams
//! ```
//!
//! The capture is the platform's and pushes blocks of whatever size it
//! gets (`parties_video::stream_audio`). This thread cuts them into frames
//! and encodes them with the chain of `parties-audio` that sends programme
//! audio (`parties_audio::auxiliary`), set up for a film rather than a
//! voice ([`STREAM_FRAME_MS`], [`STREAM_BITRATE_BPS`]). The session's task
//! sends each packet as an audio datagram of the share's screen-audio
//! track, through the gate the voice goes through.
//!
//! Music the user shares into the room
//! ([`crate::video::music`]) leaves through the same thread and the same
//! queue, as an auxiliary audio track at the bitrate the roles leave
//! ([`SoundFormat::music`]). It keeps time with no pictures, so its
//! packets carry the count of the capture's samples and no
//! `CAPTURE_CLOCK`.
//!
//! It is a thread of its own, not the audio worker: the worker runs only
//! while the devices are open, and what it encodes is gated by the
//! microphone's mute, which says nothing about the sound of a screen.
//! libopus is entered under the lock of `parties_audio::codec`, so the two
//! never encode at once.
//!
//! # What leaves
//!
//! | Field | Value |
//! |---|---|
//! | `track` | The screen-audio track the server gave the share |
//! | `seq` | Starts at 0 with the track and grows by one with every frame encoded. A packet that is dropped afterwards (the queue to the session full, the backlog gate) keeps its number: the receiver sees the gap that loss is |
//! | `timestamp` | When what a decoder makes of the frame was captured, on the clock the pictures of the share are stamped with (`parties_video::clock`), in samples at 48 kHz: milliseconds times 48. That is the capture time of the frame's first sample less the look-ahead of the encoder (6.5 ms), which only the sender knows. Frames the queue behind the capture dropped pass in it |
//! | `flags` | `CAPTURE_CLOCK`: the timestamp is on that clock (`03-protocol-v2.md` section 6.2) |
//! | `level` | The level of the frame in -dBov |
//!
//! # The capture time
//!
//! Between the capture and the stamp lie the queue and the 20 ms frame: a
//! frame is encoded up to 20 ms after its first sample was captured, and
//! later when this thread was held up. So the stamp is not the time of
//! encoding. The capture hands over blocks of whatever length; the queue
//! notes when (`StreamAudioSink::push`) and counts the frames, this
//! thread counts the frames it encodes, and the stamp of a packet is the
//! capture time of the frame at its place in that count. How wrong it can
//! be is the capture's matter: never early, and late by what the platform
//! holds a block back, which is under a block (10 ms on Windows);
//! `parties_video::stream_audio` has the details. A viewer shows a
//! picture when the sound captured with it plays
//! (`08-client-design.md` section 5.2).
//!
//! Every frame the capture delivers is sent, silent ones too: the pictures
//! of a still screen are held back, its sound is not, so that it starts
//! without the wait of a jitter buffer that primes again.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;

use parties_audio::auxiliary::AuxSendChain;
use parties_audio::codec::EncoderConfig;
use parties_audio::constants::{OPUS_FRAME_SIZE, SAMPLE_RATE, STREAM_OPUS_BITRATE};
use parties_audio::ring::AudioPacket;
use parties_proto::ids::TrackId;
use parties_proto::media::{AudioFlags, AudioHeader};
use parties_video::clock::{now_us, wire_samples};
use parties_video::stream_audio::{STREAM_AUDIO_CHANNELS, StreamAudioSource};
use tokio::sync::mpsc;

use crate::limits::STREAM_AUDIO_POLL;

/// The length of one frame of a share's sound, in milliseconds: 20, as
/// for a voice and as the C++ sent it. That is 50 datagrams a second, well
/// under the 120 a track may send
/// (`docs/rust-rewrite/03-protocol-v2.md` section 6.2), and the frame the
/// jitter buffers and the mixer of `parties-audio` count in. A longer
/// frame would save headers and cost its length in delay against the
/// pictures.
pub const STREAM_FRAME_MS: u32 = (OPUS_FRAME_SIZE as u32 * 1000) / SAMPLE_RATE;

/// The bitrate of a share's sound, in bits a second: 96 kbit/s for two
/// channels (`parties_audio::constants::STREAM_OPUS_BITRATE`).
pub const STREAM_BITRATE_BPS: u32 = STREAM_OPUS_BITRATE as u32;

// The numbers of a frame fit the protocol, or this does not build: a frame
// is 20 ms, a track sends fewer datagrams a second than it may, and a
// frame at the bitrate (240 bytes) leaves the encoder room for twice as
// much within the longest packet it makes.
const _: () = {
    assert!(STREAM_FRAME_MS == 20);
    assert!(1000 / STREAM_FRAME_MS < parties_proto::limits::MAX_AUDIO_DATAGRAMS_PER_SECOND);
    let frame_bytes = (STREAM_BITRATE_BPS / 8 * STREAM_FRAME_MS / 1000) as usize;
    assert!(frame_bytes == 240);
    assert!(2 * frame_bytes <= parties_audio::constants::MAX_OPUS_PACKET);
};

/// How the sound of one track is encoded and stamped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SoundFormat {
    /// The bitrate, in bits a second.
    pub bitrate_bps: u32,
    /// Whether the packets are stamped with their capture time on the
    /// clock of the pictures (`CAPTURE_CLOCK`): the sound of a shared
    /// screen. Without it the stamp counts the samples of the capture.
    pub capture_clock: bool,
}

impl SoundFormat {
    /// The sound of a shared screen or window.
    pub(crate) const STREAM: Self = Self {
        bitrate_bps: STREAM_BITRATE_BPS,
        capture_clock: true,
    };

    /// Music at `bitrate_bps`
    /// ([`music_bitrate`](crate::video::music::music_bitrate)).
    pub(crate) const fn music(bitrate_bps: u32) -> Self {
        Self {
            bitrate_bps,
            capture_clock: false,
        }
    }
}

/// What became of the sound of a session's shares, counted where it is
/// encoded.
#[derive(Debug, Default)]
pub(crate) struct SoundCounters {
    /// Packets that did not fit the queue to the session's task.
    pub shed: AtomicU64,
    /// Frames the queue behind the capture dropped.
    pub dropped_frames: AtomicU64,
}

/// The thread that encodes the sound of one share. Dropping it stops and
/// joins the thread, which takes at most one poll and one frame.
pub(crate) struct SoundSender {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl core::fmt::Debug for SoundSender {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SoundSender").finish_non_exhaustive()
    }
}

impl SoundSender {
    /// Starts to encode what `source` delivers as packets of `track` in
    /// `format`, and to hand them to `packets`.
    ///
    /// # Errors
    ///
    /// Why not: libopus gave no encoder, or the thread did not start.
    pub(crate) fn start(
        track: u32,
        source: StreamAudioSource,
        format: SoundFormat,
        packets: mpsc::Sender<AudioPacket>,
        counters: Arc<SoundCounters>,
    ) -> Result<Self, String> {
        let config = EncoderConfig {
            bitrate: i32::try_from(format.bitrate_bps).unwrap_or(EncoderConfig::STREAM.bitrate),
            ..EncoderConfig::STREAM
        };
        let chain = AuxSendChain::with_encoder(TrackId(track), config)
            .map_err(|error| error.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("parties-stream-audio".into())
            .spawn(move || {
                encode(
                    chain,
                    source,
                    format.capture_clock,
                    &packets,
                    &counters,
                    &flag,
                );
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }

    /// Whether the thread has ended by itself: the capture is gone and
    /// what it had delivered is encoded.
    pub(crate) fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for SoundSender {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The header of a packet with its capture time on the clock of the
/// pictures. The chain wrote the place of the packet's first frame in the
/// capture as its `timestamp`; the queue behind the capture says when the
/// frame at that place was captured
/// (`parties_video::stream_audio`, "The capture clock").
///
/// `lookahead` is how far the codec lags, in samples: what a viewer hears
/// of the packet begins that much before the packet's first frame, so
/// that is the moment the stamp names.
fn stamped(header: AudioHeader, source: &StreamAudioSource, lookahead: u32) -> AudioHeader {
    // A frame that is encoded was pushed, so the clock has started; if it
    // has not, the packet leaves as it would have before the flag.
    let Some(captured_us) = source.capture_time_us(0) else {
        return header;
    };
    AudioHeader {
        // The count wraps where the clock of the datagram does.
        timestamp: wire_samples(captured_us)
            .wrapping_add(header.timestamp)
            .wrapping_sub(lookahead),
        flags: header.flags | AudioFlags::CAPTURE_CLOCK,
        ..header
    }
}

/// The body of the thread.
fn encode(
    mut chain: AuxSendChain,
    mut source: StreamAudioSource,
    capture_clock: bool,
    packets: &mpsc::Sender<AudioPacket>,
    counters: &SoundCounters,
    stop: &AtomicBool,
) {
    // One frame at a time: a frame is encoded as soon as it is whole.
    let mut block = [0.0_f32; OPUS_FRAME_SIZE * STREAM_AUDIO_CHANNELS];
    let mut dropped_seen = 0u64;
    let lookahead = chain.lookahead();
    while !stop.load(Ordering::Acquire) {
        let count = source.read(&mut block);
        if count == 0 {
            // The capture is gone and its queue is empty: nothing more
            // comes. The session ends the share's sound; this thread only
            // has to stop spinning.
            if source.is_ended() {
                break;
            }
            std::thread::sleep(STREAM_AUDIO_POLL);
            continue;
        }
        // What the queue dropped was captured after what it holds: the
        // clock moves on once that has been read.
        let dropped = source.stats().dropped_frames;
        chain.push(&block[..count], now_us(), |packet| {
            // The chain counts the frames of the capture; the queue knows
            // when the capture handed them over.
            let header = if capture_clock {
                stamped(packet.header, &source, lookahead)
            } else {
                packet.header
            };
            // An encoder of this crate makes no packet the queue's value
            // cannot hold.
            let Some(queued) = AudioPacket::new(header, packet.payload) else {
                return;
            };
            if packets.try_send(queued).is_err() {
                counters.shed.fetch_add(1, Ordering::Relaxed);
            }
        });
        if dropped > dropped_seen {
            let lost = dropped - dropped_seen;
            dropped_seen = dropped;
            chain.skip(lost);
            counters.dropped_frames.fetch_add(lost, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use core::time::Duration;

    use parties_audio::codec::{ChannelLayout, Decoder};
    use parties_video::stream_audio::stream_audio_queue;

    use super::*;
    use crate::limits::STREAM_AUDIO_SEND_QUEUE;

    fn tone(frames: usize, left_hz: f32, right_hz: f32) -> Vec<f32> {
        let mut pcm = Vec::with_capacity(frames * 2);
        for n in 0..frames {
            let t = n as f32 / SAMPLE_RATE as f32;
            pcm.push(0.25 * (t * core::f32::consts::TAU * left_hz).sin());
            pcm.push(0.25 * (t * core::f32::consts::TAU * right_hz).sin());
        }
        pcm
    }

    #[test]
    fn blocks_of_any_size_leave_as_numbered_frames_of_stereo() {
        let (mut sink, source) = stream_audio_queue();
        let (packets, mut received) = mpsc::channel(64);
        let counters = Arc::new(SoundCounters::default());
        let sender = SoundSender::start(
            9,
            source,
            SoundFormat::STREAM,
            packets,
            Arc::clone(&counters),
        )
        .expect("the encoder starts");
        // A second of sound in blocks that do not line up with frames,
        // each stamped with the time its last frame stands for, as a
        // capture that knows its times does. They are handed over as fast
        // as the encoder takes them, never more than 100 ms ahead of what
        // it sent (the queue holds 200 ms): the test does not depend on
        // how soon a thread runs, and the stamps are the test's own.
        let began_us = now_us();
        let pcm = tone(48_000, 440.0, 1_000.0);
        let mut decoder = Decoder::new(ChannelLayout::Stereo).expect("decoder");
        let mut decoded = vec![0.0_f32; OPUS_FRAME_SIZE * 2];
        let mut played = Vec::new();
        let mut seqs = Vec::new();
        let mut stamps: Vec<u32> = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut take = |seqs: &mut Vec<u16>| match received.try_recv() {
            Ok(packet) => {
                assert_eq!(packet.header.track, TrackId(9));
                // The stamp is a time of the pictures' clock, and says
                // so.
                assert!(packet.header.flags.contains(AudioFlags::CAPTURE_CLOCK));
                stamps.push(packet.header.timestamp);
                seqs.push(packet.header.seq);
                decoder
                    .decode(packet.payload(), &mut decoded)
                    .expect("decode");
                played.extend_from_slice(&decoded);
            }
            Err(_) => {
                assert!(
                    std::time::Instant::now() < deadline,
                    "{} packets came",
                    seqs.len()
                );
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        let mut handed = 0usize;
        for piece in pcm.chunks(441 * 2) {
            handed += piece.len() / 2;
            while handed > seqs.len() * OPUS_FRAME_SIZE + 4_800 {
                take(&mut seqs);
            }
            let until_us = began_us + (handed as i64) * 1_000_000 / 48_000;
            assert_eq!(sink.push_at(piece, until_us), piece.len() / 2);
        }
        while seqs.len() < 49 {
            take(&mut seqs);
        }
        drop(sender);
        assert!(seqs.len() >= 49, "{} packets", seqs.len());
        assert!(seqs.iter().copied().eq(0..seqs.len() as u16));
        assert_eq!(counters.shed.load(Ordering::Relaxed), 0);
        assert_eq!(counters.dropped_frames.load(Ordering::Relaxed), 0);
        // The stamps are a frame apart, give or take what the capture
        // clock learned between two frames (a block that was handed over
        // sooner than any before it), and what is heard of the first
        // frame was captured when the test began, less the look-ahead of
        // the encoder (312 samples), give or take the scheduling of a
        // thread.
        for pair in stamps.windows(2) {
            let step = pair[1].wrapping_sub(pair[0]) as usize;
            assert!(
                step > OPUS_FRAME_SIZE / 2 && step < 2 * OPUS_FRAME_SIZE,
                "{step} samples from one frame to the next"
            );
        }
        let since_start = stamps[0].wrapping_sub(wire_samples(began_us)).cast_signed();
        assert!(
            (-312..SAMPLE_RATE as i32 / 10).contains(&since_start),
            "the first frame is stamped {since_start} samples after the start"
        );
        // Each side kept its tone: after the encoder's start, the left is
        // 440 Hz and holds next to nothing of the right's 1 kHz.
        let share = |channel: usize, hz: f32| {
            let step = core::f64::consts::TAU * f64::from(hz) / f64::from(SAMPLE_RATE);
            let (mut sine, mut cosine, mut energy, mut count) = (0.0, 0.0, 0.0, 0usize);
            for (index, frame) in played.chunks_exact(2).enumerate().skip(4_800) {
                let sample = f64::from(frame[channel]);
                sine += sample * (index as f64 * step).sin();
                cosine += sample * (index as f64 * step).cos();
                energy += sample * sample;
                count += 1;
            }
            2.0 * (sine * sine + cosine * cosine) / (count as f64 * energy)
        };
        assert!(share(0, 440.0) > 0.9, "left: {}", share(0, 440.0));
        assert!(share(1, 1_000.0) > 0.9, "right: {}", share(1, 1_000.0));
        assert!(share(0, 1_000.0) < 0.02, "left: {}", share(0, 1_000.0));
        assert!(share(1, 440.0) < 0.02, "right: {}", share(1, 440.0));
    }

    #[test]
    fn a_session_that_does_not_take_the_packets_costs_them_and_nothing_else() {
        let (mut sink, source) = stream_audio_queue();
        let (packets, mut received) = mpsc::channel(STREAM_AUDIO_SEND_QUEUE);
        let counters = Arc::new(SoundCounters::default());
        let sender = SoundSender::start(
            9,
            source,
            SoundFormat::STREAM,
            packets,
            Arc::clone(&counters),
        )
        .expect("the encoder starts");
        // Half a second, and nobody takes a packet.
        let pcm = tone(24_000, 440.0, 440.0);
        for piece in pcm.chunks(960) {
            sink.push(piece);
            std::thread::sleep(Duration::from_millis(1));
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while counters.shed.load(Ordering::Relaxed) < 10 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        drop(sender);
        // The queue holds its bound, the rest was dropped where it was
        // encoded, and the numbers of what is left say so.
        let mut seqs = Vec::new();
        while let Ok(packet) = received.try_recv() {
            seqs.push(packet.header.seq);
        }
        assert_eq!(seqs.len(), STREAM_AUDIO_SEND_QUEUE);
        assert!(seqs.iter().copied().eq(0..STREAM_AUDIO_SEND_QUEUE as u16));
        assert!(counters.shed.load(Ordering::Relaxed) >= 10);
    }

    #[test]
    fn the_thread_ends_with_its_capture() {
        let (sink, source) = stream_audio_queue();
        let (packets, _received) = mpsc::channel(4);
        let sender = SoundSender::start(1, source, SoundFormat::STREAM, packets, Arc::default())
            .expect("starts");
        assert!(!sender.is_finished());
        drop(sink);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !sender.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(sender.is_finished());
    }

    #[test]
    fn music_leaves_at_its_bitrate_and_counts_the_samples_of_its_capture() {
        let (mut sink, source) = stream_audio_queue();
        let (packets, mut received) = mpsc::channel(64);
        let counters = Arc::new(SoundCounters::default());
        let sender = SoundSender::start(
            4,
            source,
            SoundFormat::music(32_000),
            packets,
            Arc::clone(&counters),
        )
        .expect("the encoder starts");
        // Half a second of sound, handed over as it would be captured.
        let began_us = now_us();
        let pcm = tone(24_000, 440.0, 1_000.0);
        let mut handed = 0i64;
        for piece in pcm.chunks(480 * 2) {
            handed += (piece.len() / 2) as i64;
            parties_video::clock::sleep_until_us(began_us + handed * 1_000_000 / 48_000);
            assert_eq!(sink.push(piece), piece.len() / 2);
        }
        let mut headers = Vec::new();
        let mut bytes = 0usize;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while headers.len() < 24 && std::time::Instant::now() < deadline {
            match received.try_recv() {
                Ok(packet) => {
                    bytes += packet.payload().len();
                    headers.push(packet.header);
                }
                Err(_) => std::thread::sleep(Duration::from_millis(2)),
            }
        }
        drop(sender);
        assert!(headers.len() >= 24, "{} packets", headers.len());
        for (index, header) in headers.iter().enumerate() {
            assert_eq!(header.track, TrackId(4));
            assert_eq!(usize::from(header.seq), index);
            // No pictures to keep time with: the stamp counts samples.
            assert!(!header.flags.contains(AudioFlags::CAPTURE_CLOCK));
            assert_eq!(header.timestamp as usize, index * OPUS_FRAME_SIZE);
        }
        // 32 kbit/s is 80 bytes a frame; the sound of a screen has 240.
        let average = bytes / headers.len();
        assert!((40..=130).contains(&average), "{average} bytes a frame");
    }
}
