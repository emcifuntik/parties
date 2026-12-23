//! From a packet of the device to the calls of the owner's callbacks: pure.
//!
//! A [`Pipeline`] is everything the capture thread does with a packet once
//! it has it: convert ([`Converter`]), decide whether there is something to
//! hear ([`SilenceGate`]), call the sink or not, tell the owner what
//! changed, and count. The thread itself only waits for the device and
//! hands packets over, so all of this runs in tests as it runs in the
//! client.
//!
//! The callbacks are plain arguments of each call. Nothing is locked here:
//! the counters are atomics, which the owner reads while the thread writes.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use super::format::{Converter, Input, SourceFormat};
use super::silence::{GateStep, SilenceGate, is_quiet};
use super::{CHANNELS, CaptureEvent, SAMPLE_RATE};

/// What a capture has done so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CaptureStats {
    /// Packets the device delivered.
    pub packets: u64,
    /// Frames the device delivered, at its own rate.
    pub frames_captured: u64,
    /// Frames given to the sink, at 48 kHz.
    pub frames_delivered: u64,
    /// Frames, at 48 kHz, kept from the sink because there was nothing to
    /// hear.
    pub frames_withheld: u64,
    /// Packets the device flagged as silent (`AUDCLNT_BUFFERFLAGS_SILENT`).
    pub packets_flagged_silent: u64,
    /// Packets the device flagged as not continuing the one before
    /// (`AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY`), the first one aside.
    pub discontinuities: u64,
}

/// The counters behind [`CaptureStats`], and whether the capture is silent:
/// written by the capture thread, read by the owner.
#[derive(Debug)]
pub struct Counters {
    packets: AtomicU64,
    frames_captured: AtomicU64,
    frames_delivered: AtomicU64,
    frames_withheld: AtomicU64,
    packets_flagged_silent: AtomicU64,
    discontinuities: AtomicU64,
    silent: AtomicBool,
}

impl Counters {
    /// Counters at zero, of a capture that has heard nothing yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            packets: AtomicU64::new(0),
            frames_captured: AtomicU64::new(0),
            frames_delivered: AtomicU64::new(0),
            frames_withheld: AtomicU64::new(0),
            packets_flagged_silent: AtomicU64::new(0),
            discontinuities: AtomicU64::new(0),
            silent: AtomicBool::new(true),
        }
    }

    /// The counts now. Each count is read by itself, so a snapshot taken
    /// while a packet is worked on may hold that packet in some counts and
    /// not in others.
    #[must_use]
    pub fn snapshot(&self) -> CaptureStats {
        CaptureStats {
            packets: self.packets.load(Ordering::Relaxed),
            frames_captured: self.frames_captured.load(Ordering::Relaxed),
            frames_delivered: self.frames_delivered.load(Ordering::Relaxed),
            frames_withheld: self.frames_withheld.load(Ordering::Relaxed),
            packets_flagged_silent: self.packets_flagged_silent.load(Ordering::Relaxed),
            discontinuities: self.discontinuities.load(Ordering::Relaxed),
        }
    }

    /// Whether the capture has nothing to hear now.
    #[must_use]
    pub fn is_silent(&self) -> bool {
        self.silent.load(Ordering::Relaxed)
    }
}

impl Default for Counters {
    fn default() -> Self {
        Self::new()
    }
}

fn add(counter: &AtomicU64, amount: usize) {
    counter.fetch_add(amount as u64, Ordering::Relaxed);
}

/// What the capture thread does with the packets of the device.
#[derive(Debug)]
pub struct Pipeline {
    converter: Converter,
    gate: SilenceGate,
    counters: Arc<Counters>,
    /// Whether a packet was seen: the first one is always flagged as a
    /// discontinuity, and there is nothing before it to be discontinuous
    /// with.
    seen_packet: bool,
}

impl Pipeline {
    /// A pipeline for a device that delivers `format`. `None` when the
    /// format cannot be converted ([`Converter::new`]).
    #[must_use]
    pub fn new(format: SourceFormat, counters: Arc<Counters>) -> Option<Self> {
        Some(Self {
            converter: Converter::new(format)?,
            gate: SilenceGate::new(),
            counters,
            seen_packet: false,
        })
    }

