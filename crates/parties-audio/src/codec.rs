//! Opus, configured as the C++ client configures it
//! (`common/src/codec.cpp`, `OpusCodec`).
//!
//! libopus comes through the `opus` crate, which builds the library from
//! the C sources bundled with `opusic-sys`. Nothing here is `unsafe`.
//!
//! | Stream | [`EncoderConfig`] | What libopus is told |
//! |---|---|---|
//! | Voice | [`EncoderConfig::VOICE`] | 48 kHz, mono, VoIP application, voice signal, 40 kbit/s, in-band FEC for 15% expected loss, DTX off, constrained VBR, complexity 10 |
//! | Auxiliary (music) | [`EncoderConfig::AUX_MONO`], [`EncoderConfig::AUX_STEREO`] | 48 kHz, audio application, music signal, 64 kbit/s, the same loss settings |
//! | The sound of a shared screen | [`EncoderConfig::STREAM`] | As the auxiliary one, in stereo at 96 kbit/s |
//!
//! A frame is always 20 ms ([`OPUS_FRAME_SIZE`] samples per channel).
//!
//! The decoder has the three calls of the C++ `OpusCodec::decode`:
//! [`Decoder::decode`] for the packet of the frame, [`Decoder::decode_fec`]
//! to rebuild a lost frame from the packet that follows it, and
//! [`Decoder::conceal`] when there is nothing to decode from.
//!
//! Encoding and decoding do not allocate in Rust.
//!
//! # Two properties of the bundled libopus that this module guards against
//!
//! - **It may not be thread-safe.** libopus keeps its temporaries in
//!   variable-length arrays or `alloca` where its build finds one of them,
//!   and otherwise in one process-wide scratch buffer
//!   (`NONTHREADSAFE_PSEUDOSTACK`). With the Microsoft C compiler
//!   (`cl.exe`) the build of `opusic-sys` 0.7.7 ended up with the scratch
//!   buffer on the machine this was written on: the probes of its CMake
//!   script failed and it fell back without a word. Two threads in libopus
//!   at once then corrupt each other. With `clang-cl` as the C compiler
//!   (`CC=clang-cl`) the same build finds variable-length arrays. So that
//!   the crate is right with either, every call into libopus made here
//!   holds one process-wide lock. The audio worker is the only thread
//!   that uses Opus in steady state, so the lock is not contended there;
//!   it costs two atomic operations per call. While the user shares a
//!   screen with its sound a second thread encodes
//!   ([`crate::auxiliary`]), fifty frames a second: the worker then waits
//!   for at most one such frame, far less than the sound it keeps ahead
//!   of the device. Everything in the process that uses Opus must go
//!   through this module.
//! - **It ends the process on input that is not a number.** The build
//!   turns on libopus' hardening, whose assertions abort, and the encoder
//!   asserts that its input is finite. [`Encoder::encode`] therefore
//!   refuses a frame with a sample that is not finite.

use std::sync::{Mutex, MutexGuard, PoisonError};

use thiserror::Error;

use crate::constants::{
    OPUS_BITRATE, OPUS_EXPECTED_LOSS_PCT, OPUS_FRAME_SIZE, SAMPLE_RATE, SECONDARY_OPUS_BITRATE,
    STREAM_OPUS_BITRATE,
};

/// Held around every call into libopus. See the module documentation.
static OPUS_LOCK: Mutex<()> = Mutex::new(());

fn lock_opus() -> MutexGuard<'static, ()> {
    // Nothing unwinds while the lock is held, and the guarded value is
    // empty: a poisoned lock is as good as a clean one.
    OPUS_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What libopus refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum CodecError {
    /// A libopus call failed.
    #[error("{function}: {description}")]
    Opus {
        /// The libopus function.
        function: &'static str,
        /// What libopus says about its error code.
        description: &'static str,
    },
    /// The block given to the encoder is not one frame.
    #[error("the encoder takes {expected} samples, {got} were given")]
    FrameLength {
        /// One frame, in samples of all channels.
        expected: usize,
        /// What was given.
        got: usize,
    },
    /// The block given to the encoder holds a sample that is not a finite
    /// number.
    #[error("the frame holds a sample that is not a finite number")]
    NotFinite,
    /// The buffer given to the decoder is not one frame.
    #[error("the decoder writes {expected} samples, the buffer holds {got}")]
    BufferLength {
        /// One frame, in samples of all channels.
        expected: usize,
        /// The length of the buffer.
        got: usize,
    },
}

