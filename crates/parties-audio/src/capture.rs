//! The capture chain: 10 ms blocks of the microphone in, audio packets out, as
//! a plain value.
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
//! | `timestamp` | The capture time of the first sample of the frame, in samples at 48 kHz: the delay of the suppressor is taken off. It does jump across a pause |
//! | `flags` | `END_OF_TALKSPURT` on the packet with which the gate closes |
//! | `level` | The level of the frame after suppression, in -dBov |
//!
//! # Speech
//!
//! While the suppressor works, a block opens the gate only if it is loud
//! enough **and** is speech ([`crate::denoise`]), so that typing leaves it
//! shut. The automatic gain goes by the same verdict. Without the suppressor,
//! or before its network is there, both judge by level alone.
//!
//! # Edges
//!
//! - **The gate opens where the sound began.** The verdict comes 40 to
//!   120 ms after a word has begun, so what was not sent goes first, from
//!   [`LEAD_BLOCKS`] before the first loud block and at most
//!   [`PRE_ROLL_BLOCKS`]: a packet with every block until they are caught up
//!   with. Only with the verdict: by level alone the gate opens with the block
//!   that is loud.
//! - **The gate closes on a frame boundary.** The block on which the gate
//!   closes completes the frame, the packet goes out marked as the end of the
//!   talkspurt, and nothing is kept: a block left over would be sent glued to
//!   the first block of the next talkspurt, however much later.
//! - **Muting drops what is buffered** for the same reason, everywhere
//!   ([`CaptureChain::forget_sound`]): the last 30 ms before it are not sent.
//!   The meter falls to zero while muted.
//! - **Samples that are not finite numbers are replaced by silence** before
//!   anything else: the suppressor would carry them for ever, and the bundled
//!   libopus ends the process on them ([`crate::codec`]).

mod pre_roll;

use parties_proto::ids::TrackId;
use parties_proto::media::{AudioFlags, AudioHeader};

use crate::codec::{CodecError, Encoder, EncoderConfig};
use crate::constants::{FRAME_SIZE, MAX_OPUS_PACKET, OPUS_FRAME_SIZE};
use crate::denoise::{DELAY, Denoiser, SuppressionState};
use crate::echo::EchoStage;
use crate::gain::AutomaticGain;
use crate::gate::{GateDecision, VoiceGate};
use crate::level::{InputLevel, level_dbov, rms};

use self::pre_roll::PreRoll;
pub use self::pre_roll::{LEAD_BLOCKS, PRE_ROLL_BLOCKS};