    /// Takes one packet of the device.
    ///
    /// `discontinuity` is the flag of the device that this packet does not
    /// continue the one before. `sink` gets what there is to hear, in
    /// blocks of at most [`MAX_BLOCK_FRAMES`](super::MAX_BLOCK_FRAMES)
    /// frames; `events` gets [`CaptureEvent::Discontinuity`] before the
    /// blocks of a discontinuous packet, when the sink had sound before it,
    /// and [`CaptureEvent::Silence`] in place of the first block that is
    /// withheld.
    pub fn packet(
        &mut self,
        input: Input<'_>,
        discontinuity: bool,
        sink: &mut dyn FnMut(&[f32]),
        events: &mut dyn FnMut(CaptureEvent),
    ) {
        let Self {
            converter,
            gate,
            counters,
            seen_packet,
        } = self;

        let flagged_silent = matches!(input, Input::Silence { .. });
        add(&counters.packets, 1);
        add(&counters.frames_captured, input.frames(converter.format()));
        if flagged_silent {
            add(&counters.packets_flagged_silent, 1);
        }
        if discontinuity && *seen_packet {
            add(&counters.discontinuities, 1);
            if !gate.is_silent() {
                events(CaptureEvent::Discontinuity);
            }
        }
        *seen_packet = true;

        converter.convert(input, &mut |block| {
            let frames = block.len() / CHANNELS;
            let quiet = flagged_silent || is_quiet(block);
            match gate.block(frames, quiet) {
                GateStep::Deliver => {
                    counters.silent.store(false, Ordering::Relaxed);
                    add(&counters.frames_delivered, frames);
                    sink(block);
                }
                GateStep::Withhold => add(&counters.frames_withheld, frames),
                GateStep::WithholdAndReport => {
                    add(&counters.frames_withheld, frames);
                    counters.silent.store(true, Ordering::Relaxed);
                    events(CaptureEvent::Silence);
                }
            }
        });
    }

    /// Takes time in which the device delivered no packet.
    pub fn idle(&mut self, elapsed: Duration, events: &mut dyn FnMut(CaptureEvent)) {
        let frames = elapsed.as_micros() * u128::from(SAMPLE_RATE) / 1_000_000;
        if self.gate.idle(u64::try_from(frames).unwrap_or(u64::MAX)) {
            self.counters.silent.store(true, Ordering::Relaxed);
            events(CaptureEvent::Silence);
        }
    }

    /// Whether the capture has nothing to hear now.
    #[must_use]
    pub const fn is_silent(&self) -> bool {
        self.gate.is_silent()
    }
}

#[cfg(test)]
mod tests {
    use super::super::MAX_BLOCK_FRAMES;
    use super::super::format::SampleEncoding;
    use super::super::silence::SILENCE_HOLD_FRAMES;
    use super::*;

    /// Ten milliseconds, the size of a packet of the device.
    const PACKET_FRAMES: usize = 480;

    /// What the owner's callbacks saw, in order.
    #[derive(Debug, PartialEq)]
    enum Seen {
        Block(usize),
        Event(CaptureEvent),
    }

    struct Harness {
        pipeline: Pipeline,
        counters: Arc<Counters>,
        seen: Vec<Seen>,
        samples: Vec<f32>,
    }

    impl Harness {
        fn new(format: SourceFormat) -> Self {
            let counters = Arc::new(Counters::new());
            Self {
                pipeline: Pipeline::new(format, Arc::clone(&counters)).expect("a pipeline"),
                counters,
                seen: Vec::new(),
                samples: Vec::new(),
            }
        }

        fn packet(&mut self, input: Input<'_>, discontinuity: bool) {
            // One list for both callbacks, to see their order.
            let seen = core::cell::RefCell::new(&mut self.seen);
            let samples = &mut self.samples;
            self.pipeline.packet(
                input,
                discontinuity,
                &mut |block| {
                    samples.extend_from_slice(block);
                    seen.borrow_mut().push(Seen::Block(block.len() / CHANNELS));
                },
                &mut |event| seen.borrow_mut().push(Seen::Event(event)),
            );
        }

        fn tone(&mut self, frames: usize) {
            let bytes: Vec<u8> = (0..frames * CHANNELS)
                .flat_map(|n| (0.25 * ((n / 2) as f32 * 0.05).sin() + 0.3).to_le_bytes())
                .collect();
            self.packet(Input::Samples(&bytes), false);
        }

        fn zeros(&mut self, frames: usize) {
            let bytes = vec![0_u8; frames * SourceFormat::WANTED.bytes_per_frame()];
            self.packet(Input::Samples(&bytes), false);
        }

