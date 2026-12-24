//! The whole voice path without devices: a speech-like signal goes
//! through the capture chain, through a simulated network that loses and
//! reorders packets, and through the playback chain.
//!
//! ```text
//! signal -> CaptureChain -> packets -> loss, reordering -> PlaybackChain -> signal
//! ```
//!
//! Time is simulated in 20 ms slots: two capture blocks, at most one
//! packet, what arrives in the slot, two rendered blocks.
//!
//! # What is measured
//!
//! Input and output are compared by their loudness over time: the root
//! mean square of every 10 ms block, after finding the delay of the path.
//!
//! - **Continuity**: the share of blocks in which the input is clearly
//!   audible and the output is all but silent (more than 20 dB below what
//!   the path makes of that input). Those are the holes a listener hears.
//! - **Quality**: the correlation of the two loudness curves, and the
//!   overall gain of the path.
//! - **Order and bookkeeping**: every frame of output is accounted for as
//!   decoded, rebuilt or concealed, and the playout clock does not jump.
//!
//! The thresholds are in [`Expect`], one row per loss rate, next to what
//! was measured when the test was written.

mod common;

use std::collections::VecDeque;

use common::Lcg;
use parties_audio::capture::CaptureChain;
use parties_audio::codec::ChannelLayout;
use parties_audio::constants::{FRAME_SIZE, SAMPLE_RATE};
use parties_audio::echo::EchoStage;
use parties_audio::jitter::DecodeStats;
use parties_audio::level::rms;
use parties_audio::playback::{MixKind, PlaybackChain};
use parties_audio::ring::AudioPacket;
use parties_proto::ids::TrackId;

/// The length of the signal: ten seconds.
const SLOTS: usize = 500;

/// Slots of silence after the signal: one second.
const TAIL_SLOTS: usize = 50;

/// The share of the packets that survive loss and arrive later than their
/// successor.
const REORDER_SHARE: f64 = 0.08;

/// A voiced, speech-like signal: a pitch that glides between 110 and
/// 160 Hz with harmonics up to 3.5 kHz falling off like a voice, under a
/// syllable-like envelope of 3 Hz that never stays quiet for longer than
/// the hold of the gate.
struct Voice {
    phase: f64,
    n: u64,
}

impl Voice {
    fn new() -> Self {
        Self { phase: 0.0, n: 0 }
    }

    fn block(&mut self) -> [f32; FRAME_SIZE] {
        let mut block = [0.0; FRAME_SIZE];
        for sample in &mut block {
            let t = self.n as f64 / f64::from(SAMPLE_RATE);
            let pitch = 135.0 + 25.0 * (2.0 * std::f64::consts::PI * 0.7 * t).sin();
            self.phase += 2.0 * std::f64::consts::PI * pitch / f64::from(SAMPLE_RATE);
            let envelope = 0.15 + 0.85 * (0.5 + 0.5 * (2.0 * std::f64::consts::PI * 3.0 * t).sin());
            let mut value = 0.0;
            let mut harmonic = 1.0;
            while harmonic * pitch < 3_500.0 {
                value += (self.phase * harmonic).sin() / harmonic;
                harmonic += 1.0;
            }
            *sample = (0.22 * envelope * value) as f32;
            self.n += 1;
        }
        block
    }
}

/// What a run gave.
#[derive(Debug)]
struct Outcome {
    sent: usize,
    lost: usize,
    /// The delay of the path in 10 ms blocks.
    delay_blocks: usize,
    /// The correlation of the loudness curves of input and output.
    correlation: f64,
    /// Output level over input level.
    gain: f64,
    /// The share of audible input blocks whose output is a hole.
    hole_share: f64,
    stats: DecodeStats,
    /// Frames of output from the first packet played to the end.
    frames_out: u64,
}

fn correlation(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len().min(b.len()) as f64;
    let mean_a = a.iter().sum::<f64>() / n;
    let mean_b = b.iter().sum::<f64>() / n;
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (&x, &y) in a.iter().zip(b) {
        ab += (x - mean_a) * (y - mean_b);
        aa += (x - mean_a) * (x - mean_a);
        bb += (y - mean_b) * (y - mean_b);
    }
    ab / (aa * bb).sqrt().max(1e-30)
}

