//! The capture chain: 10 ms blocks of the microphone in, audio packets
//! out. A port of `AudioEngine::process_capture`
//! (`client/src/audio_engine.cpp`) as a plain value, with the header fields
//! protocol 2.0 adds.
//!
//! ```text
//! block -> input gain -> echo cancellation -> [muted: stop] -> noise suppression
//!       -> automatic gain -> level -> gate -> two blocks make a 20 ms frame -> Opus -> packet
//! ```
//!
//! The chain owns no device, thread or clock. Whoever drives it gives it
//! one block of 48 kHz mono at a time, with the capture time of the block,
//! and gets back what the block did: the level for the meter, whether the
//! chain is transmitting, and a packet when a frame was completed.
//!
//! # The order of the stages
//!
//! - **The input gain** (the user's microphone volume) is a fixed factor
//!   and comes first, so that everything after it sees the microphone as
//!   the user set it.
//! - **Echo cancellation** ([`crate::echo`]) works on the raw microphone:
//!   it models the way from the loudspeakers to the microphone as a
//!   filter that does not change from one moment to the next, and a stage
//!   before it that changed the signal by its content (a suppressor, a
//!   gain that moves) would break that.
//! - **Noise suppression** ([`crate::denoise`]) comes before the gain: it
//!   should hear the noise as the room makes it, and its verdict on each
//!   block (speech or not) is what the gain is steered by.
//! - **Automatic gain** ([`crate::gain`]) comes after both, so that it
//!   levels the talker and not the echo or the noise, and before the
//!   gate, so that the gate and the meter see what is sent.
//! - **The gate** is last: the level it compares with the threshold is
//!   the level of what would be sent.
//!
//! Echo cancellation and automatic gain are off in a new chain, and a
//! stage that is off does nothing at all.
//!
//! # The packet
//!
//! | Field | Value |
//! |---|---|
//! | `track` | The track the server assigned to the microphone |
//! | `seq` | Starts at 0 and grows by one per packet. It has no gap across a pause: the receiver's jitter buffer relies on that |
//! | `timestamp` | The capture time of the first sample of the frame, in samples at 48 kHz. It does jump across a pause |
//! | `flags` | `END_OF_TALKSPURT` on the packet with which the gate closes |
//! | `level` | The level of the frame after suppression, in -dBov |
//!
//! # Where this differs from the C++
//!
//! - **The gate closes on a frame boundary.** The C++ left a block that had
//!   passed the gate in its buffer when the gate closed on the next one,
//!   and sent it glued to the first block of the next talkspurt, however
//!   much later. Here the block on which the gate closes completes the
//!   frame, the packet goes out marked as the end of the talkspurt, and
//!   nothing is kept.
//! - **Muting drops what is buffered** for the same reason, and the meter
//!   falls to zero while muted (the C++ left the last level standing).
//! - **Samples that are not finite numbers are replaced by silence** before
//!   anything else: the suppressor would carry them for ever, and the
//!   bundled libopus ends the process on them ([`crate::codec`]).

use parties_proto::ids::TrackId;
use parties_proto::media::{AudioFlags, AudioHeader};

use crate::codec::{CodecError, Encoder, EncoderConfig};
use crate::constants::{FRAME_SIZE, MAX_OPUS_PACKET, OPUS_FRAME_SIZE};
use crate::denoise::Denoiser;
use crate::echo::EchoStage;
use crate::gain::AutomaticGain;
use crate::gate::{GateDecision, VoiceGate};
use crate::level::{InputLevel, level_dbov, rms};

/// A packet the chain produced: the header of its datagram and its Opus
/// payload, borrowed from the chain until the next block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EncodedPacket<'a> {
    /// The header of the audio datagram.
    pub header: AudioHeader,
    /// The Opus payload, at most [`MAX_OPUS_PACKET`] bytes.
    pub payload: &'a [u8],
}