        fn idle(&mut self, elapsed: Duration) {
            let seen = &mut self.seen;
            self.pipeline
                .idle(elapsed, &mut |event| seen.push(Seen::Event(event)));
        }

        fn blocks(&self) -> usize {
            self.seen
                .iter()
                .filter(|seen| matches!(seen, Seen::Block(_)))
                .count()
        }

        fn events(&self) -> Vec<CaptureEvent> {
            self.seen
                .iter()
                .filter_map(|seen| match seen {
                    Seen::Event(event) => Some(*event),
                    Seen::Block(_) => None,
                })
                .collect()
        }
    }

    #[test]
    fn sound_reaches_the_sink_block_by_block() {
        let mut harness = Harness::new(SourceFormat::WANTED);
        for _ in 0..10 {
            harness.tone(PACKET_FRAMES);
        }
        assert_eq!(harness.blocks(), 10);
        assert!(harness.events().is_empty());
        assert_eq!(harness.samples.len(), 10 * PACKET_FRAMES * CHANNELS);
        assert!(!harness.counters.is_silent());
        assert!(!harness.pipeline.is_silent());
        assert_eq!(
            harness.counters.snapshot(),
            CaptureStats {
                packets: 10,
                frames_captured: 4_800,
                frames_delivered: 4_800,
                ..CaptureStats::default()
            }
        );
    }

    #[test]
    fn a_capture_that_hears_nothing_never_calls_the_sink() {
        // What the device delivers while nothing plays: zeros, not flagged.
        let mut harness = Harness::new(SourceFormat::WANTED);
        for _ in 0..300 {
            harness.zeros(PACKET_FRAMES);
        }
        // And what it could deliver instead: packets flagged as silent.
        for _ in 0..300 {
            harness.packet(
                Input::Silence {
                    frames: PACKET_FRAMES,
                },
                false,
            );
        }
        assert!(harness.seen.is_empty(), "no block and no event");
        assert!(harness.counters.is_silent());
        let stats = harness.counters.snapshot();
        assert_eq!(stats.packets, 600);
        assert_eq!(stats.frames_captured, 600 * PACKET_FRAMES as u64);
        assert_eq!(stats.frames_delivered, 0);
        assert_eq!(stats.frames_withheld, 600 * PACKET_FRAMES as u64);
        assert_eq!(stats.packets_flagged_silent, 300);
    }

    #[test]
    fn after_sound_a_hold_of_silence_is_delivered_then_silence_is_said_once() {
        let mut harness = Harness::new(SourceFormat::WANTED);
        harness.tone(PACKET_FRAMES);
        let held = (SILENCE_HOLD_FRAMES / PACKET_FRAMES as u64) as usize;
        for _ in 0..held + 50 {
            harness.zeros(PACKET_FRAMES);
        }
        assert_eq!(harness.blocks(), 1 + held);
        assert_eq!(harness.events(), [CaptureEvent::Silence]);
        // The event comes after the last block, where the next block would
        // have been.
        assert_eq!(
            harness.seen.get(1 + held),
            Some(&Seen::Event(CaptureEvent::Silence))
        );
        // What the sink saw last is silence.
        let tail = &harness.samples[harness.samples.len() - PACKET_FRAMES * CHANNELS..];
        assert!(tail.iter().all(|sample| *sample == 0.0));
        assert!(harness.counters.is_silent());

        // Sound returns: the sink is called again, without another event.
        harness.tone(PACKET_FRAMES);
        assert_eq!(harness.blocks(), 2 + held);
        assert_eq!(harness.events(), [CaptureEvent::Silence]);
        assert!(!harness.counters.is_silent());
    }

    #[test]
    fn a_packet_flagged_silent_is_not_read_and_counts_as_quiet() {
        let mut harness = Harness::new(SourceFormat::WANTED);
        harness.tone(PACKET_FRAMES);
        harness.packet(
            Input::Silence {
                frames: PACKET_FRAMES,
            },
            false,
        );
        // Within the hold: delivered, as zeros.
        assert_eq!(harness.blocks(), 2);
        let tail = &harness.samples[PACKET_FRAMES * CHANNELS..];
        assert_eq!(tail.len(), PACKET_FRAMES * CHANNELS);
        assert!(tail.iter().all(|sample| *sample == 0.0));
        assert_eq!(harness.counters.snapshot().packets_flagged_silent, 1);
    }