fn run(loss: f64, seed: u64) -> Outcome {
    let track = TrackId(42);
    let mut capture = CaptureChain::new(track).expect("the capture chain");
    // This voice is one for the jitter buffer, not for a network that knows
    // speech: `tests/noise.rs` has that.
    capture.set_denoise_enabled(false);
    let mut playback = PlaybackChain::new(ChannelLayout::Mono);
    let mut echo = EchoStage::off();
    let mut voice = Voice::new();
    let mut rng = Lcg(seed);

    // Packets in flight, with the slot in which they arrive.
    let mut in_flight: VecDeque<(usize, AudioPacket)> = VecDeque::new();
    let mut input_levels = Vec::new();
    let mut output_levels = Vec::new();
    let (mut sent, mut lost, mut reordered) = (0, 0, 0);
    let mut last_arrived_seq: Option<u16> = None;
    let mut out_of_order_arrivals = 0;

    // A tail lets the hold of the gate, the jitter buffer and concealment
    // run out.
    for slot in 0..SLOTS + TAIL_SLOTS {
        // Capture: two blocks.
        for half in 0..2 {
            let mut block = if slot < SLOTS {
                voice.block()
            } else {
                [0.0; FRAME_SIZE]
            };
            input_levels.push(f64::from(rms(&block)));
            let capture_time = ((slot * 2 + half) * FRAME_SIZE) as u32;
            let outcome = capture.process(&mut block, capture_time, &mut echo);
            if let Some(packet) = outcome.packet {
                sent += 1;
                assert_eq!(packet.header.track, track);
                if rng.next_unit() < loss {
                    lost += 1;
                    continue;
                }
                // One slot of transit; some packets take two or three
                // more and arrive behind their successors.
                let extra = if rng.next_unit() < REORDER_SHARE {
                    reordered += 1;
                    1 + (rng.next_u32() % 2) as usize
                } else {
                    0
                };
                let queued = AudioPacket::new(packet.header, packet.payload).expect("a packet");
                in_flight.push_back((slot + 1 + extra, queued));
            }
        }

        // The network delivers what is due in this slot.
        let mut index = 0;
        while index < in_flight.len() {
            if in_flight[index].0 <= slot {
                let (_, packet) = in_flight.remove(index).expect("an index in range");
                if let Some(previous) = last_arrived_seq
                    && packet.header.seq.wrapping_sub(previous) > 32_768
                {
                    out_of_order_arrivals += 1;
                }
                last_arrived_seq = Some(packet.header.seq);
                playback.push(MixKind::Voice, &packet.header, packet.payload());
            } else {
                index += 1;
            }
        }

        // Playback: two blocks.
        for half in 0..2 {
            let mut output = [0.0_f32; FRAME_SIZE * 2];
            let now_us = ((slot * 2 + half) * 10_000) as i64;
            playback.render(&mut output, now_us, &mut echo);
            let left: Vec<f32> = output.chunks_exact(2).map(|frame| frame[0]).collect();
            assert!(
                left.iter()
                    .all(|sample| sample.is_finite() && sample.abs() <= 1.0)
            );
            for frame in output.chunks_exact(2) {
                assert_eq!(frame[0], frame[1], "voice plays on both channels alike");
            }
            output_levels.push(f64::from(rms(&left)));
        }
    }
    if reordered > 0 && loss < 0.5 {
        assert!(out_of_order_arrivals > 0, "the network did reorder");
    }

    // The delay of the path: the shift at which the loudness curves fit
    // best.
    let span = SLOTS * 2 - 100;
    let (delay_blocks, best) = (0..40)
        .map(|delay| {
            (
                delay,
                correlation(
                    &input_levels[50..50 + span],
                    &output_levels[50 + delay..50 + delay + span],
                ),
            )
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .expect("delays to try");

    let input = &input_levels[50..50 + span];
    let output = &output_levels[50 + delay_blocks..50 + delay_blocks + span];
    let gain = (output.iter().map(|x| x * x).sum::<f64>()
        / input.iter().map(|x| x * x).sum::<f64>())
    .sqrt();
    let audible: Vec<(f64, f64)> = input
        .iter()
        .zip(output)
        .filter(|(level, _)| **level > 0.05)
        .map(|(&level, &out)| (level, out))
        .collect();
    let holes = audible
        .iter()
        .filter(|(level, out)| *out < level * gain * 0.1)
        .count();

    let stats = playback.voice().decode_stats();
    Outcome {
        sent,
        lost,
        delay_blocks,
        correlation: best,
        gain,
        hole_share: holes as f64 / audible.len() as f64,
        stats,
        frames_out: stats.normal + stats.fec + stats.plc,
    }
}

/// What a loss rate must give.
struct Expect {
    loss: f64,
    /// The correlation of the loudness curves, at least.
    min_correlation: f64,
    /// The share of audible blocks that are holes, at most.
    max_hole_share: f64,
    /// The share of output frames decoded from their own packet, at least.
    min_normal_share: f64,
    /// Whether forward error correction must have been used.
    fec_used: bool,
}

/// Measured when this was written, over seeds 1 to 3 (the delay of the
/// path was 100 to 120 ms and its gain 1.70 to 1.79 in every run):
///
/// | Loss | Correlation | Holes | Decoded normally | Rebuilt by FEC | Concealed |
/// |---|---|---|---|---|---|
/// | 0% | 0.974 | 0 | 98.1% | 0 | 10 frames, all after the end |
/// | 5% | 0.963 to 0.973 | 0 | 93.0 to 93.3% | 24 to 26 of 25 to 27 lost | 11 to 12 |
/// | 20% | 0.930 to 0.954 | 0 | 79.1 to 83.3% | 63 to 80 of 78 to 100 lost | 24 to 30 |
const EXPECTATIONS: [Expect; 3] = [
    Expect {
        loss: 0.0,
        min_correlation: 0.95,
        max_hole_share: 0.0,
        min_normal_share: 0.97,
        fec_used: false,
    },
    Expect {
        loss: 0.05,
        min_correlation: 0.93,
        max_hole_share: 0.01,
        min_normal_share: 0.90,
        fec_used: true,
    },
    Expect {
        loss: 0.20,
        min_correlation: 0.88,
        max_hole_share: 0.03,
        min_normal_share: 0.70,
        fec_used: true,
    },
];

#[test]
fn speech_survives_loss_and_reordering() {
    for expect in &EXPECTATIONS {
        for seed in [1, 2] {
            let outcome = run(expect.loss, seed);
            println!("loss {:.0}% seed {seed}: {outcome:?}", expect.loss * 100.0);

            // The whole signal was sent: the gate stayed open.
            assert!(outcome.sent >= SLOTS - 2, "{} packets sent", outcome.sent);
            if expect.loss == 0.0 {
                assert_eq!(outcome.lost, 0);
            } else {
                let share = outcome.lost as f64 / outcome.sent as f64;
                assert!(
                    (share - expect.loss).abs() < expect.loss * 0.5 + 0.01,
                    "lost {share:.3} of the packets"
                );
            }

            // Quality.
            assert!(
                outcome.correlation >= expect.min_correlation,
                "loss {}: correlation {:.3}",
                expect.loss,
                outcome.correlation
            );
            // Make-up gain is +6 dB; suppression and the codec take a
            // little off.
            assert!(
                (1.2..=2.4).contains(&outcome.gain),
                "loss {}: gain {:.2}",
                expect.loss,
                outcome.gain
            );
            // Mouth to ear, without devices and transit: the pre-buffer
            // and the frame, 60 to 140 ms.
            assert!(
                (6..=14).contains(&outcome.delay_blocks),
                "loss {}: delay {} blocks",
                expect.loss,
                outcome.delay_blocks
            );

            // Continuity.
            assert!(
                outcome.hole_share <= expect.max_hole_share,
                "loss {}: {:.3} of the audible blocks are holes",
                expect.loss,
                outcome.hole_share
            );
            let normal_share = outcome.stats.normal as f64 / outcome.frames_out as f64;
            assert!(
                normal_share >= expect.min_normal_share,
                "loss {}: {:.3} of the frames decoded normally",
                expect.loss,
                normal_share
            );
            assert_eq!(
                expect.fec_used,
                outcome.stats.fec > 0,
                "loss {}",
                expect.loss
            );

            // Order: reordering alone never makes the clock jump, and loss
            // of this kind does so at most a few times.
            if expect.loss == 0.0 {
                assert_eq!(outcome.stats.resync, 0);
                assert_eq!(
                    outcome.stats.plc, 10,
                    "only the end of the signal is concealed"
                );
            } else {
                assert!(
                    outcome.stats.resync <= 3,
                    "{} resyncs",
                    outcome.stats.resync
                );
            }
        }
    }
}

#[test]
fn a_pause_of_the_speaker_is_a_pause_for_the_listener() {
    // Two seconds of speech, two of silence, two of speech.
    let track = TrackId(5);
    let mut capture = CaptureChain::new(track).expect("the capture chain");
    // This voice is one for the jitter buffer, not for a network that knows
    // speech: `tests/noise.rs` has that.
    capture.set_denoise_enabled(false);
    let mut playback = PlaybackChain::new(ChannelLayout::Mono);
    let mut echo = EchoStage::off();
    let mut voice = Voice::new();
    let mut heard = Vec::new();
    let mut ends = 0;
    let mut packets = 0;
    for block_index in 0..600u32 {
        let speaking = !(200..400).contains(&block_index);
        let mut block = if speaking {
            voice.block()
        } else {
            [0.0; FRAME_SIZE]
        };
        let outcome = capture.process(&mut block, block_index * FRAME_SIZE as u32, &mut echo);
        if let Some(packet) = outcome.packet {
            packets += 1;
            ends += usize::from(
                packet
                    .header
                    .flags
                    .contains(parties_proto::media::AudioFlags::END_OF_TALKSPURT),
            );
            playback.push(MixKind::Voice, &packet.header, packet.payload);
        }
        let mut output = [0.0_f32; FRAME_SIZE * 2];
        playback.render(&mut output, i64::from(block_index) * 10_000, &mut echo);
        heard.push(rms(&output));
    }
    // 2 s of speech and the hold of 300 ms make 115 packets; the second
    // 2 s are cut off at their end and make 100. The gate may need a
    // block or two to open on a first syllable.
    assert!((211..=215).contains(&packets), "{packets} packets");
    assert_eq!(
        ends, 1,
        "the first talkspurt ended once; the second is still open"
    );
    // Deep in the pause the listener hears nothing: the hold (300 ms),
    // the jitter buffer (80 ms) and concealment (200 ms) are over.
    assert!(heard[300..390].iter().all(|&level| level < 1e-4));
    // And the second talkspurt is heard, without a jump of the clock.
    assert!(heard[450..590].iter().sum::<f32>() / 140.0 > 0.02);
    let stats = playback.voice().decode_stats();
    assert_eq!(stats.resync, 0);
    assert_eq!(stats.fec, 0);
    assert_eq!(playback.voice().drop_stats().late, 0);
}