impl From<opus::Error> for CodecError {
    fn from(error: opus::Error) -> Self {
        Self::Opus {
            function: error.function(),
            description: error.description(),
        }
    }
}

/// How many channels a stream has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ChannelLayout {
    /// One channel: voice.
    #[default]
    Mono,
    /// Two interleaved channels, left then right: auxiliary audio may be
    /// stereo (`docs/rust-rewrite/03-protocol-v2.md` section 6.2).
    Stereo,
}

impl ChannelLayout {
    /// The number of channels.
    #[must_use]
    pub const fn count(self) -> usize {
        match self {
            Self::Mono => 1,
            Self::Stereo => 2,
        }
    }

    /// The length of one 20 ms frame in samples of all channels.
    #[must_use]
    pub const fn frame_len(self) -> usize {
        OPUS_FRAME_SIZE * self.count()
    }

    const fn to_opus(self) -> opus::Channels {
        match self {
            Self::Mono => opus::Channels::Mono,
            Self::Stereo => opus::Channels::Stereo,
        }
    }
}

/// The tuning profile of an encoder (`OpusMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OpusMode {
    /// Speech from a microphone: the VoIP application and the voice signal
    /// hint, which keep the encoder in the modes that carry in-band FEC.
    #[default]
    Voice,
    /// Full-band programme material: the audio application and the music
    /// signal hint.
    Music,
}

/// How an encoder is set up: the arguments of `OpusCodec::init_encoder`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EncoderConfig {
    /// Mono or stereo.
    pub channels: ChannelLayout,
    /// The target bitrate in bits per second.
    pub bitrate: i32,
    /// Whether packets carry a low-bitrate copy of the previous frame
    /// (in-band FEC, "LBRR"). It also turns on constrained VBR and
    /// complexity 10, as in the C++.
    pub inband_fec: bool,
    /// The packet loss the encoder is told to expect, in percent. In-band
    /// FEC is only emitted when it is above 0.
    pub expected_loss_pct: i32,
    /// The tuning profile.
    pub mode: OpusMode,
    /// Discontinuous transmission. Off in the C++ ("it would add in-band
    /// gaps the receiver would mistake for loss"); the gate of the capture
    /// chain stops transmission instead. It becomes usable once the
    /// receive path reads timestamps
    /// (`docs/rust-rewrite/08-client-design.md` section 4).
    pub dtx: bool,
}

impl EncoderConfig {
    /// The voice encoder of `AudioEngine::init`.
    pub const VOICE: Self = Self {
        channels: ChannelLayout::Mono,
        bitrate: OPUS_BITRATE,
        inband_fec: true,
        expected_loss_pct: OPUS_EXPECTED_LOSS_PCT,
        mode: OpusMode::Voice,
        dtx: false,
    };

    /// The auxiliary encoder of `AudioEngine::init`: music profile, mono.
    pub const AUX_MONO: Self = Self {
        channels: ChannelLayout::Mono,
        bitrate: SECONDARY_OPUS_BITRATE,
        inband_fec: true,
        expected_loss_pct: OPUS_EXPECTED_LOSS_PCT,
        mode: OpusMode::Music,
        dtx: false,
    };

    /// The auxiliary encoder in stereo. The C++ client has no stereo
    /// auxiliary stream; the settings are those of the mono one.
    pub const AUX_STEREO: Self = Self {
        channels: ChannelLayout::Stereo,
        ..Self::AUX_MONO
    };

    /// The encoder of the sound of a shared screen or window: stereo,
    /// music profile, [`STREAM_OPUS_BITRATE`]. The loss settings are those
    /// of the auxiliary encoder: the music modes of Opus carry no in-band
    /// copy, but an encoder that expects loss leans less on the frame
    /// before, so a lost packet costs one frame and not several.
    pub const STREAM: Self = Self {
        channels: ChannelLayout::Stereo,
        bitrate: STREAM_OPUS_BITRATE,
        ..Self::AUX_MONO
    };
}

/// An Opus encoder for 20 ms frames at 48 kHz.
pub struct Encoder {
    inner: opus::Encoder,
    config: EncoderConfig,
}