/// What one block did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaptureOutcome<'a> {
    /// The level of the block after suppression and automatic gain, for
    /// the meter of the settings page. Silent while muted.
    pub level: InputLevel,
    /// Whether the block is being sent: the gate is open and the
    /// microphone is not muted (`is_transmitting`).
    pub transmitting: bool,
    /// The probability that the block holds speech, when noise
    /// suppression is on.
    pub speech_probability: Option<f32>,
    /// The gain automatic gain control gave the block, in dB, when it is
    /// on.
    pub gain_db: Option<f32>,
    /// The packet this block completed, if any.
    pub packet: Option<EncodedPacket<'a>>,
}

/// Counters of a capture chain.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CaptureStats {
    /// Blocks processed.
    pub blocks: u64,
    /// Packets produced.
    pub packets: u64,
    /// Frames the encoder refused. Nothing was sent for them.
    pub encode_errors: u64,
    /// Samples that were not finite numbers and were replaced by silence.
    pub bad_samples: u64,
}

/// The capture chain. See the module documentation.
pub struct CaptureChain {
    track: TrackId,
    muted: bool,
    /// The input gain as a factor; 1 leaves the microphone as it is.
    input_gain: f32,
    denoise_enabled: bool,
    denoiser: Denoiser,
    agc_enabled: bool,
    agc: AutomaticGain,
    gate: VoiceGate,
    encoder: Encoder,
    /// Blocks that passed the gate, until they make a frame
    /// (`encode_buf_`).
    frame: [f32; OPUS_FRAME_SIZE],
    frame_len: usize,
    /// The capture time of the first sample in `frame`.
    frame_timestamp: u32,
    /// The sequence number of the next packet (`voice_seq_`).
    seq: u16,
    packet: [u8; MAX_OPUS_PACKET],
    stats: CaptureStats,
}

impl core::fmt::Debug for CaptureChain {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CaptureChain")
            .field("track", &self.track)
            .field("muted", &self.muted)
            .field("input_gain", &self.input_gain)
            .field("denoise_enabled", &self.denoise_enabled)
            .field("agc_enabled", &self.agc_enabled)
            .field("gate", &self.gate)
            .field("seq", &self.seq)
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl CaptureChain {
    /// A chain for the microphone track `track`, with the settings of a new
    /// client: not muted, the microphone at its own level, noise
    /// suppression on, automatic gain off, voice activation on at the
    /// default threshold.
    pub fn new(track: TrackId) -> Result<Self, CodecError> {
        Ok(Self {
            track,
            muted: false,
            input_gain: 1.0,
            denoise_enabled: true,
            denoiser: Denoiser::new(),
            agc_enabled: false,
            agc: AutomaticGain::new(),
            gate: VoiceGate::new(),
            encoder: Encoder::new(EncoderConfig::VOICE)?,
            frame: [0.0; OPUS_FRAME_SIZE],
            frame_len: 0,
            frame_timestamp: 0,
            seq: 0,
            packet: [0; MAX_OPUS_PACKET],
            stats: CaptureStats::default(),
        })
    }

    /// Sets the track the packets are sent on, for example after joining
    /// another channel.
    pub fn set_track(&mut self, track: TrackId) {
        self.track = track;
    }

    /// Mutes or unmutes the microphone (`set_muted`). Push-to-talk is this
    /// call. While muted nothing is suppressed, measured, encoded or kept.
    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        if muted {
            self.frame_len = 0;
            self.gate.reset();
        }
    }

    /// Whether the microphone is muted.
    #[must_use]
    pub const fn muted(&self) -> bool {
        self.muted
    }

    /// Sets the input gain, the user's microphone volume, as a factor: 1
    /// leaves the microphone as it is. The result is kept within full
    /// scale. A factor that is not a finite number, or is negative, is
    /// ignored.
    pub fn set_input_gain(&mut self, gain: f32) {
        if gain.is_finite() && gain >= 0.0 {
            self.input_gain = gain;
        }
    }

    /// The input gain as a factor.
    #[must_use]
    pub const fn input_gain(&self) -> f32 {
        self.input_gain
    }

