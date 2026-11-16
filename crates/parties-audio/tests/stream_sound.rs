//! The sound of a watched stream from its encoder to the speakers, with
//! no device and no network: the sending chain with the settings of a
//! shared screen ([`EncoderConfig::STREAM`]), a path that loses, delays
//! and stalls, and the stream mix of the playback chain
//! ([`MixKind::Stream`]).
//!
//! What is held to: each side keeps its tone, the gaps a lossy path
//! leaves are bounded, and the jitter buffer neither grows past its bound
//! nor keeps the delay a stall left behind.

use std::collections::BTreeMap;

use parties_audio::auxiliary::AuxSendChain;
use parties_audio::codec::{ChannelLayout, EncoderConfig};
use parties_audio::constants::{FRAME_SIZE, OPUS_FRAME_SIZE, SAMPLE_RATE};
use parties_audio::echo::EchoStage;
use parties_audio::jitter::{
    STREAM_JITTER_PRE_BUFFER, STREAM_MAX_JITTER_PACKETS, STREAM_TRIM_ABOVE,
};
use parties_audio::playback::{MixKind, PlaybackChain};
use parties_audio::ring::AudioPacket;
use parties_proto::ids::TrackId;

const TRACK: TrackId = TrackId(12);
const LEFT_HZ: f64 = 440.0;
const RIGHT_HZ: f64 = 1_000.0;
const TONE: f32 = 0.25;

/// A generator of numbers that depends only on its seed (xorshift).
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A number in `0..below`.
    fn below(&mut self, below: u64) -> u64 {
        self.next() % below
    }
}

/// `frames` frames of a film: 440 Hz on the left, 1 kHz on the right,
/// starting at frame `from`.
fn film(from: usize, frames: usize) -> Vec<f32> {
    let mut pcm = Vec::with_capacity(frames * 2);
    for n in from..from + frames {
        let t = n as f64 / f64::from(SAMPLE_RATE);
        pcm.push(TONE * (t * core::f64::consts::TAU * LEFT_HZ).sin() as f32);
        pcm.push(TONE * (t * core::f64::consts::TAU * RIGHT_HZ).sin() as f32);
    }
    pcm
}

/// The amplitude of the component of `hz` on one channel of interleaved
/// stereo.
fn level(stereo: &[f32], channel: usize, hz: f64) -> f64 {
    let frames = stereo.len() / 2;
    let (mut sine, mut cosine) = (0.0_f64, 0.0_f64);
    for (n, frame) in stereo.chunks_exact(2).enumerate() {
        let phase = core::f64::consts::TAU * hz * n as f64 / f64::from(SAMPLE_RATE);
        let sample = f64::from(frame[channel]);
        sine += sample * phase.sin();
        cosine += sample * phase.cos();
    }
    2.0 * sine.hypot(cosine) / frames as f64
}

/// The amplitude a sine of the root mean square of one channel has. Unlike
/// [`level`] it does not mind where the tone's phase is: a frame that was
/// left out moves the phase and takes nothing from this.
fn loudness(stereo: &[f32], channel: usize) -> f64 {
    let frames = stereo.len() / 2;
    let squares: f64 = stereo
        .chunks_exact(2)
        .map(|frame| f64::from(frame[channel]) * f64::from(frame[channel]))
        .sum();
    (2.0 * squares / frames as f64).sqrt()
}

/// What came of a run.
struct Heard {
    /// What was played, interleaved stereo, one second per entry.
    seconds: Vec<Vec<f32>>,
    /// The longest any source's queue was after a tick, per tick.
    queued: Vec<usize>,
    chain: PlaybackChain,
    sent: usize,
}

