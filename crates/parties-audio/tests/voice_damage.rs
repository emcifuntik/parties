//! The voice and the sound of a stream under damage, in simulated time:
//! jitter of up to 200 ms, a sender whose clock runs a little fast or slow,
//! pauses of the sender (DTX), loss across the wrap of the sequence, and a
//! real Opus stream mixed with garbage, copies, cut packets and bursts of
//! loss.
//!
//! A sender emits one packet per 20 ms of its own clock; the network
//! delays each by a base and a random jitter, loses and copies some; the
//! receiver asks its jitter buffer for a frame every 20 ms of its clock.
//! Everything runs on numbers: no thread, no sleep, no device.
//!
//! The promises (`parties_audio::jitter`):
//!
//! - The queue never holds more than its bound, and the delay a packet
//!   is played with stays bounded: the playout does not drift away from
//!   the sender, whichever clock is faster.
//! - Play never goes back and never repeats a packet.
//! - After a pause of the sender the next words are played from their
//!   first packet, with the delay of the pre-buffer.
//! - Garbage, copies and cut packets cost at most their own frames: the
//!   output stays finite and within full scale, and the mixer goes on.

mod common;

use common::{encode_all, energy, make_reference};
use parties_audio::constants::OPUS_FRAME_SIZE;
use parties_audio::jitter::{
    JitterBuffer, JitterDepth, MAX_JITTER_PACKETS, MAX_RESIDENCE_FRAMES, Playout,
    STREAM_MAX_JITTER_PACKETS, seq_diff,
};
use parties_audio::mixer::{MixerConfig, VoiceMixer};
use parties_proto::ids::TrackId;
use proptest::prelude::*;

/// One frame: 20 ms, in microseconds.
const FRAME_US: i64 = 20_000;

/// A xorshift generator: a run repeats for its seed.
struct Rng(u64);

impl Rng {
    const fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn below(&mut self, bound: i64) -> i64 {
        if bound <= 0 {
            0
        } else {
            (self.next() % bound.unsigned_abs()) as i64
        }
    }
}

/// What the path and the sender do.
#[derive(Clone, Copy, Debug)]
struct Path {
    seed: u64,
    /// How much faster the sender's clock runs than the receiver's, in
    /// parts per million; negative: slower.
    drift_ppm: i64,
    /// The delay every packet has.
    base_delay_us: i64,
    /// The most extra delay a packet gets, uniform from 0.
    jitter_us: i64,
    /// The share of packets lost.
    loss: f64,
    /// The share of packets that arrive twice.
    duplicate: f64,
    /// Talk spurts and pauses: `Some((talk, pause))` in frames, each drawn
    /// uniformly from the number to twice the number; `None`: the sender
    /// never pauses.
    dtx: Option<(i64, i64)>,
    /// The first sequence number.
    first_seq: u16,
    /// How long the run lasts, in receiver frames.
    frames: i64,
}

impl Path {
    const fn clean(seed: u64) -> Self {
        Self {
            seed,
            drift_ppm: 0,
            base_delay_us: 30_000,
            jitter_us: 0,
            loss: 0.0,
            duplicate: 0.0,
            dtx: None,
            first_seq: 0,
            frames: 3_000,
        }
    }
}

/// One packet on its way.
#[derive(Clone, Copy, Debug)]
struct Sent {
    seq: u16,
    sent_us: i64,
    arrives_us: i64,
    /// The first packet of a talk spurt, after a pause of the sender.
    first_of_spurt: bool,
    /// A second copy of a packet.
    copy: bool,
}

/// What the receiver saw.
#[derive(Debug, Default)]
struct Heard {
    /// For every packet played: the time from its sending to its frame,
    /// with the receiver frame it was played in.
    delays: Vec<(i64, i64)>,
    /// The delay each talk spurt began with, for the spurts whose first
    /// packet was played.
    spurt_delays: Vec<i64>,
    /// Talk spurts whose first packet was not played.
    spurts_cut: usize,
    sent: usize,
    played: usize,
    rebuilt: usize,
    concealed: usize,
    longest_queue: usize,
}