    /// Turns automatic gain control on or off. Turning it on starts it
    /// from a gain of 0 dB.
    pub fn set_automatic_gain(&mut self, enabled: bool) {
        if enabled && !self.agc_enabled {
            self.agc.reset();
        }
        self.agc_enabled = enabled;
    }

    /// Whether automatic gain control is on.
    #[must_use]
    pub const fn automatic_gain(&self) -> bool {
        self.agc_enabled
    }

    /// The gain automatic gain control applies right now, in dB; `None`
    /// while it is off.
    #[must_use]
    pub fn automatic_gain_db(&self) -> Option<f32> {
        self.agc_enabled.then(|| self.agc.gain_db())
    }

    /// Turns noise suppression on or off (`set_denoise_enabled`).
    pub fn set_denoise_enabled(&mut self, enabled: bool) {
        self.denoise_enabled = enabled;
    }

    /// Whether noise suppression is on.
    #[must_use]
    pub const fn denoise_enabled(&self) -> bool {
        self.denoise_enabled
    }

    /// The gate: voice activation and its threshold.
    pub fn gate_mut(&mut self) -> &mut VoiceGate {
        &mut self.gate
    }

    /// The gate.
    #[must_use]
    pub const fn gate(&self) -> &VoiceGate {
        &self.gate
    }

    /// Changes the bitrate of the encoder.
    pub fn set_bitrate(&mut self, bits_per_second: i32) -> Result<(), CodecError> {
        self.encoder.set_bitrate(bits_per_second)
    }

    /// The sequence number the next packet gets.
    #[must_use]
    pub const fn next_seq(&self) -> u16 {
        self.seq
    }

    /// Starts the sequence over at 0, as the C++ did on a new connection.
    pub fn reset_sequence(&mut self) {
        self.seq = 0;
        self.frame_len = 0;
    }

    /// The counters.
    #[must_use]
    pub const fn stats(&self) -> CaptureStats {
        self.stats
    }