/// Sends `ticks` frames of the film through `path` into the stream mix,
/// and plays 20 ms per tick in two blocks, as the audio worker does.
/// `path` says what becomes of the packet of one 20 ms tick: `None` loses
/// it, otherwise it arrives that many ticks later.
fn run(ticks: usize, mut path: impl FnMut(usize, &mut Random) -> Option<usize>) -> Heard {
    let mut sender =
        AuxSendChain::with_encoder(TRACK, EncoderConfig::STREAM).expect("the encoder of a stream");
    assert_eq!(sender.channels(), ChannelLayout::Stereo);
    let mut chain = PlaybackChain::new(ChannelLayout::Mono);
    let mut echo = EchoStage::off();
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    // The packets on their way, by the tick they arrive at.
    let mut in_flight: BTreeMap<usize, Vec<AudioPacket>> = BTreeMap::new();
    let mut played = Vec::new();
    let mut queued = Vec::new();
    let mut sent = 0;
    let mut block = [0.0_f32; FRAME_SIZE * 2];
    for tick in 0..ticks {
        let pcm = film(tick * OPUS_FRAME_SIZE, OPUS_FRAME_SIZE);
        sender.push(&pcm, tick as i64 * 20_000, |packet| {
            sent += 1;
            if let Some(delay) = path(tick, &mut random) {
                let packet = AudioPacket::new(packet.header, packet.payload).expect("it fits");
                in_flight.entry(tick + delay).or_default().push(packet);
            }
        });
        for packet in in_flight.remove(&tick).unwrap_or_default() {
            chain.push(MixKind::Stream, &packet.header, packet.payload());
        }
        for _ in 0..2 {
            chain.render(&mut block, tick as i64 * 20_000, &mut echo);
            played.extend_from_slice(&block);
        }
        queued.push(chain.streams().longest_queue());
    }
    let seconds = played
        .chunks_exact(SAMPLE_RATE as usize * 2)
        .map(<[f32]>::to_vec)
        .collect();
    Heard {
        seconds,
        queued,
        chain,
        sent,
    }
}

#[test]
fn a_clean_path_plays_each_side_as_it_was_captured() {
    let heard = run(250, |_, _| Some(0));
    assert_eq!(heard.sent, 250);
    // The first second holds the wait of the jitter buffer; the rest is
    // the film: no make-up gain, no gain control, each tone on its side.
    for second in &heard.seconds[1..] {
        let (left, right) = (level(second, 0, LEFT_HZ), level(second, 1, RIGHT_HZ));
        assert!((left / f64::from(TONE) - 1.0).abs() < 0.1, "left {left:.4}");
        assert!(
            (right / f64::from(TONE) - 1.0).abs() < 0.1,
            "right {right:.4}"
        );
        assert!(level(second, 0, RIGHT_HZ) < 0.01);
        assert!(level(second, 1, LEFT_HZ) < 0.01);
    }
    let stats = heard.chain.streams().decode_stats();
    assert_eq!((stats.plc, stats.fec, stats.resync), (0, 0, 0));
    assert_eq!(heard.chain.streams().drop_stats().trimmed, 0);
    // It plays its pre-buffer behind, and no further.
    assert!(
        heard.queued[50..]
            .iter()
            .all(|&queued| queued < STREAM_JITTER_PRE_BUFFER),
        "{:?}",
        &heard.queued[50..60]
    );
    // What started to play did so once the pre-buffer was there.
    let started = heard.seconds[0]
        .chunks_exact(2)
        .position(|frame| frame[0] != 0.0)
        .expect("it plays within a second");
    assert_eq!(
        started / OPUS_FRAME_SIZE,
        STREAM_JITTER_PRE_BUFFER - 1,
        "started at frame {started}"
    );
}