/// The sender's packets for `path`, in the order they arrive.
fn send(path: &Path, rng: &mut Rng) -> Vec<Sent> {
    let duration_us = path.frames * FRAME_US;
    // The sender's period in receiver time.
    let period_us = FRAME_US as f64 * 1_000_000.0 / (1_000_000 + path.drift_ppm) as f64;
    let mut arrivals = Vec::new();
    let mut seq = path.first_seq;
    let mut tick = 0_i64;
    let mut talking_left = path
        .dtx
        .map_or(i64::MAX, |(talk, _)| talk + rng.below(talk + 1));
    let mut first_of_spurt = true;
    loop {
        let sent_us = (tick as f64 * period_us) as i64;
        if sent_us >= duration_us {
            break;
        }
        tick += 1;
        if talking_left == 0 {
            // A pause: nothing is sent, and the numbers go on without a
            // gap afterwards.
            let (_, pause) = path.dtx.expect("pauses only with DTX");
            let pause = pause + rng.below(pause + 1);
            tick += pause - 1;
            talking_left = path
                .dtx
                .map_or(i64::MAX, |(talk, _)| talk + rng.below(talk + 1));
            first_of_spurt = true;
            continue;
        }
        talking_left -= 1;
        let arrives_us = sent_us + path.base_delay_us + rng.below(path.jitter_us + 1);
        let lost = rng.unit() < path.loss;
        if !lost {
            arrivals.push(Sent {
                seq,
                sent_us,
                arrives_us,
                first_of_spurt,
                copy: false,
            });
        }
        if rng.unit() < path.duplicate {
            arrivals.push(Sent {
                seq,
                sent_us,
                arrives_us: arrives_us + rng.below(path.jitter_us + FRAME_US),
                first_of_spurt: false,
                copy: true,
            });
        }
        first_of_spurt = false;
        seq = seq.wrapping_add(1);
    }
    arrivals.sort_by_key(|sent| sent.arrives_us);
    arrivals
}

/// Runs `path` through a buffer of `depth`, checking the bounds on every
/// frame.
fn run(path: &Path, depth: JitterDepth) -> Heard {
    let mut rng = Rng::new(path.seed);
    let arrivals = send(path, &mut rng);
    let mut buffer = JitterBuffer::with_depth(depth);
    let mut heard = Heard {
        sent: arrivals.iter().filter(|sent| !sent.copy).count(),
        ..Heard::default()
    };
    // What was sent under each number: the original, or the copy of an
    // original that was lost.
    let mut sent_of: std::collections::HashMap<u16, Sent> = std::collections::HashMap::new();
    for sent in &arrivals {
        let entry = sent_of.entry(sent.seq).or_insert(*sent);
        if !sent.copy {
            *entry = *sent;
        }
    }
    let mut next = 0;
    let mut last_played: Option<u16> = None;
    // A drain at the end.
    for frame in 0..path.frames + i64::from(MAX_RESIDENCE_FRAMES) {
        let now = frame * FRAME_US;
        while next < arrivals.len() && arrivals[next].arrives_us <= now {
            let packet = arrivals[next];
            buffer.push(packet.seq, &packet.seq.to_le_bytes());
            next += 1;
        }
        heard.longest_queue = heard.longest_queue.max(buffer.len());
        assert!(
            buffer.len() <= depth.max_packets,
            "{} packets queued, {} the bound",
            buffer.len(),
            depth.max_packets
        );
        match buffer.next_frame() {
            Playout::Normal { seq, payload } => {
                assert_eq!(payload, &seq.to_le_bytes()[..], "the payload of its packet");
                if let Some(previous) = last_played {
                    assert!(
                        seq_diff(previous, seq) > 0,
                        "packet {seq} played after {previous}"
                    );
                }
                last_played = Some(seq);
                let sent = sent_of[&seq];
                let delay = now - sent.sent_us;
                heard.delays.push((frame, delay));
                if sent.first_of_spurt {
                    heard.spurt_delays.push(delay);
                }
                heard.played += 1;
            }
            Playout::Fec { .. } => heard.rebuilt += 1,
            Playout::Conceal { .. } => heard.concealed += 1,
            Playout::Silence => {}
        }
    }
    let spurts = arrivals.iter().filter(|sent| sent.first_of_spurt).count();
    heard.spurts_cut = spurts - heard.spurt_delays.len();
    heard
}