    #[test]
    fn a_device_that_goes_mute_is_silent_after_the_hold() {
        let mut harness = Harness::new(SourceFormat::WANTED);
        harness.tone(PACKET_FRAMES);
        for _ in 0..9 {
            harness.idle(Duration::from_millis(100));
        }
        assert!(harness.events().is_empty());
        harness.idle(Duration::from_millis(100));
        harness.idle(Duration::from_millis(100));
        assert_eq!(harness.events(), [CaptureEvent::Silence]);
        assert!(harness.counters.is_silent());
        // Idle time before any sound says nothing.
        let mut fresh = Harness::new(SourceFormat::WANTED);
        fresh.idle(Duration::from_secs(3_600));
        assert!(fresh.seen.is_empty());
    }

    #[test]
    fn a_discontinuity_is_told_before_the_blocks_it_precedes() {
        let mut harness = Harness::new(SourceFormat::WANTED);
        // The first packet of a capture is always flagged: not told.
        let bytes: Vec<u8> = (0..PACKET_FRAMES * CHANNELS)
            .flat_map(|_| 0.5_f32.to_le_bytes())
            .collect();
        harness.packet(Input::Samples(&bytes), true);
        assert_eq!(harness.seen, [Seen::Block(PACKET_FRAMES)]);

        harness.packet(Input::Samples(&bytes), true);
        assert_eq!(
            harness.seen,
            [
                Seen::Block(PACKET_FRAMES),
                Seen::Event(CaptureEvent::Discontinuity),
                Seen::Block(PACKET_FRAMES),
            ]
        );
        assert_eq!(harness.counters.snapshot().discontinuities, 1);
    }

    #[test]
    fn a_discontinuity_during_silence_is_counted_but_not_told() {
        let mut harness = Harness::new(SourceFormat::WANTED);
        harness.zeros(PACKET_FRAMES);
        let bytes = vec![0_u8; PACKET_FRAMES * 8];
        harness.packet(Input::Samples(&bytes), true);
        assert!(harness.seen.is_empty());
        assert_eq!(harness.counters.snapshot().discontinuities, 1);
    }

    #[test]
    fn a_block_just_under_the_threshold_is_quiet_and_one_at_it_is_not() {
        use super::super::silence::SILENCE_PEAK;
        let mut harness = Harness::new(SourceFormat::WANTED);
        let quiet: Vec<u8> = (0..PACKET_FRAMES * CHANNELS)
            .flat_map(|_| (SILENCE_PEAK * 0.9).to_le_bytes())
            .collect();
        harness.packet(Input::Samples(&quiet), false);
        assert_eq!(harness.blocks(), 0);
        let audible: Vec<u8> = (0..PACKET_FRAMES * CHANNELS)
            .flat_map(|_| SILENCE_PEAK.to_le_bytes())
            .collect();
        harness.packet(Input::Samples(&audible), false);
        assert_eq!(harness.blocks(), 1);
    }

    #[test]
    fn another_rate_and_layout_reach_the_sink_as_48_khz_stereo() {
        let format = SourceFormat {
            sample_rate: 44_100,
            channels: 1,
            encoding: SampleEncoding::Int16,
        };
        let mut harness = Harness::new(format);
        // One second in packets of 10 ms.
        for packet in 0..100 {
            let bytes: Vec<u8> = (0..441)
                .flat_map(|n| {
                    let phase = (packet * 441 + n) as f32 * 0.1;
                    ((phase.sin() * 12_000.0) as i16).to_le_bytes()
                })
                .collect();
            harness.packet(Input::Samples(&bytes), false);
        }
        let stats = harness.counters.snapshot();
        assert_eq!(stats.frames_captured, 44_100);
        assert!(
            (47_900..=48_000).contains(&stats.frames_delivered),
            "delivered {}",
            stats.frames_delivered
        );
        assert_eq!(
            harness.samples.len() as u64,
            stats.frames_delivered * CHANNELS as u64
        );
        // Both sides carry the one channel.
        assert!(
            harness
                .samples
                .chunks_exact(CHANNELS)
                .all(|frame| frame[0] == frame[1])
        );
        for seen in &harness.seen {
            let Seen::Block(frames) = seen else {
                panic!("no event expected: {seen:?}");
            };
            assert!((1..=MAX_BLOCK_FRAMES).contains(frames));
        }
    }

    #[test]
    fn a_format_that_cannot_be_converted_has_no_pipeline() {
        let format = SourceFormat {
            sample_rate: 48_000,
            channels: 0,
            encoding: SampleEncoding::Float32,
        };
        assert!(Pipeline::new(format, Arc::new(Counters::new())).is_none());
    }
}