/// For so many blocks after the sound was forgotten the echo canceller gives
/// back something of before: 10 ms of silence and 50 ms of fading in.
const SETTLING_BLOCKS: usize = 6;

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
    /// Whether the block is being sent: the gate is open and the microphone is
    /// not muted.
    pub transmitting: bool,
    /// Whether the block is speech; `None` while noise suppression does
    /// not work and nobody can say.
    pub speech: Option<bool>,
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
    /// Blocks that passed the gate, until they make a frame.
    frame: [f32; OPUS_FRAME_SIZE],
    frame_len: usize,
    /// The capture time of the first sample in `frame`.
    frame_timestamp: u32,
    /// The blocks before the gate opens, and until they are sent.
    pre_roll: PreRoll,
    /// Blocks in `pre_roll` are still to be sent, although the gate may
    /// have closed.
    catching_up: bool,
    /// Blocks since the sound was forgotten, up to [`SETTLING_BLOCKS`].
    settled: usize,
    /// The sequence number of the next packet.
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
    ///
    /// The network of the suppressor is read on a thread that the first
    /// block starts.
    pub fn new(track: TrackId) -> Result<Self, CodecError> {
        Self::with_denoiser(track, Denoiser::new())
    }

    /// The same with this suppressor, for example one whose network is
    /// there from the first block ([`Denoiser::loaded`]).
    pub fn with_denoiser(track: TrackId, denoiser: Denoiser) -> Result<Self, CodecError> {
        Ok(Self {
            track,
            muted: false,
            input_gain: 1.0,
            denoise_enabled: true,
            denoiser,
            agc_enabled: false,
            agc: AutomaticGain::new(),
            gate: VoiceGate::new(),
            encoder: Encoder::new(EncoderConfig::VOICE)?,
            frame: [0.0; OPUS_FRAME_SIZE],
            frame_len: 0,
            frame_timestamp: 0,
            pre_roll: PreRoll::new(),
            catching_up: false,
            settled: SETTLING_BLOCKS,
            seq: 0,
            packet: [0; MAX_OPUS_PACKET],
            stats: CaptureStats::default(),
        })
    }

    /// Sets the track the packets are sent on, for example after joining
    /// another channel: whoever is there hears nothing from before.
    pub fn set_track(&mut self, track: TrackId) {
        if track != self.track {
            self.forget_sound();
        }
        self.track = track;
    }

    /// Forgets every sound that was not sent yet, and that the gate was
    /// open. For whenever what is captured from now on goes to somebody else
    /// or comes from another microphone.
    pub fn forget_sound(&mut self) {
        self.drop_unsent();
        self.gate.reset();
        self.denoiser.forget_sound();
        self.settled = 0;
        if self.encoder.forget_sound().is_err() {
            self.stats.encode_errors = self.stats.encode_errors.wrapping_add(1);
        }
    }

    /// Mutes or unmutes the microphone (`set_muted`). Push-to-talk is this
    /// call. While muted nothing is suppressed, measured, encoded or kept.
    pub fn set_muted(&mut self, muted: bool) {
        if muted != self.muted {
            self.forget_sound();
        }
        self.muted = muted;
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

    /// Turns noise suppression on or off (`set_denoise_enabled`). It delays
    /// the microphone by [`DELAY`]: turned on it starts with that much
    /// silence, turned off it drops as much. Turned on again it also tries
    /// anew a network that was too slow for the computer.
    pub fn set_denoise_enabled(&mut self, enabled: bool) {
        if enabled != self.denoise_enabled {
            self.denoiser.forget_sound();
            self.drop_unsent();
            if enabled {
                self.denoiser.try_again();
            }
        }
        self.denoise_enabled = enabled;
    }

    /// Whether noise suppression is on.
    #[must_use]
    pub const fn denoise_enabled(&self) -> bool {
        self.denoise_enabled
    }

    /// What noise suppression does right now.
    #[must_use]
    pub const fn suppression(&self) -> SuppressionState {
        if self.denoise_enabled {
            self.denoiser.state()
        } else {
            SuppressionState::Off
        }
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

    /// Starts the sequence over at 0, as for a new connection.
    pub fn reset_sequence(&mut self) {
        self.seq = 0;
        self.forget_sound();
    }

    fn drop_unsent(&mut self) {
        self.frame_len = 0;
        self.pre_roll.clear();
        self.catching_up = false;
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
        mut capture_time: u32,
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

        let cancelled = echo.process_capture(block);
        self.settle(block, cancelled);

        // Muted too: the network is ready before the first word.
        if self.denoise_enabled {
            self.denoiser.load();
        }

        // Muted: keep the canceller going, but run no part of the
        // transmit chain and keep no sample of the microphone.
        if self.muted {
            return CaptureOutcome {
                level: InputLevel::SILENT,
                transmitting: false,
                speech: None,
                gain_db: None,
                packet: None,
            };
        }

        let speech = if self.denoise_enabled {
            capture_time = capture_time.wrapping_sub(DELAY as u32);
            self.denoiser.process(block)
        } else {
            None
        };

        let gain_db = if self.agc_enabled {
            Some(self.agc.process(block, speech).gain_db)
        } else {
            None
        };

        let level = InputLevel { rms: rms(block) };

        let (transmitting, end_of_talkspurt) = match self.gate.decide(level.rms, speech) {
            GateDecision::Open { hold_expired } => (true, hold_expired),
            // The gate closes inside a frame: this block completes it.
            GateDecision::Closed => (false, true),
        };

        let mut packet = None;
        if transmitting || self.frame_len > 0 || self.catching_up {
            if !self.catching_up {
                self.pre_roll.open();
            }
            self.pre_roll.send(block);
            packet = self.send_waiting(capture_time, end_of_talkspurt);
        } else if speech.is_some() {
            self.pre_roll.keep(block, self.gate.is_loud(level.rms));
        } else {
            self.pre_roll.clear();
        }

        CaptureOutcome {
            level,
            transmitting,
            speech,
            gain_db,
            packet: packet.map(|(header, len)| EncodedPacket {
                header,
                payload: &self.packet[..len],
            }),
        }
    }

    /// Keeps back what the echo canceller still holds after the sound was
    /// forgotten; it goes on with what it knows of the room.
    ///
    /// It gives everything back 9 ms late, so the first block is silenced. Its
    /// high-pass filter then rings for 100 ms. When a low voice has just
    /// stopped that is a thump, so the sound is faded in over the first half.
    /// The network takes the thump away by itself, and gets the first word as
    /// it is.
    fn settle(&mut self, block: &mut [f32; FRAME_SIZE], cancelled: bool) {
        if self.settled == SETTLING_BLOCKS {
            return;
        }
        let since = self.settled;
        self.settled += 1;
        if !cancelled {
            return;
        }
        if since == 0 {
            block.fill(0.0);
        } else if self.suppression() != SuppressionState::Working {
            let faded = (since - 1) * FRAME_SIZE;
            let whole = ((SETTLING_BLOCKS - 1) * FRAME_SIZE) as f32;
            for (index, sample) in block.iter_mut().enumerate() {
                let share = (faded + index) as f32 / whole;
                *sample *= share * share;
            }
        }
    }

    /// Hands the blocks that wait to the encoder until a packet is made.
    /// The last of them is of `capture_time`, and ends the talkspurt if
    /// `end_of_talkspurt`.
    fn send_waiting(
        &mut self,
        capture_time: u32,
        end_of_talkspurt: bool,
    ) -> Option<(AudioHeader, usize)> {
        let mut packet = None;
        while packet.is_none()
            && let Some(block) = self.pre_roll.take_oldest()
        {
            let behind = self.pre_roll.len();
            let time = capture_time.wrapping_sub((behind * FRAME_SIZE) as u32);
            packet = self.append(&block, time, end_of_talkspurt && behind == 0);
        }
        self.catching_up = self.pre_roll.len() > 0;
        packet
    }

    /// Appends a block to the frame, and encodes the frame when that
    /// completes it. Returns the header of the packet and its length in
    /// `packet`.
    fn append(
        &mut self,
        block: &[f32; FRAME_SIZE],
        capture_time: u32,
        end_of_talkspurt: bool,
    ) -> Option<(AudioHeader, usize)> {
        if self.frame_len == 0 {
            self.frame_timestamp = capture_time;
        }
        self.frame[self.frame_len..self.frame_len + FRAME_SIZE].copy_from_slice(block);
        self.frame_len += FRAME_SIZE;
        if self.frame_len < OPUS_FRAME_SIZE {
            return None;
        }
        self.frame_len = 0;
        match self.encoder.encode(&self.frame, &mut self.packet) {
            Ok(len) if len > 0 => {
                let header = AudioHeader {
                    track: self.track,
                    seq: self.seq,
                    timestamp: self.frame_timestamp,
                    flags: AudioFlags::EMPTY.with(AudioFlags::END_OF_TALKSPURT, end_of_talkspurt),
                    level: level_dbov(rms(&self.frame)),
                };
                self.seq = self.seq.wrapping_add(1);
                self.stats.packets = self.stats.packets.wrapping_add(1);
                Some((header, len))
            }
            Ok(_) => None,
            Err(_) => {
                self.stats.encode_errors = self.stats.encode_errors.wrapping_add(1);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests;