impl core::fmt::Debug for Encoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Encoder")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl Encoder {
    /// Creates an encoder and applies the settings in the order of
    /// `OpusCodec::init_encoder`.
    pub fn new(config: EncoderConfig) -> Result<Self, CodecError> {
        let application = match config.mode {
            OpusMode::Voice => opus::Application::Voip,
            OpusMode::Music => opus::Application::Audio,
        };
        let signal = match config.mode {
            OpusMode::Voice => opus::Signal::Voice,
            OpusMode::Music => opus::Signal::Music,
        };
        let _opus = lock_opus();
        let mut inner = opus::Encoder::new(SAMPLE_RATE, config.channels.to_opus(), application)?;
        inner.set_bitrate(opus::Bitrate::Bits(config.bitrate))?;
        if config.inband_fec {
            inner.set_inband_fec(true)?;
            inner.set_packet_loss_perc(config.expected_loss_pct)?;
            inner.set_signal(signal)?;
            inner.set_dtx(config.dtx)?;
            inner.set_vbr(true)?;
            inner.set_vbr_constraint(true)?;
            inner.set_complexity(10)?;
        } else if config.mode == OpusMode::Music {
            inner.set_signal(signal)?;
            inner.set_dtx(config.dtx)?;
            inner.set_vbr(true)?;
            inner.set_complexity(10)?;
        } else if config.dtx {
            inner.set_dtx(true)?;
        }
        Ok(Self { inner, config })
    }

    /// The settings the encoder was created with. The bitrate follows
    /// [`Encoder::set_bitrate`].
    #[must_use]
    pub const fn config(&self) -> &EncoderConfig {
        &self.config
    }

    /// Encodes one 20 ms frame: `pcm` holds
    /// [`ChannelLayout::frame_len`] samples, interleaved when stereo. The
    /// packet is written to the start of `packet`, whose length is the most
    /// the packet may take; the return value is its length.
    pub fn encode(&mut self, pcm: &[f32], packet: &mut [u8]) -> Result<usize, CodecError> {
        let expected = self.config.channels.frame_len();
        if pcm.len() != expected {
            return Err(CodecError::FrameLength {
                expected,
                got: pcm.len(),
            });
        }
        // libopus would end the process on a sample that is not finite.
        if !pcm.iter().all(|sample| sample.is_finite()) {
            return Err(CodecError::NotFinite);
        }
        let _opus = lock_opus();
        Ok(self.inner.encode_float(pcm, packet)?)
    }

    /// Changes the target bitrate (`OpusCodec::set_bitrate`).
    pub fn set_bitrate(&mut self, bits_per_second: i32) -> Result<(), CodecError> {
        let _opus = lock_opus();
        self.inner
            .set_bitrate(opus::Bitrate::Bits(bits_per_second))?;
        self.config.bitrate = bits_per_second;
        Ok(())
    }

    /// Whether libopus reports in-band FEC as enabled.
    #[cfg(test)]
    pub fn inband_fec_enabled(&mut self) -> Result<bool, CodecError> {
        let _opus = lock_opus();
        Ok(self.inner.get_inband_fec()?)
    }

    /// How far the codec lags, in samples at 48 kHz: what a decoder makes
    /// of a packet begins that many samples before the frame the packet
    /// was encoded from (`OPUS_GET_LOOKAHEAD`: 312 samples, 6.5 ms, for
    /// both profiles as they are set up here). Whoever says when a packet
    /// was captured, to keep pictures in time with it, takes this off.
    pub fn lookahead(&mut self) -> Result<u32, CodecError> {
        let _opus = lock_opus();
        Ok(u32::try_from(self.inner.get_lookahead()?).unwrap_or(0))
    }
}

/// An Opus decoder for 20 ms frames at 48 kHz.
///
/// A mono decoder plays a stereo packet mixed down, and a stereo decoder
/// plays a mono packet on both channels: libopus does both.
pub struct Decoder {
    inner: opus::Decoder,
    channels: ChannelLayout,
}

impl core::fmt::Debug for Decoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Decoder")
            .field("channels", &self.channels)
            .finish_non_exhaustive()
    }
}