#[test]
fn loss_and_reordering_leave_bounded_gaps_and_a_bounded_buffer() {
    // A twentieth is lost; the rest arrives up to two ticks late, so
    // neighbours swap places.
    let mut lost = 0usize;
    let heard = run(1_000, |_, random: &mut Random| {
        if random.below(20) == 0 {
            lost += 1;
            None
        } else {
            Some(random.below(3) as usize)
        }
    });
    assert!((20..=90).contains(&lost), "{lost} of 1000 lost");
    // Every second holds the film, each tone on its side: a lost frame is
    // one concealed frame, which is a little quieter than the film and not
    // quite in step with it.
    for (number, second) in heard.seconds.iter().enumerate().skip(1) {
        let (left, right) = (level(second, 0, LEFT_HZ), level(second, 1, RIGHT_HZ));
        assert!(
            left > 0.6 * f64::from(TONE) && right > 0.6 * f64::from(TONE),
            "second {number}: {left:.4} and {right:.4}"
        );
        let (left, right) = (loudness(second, 0), loudness(second, 1));
        assert!(
            left > 0.7 * f64::from(TONE) && right > 0.7 * f64::from(TONE),
            "second {number} is as loud as {left:.4} and {right:.4}"
        );
        assert!(level(second, 0, RIGHT_HZ) < 0.02 && level(second, 1, LEFT_HZ) < 0.02);
    }
    let streams = heard.chain.streams();
    let stats = streams.decode_stats();
    let drops = streams.drop_stats();
    // What is not played from its own packet is as much as was lost or
    // came too late, not a run of concealment that feeds itself.
    let unplayed = stats.plc + stats.fec;
    assert!(
        unplayed <= 2 * lost as u64 + 20,
        "{unplayed} frames without their packet for {lost} lost: {stats:?} {drops:?}"
    );
    assert!(stats.normal >= 900, "{stats:?}");
    assert!(stats.resync <= 2, "{stats:?}");
    // The buffer never held more than its bound, and stayed near what it
    // aims for.
    let longest = heard.queued.iter().copied().max().unwrap_or(0);
    assert!(longest <= STREAM_MAX_JITTER_PACKETS, "{longest} queued");
    assert!(longest <= STREAM_TRIM_ABOVE + 2, "{longest} queued");
}

#[test]
fn the_delay_a_stall_left_behind_goes_away_without_a_pause() {
    // Two seconds into the film the path holds everything for 300 ms and
    // delivers it in one go; the film never pauses.
    let stall = 100..115;
    let heard = run(1_000, |tick, _| {
        if stall.contains(&tick) {
            Some(stall.end - tick)
        } else {
            Some(0)
        }
    });
    // The burst was kept whole: more than a voice's buffer holds.
    let longest = heard.queued.iter().copied().max().unwrap_or(0);
    assert!(
        longest > 10 && longest <= STREAM_MAX_JITTER_PACKETS,
        "{longest} queued"
    );
    // And the buffer is back at what it aims for within ten seconds, one
    // frame left out every half second: the sound is not 300 ms behind
    // its pictures for the rest of the film.
    let back = heard
        .queued
        .iter()
        .rposition(|&queued| queued > STREAM_TRIM_ABOVE)
        .expect("the queue was long");
    assert!(back < stall.end + 500, "still long at tick {back}");
    let drops = heard.chain.streams().drop_stats();
    assert!(
        (1..=STREAM_MAX_JITTER_PACKETS as u64).contains(&drops.trimmed),
        "{drops:?}"
    );
    assert_eq!(drops.evicted, 0, "{drops:?}");
    // The film played through from the second after the stall on, at its
    // loudness: a frame left out moves the phase of a tone and takes
    // nothing else.
    for (number, second) in heard.seconds.iter().enumerate().skip(4) {
        let (left, right) = (loudness(second, 0), loudness(second, 1));
        assert!(
            left > 0.95 * f64::from(TONE) && right > 0.95 * f64::from(TONE),
            "second {number} is as loud as {left:.4} and {right:.4}"
        );
    }
    // And once nothing is left out any more, in step again.
    let last = heard.seconds.last().expect("twenty seconds");
    assert!(level(last, 0, LEFT_HZ) > 0.9 * f64::from(TONE));
    assert!(level(last, 1, RIGHT_HZ) > 0.9 * f64::from(TONE));
}