    /// Takes one 10 ms block of the microphone at 48 kHz, mono.
    /// `capture_time` is the time of its first sample in samples at
    /// 48 kHz, on a clock that keeps running across blocks that are not
    /// sent; it wraps. The block is processed in place. `echo` is the seam
    /// to the playback chain; its canceller, when there is one, sees every
    /// block, muted or not.
    pub fn process<'a>(
        &'a mut self,
        block: &mut [f32; FRAME_SIZE],
        capture_time: u32,
        echo: &mut EchoStage,
    ) -> CaptureOutcome<'a> {
        self.stats.blocks = self.stats.blocks.wrapping_add(1);

        for sample in block.iter_mut() {
            if !sample.is_finite() {
                *sample = 0.0;
                self.stats.bad_samples = self.stats.bad_samples.wrapping_add(1);
            }
        }

        // Unity is the common case and costs nothing.
        if self.input_gain.to_bits() != 1.0_f32.to_bits() {
            for sample in block.iter_mut() {
                *sample = (*sample * self.input_gain).clamp(-1.0, 1.0);
            }
        }

        echo.process_capture(block);

        // Muted: keep the canceller going, but run no part of the
        // transmit chain and keep no sample of the microphone.
        if self.muted {
            return CaptureOutcome {
                level: InputLevel::SILENT,
                transmitting: false,
                speech_probability: None,
                gain_db: None,
                packet: None,
            };
        }

        let speech_probability = if self.denoise_enabled {
            Some(self.denoiser.process(block))
        } else {
            None
        };

        let gain_db = if self.agc_enabled {
            Some(self.agc.process(block, speech_probability).gain_db)
        } else {
            None
        };

        let level = InputLevel { rms: rms(block) };

        let (transmitting, end_of_talkspurt) = match self.gate.decide(level.rms) {
            GateDecision::Open { hold_expired } => (true, hold_expired),
            GateDecision::Closed => {
                if self.frame_len == 0 {
                    return CaptureOutcome {
                        level,
                        transmitting: false,
                        speech_probability,
                        gain_db,
                        packet: None,
                    };
                }
                // The gate closes inside a frame: this block completes it.
                (false, true)
            }
        };

        if self.frame_len == 0 {
            self.frame_timestamp = capture_time;
        }
        self.frame[self.frame_len..self.frame_len + FRAME_SIZE].copy_from_slice(block);
        self.frame_len += FRAME_SIZE;

        let mut packet = None;
        if self.frame_len >= OPUS_FRAME_SIZE {
            self.frame_len = 0;
            match self.encoder.encode(&self.frame, &mut self.packet) {
                Ok(len) if len > 0 => {
                    let header = AudioHeader {
                        track: self.track,
                        seq: self.seq,
                        timestamp: self.frame_timestamp,
                        flags: AudioFlags::EMPTY
                            .with(AudioFlags::END_OF_TALKSPURT, end_of_talkspurt),
                        level: level_dbov(rms(&self.frame)),
                    };
                    self.seq = self.seq.wrapping_add(1);
                    self.stats.packets = self.stats.packets.wrapping_add(1);
                    packet = Some(EncodedPacket {
                        header,
                        payload: &self.packet[..len],
                    });
                }
                Ok(_) => {}
                Err(_) => self.stats.encode_errors = self.stats.encode_errors.wrapping_add(1),
            }
        }

        CaptureOutcome {
            level,
            transmitting,
            speech_probability,
            gain_db,
            packet,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{ChannelLayout, Decoder};
    use crate::echo::{EchoCanceller, EchoStage, FAR_END_BLOCK};
    use crate::gain::AGC_TARGET_DBFS;
    use crate::gate::VAD_HOLD_FRAMES;

    const TRACK: TrackId = TrackId(11);

    /// A tone of the given amplitude; `index` is the number of the block.
    fn tone(index: u32, amplitude: f32) -> [f32; FRAME_SIZE] {
        let mut block = [0.0; FRAME_SIZE];
        for (i, sample) in block.iter_mut().enumerate() {
            let n = (index as usize * FRAME_SIZE + i) as f32;
            *sample = amplitude * (n * 2.0 * std::f32::consts::PI * 300.0 / 48_000.0).sin();
        }
        block
    }

    /// A chain without suppression, so that the level of a block is what
    /// the test put in.
    fn plain_chain() -> CaptureChain {
        let mut chain = CaptureChain::new(TRACK).expect("encoder");
        chain.set_denoise_enabled(false);
        chain
    }

    /// Runs `blocks` through the chain and returns the headers of the
    /// packets, each with the index of the block that completed it.
    fn run(chain: &mut CaptureChain, blocks: &[(u32, f32)]) -> Vec<(u32, AudioHeader)> {
        let mut echo = EchoStage::off();
        let mut packets = Vec::new();
        for &(index, amplitude) in blocks {
            let mut block = tone(index, amplitude);
            let outcome = chain.process(&mut block, index * FRAME_SIZE as u32, &mut echo);
            if let Some(packet) = outcome.packet {
                assert!(!packet.payload.is_empty());
                assert!(packet.payload.len() <= MAX_OPUS_PACKET);
                packets.push((index, packet.header));
            }
        }
        packets
    }

    #[test]
    fn two_blocks_make_a_packet() {
        let mut chain = plain_chain();
        let blocks: Vec<(u32, f32)> = (0..10).map(|index| (index, 0.3)).collect();
        let packets = run(&mut chain, &blocks);
        assert_eq!(packets.len(), 5);
        for (number, (completed_by, header)) in packets.iter().enumerate() {
            assert_eq!(*completed_by as usize, number * 2 + 1);
            assert_eq!(header.track, TRACK);
            assert_eq!(usize::from(header.seq), number);
            assert_eq!(header.timestamp as usize, number * OPUS_FRAME_SIZE);
            assert_eq!(header.flags, AudioFlags::EMPTY);
            // A sine of amplitude 0.3 has a root mean square of 0.212:
            // -13.5 dBov.
            assert!((13..=14).contains(&header.level), "level {}", header.level);
        }
        assert_eq!(chain.stats().packets, 5);
        assert_eq!(chain.next_seq(), 5);
    }

    #[test]
    fn a_quiet_microphone_sends_nothing() {
        let mut chain = plain_chain();
        let blocks: Vec<(u32, f32)> = (0..50).map(|index| (index, 0.001)).collect();
        assert!(run(&mut chain, &blocks).is_empty());
        let mut echo = EchoStage::off();
        let outcome = chain.process(&mut tone(50, 0.001), 0, &mut echo);
        assert!(!outcome.transmitting);
        assert!(outcome.level.rms > 0.0);
    }

    #[test]
    fn the_hold_keeps_sending_and_the_last_packet_ends_the_talkspurt() {
        let mut chain = plain_chain();
        // Four loud blocks, then quiet for ever.
        let blocks: Vec<(u32, f32)> = (0..80)
            .map(|index| (index, if index < 4 { 0.3 } else { 0.001 }))
            .collect();
        let packets = run(&mut chain, &blocks);
        // 4 loud blocks and 30 blocks of hold: 34 blocks, 17 packets.
        assert_eq!(packets.len(), (4 + VAD_HOLD_FRAMES as usize) / 2);
        let (last_block, last) = packets.last().expect("packets");
        assert_eq!(*last_block, 33);
        assert_eq!(last.flags, AudioFlags::END_OF_TALKSPURT);
        for (_, header) in &packets[..packets.len() - 1] {
            assert_eq!(header.flags, AudioFlags::EMPTY);
        }
    }

    #[test]
    fn a_gate_that_closes_inside_a_frame_completes_it() {
        let mut chain = plain_chain();
        // Three loud blocks: the hold runs out on block 32, the first half
        // of a frame, and block 33 is below the threshold.
        let blocks: Vec<(u32, f32)> = (0..80)
            .map(|index| (index, if index < 3 { 0.3 } else { 0.001 }))
            .collect();
        let packets = run(&mut chain, &blocks);
        let (last_block, last) = packets.last().expect("packets");
        assert_eq!(*last_block, 33);
        assert_eq!(last.flags, AudioFlags::END_OF_TALKSPURT);
        assert_eq!(last.timestamp, 32 * FRAME_SIZE as u32);
        assert_eq!(packets.len(), 17);
    }

    #[test]
    fn the_sequence_has_no_gap_across_a_pause_and_the_timestamp_jumps() {
        let mut chain = plain_chain();
        let blocks: Vec<(u32, f32)> = (0..300)
            .map(|index| {
                let loud = index < 4 || (200..204).contains(&index);
                (index, if loud { 0.3 } else { 0.001 })
            })
            .collect();
        let packets = run(&mut chain, &blocks);
        for (number, (_, header)) in packets.iter().enumerate() {
            assert_eq!(usize::from(header.seq), number);
        }
        let first_of_second = packets
            .iter()
            .find(|(block, _)| *block >= 200)
            .expect("a second talkspurt");
        assert_eq!(first_of_second.1.seq, 17);
        assert_eq!(first_of_second.1.timestamp, 200 * FRAME_SIZE as u32);
        // Nothing of the first talkspurt is in the second.
        let ends: Vec<u16> = packets
            .iter()
            .filter(|(_, header)| header.flags.contains(AudioFlags::END_OF_TALKSPURT))
            .map(|(_, header)| header.seq)
            .collect();
        assert_eq!(ends, [16, 33]);
    }

    #[test]
    fn without_voice_activation_everything_is_sent() {
        let mut chain = plain_chain();
        chain.gate_mut().set_enabled(false);
        let blocks: Vec<(u32, f32)> = (0..20).map(|index| (index, 0.0)).collect();
        let packets = run(&mut chain, &blocks);
        assert_eq!(packets.len(), 10);
        // Digital silence is level 127.
        assert!(packets.iter().all(|(_, header)| header.level == 127));
    }

    #[test]
    fn muting_stops_at_once_and_keeps_nothing() {
        let mut chain = plain_chain();
        let mut echo = EchoStage::off();
        // One block is waiting for its second half.
        assert!(
            chain
                .process(&mut tone(0, 0.3), 0, &mut echo)
                .packet
                .is_none()
        );
        chain.set_muted(true);
        assert!(chain.muted());
        for index in 1..10 {
            let outcome = chain.process(&mut tone(index, 0.3), index * 480, &mut echo);
            assert_eq!(outcome.level, InputLevel::SILENT);
            assert!(!outcome.transmitting);
            assert!(outcome.packet.is_none());
        }
        chain.set_muted(false);
        // A whole new frame is needed: the block from before is gone.
        assert!(
            chain
                .process(&mut tone(10, 0.3), 4800, &mut echo)
                .packet
                .is_none()
        );
        let outcome = chain.process(&mut tone(11, 0.3), 5280, &mut echo);
        let packet = outcome.packet.expect("a packet");
        assert_eq!(packet.header.seq, 0);
        assert_eq!(packet.header.timestamp, 4800);
    }

    #[test]
    fn samples_that_are_not_numbers_become_silence() {
        let mut chain = CaptureChain::new(TRACK).expect("encoder");
        chain.gate_mut().set_enabled(false);
        let mut echo = EchoStage::off();
        let mut packets = 0;
        for index in 0..20 {
            let mut block = tone(index, 0.3);
            block[7] = f32::NAN;
            block[100] = f32::INFINITY;
            let outcome = chain.process(&mut block, index * 480, &mut echo);
            assert!(outcome.level.rms.is_finite());
            assert!(block.iter().all(|sample| sample.is_finite()));
            packets += usize::from(outcome.packet.is_some());
        }
        assert_eq!(packets, 10);
        assert_eq!(chain.stats().bad_samples, 40);
        assert_eq!(chain.stats().encode_errors, 0);
    }

    #[test]
    fn the_packets_decode_to_the_signal() {
        let mut chain = plain_chain();
        let mut decoder = Decoder::new(ChannelLayout::Mono).expect("decoder");
        let mut echo = EchoStage::off();
        let mut pcm = [0.0_f32; OPUS_FRAME_SIZE];
        let mut energy = 0.0_f64;
        for index in 0..100 {
            let mut block = tone(index, 0.3);
            let outcome = chain.process(&mut block, index * 480, &mut echo);
            assert!(outcome.transmitting);
            assert_eq!(outcome.speech_probability, None);
            if let Some(packet) = outcome.packet {
                decoder.decode(packet.payload, &mut pcm).expect("decode");
                if index >= 20 {
                    energy += pcm
                        .iter()
                        .map(|&s| f64::from(s) * f64::from(s))
                        .sum::<f64>();
                }
            }
        }
        // 40 frames of a sine of amplitude 0.3: 0.045 per sample.
        let expected = 40.0 * 960.0 * 0.045;
        assert!(
            (energy / expected - 1.0).abs() < 0.25,
            "energy {energy}, expected about {expected}"
        );
    }

    #[test]
    fn suppression_reports_a_speech_probability() {
        let mut chain = CaptureChain::new(TRACK).expect("encoder");
        let mut echo = EchoStage::off();
        let outcome = chain.process(&mut tone(0, 0.3), 0, &mut echo);
        let probability = outcome.speech_probability.expect("suppression is on");
        assert!((0.0..=1.0).contains(&probability));
    }

    #[test]
    fn the_input_gain_scales_the_microphone_and_stays_within_full_scale() {
        let mut chain = plain_chain();
        chain.gate_mut().set_enabled(false);
        let mut echo = EchoStage::off();
        let plain = chain.process(&mut tone(0, 0.1), 0, &mut echo).level.rms;
        chain.set_input_gain(2.0);
        assert_eq!(chain.input_gain(), 2.0);
        let mut block = tone(1, 0.1);
        let doubled = chain.process(&mut block, 480, &mut echo).level.rms;
        assert!(
            (doubled / plain - 2.0).abs() < 0.01,
            "{doubled} against {plain}"
        );
        // Far too much gain: clipped, not beyond full scale.
        chain.set_input_gain(100.0);
        let mut block = tone(2, 0.3);
        chain.process(&mut block, 960, &mut echo);
        assert!(block.iter().all(|sample| sample.abs() <= 1.0));
        // Nonsense is ignored.
        chain.set_input_gain(f32::NAN);
        chain.set_input_gain(-1.0);
        chain.set_input_gain(f32::INFINITY);
        assert_eq!(chain.input_gain(), 100.0);
    }

    /// Doubles the microphone and remembers the level it was given.
    struct Doubler(std::sync::Arc<std::sync::Mutex<Vec<f32>>>);

    impl EchoCanceller for Doubler {
        fn analyze_far_end(&mut self, _stereo: &[f32; FAR_END_BLOCK]) {}

        fn process_capture(&mut self, block: &mut [f32; FRAME_SIZE]) {
            self.0.lock().expect("levels").push(rms(block));
            for sample in block.iter_mut() {
                *sample *= 2.0;
            }
        }

        fn reset(&mut self) {}
    }

    #[test]
    fn the_canceller_sits_between_the_input_gain_and_everything_else() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut echo = EchoStage::with(Box::new(Doubler(std::sync::Arc::clone(&seen))));
        let mut chain = plain_chain();
        chain.gate_mut().set_enabled(false);
        chain.set_input_gain(0.5);
        let raw = rms(&tone(0, 0.2));
        let outcome = chain.process(&mut tone(0, 0.2), 0, &mut echo);
        // The canceller saw the microphone after the input gain, and the
        // meter saw what the canceller made of it.
        let given = seen.lock().expect("levels")[0];
        assert!((given / raw - 0.5).abs() < 0.001, "{given} against {raw}");
        assert!((outcome.level.rms / raw - 1.0).abs() < 0.001);

        // Muted: the canceller still sees every block, and nothing else
        // runs.
        chain.set_muted(true);
        for index in 1..5 {
            let outcome = chain.process(&mut tone(index, 0.2), index * 480, &mut echo);
            assert_eq!(outcome.level, InputLevel::SILENT);
        }
        assert_eq!(seen.lock().expect("levels").len(), 5);
    }

    #[test]
    fn automatic_gain_brings_a_quiet_microphone_to_the_target_and_the_gate_sees_it() {
        let mut chain = plain_chain();
        let mut echo = EchoStage::off();
        // Off: a tone at -46 dB stays below the default threshold of
        // -34 dB, and nothing is sent.
        let quiet = 0.007;
        let mut sent = 0;
        for index in 0..100 {
            let outcome = chain.process(&mut tone(index, quiet), index * 480, &mut echo);
            assert_eq!(outcome.gain_db, None);
            sent += usize::from(outcome.packet.is_some());
        }
        assert_eq!(sent, 0);
        assert_eq!(chain.automatic_gain_db(), None);

        // On, with words and pauses so that the stage (which judges by
        // level here: suppression is off) knows the voice from the floor.
        chain.set_automatic_gain(true);
        assert!(chain.automatic_gain());
        let mut last_word_level = 0.0;
        let mut sent = 0;
        for index in 100..1_100 {
            let word = index % 50 < 30;
            let amplitude = if word { quiet } else { 0.000_05 };
            let outcome = chain.process(&mut tone(index, amplitude), index * 480, &mut echo);
            assert!(outcome.gain_db.is_some());
            if word {
                last_word_level = outcome.level.rms;
            }
            sent += usize::from(outcome.packet.is_some());
        }
        let level_db = 20.0 * last_word_level.log10();
        assert!(
            (level_db - AGC_TARGET_DBFS).abs() < 1.0,
            "the words are at {level_db} dB"
        );
        let gain = chain.automatic_gain_db().expect("it is on");
        assert!((gain - 23.1).abs() < 1.0, "{gain} dB");
        // The gate opened for them.
        assert!(sent > 300, "{sent} packets");

        // Off again: the microphone is as it was.
        chain.set_automatic_gain(false);
        let outcome = chain.process(&mut tone(1_100, quiet), 0, &mut echo);
        let untouched = rms(&tone(1_100, quiet));
        assert!((outcome.level.rms / untouched - 1.0).abs() < 0.001);
    }
}