impl Decoder {
    /// Creates a decoder (`OpusCodec::init_decoder`).
    pub fn new(channels: ChannelLayout) -> Result<Self, CodecError> {
        let _opus = lock_opus();
        Ok(Self {
            inner: opus::Decoder::new(SAMPLE_RATE, channels.to_opus())?,
            channels,
        })
    }

    /// The layout the decoder writes.
    #[must_use]
    pub const fn channels(&self) -> ChannelLayout {
        self.channels
    }

    fn check(&self, pcm: &[f32]) -> Result<(), CodecError> {
        let expected = self.channels.frame_len();
        if pcm.len() == expected {
            Ok(())
        } else {
            Err(CodecError::BufferLength {
                expected,
                got: pcm.len(),
            })
        }
    }

    /// Decodes the packet of a frame into `pcm`, which holds exactly one
    /// frame. Returns the samples per channel written: fewer than a frame
    /// when the packet is shorter than 20 ms, and the rest of `pcm` is left
    /// as it was. An empty packet is concealed, as in libopus.
    ///
    /// The packet comes from a peer: a malformed one is an error, never a
    /// panic.
    pub fn decode(&mut self, packet: &[u8], pcm: &mut [f32]) -> Result<usize, CodecError> {
        self.check(pcm)?;
        let _opus = lock_opus();
        Ok(self.inner.decode_float(packet, pcm, false)?)
    }

    /// Rebuilds a lost frame from the in-band FEC of `next_packet`, the
    /// packet of the frame after it. libopus conceals when that packet
    /// carries no FEC. The same packet is then decoded normally for its own
    /// frame, with nothing in between: libopus needs the two calls in a
    /// row.
    pub fn decode_fec(&mut self, next_packet: &[u8], pcm: &mut [f32]) -> Result<usize, CodecError> {
        self.check(pcm)?;
        let _opus = lock_opus();
        Ok(self.inner.decode_float(next_packet, pcm, true)?)
    }

    /// Conceals a frame for which there is no packet and no successor.
    pub fn conceal(&mut self, pcm: &mut [f32]) -> Result<usize, CodecError> {
        self.check(pcm)?;
        let _opus = lock_opus();
        Ok(self.inner.decode_float(&[], pcm, false)?)
    }
}