/// The middle and the largest delay of the packets played between
/// `from` and `to` (receiver frames), in milliseconds.
fn delays_between(heard: &Heard, from: i64, to: i64) -> (i64, i64) {
    let mut delays: Vec<i64> = heard
        .delays
        .iter()
        .filter(|(frame, _)| (from..to).contains(frame))
        .map(|(_, delay)| delay / 1_000)
        .collect();
    assert!(
        !delays.is_empty(),
        "something was played from {from} to {to}"
    );
    delays.sort_unstable();
    (delays[delays.len() / 2], delays[delays.len() - 1])
}

/// The most a packet can wait in a buffer of `depth` behind a path that
/// delays by up to `path_us`: the path, the queue, and a frame of rounding.
fn delay_bound_ms(depth: JitterDepth, path: &Path) -> i64 {
    (path.base_delay_us + path.jitter_us) / 1_000 + (depth.max_packets as i64 + 1) * 20
}

/// A sender a little faster or slower than the receiver, for ten minutes
/// of simulated time, behind a path with jitter: the delay never leaves its
/// bound, and in the last minute it is where it was after the first.
///
/// A voice talks the way people do, 2 to 4 s at a time with half a second
/// to a second of quiet in between, and catches up with a slower sender in
/// those pauses. Over a long stretch without a pause it would not: the
/// cushion of its pre-buffer runs out, and every packet the jitter delays
/// past its frame is lost, as in the C++ (`parties_audio::jitter`,
/// "Known weaknesses kept from the C++"). The sound of a stream has no
/// pauses, and primes again by itself.
fn the_playout_does_not_drift(depth: JitterDepth, drift_ppm: i64) {
    let dtx = (depth == JitterDepth::VOICE).then_some((100, 25));
    let path = Path {
        drift_ppm,
        jitter_us: 40_000,
        dtx,
        frames: 30_000,
        ..Path::clean(drift_ppm.unsigned_abs() + 7)
    };
    let heard = run(&path, depth);
    let first = delays_between(&heard, 1_500, 4_500);
    let last = delays_between(&heard, 27_000, 30_000);
    println!(
        "{depth:?} at {drift_ppm} ppm: first minute {first:?} ms, last minute {last:?} ms, \
         played {} of {} sent, {} rebuilt, {} concealed, longest queue {}",
        heard.played, heard.sent, heard.rebuilt, heard.concealed, heard.longest_queue
    );
    let bound = delay_bound_ms(depth, &path);
    assert!(first.1 <= bound && last.1 <= bound, "over {bound} ms");
    // Ten minutes at 0.5 % is three seconds of the sender's time: had the
    // buffer followed it, the middle delay would have moved by that much.
    assert!(
        (last.0 - first.0).abs() <= bound - path.base_delay_us / 1_000,
        "the middle delay moved from {} to {} ms",
        first.0,
        last.0
    );
    // A clock that is off by half a percent costs about that share of the
    // packets, never more than a few percent.
    assert!(
        heard.played * 100 >= heard.sent * 95,
        "{} of {} played",
        heard.played,
        heard.sent
    );
}

#[test]
fn a_fast_sender_does_not_make_a_voice_drift() {
    the_playout_does_not_drift(JitterDepth::VOICE, 5_000);
}

#[test]
fn a_slow_sender_does_not_make_a_voice_drift() {
    the_playout_does_not_drift(JitterDepth::VOICE, -5_000);
}

#[test]
fn a_fast_sender_does_not_make_the_sound_of_a_stream_drift() {
    the_playout_does_not_drift(JitterDepth::STREAM, 5_000);
}

#[test]
fn a_slow_sender_does_not_make_the_sound_of_a_stream_drift() {
    the_playout_does_not_drift(JitterDepth::STREAM, -5_000);
}

#[test]
fn jitter_of_up_to_200_ms_keeps_the_queues_bounded_and_the_play_in_order() {
    for (depth, max_packets) in [
        (JitterDepth::VOICE, MAX_JITTER_PACKETS),
        (JitterDepth::STREAM, STREAM_MAX_JITTER_PACKETS),
    ] {
        for jitter_ms in [0, 20, 50, 100, 200] {
            let path = Path {
                jitter_us: jitter_ms * 1_000,
                loss: 0.02,
                duplicate: 0.02,
                ..Path::clean(jitter_ms.unsigned_abs() + 11)
            };
            let heard = run(&path, depth);
            let (middle, worst) = delays_between(&heard, 100, path.frames);
            println!(
                "{jitter_ms} ms of jitter, {depth:?}: delay {middle} ms (worst {worst} ms), \
                 played {} of {} arrivals, {} rebuilt, {} concealed, longest queue {}",
                heard.played, heard.sent, heard.rebuilt, heard.concealed, heard.longest_queue
            );
            assert!(heard.longest_queue <= max_packets);
            assert!(worst <= delay_bound_ms(depth, &path), "worst {worst} ms");
            // Jitter within the depth of the buffer costs (nearly) nothing
            // beyond the loss itself.
            if jitter_ms <= 50 {
                assert!(
                    heard.played * 100 >= heard.sent * 90,
                    "{jitter_ms} ms: {} of {} played",
                    heard.played,
                    heard.sent
                );
            } else {
                // Beyond it, the buffer keeps playing what it can: most of it.
                assert!(
                    heard.played * 2 >= heard.sent,
                    "{jitter_ms} ms: {} of {} played",
                    heard.played,
                    heard.sent
                );
            }
        }
    }
}

#[test]
fn after_each_pause_the_next_words_play_from_their_first_packet() {
    // Talk for 2 to 4 s, pause for 3 to 6 s: longer than the 200 ms a
    // buffer conceals before it goes silent. The sequence wraps early on.
    let path = Path {
        dtx: Some((100, 150)),
        jitter_us: 30_000,
        frames: 50_000,
        first_seq: 65_000,
        ..Path::clean(99)
    };
    let heard = run(&path, JitterDepth::VOICE);
    println!(
        "pauses: {} spurts played from their start, {} cut, delays {:?}",
        heard.spurt_delays.len(),
        heard.spurts_cut,
        &heard.spurt_delays[..heard.spurt_delays.len().min(20)]
    );
    assert!(heard.spurt_delays.len() >= 50, "{heard:?}");
    assert_eq!(
        heard.spurts_cut, 0,
        "the first words of a spurt are not lost"
    );
    // Each spurt starts with the delay of the pre-buffer and the path,
    // whatever came before it: the delay does not pile up pause after
    // pause.
    let bound = (path.base_delay_us + path.jitter_us) / 1_000 + 4 * 20 + 20;
    for delay in &heard.spurt_delays {
        assert!(delay / 1_000 <= bound, "a spurt began {delay} us late");
    }
    // Across the wrap of the sequence and the pauses, every packet played.
    assert_eq!(heard.played, heard.sent);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Whatever the drift, the jitter, the loss, the copies, the pauses and
    /// where the sequence starts: the bounds hold, play stays in order,
    /// and the delay stays within its bound.
    #[test]
    fn no_path_breaks_the_bounds(
        seed in any::<u64>(),
        drift_ppm in -20_000_i64..20_000,
        jitter_ms in 0_i64..200,
        loss in 0.0_f64..0.3,
        duplicate in 0.0_f64..0.1,
        dtx in prop::option::of((5_i64..200, 5_i64..100)),
        first_seq in any::<u16>(),
        stream in any::<bool>(),
    ) {
        let path = Path {
            seed,
            drift_ppm,
            base_delay_us: 10_000,
            jitter_us: jitter_ms * 1_000,
            loss,
            duplicate,
            dtx,
            first_seq,
            frames: 3_000,
        };
        let depth = if stream { JitterDepth::STREAM } else { JitterDepth::VOICE };
        // `run` asserts the queue's bound and the order of play.
        let heard = run(&path, depth);
        // The buffer's own promise: no packet stays longer than
        // `MAX_RESIDENCE_FRAMES`, however it is lost, copied or drifts.
        // The tighter bound of the tests above does not hold here: a
        // spurt that loss left shorter than the pre-buffer waits out the
        // prime timeout first (200 ms), as the module documents.
        let bound_ms = (path.base_delay_us + path.jitter_us) / 1_000
            + (i64::from(MAX_RESIDENCE_FRAMES) + 1) * 20;
        if let Some(&(_, worst)) = heard.delays.iter().max_by_key(|(_, delay)| *delay) {
            prop_assert!(
                worst / 1_000 <= bound_ms,
                "a packet played {} ms after it was sent", worst / 1_000
            );
        }
    }
}