/// Whether a packet carries in-band FEC ("LBRR") for the frame before it:
/// what `opus_packet_has_lbrr` of libopus answers. A packet that does not
/// parse carries none.
///
/// For diagnostics and tests: it allocates a small list of frames.
#[must_use]
pub fn packet_has_lbrr(packet: &[u8]) -> bool {
    let Some(&toc) = packet.first() else {
        return false;
    };
    // The top bit of the table-of-contents byte marks the CELT-only modes,
    // which have no in-band FEC.
    if toc & 0x80 != 0 {
        return false;
    }
    let _opus = lock_opus();
    let Ok(samples_per_frame) = opus::packet::get_samples_per_frame(packet, SAMPLE_RATE) else {
        return false;
    };
    // A SILK frame of 40 or 60 ms is two or three 20 ms frames, each with
    // its own flag.
    let silk_frames = if samples_per_frame > OPUS_FRAME_SIZE {
        samples_per_frame / OPUS_FRAME_SIZE
    } else {
        1
    };
    if silk_frames > 3 {
        return false;
    }
    let stereo = matches!(
        opus::packet::get_nb_channels(packet),
        Ok(opus::Channels::Stereo)
    );
    let Ok(parsed) = opus::packet::parse(packet) else {
        return false;
    };
    let Some(&first) = parsed.frames.first().and_then(|frame| frame.first()) else {
        return false;
    };
    // The SILK header starts with one voice-activity flag per 20 ms frame,
    // then the LBRR flag; a stereo packet has a second such group for the
    // side channel.
    let mid = (first >> (7 - silk_frames)) & 1 == 1;
    let side = stereo && (first >> (6 - 2 * silk_frames)) & 1 == 1;
    mid || side
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::MAX_OPUS_PACKET;

    fn tone(frame: usize, channels: ChannelLayout) -> Vec<f32> {
        let count = channels.count();
        let mut pcm = vec![0.0; channels.frame_len()];
        for i in 0..OPUS_FRAME_SIZE {
            let n = (frame * OPUS_FRAME_SIZE + i) as f32;
            let sample = 0.3 * (n * 2.0 * std::f32::consts::PI * 220.0 / SAMPLE_RATE as f32).sin();
            for channel in 0..count {
                pcm[i * count + channel] = sample;
            }
        }
        pcm
    }

    #[test]
    fn the_voice_encoder_is_set_up_like_the_c_plus_plus_one() {
        let mut encoder = Encoder::new(EncoderConfig::VOICE).expect("voice encoder");
        assert_eq!(encoder.inband_fec_enabled(), Ok(true));
        assert_eq!(encoder.inner.get_packet_loss_perc().ok(), Some(15));
        assert_eq!(
            encoder.inner.get_bitrate().ok(),
            Some(opus::Bitrate::Bits(40_000))
        );
        assert_eq!(encoder.inner.get_signal().ok(), Some(opus::Signal::Voice));
        assert_eq!(
            encoder.inner.get_application().ok(),
            Some(opus::Application::Voip)
        );
        assert_eq!(encoder.inner.get_dtx().ok(), Some(false));
        assert_eq!(encoder.inner.get_vbr().ok(), Some(true));
        assert_eq!(encoder.inner.get_vbr_constraint().ok(), Some(true));
        assert_eq!(encoder.inner.get_complexity().ok(), Some(10));
        assert_eq!(encoder.inner.get_sample_rate().ok(), Some(48_000));
    }

    #[test]
    fn the_auxiliary_encoder_uses_the_music_profile() {
        for config in [EncoderConfig::AUX_MONO, EncoderConfig::AUX_STEREO] {
            let mut encoder = Encoder::new(config).expect("auxiliary encoder");
            assert_eq!(
                encoder.inner.get_bitrate().ok(),
                Some(opus::Bitrate::Bits(64_000))
            );
            assert_eq!(encoder.inner.get_signal().ok(), Some(opus::Signal::Music));
            assert_eq!(
                encoder.inner.get_application().ok(),
                Some(opus::Application::Audio)
            );
            assert_eq!(encoder.inner.get_dtx().ok(), Some(false));
            assert_eq!(encoder.inner.get_complexity().ok(), Some(10));
        }
    }

    #[test]
    fn a_frame_survives_the_codec_in_mono_and_in_stereo() {
        for (config, layout) in [
            (EncoderConfig::VOICE, ChannelLayout::Mono),
            (EncoderConfig::AUX_MONO, ChannelLayout::Mono),
            (EncoderConfig::AUX_STEREO, ChannelLayout::Stereo),
        ] {
            let mut encoder = Encoder::new(config).expect("encoder");
            let mut decoder = Decoder::new(layout).expect("decoder");
            let mut packet = [0u8; MAX_OPUS_PACKET];
            let mut pcm = vec![0.0; layout.frame_len()];
            let mut energy = 0.0_f64;
            for frame in 0..10 {
                let len = encoder
                    .encode(&tone(frame, layout), &mut packet)
                    .expect("encode");
                assert!(len > 0 && len <= MAX_OPUS_PACKET);
                let samples = decoder.decode(&packet[..len], &mut pcm).expect("decode");
                assert_eq!(samples, OPUS_FRAME_SIZE);
                energy += pcm
                    .iter()
                    .map(|&s| f64::from(s) * f64::from(s))
                    .sum::<f64>();
            }
            assert!(energy > 1.0, "{config:?} decoded to {energy}");
        }
    }

    #[test]
    fn a_stereo_packet_plays_on_a_mono_decoder_and_the_reverse() {
        let mut packet = [0u8; MAX_OPUS_PACKET];

        let mut stereo_encoder = Encoder::new(EncoderConfig::AUX_STEREO).expect("encoder");
        let mut mono_decoder = Decoder::new(ChannelLayout::Mono).expect("decoder");
        let len = stereo_encoder
            .encode(&tone(0, ChannelLayout::Stereo), &mut packet)
            .expect("encode");
        let mut mono = [0.0; OPUS_FRAME_SIZE];
        assert_eq!(
            mono_decoder.decode(&packet[..len], &mut mono),
            Ok(OPUS_FRAME_SIZE)
        );

        let mut mono_encoder = Encoder::new(EncoderConfig::AUX_MONO).expect("encoder");
        let mut stereo_decoder = Decoder::new(ChannelLayout::Stereo).expect("decoder");
        let len = mono_encoder
            .encode(&tone(0, ChannelLayout::Mono), &mut packet)
            .expect("encode");
        let mut stereo = [0.0; OPUS_FRAME_SIZE * 2];
        assert_eq!(
            stereo_decoder.decode(&packet[..len], &mut stereo),
            Ok(OPUS_FRAME_SIZE)
        );
        for frame in stereo.chunks_exact(2) {
            assert_eq!(frame[0], frame[1]);
        }
    }

    #[test]
    fn a_frame_that_is_not_finite_is_refused_before_libopus_sees_it() {
        let mut encoder = Encoder::new(EncoderConfig::VOICE).expect("encoder");
        let mut packet = [0u8; MAX_OPUS_PACKET];
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut pcm = [0.0_f32; OPUS_FRAME_SIZE];
            pcm[17] = bad;
            assert_eq!(
                encoder.encode(&pcm, &mut packet),
                Err(CodecError::NotFinite)
            );
        }
        assert!(encoder.encode(&[0.0; OPUS_FRAME_SIZE], &mut packet).is_ok());
    }

    /// The bundled libopus may share one scratch buffer between all its
    /// users (see the module documentation). Codecs on several threads
    /// must still give what one thread gives.
    #[test]
    fn codecs_on_several_threads_do_not_disturb_each_other() {
        fn run() -> (Vec<u8>, Vec<f32>) {
            let mut encoder = Encoder::new(EncoderConfig::VOICE).expect("encoder");
            let mut decoder = Decoder::new(ChannelLayout::Mono).expect("decoder");
            let mut packet = [0u8; MAX_OPUS_PACKET];
            let mut pcm = [0.0_f32; OPUS_FRAME_SIZE];
            let mut bytes = Vec::new();
            let mut samples = Vec::new();
            for frame in 0..100 {
                let len = encoder
                    .encode(&tone(frame, ChannelLayout::Mono), &mut packet)
                    .expect("encode");
                bytes.extend_from_slice(&packet[..len]);
                decoder.decode(&packet[..len], &mut pcm).expect("decode");
                samples.extend_from_slice(&pcm);
            }
            (bytes, samples)
        }
        let expected = run();
        let threads: Vec<_> = (0..8).map(|_| std::thread::spawn(run)).collect();
        for thread in threads {
            let got = thread.join().expect("a codec thread panicked");
            assert!(got == expected, "a thread got a different stream");
        }
    }

    #[test]
    fn wrong_lengths_are_errors() {
        let mut encoder = Encoder::new(EncoderConfig::VOICE).expect("encoder");
        let mut packet = [0u8; MAX_OPUS_PACKET];
        assert_eq!(
            encoder.encode(&[0.0; 480], &mut packet),
            Err(CodecError::FrameLength {
                expected: 960,
                got: 480
            })
        );
        let mut decoder = Decoder::new(ChannelLayout::Mono).expect("decoder");
        let mut short = [0.0; 480];
        assert_eq!(
            decoder.conceal(&mut short),
            Err(CodecError::BufferLength {
                expected: 960,
                got: 480
            })
        );
    }

    #[test]
    fn garbage_from_a_peer_is_an_error_or_sound_but_never_a_panic() {
        let mut decoder = Decoder::new(ChannelLayout::Mono).expect("decoder");
        let mut pcm = [0.0; OPUS_FRAME_SIZE];
        let mut state = 0x1234_5678_u32;
        for len in 0..200 {
            let packet: Vec<u8> = (0..len)
                .map(|_| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (state >> 24) as u8
                })
                .collect();
            let _ = decoder.decode(&packet, &mut pcm);
            let _ = decoder.decode_fec(&packet, &mut pcm);
            let _ = packet_has_lbrr(&packet);
            assert!(pcm.iter().all(|sample| sample.is_finite()));
        }
        assert_eq!(decoder.conceal(&mut pcm), Ok(OPUS_FRAME_SIZE));
    }

    #[test]
    fn a_packet_without_frames_has_no_fec() {
        assert!(!packet_has_lbrr(&[]));
        // A CELT-only packet.
        assert!(!packet_has_lbrr(&[0x80, 0, 0]));
        // A SILK table-of-contents byte with nothing behind it.
        assert!(!packet_has_lbrr(&[0x08]));
    }
}