/// A voice stream of real Opus packets, the way a hostile path and a
/// broken peer deliver it: bursts of loss, copies, packets swapped,
/// garbage and packets cut short in between.
#[test]
fn a_real_voice_mixed_with_garbage_loss_and_copies_plays_on() {
    let frames = 1_000;
    let (packets, _) = encode_all(&make_reference(frames));
    let mut rng = Rng::new(5);
    let mut mixer = VoiceMixer::new(MixerConfig::VOICE);
    let track = TrackId(9);
    let mut output = [0.0_f32; OPUS_FRAME_SIZE];
    let mut total_energy = 0.0;
    let mut garbage_sent = 0;
    let mut held_back: Option<(u16, Vec<u8>)> = None;
    let mut burst = 0;
    for tick in 0..packets.len() + 20 {
        if let Some(packet) = packets.get(tick) {
            if burst == 0 && rng.unit() < 0.02 {
                // A burst of three to eight packets.
                burst = 3 + rng.below(6);
            }
            let lost = burst > 0 || rng.unit() < 0.05;
            burst = (burst - 1).max(0);
            if !lost {
                match rng.below(10) {
                    // Swapped with the next one.
                    0 if held_back.is_none() => {
                        held_back = Some((packet.seq, packet.bytes.clone()));
                    }
                    // Twice.
                    1 => {
                        mixer.push_packet(track, packet.seq, &packet.bytes);
                        mixer.push_packet(track, packet.seq, &packet.bytes);
                    }
                    // Cut short.
                    2 => {
                        let cut = packet.bytes.len() / 2;
                        mixer.push_packet(track, packet.seq, &packet.bytes[..cut]);
                    }
                    // Garbage under its number.
                    3 => {
                        let bytes: Vec<u8> = (0..packet.bytes.len().max(3))
                            .map(|_| rng.next() as u8)
                            .collect();
                        mixer.push_packet(track, packet.seq, &bytes);
                        garbage_sent += 1;
                    }
                    _ => {
                        mixer.push_packet(track, packet.seq, &packet.bytes);
                    }
                }
                if let Some((seq, bytes)) = held_back.take_if(|(seq, _)| *seq != packet.seq) {
                    mixer.push_packet(track, seq, &bytes);
                }
            }
            // Empty packets and packets of every length up to the limit.
            if rng.unit() < 0.01 {
                mixer.push_packet(track, packet.seq.wrapping_add(3), &[]);
            }
        }
        output.fill(0.0);
        mixer.mix_output(&mut output, tick as i64 * FRAME_US);
        for sample in output {
            assert!(sample.is_finite(), "a sample that is not a number");
            assert!(sample.abs() <= 1.0, "a sample over full scale: {sample}");
        }
        total_energy += energy(&output);
    }
    let decoded = mixer.decode_stats();
    let drops = mixer.drop_stats();
    println!(
        "chaos: {decoded:?}, {drops:?}, decode errors {}, garbage sent {garbage_sent}, \
         energy {total_energy:.1}",
        mixer.decode_errors()
    );
    // The voice was heard through it all, and its gaps were filled.
    assert!(decoded.normal as usize >= frames / 2, "{decoded:?}");
    assert!(decoded.fec > 0 && decoded.plc > 0, "{decoded:?}");
    assert!(drops.duplicate > 0, "{drops:?}");
    assert!(total_energy > 1.0, "the voice was played");
    // One source, whatever it sent.
    assert_eq!(mixer.source_count(), 1);
}
