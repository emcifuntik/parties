//! The playback chain: audio packets in, stereo frames for the speakers
//! out. A port of `AudioEngine::process_playback`
//! (`client/src/audio_engine.cpp`) as a plain value.
//!
//! ```text
//! packets -> jitter buffer and decoder per track -> voice mix (mono, make-up gain)
//!              -> optional normalisation -> both channels -+
//! packets -> jitter buffer and decoder per track -> auxiliary mix ---+-> limiter -> out
//! packets -> deeper jitter buffer and decoder per track -> stream mix +       |
//! cues ---------------------------------------------------------------+       |
//! the test sound -----------------------------------------------------+       |
//!                                                                      |       +-> far end of echo cancellation
//! the user's own microphone, while it is tested -> monitor mix ----------------+-> out
//! ```
//!
//! What leaves the limiter is the reference of echo cancellation
//! ([`crate::echo`]): every source of this chain but one is in it. A
//! source that played past this chain would come back from the other side
//! as echo. The one that is left out is the microphone test, which is
//! added after the reference was taken: see below.
//!
//! The chain owns no device, thread or clock. Whoever drives it pushes the
//! packets that arrived and asks for the frames the device will need next;
//! each 20 ms of output asked for is one tick of every jitter buffer, as in
//! the C++, where the playback callback pulled the mixers.
//!
//! # Where this differs from the C++
//!
//! - The auxiliary mix may be stereo.
//! - The cues are a source of this chain; the C++ played them on a device
//!   of their own. They are heard while deafened.
//! - The sound of watched streams (`StreamAudioPlayer`, which played it
//!   past the mixers) is a third mix of this chain ([`MixKind::Stream`]):
//!   stereo, with no make-up gain, no normalisation and a deeper jitter
//!   buffer, one source per stream where the C++ had one for all. It is
//!   in the reference of echo cancellation like everything else here, and
//!   silent while deafened. What it has queued is thrown away when the
//!   listener is deafened or undeafened and when the output device
//!   changes ([`PlaybackChain::forget_stream_sound`]): a film does not go
//!   on with sound from before a pause, and its playhead names no moment
//!   from before it. A stream whose packets say when they were
//!   captured (`AudioFlags::CAPTURE_CLOCK`) has a playhead
//!   ([`PlaybackChain::stream_playheads`]): the pictures of the stream
//!   are timed by it ([`crate::stream_clock`]).
//! - Normalisation works on blocks of at most 10 ms; the C++ worked on
//!   whatever the device callback asked for.
//! - A packet marked as end-to-end encrypted is dropped, as
//!   `docs/rust-rewrite/03-protocol-v2.md` section 6.1 requires of a
//!   receiver without a key.
//!
//! # The two tests of the settings page
//!
//! - **The microphone test** plays the user's own microphone back to
//!   them: the packets the capture chain made are given to a mix of their
//!   own ([`PlaybackChain::push_monitor`]), besides going wherever they
//!   go anyway. It is
//!   set up like the voice mix (a jitter buffer, a decoder, the make-up
//!   gain), so the user hears what a listener in a room would: after the
//!   input volume, echo cancellation, noise suppression, automatic gain,
//!   the gate and Opus. It is heard while deafened, since deafening is
//!   about the others, and it has the volume of everything that is played
//!   ([`PlaybackChain::set_monitor_volume`]). It is **not** in the
//!   reference of echo cancellation. With the user's voice as the far
//!   end, the canceller is asked to remove from the microphone what the
//!   microphone itself said a moment ago, and for a held sound it does:
//!   the voice is cancelled, the test falls silent, the reference with
//!   it, the canceller lets go, and the voice comes back, about once a
//!   second (the owner's report of 2026-12-20: "a second of signal, a
//!   second of none"). The price is that a test over loudspeakers is
//!   heard by the microphone again; the settings page says to use
//!   headphones.
//! - **The test sound** ([`PlaybackChain::play_test_sound`]) is two notes
//!   that are computed, not read from a file: [`TEST_SOUND_MS`] long, on
//!   both channels, at the volume it is asked for with, heard while
//!   deafened. It says that the output device plays and how loud.

use std::sync::Arc;

use parties_proto::ids::TrackId;
use parties_proto::media::{AudioFlags, AudioHeader};

use crate::codec::ChannelLayout;
use crate::constants::{
    FRAME_SIZE, SAMPLE_RATE, SILENCE_RMS, VOLUME_MAX_POSITION, clamp_position,
    volume_position_to_gain,
};
use crate::echo::EchoStage;
use crate::level::rms;
use crate::mixer::{MixerConfig, MixerPush, VoiceMixer};
use crate::sounds::{CuePlayer, SoundBank};

/// The normalisation target of a new client, as a slider position
/// (`normalize_target_{0.8f}`).
pub const DEFAULT_NORMALIZE_TARGET: f32 = 0.8;

/// How fast the normalisation gain follows the level, per block
/// (`alpha = 0.05f`).
const NORMALIZE_SMOOTHING: f32 = 0.05;

/// The range of the normalisation gain (`std::clamp(desired_gain, 0.1f,
/// 10.0f)`).
const NORMALIZE_GAIN_RANGE: (f32, f32) = (0.1, 10.0);

/// How long the test sound is, in milliseconds
/// ([`PlaybackChain::play_test_sound`]).
pub const TEST_SOUND_MS: u32 = 900;

/// The two notes of the test sound: when each starts, in milliseconds, and
/// its pitch in Hz. The second starts while the first still rings.
const TEST_SOUND_NOTES: [(u32, f32); 2] = [(0, 659.26), (300, 880.0)];

/// How long a note of the test sound rises, in samples: 5 ms, so that it
/// does not click.
const TEST_SOUND_ATTACK: f32 = SAMPLE_RATE as f32 * 0.005;

/// The time in which a note of the test sound falls to a third, in
/// samples: 150 ms.
const TEST_SOUND_DECAY: f32 = SAMPLE_RATE as f32 * 0.15;

/// The peak of one note of the test sound at unity volume: -14 dB, so that
/// the two notes together stay well within full scale at twice that.
const TEST_SOUND_PEAK: f32 = 0.2;

/// The test sound while it plays: where it is, and how loud.
#[derive(Clone, Copy, Debug)]
struct TestSound {
    /// The sample that is rendered next.
    at: u32,
    /// The gain of the volume it was asked for with.
    gain: f32,
}

impl TestSound {
    const SAMPLES: u32 = SAMPLE_RATE / 1_000 * TEST_SOUND_MS;

    /// The sample at `at`, at unity volume.
    fn sample(at: u32) -> f32 {
        let mut sum = 0.0;
        for (start_ms, pitch) in TEST_SOUND_NOTES {
            let start = SAMPLE_RATE / 1_000 * start_ms;
            let Some(since) = at.checked_sub(start) else {
                continue;
            };
            let since = since as f32;
            let envelope = (since / TEST_SOUND_ATTACK).min(1.0) * (-since / TEST_SOUND_DECAY).exp();
            let phase = since * pitch / SAMPLE_RATE as f32;
            sum += TEST_SOUND_PEAK * envelope * (phase.fract() * core::f32::consts::TAU).sin();
        }
        // The last 10 ms fall to nothing, whatever still rings.
        let left = (Self::SAMPLES - at) as f32;
        sum * (left / (SAMPLE_RATE as f32 * 0.01)).min(1.0)
    }

    /// Adds the next frames of the sound to both channels of `block`.
    /// Returns whether the sound goes on after them.
    fn mix_into(&mut self, block: &mut [f32]) -> bool {
        for frame in block.chunks_exact_mut(2) {
            if self.at >= Self::SAMPLES {
                return false;
            }
            let sample = Self::sample(self.at) * self.gain;
            frame[0] += sample;
            frame[1] += sample;
            self.at += 1;
        }
        self.at < Self::SAMPLES
    }
}

/// Which mix a track belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MixKind {
    /// A microphone: the voice mix.
    Voice,
    /// Music, a sound board, a plugin: the auxiliary mix.
    Aux,
    /// The sound of a screen or window somebody shares: the stream mix.
    Stream,
}

impl MixKind {
    /// Every mix.
    pub const ALL: [Self; 3] = [Self::Voice, Self::Aux, Self::Stream];
}

/// What became of a packet given to [`PlaybackChain::push`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackPush {
    /// The mixer took it and says what it did.
    Mixer(MixerPush),
    /// The packet is marked as end-to-end encrypted and there is no key.
    Encrypted,
}

impl PlaybackPush {
    /// Whether the packet created the source of its track: the caller
    /// applies the saved volume of that member now.
    #[must_use]
    pub const fn created(self) -> bool {
        matches!(self, Self::Mixer(push) if push.created())
    }

    /// Whether the packet is queued for playing.
    #[must_use]
    pub const fn is_queued(self) -> bool {
        matches!(self, Self::Mixer(push) if push.is_queued())
    }
}

/// The playback chain. See the module documentation.
#[derive(Debug)]
pub struct PlaybackChain {
    voice: VoiceMixer,
    aux: VoiceMixer,
    streams: VoiceMixer,
    /// The user's own microphone while it is tested: one source at most.
    monitor: VoiceMixer,
    /// The test sound, while it plays.
    test_sound: Option<TestSound>,
    cues: Option<CuePlayer>,
    deafened: bool,
    normalize_enabled: bool,
    normalize_target: f32,
    /// The smoothed normalisation gain (`current_gain_`).
    normalize_gain: f32,
    voice_block: [f32; FRAME_SIZE],
    aux_block: [f32; FRAME_SIZE * 2],
    encrypted_dropped: u64,
}

impl PlaybackChain {
    /// A chain with an empty voice mix, an empty auxiliary mix of the
    /// given layout and an empty stream mix, without cues.
    #[must_use]
    pub fn new(aux_channels: ChannelLayout) -> Self {
        Self {
            voice: VoiceMixer::new(MixerConfig::VOICE),
            aux: VoiceMixer::new(MixerConfig {
                channels: aux_channels,
                ..MixerConfig::AUX
            }),
            streams: VoiceMixer::new(MixerConfig::STREAM),
            monitor: VoiceMixer::new(MixerConfig::VOICE),
            test_sound: None,
            cues: None,
            deafened: false,
            normalize_enabled: false,
            normalize_target: DEFAULT_NORMALIZE_TARGET,
            normalize_gain: 1.0,
            voice_block: [0.0; FRAME_SIZE],
            aux_block: [0.0; FRAME_SIZE * 2],
            encrypted_dropped: 0,
        }
    }

    /// Adds the cues of `bank` as a source.
    #[must_use]
    pub fn with_cues(mut self, bank: Arc<SoundBank>) -> Self {
        self.cues = Some(CuePlayer::new(bank));
        self
    }

    /// The voice mix, for volumes, compression, levels and counters.
    #[must_use]
    pub const fn voice(&self) -> &VoiceMixer {
        &self.voice
    }

    /// The voice mix.
    pub fn voice_mut(&mut self) -> &mut VoiceMixer {
        &mut self.voice
    }

    /// The auxiliary mix.
    #[must_use]
    pub const fn aux(&self) -> &VoiceMixer {
        &self.aux
    }

    /// The auxiliary mix.
    pub fn aux_mut(&mut self) -> &mut VoiceMixer {
        &mut self.aux
    }

    /// The stream mix: the sound of watched streams.
    #[must_use]
    pub const fn streams(&self) -> &VoiceMixer {
        &self.streams
    }

    /// The stream mix.
    #[cfg(test)]
    pub fn streams_mut(&mut self) -> &mut VoiceMixer {
        &mut self.streams
    }

    /// The mix of a kind.
    #[must_use]
    pub const fn mixer(&self, kind: MixKind) -> &VoiceMixer {
        match kind {
            MixKind::Voice => &self.voice,
            MixKind::Aux => &self.aux,
            MixKind::Stream => &self.streams,
        }
    }

    /// The mix of a kind.
    pub fn mixer_mut(&mut self, kind: MixKind) -> &mut VoiceMixer {
        match kind {
            MixKind::Voice => &mut self.voice,
            MixKind::Aux => &mut self.aux,
            MixKind::Stream => &mut self.streams,
        }
    }

    /// The cue player, when the chain has one.
    pub fn cues_mut(&mut self) -> Option<&mut CuePlayer> {
        self.cues.as_mut()
    }

    /// Turns all received sound off or on (`set_deafened`). While deafened
    /// the mixers are not pulled, so their jitter buffers stand still.
    ///
    /// The stream mix forgets what it holds when this changes
    /// ([`PlaybackChain::forget_stream_sound`]): a film must not go on
    /// with what was queued before the pause. The voice and auxiliary
    /// mixes keep theirs, as in the C++.
    pub fn set_deafened(&mut self, deafened: bool) {
        if deafened != self.deafened {
            self.forget_stream_sound();
        }
        self.deafened = deafened;
    }

    /// Throws away the sound the stream mix has left of every watched
    /// stream ([`VoiceMixer::flush`]): for whoever stops pulling this
    /// chain for a while, or pulls it again after one. Without it the
    /// first tenth of a second after the pause would be sound from
    /// before it, and the playheads of the streams
    /// ([`PlaybackChain::stream_playheads`]) would name a moment long
    /// past, by which the pictures of the streams are timed.
    pub fn forget_stream_sound(&mut self) {
        self.streams.flush();
    }

    /// Whether received sound is off.
    #[must_use]
    pub const fn deafened(&self) -> bool {
        self.deafened
    }

    /// Turns the normalisation of the voice mix on or off and sets its
    /// target as a slider position between 0 and 1
    /// (`set_normalize_enabled`, `set_normalize_target`). A target that is
    /// not a number is ignored.
    pub fn set_normalize(&mut self, enabled: bool, target: f32) {
        self.normalize_enabled = enabled;
        if let Some(target) = clamp_position(target, 1.0) {
            self.normalize_target = target;
        }
    }

    /// Packets dropped because they were marked as encrypted.
    #[must_use]
    pub const fn encrypted_dropped(&self) -> u64 {
        self.encrypted_dropped
    }

    /// Takes an audio packet as it arrives: the header of its datagram and
    /// its Opus payload. `kind` says which mix its track belongs to; the
    /// control plane knows.
    pub fn push(&mut self, kind: MixKind, header: &AudioHeader, payload: &[u8]) -> PlaybackPush {
        if header.flags.contains(AudioFlags::ENCRYPTED) {
            self.encrypted_dropped = self.encrypted_dropped.wrapping_add(1);
            return PlaybackPush::Encrypted;
        }
        // The sound of a shared screen says when it was captured, on the
        // clock of the share's pictures.
        let stamp = header
            .flags
            .contains(AudioFlags::CAPTURE_CLOCK)
            .then_some(header.timestamp);
        PlaybackPush::Mixer(self.mixer_mut(kind).push_packet_stamped(
            header.track,
            header.seq,
            stamp,
            payload,
        ))
    }

    /// Takes a packet of the user's own microphone, to be played back to
    /// them: the microphone test of the settings page. It is a packet of
    /// the capture chain as it leaves for a room, and it is
    /// played as a voice of a room is, in a mix of its own that is heard
    /// while deafened too. The first packet creates the one source of that
    /// mix; [`PlaybackChain::clear_monitor`] ends the test.
    pub fn push_monitor(&mut self, header: &AudioHeader, payload: &[u8]) -> MixerPush {
        self.monitor.push_packet(header.track, header.seq, payload)
    }

    /// Ends the microphone test: forgets its source and what it has
    /// queued, so that nothing of it is heard after the test, or at the
    /// start of the next one.
    pub fn clear_monitor(&mut self) {
        self.monitor.clear();
    }

    /// The volume the tested microphone is played back at, as a slider
    /// position from 0 to 2: the volume of everything that is played.
    pub fn set_monitor_volume(&mut self, position: f32) {
        self.monitor.set_master_volume(position);
    }

    /// The mix of the microphone test, for levels and counters.
    #[must_use]
    pub const fn monitor(&self) -> &VoiceMixer {
        &self.monitor
    }

    /// Starts the test sound of the settings page, from its beginning, at
    /// the volume of the slider position `position` (0 to 2). One that
    /// plays is started over. A position that is not a number plays
    /// nothing.
    pub fn play_test_sound(&mut self, position: f32) {
        self.test_sound = clamp_position(position, VOLUME_MAX_POSITION).map(|position| TestSound {
            at: 0,
            gain: volume_position_to_gain(position),
        });
    }

    /// Ends the test sound where it is.
    pub fn stop_test_sound(&mut self) {
        self.test_sound = None;
    }

    /// Whether the test sound plays.
    #[must_use]
    pub const fn test_sound_playing(&self) -> bool {
        self.test_sound.is_some()
    }

    /// For every source of the stream mix, the capture time of the sample
    /// the next [`render`](Self::render) begins with, in samples at 48 kHz
    /// on the clock of the stream's pictures
    /// ([`VoiceMixer::playheads`]): which moment of each watched stream is
    /// heard once that sample is. `None` for a stream that plays nothing
    /// with a capture stamp, and for every stream while deafened.
    pub fn stream_playheads(&self) -> impl Iterator<Item = (TrackId, Option<u32>)> + '_ {
        let deafened = self.deafened;
        self.streams
            .playheads()
            .map(move |(track, playhead)| (track, playhead.filter(|_| !deafened)))
    }

    /// Renders the next frames for the speakers into `output`: interleaved
    /// stereo at 48 kHz, any whole number of frames. `output` is
    /// overwritten. `now_us` is a reading of a monotonic clock in
    /// microseconds. `echo` gets what was rendered, less the microphone
    /// test, as the reference of echo cancellation; while that is off it
    /// takes nothing.
    pub fn render(&mut self, output: &mut [f32], now_us: i64, echo: &mut EchoStage) {
        output.fill(0.0);
        for block in output.chunks_mut(FRAME_SIZE * 2) {
            let frames = block.len() / 2;
            if !self.deafened {
                self.render_voice(block, frames, now_us);
                self.render_aux(block, frames, now_us);
                self.render_streams(block, frames, now_us);
            }
            // The test sound of the settings page is the user's own: it
            // is heard while deafened, like the cues.
            if let Some(sound) = &mut self.test_sound
                && !sound.mix_into(&mut block[..frames * 2])
            {
                self.test_sound = None;
            }
            if let Some(cues) = &mut self.cues {
                cues.mix_into(&mut block[..frames * 2], 2);
            }
            // The sources each stay within full scale; their sum may not.
            for sample in block.iter_mut() {
                *sample = sample.clamp(-1.0, 1.0);
            }
            echo.push_far_end(block);
            // The microphone test comes after the reference was taken:
            // the user's own voice is not an echo to remove from it. It
            // is heard while deafened too.
            if self.render_monitor(block, frames, now_us) {
                for sample in block.iter_mut() {
                    *sample = sample.clamp(-1.0, 1.0);
                }
            }
        }
    }

    /// The voice mix: mono, optionally normalised, onto both channels.
    fn render_voice(&mut self, block: &mut [f32], frames: usize, now_us: i64) {
        let mono = &mut self.voice_block[..frames];
        self.voice.mix_output(mono, now_us);

        if self.normalize_enabled {
            let level = rms(mono);
            if level > SILENCE_RMS {
                // A power curve, so that the slider feels even.
                let target = self.normalize_target.powi(3);
                let desired =
                    (target / level).clamp(NORMALIZE_GAIN_RANGE.0, NORMALIZE_GAIN_RANGE.1);
                self.normalize_gain += NORMALIZE_SMOOTHING * (desired - self.normalize_gain);
                for sample in mono.iter_mut() {
                    *sample = (*sample * self.normalize_gain).clamp(-1.0, 1.0);
                }
            }
        }

        for (frame, &sample) in block.chunks_exact_mut(2).zip(mono.iter()) {
            frame[0] = sample;
            frame[1] = sample;
        }
    }

    /// The microphone test, added on top on both channels: the user's own
    /// voice as a room would hear it. Returns whether a test runs.
    fn render_monitor(&mut self, block: &mut [f32], frames: usize, now_us: i64) -> bool {
        // No test runs: nothing to mix.
        if self.monitor.source_count() == 0 {
            return false;
        }
        let mono = &mut self.voice_block[..frames];
        self.monitor.mix_output(mono, now_us);
        for (frame, &sample) in block.chunks_exact_mut(2).zip(mono.iter()) {
            frame[0] += sample;
            frame[1] += sample;
        }
        true
    }

    /// The auxiliary mix, added on top: no normalisation, no make-up gain.
    fn render_aux(&mut self, block: &mut [f32], frames: usize, now_us: i64) {
        match self.aux.config().channels {
            ChannelLayout::Mono => {
                let mono = &mut self.aux_block[..frames];
                self.aux.mix_output(mono, now_us);
                for (frame, &sample) in block.chunks_exact_mut(2).zip(mono.iter()) {
                    frame[0] += sample;
                    frame[1] += sample;
                }
            }
            ChannelLayout::Stereo => {
                let stereo = &mut self.aux_block[..frames * 2];
                self.aux.mix_output(stereo, now_us);
                for (mixed, &sample) in block.iter_mut().zip(stereo.iter()) {
                    *mixed += sample;
                }
            }
        }
    }

    /// The stream mix, added on top with its sides kept: the sound of a
    /// film as it was captured, at the volume the user gave it.
    fn render_streams(&mut self, block: &mut [f32], frames: usize, now_us: i64) {
        // Nobody watches a stream with sound: nothing to mix.
        if self.streams.source_count() == 0 {
            return;
        }
        let stereo = &mut self.aux_block[..frames * 2];
        self.streams.mix_output(stereo, now_us);
        for (mixed, &sample) in block.iter_mut().zip(stereo.iter()) {
            *mixed += sample;
        }
    }
}

#[cfg(test)]
mod tests {
    use parties_proto::ids::TrackId;

    use super::*;
    use crate::codec::{Encoder, EncoderConfig};
    use crate::constants::{MAX_OPUS_PACKET, OPUS_FRAME_SIZE, VOICE_OUTPUT_GAIN_DB, db_to_gain};
    use crate::echo::{EchoCanceller, FAR_END_BLOCK};
    use crate::sounds::Cue;

    /// Remembers what it was given as the far end.
    struct RecordingEcho(Arc<std::sync::Mutex<Vec<f32>>>);

    impl EchoCanceller for RecordingEcho {
        fn analyze_far_end(&mut self, stereo: &[f32; FAR_END_BLOCK]) {
            self.0.lock().expect("far end").extend_from_slice(stereo);
        }

        fn process_capture(&mut self, _block: &mut [f32; FRAME_SIZE]) {}

        fn reset(&mut self) {}
    }

    fn encode(config: EncoderConfig, frames: usize, amplitude: f32) -> Vec<Vec<u8>> {
        let mut encoder = Encoder::new(config).expect("encoder");
        let channels = config.channels.count();
        let mut packet = [0u8; MAX_OPUS_PACKET];
        (0..frames)
            .map(|frame| {
                let mut pcm = vec![0.0; config.channels.frame_len()];
                for i in 0..OPUS_FRAME_SIZE {
                    let n = (frame * OPUS_FRAME_SIZE + i) as f32;
                    let sample =
                        amplitude * (n * 2.0 * std::f32::consts::PI * 330.0 / 48_000.0).sin();
                    // Stereo: left only.
                    pcm[i * channels] = sample;
                }
                let len = encoder.encode(&pcm, &mut packet).expect("encode");
                packet[..len].to_vec()
            })
            .collect()
    }

    fn header(track: u32, seq: usize) -> AudioHeader {
        AudioHeader {
            track: TrackId(track),
            seq: seq as u16,
            timestamp: (seq * OPUS_FRAME_SIZE) as u32,
            flags: AudioFlags::EMPTY,
            level: 20,
        }
    }

    /// Pushes one packet per 20 ms and renders in 10 ms blocks. Returns the
    /// energy of the left and of the right channel after `skip` frames.
    fn play(
        chain: &mut PlaybackChain,
        kind: MixKind,
        packets: &[Vec<u8>],
        skip: usize,
    ) -> (f64, f64) {
        let mut echo = EchoStage::off();
        let mut output = [0.0_f32; FRAME_SIZE * 2];
        let (mut left, mut right) = (0.0, 0.0);
        for (seq, packet) in packets.iter().enumerate() {
            chain.push(kind, &header(1, seq), packet);
            for _ in 0..2 {
                chain.render(&mut output, 0, &mut echo);
                assert!(output.iter().all(|sample| (-1.0..=1.0).contains(sample)));
                if seq >= skip {
                    for frame in output.chunks_exact(2) {
                        left += f64::from(frame[0]) * f64::from(frame[0]);
                        right += f64::from(frame[1]) * f64::from(frame[1]);
                    }
                }
            }
        }
        (left, right)
    }

    #[test]
    fn voice_plays_on_both_channels_with_make_up_gain() {
        let packets = encode(EncoderConfig::VOICE, 60, 0.1);
        let mut chain = PlaybackChain::new(ChannelLayout::Mono);
        let (left, right) = play(&mut chain, MixKind::Voice, &packets, 10);
        assert!(left > 0.0);
        assert_eq!(left, right);
        // 50 frames of a sine of amplitude 0.1, times the make-up gain.
        let gain = f64::from(db_to_gain(VOICE_OUTPUT_GAIN_DB));
        let expected = 50.0 * 960.0 * 0.005 * gain * gain;
        assert!(
            (left / expected - 1.0).abs() < 0.3,
            "{left} against {expected}"
        );
    }

    #[test]
    fn stereo_auxiliary_audio_keeps_its_sides_and_gets_no_make_up_gain() {
        let packets = encode(EncoderConfig::AUX_STEREO, 60, 0.1);
        let mut chain = PlaybackChain::new(ChannelLayout::Stereo);
        let (left, right) = play(&mut chain, MixKind::Aux, &packets, 10);
        let expected = 50.0 * 960.0 * 0.005;
        assert!(
            (left / expected - 1.0).abs() < 0.3,
            "{left} against {expected}"
        );
        assert!(right < left * 0.01);
    }

    #[test]
    fn the_sound_of_a_stream_keeps_its_sides_and_gets_no_make_up_gain() {
        let packets = encode(EncoderConfig::STREAM, 60, 0.1);
        // The auxiliary mix is mono here: the stream mix is stereo
        // whatever that one is.
        let mut chain = PlaybackChain::new(ChannelLayout::Mono);
        let (left, right) = play(&mut chain, MixKind::Stream, &packets, 10);
        let expected = 50.0 * 960.0 * 0.005;
        assert!(
            (left / expected - 1.0).abs() < 0.3,
            "{left} against {expected}"
        );
        assert!(right < left * 0.01, "{right} against {left}");
        assert_eq!(chain.streams().source_count(), 1);
        assert_eq!(chain.voice().source_count(), 0);
        assert_eq!(chain.aux().source_count(), 0);
        assert_eq!(chain.mixer(MixKind::Stream).config(), MixerConfig::STREAM);
    }

    #[test]
    fn the_volume_of_a_stream_scales_it_and_deafening_silences_it() {
        let packets = encode(EncoderConfig::STREAM, 60, 0.1);
        let mut plain = PlaybackChain::new(ChannelLayout::Mono);
        let (unity, _) = play(&mut plain, MixKind::Stream, &packets, 10);

        // The volume is that of the track, set once its source exists.
        let mut quiet = PlaybackChain::new(ChannelLayout::Mono);
        quiet.push(MixKind::Stream, &header(1, 0), &packets[0]);
        quiet.streams_mut().set_track_volume(TrackId(1), 0.5);
        let (half, _) = play(&mut quiet, MixKind::Stream, &packets[1..], 9);
        let gain = f64::from(crate::constants::volume_position_to_gain(0.5));
        assert!(gain < 0.5, "the slider is a curve in decibels: {gain}");
        // `play` numbers its packets from 0 again: the first is a
        // duplicate of the one pushed above, and one frame is concealed.
        assert!(
            (half / (unity * gain * gain) - 1.0).abs() < 0.2,
            "{half} against {unity} at {gain}"
        );

        let mut silent = PlaybackChain::new(ChannelLayout::Mono);
        silent.push(MixKind::Stream, &header(1, 0), &packets[0]);
        silent.streams_mut().set_track_volume(TrackId(1), 0.0);
        let (none, _) = play(&mut silent, MixKind::Stream, &packets[1..], 0);
        assert_eq!(none, 0.0);

        let mut deafened = PlaybackChain::new(ChannelLayout::Mono);
        deafened.set_deafened(true);
        let (left, right) = play(&mut deafened, MixKind::Stream, &packets, 0);
        assert_eq!((left, right), (0.0, 0.0));
        assert_eq!(deafened.streams().decode_stats().normal, 0);
    }

    #[test]
    fn the_sound_of_a_stream_is_in_the_reference_of_echo_cancellation() {
        let packets = encode(EncoderConfig::STREAM, 20, 0.1);
        let mut chain = PlaybackChain::new(ChannelLayout::Mono);
        let far_end = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut echo = EchoStage::with(Box::new(RecordingEcho(Arc::clone(&far_end))));
        let mut played = Vec::new();
        let mut output = [0.0_f32; FRAME_SIZE * 2];
        for (seq, packet) in packets.iter().enumerate() {
            chain.push(MixKind::Stream, &header(1, seq), packet);
            for _ in 0..2 {
                chain.render(&mut output, 0, &mut echo);
                played.extend_from_slice(&output);
            }
        }
        assert!(played.iter().any(|&sample| sample != 0.0));
        let far_end = far_end.lock().expect("far end");
        assert_eq!(far_end[..], played[..far_end.len()]);
        assert_eq!(far_end.len(), played.len());
    }

    #[test]
    fn mono_auxiliary_audio_plays_on_both_channels() {
        let packets = encode(EncoderConfig::AUX_MONO, 60, 0.1);
        let mut chain = PlaybackChain::new(ChannelLayout::Mono);
        let (left, right) = play(&mut chain, MixKind::Aux, &packets, 10);
        assert!(left > 1.0);
        assert_eq!(left, right);
    }

    #[test]
    fn deafened_is_silent_and_holds_the_jitter_buffers() {
        let packets = encode(EncoderConfig::VOICE, 20, 0.1);
        let mut chain = PlaybackChain::new(ChannelLayout::Mono);
        chain.set_deafened(true);
        assert!(chain.deafened());
        let (left, right) = play(&mut chain, MixKind::Voice, &packets, 0);
        assert_eq!((left, right), (0.0, 0.0));
        assert_eq!(chain.voice().decode_stats().normal, 0);
        chain.set_deafened(false);
        let mut output = [0.0_f32; FRAME_SIZE * 2];
        chain.render(&mut output, 0, &mut EchoStage::off());
        assert_eq!(chain.voice().decode_stats().normal, 1);
    }

    #[test]
    fn normalisation_brings_a_quiet_voice_up() {
        let packets = encode(EncoderConfig::VOICE, 200, 0.02);
        let mut plain = PlaybackChain::new(ChannelLayout::Mono);
        let (unchanged, _) = play(&mut plain, MixKind::Voice, &packets, 150);
        let mut normalised = PlaybackChain::new(ChannelLayout::Mono);
        normalised.set_normalize(true, 0.8);
        let (raised, _) = play(&mut normalised, MixKind::Voice, &packets, 150);
        assert!(raised > unchanged * 9.0, "{raised} against {unchanged}");
    }

    #[test]
    fn an_encrypted_packet_never_reaches_a_decoder() {
        let mut chain = PlaybackChain::new(ChannelLayout::Mono);
        let mut encrypted = header(1, 0);
        encrypted.flags = AudioFlags::ENCRYPTED;
        assert_eq!(
            chain.push(MixKind::Voice, &encrypted, &[1, 2, 3]),
            PlaybackPush::Encrypted
        );
        assert_eq!(chain.voice().source_count(), 0);
        assert_eq!(chain.encrypted_dropped(), 1);
        let pushed = chain.push(MixKind::Voice, &header(1, 0), &[]);
        assert!(pushed.created() && pushed.is_queued());
    }

    #[test]
    fn cues_play_while_deafened_and_the_sum_is_limited() {
        let bank = Arc::new(SoundBank::embedded().expect("cues"));
        let mut chain = PlaybackChain::new(ChannelLayout::Mono).with_cues(Arc::clone(&bank));
        chain.set_deafened(true);
        let cues = chain.cues_mut().expect("a cue player");
        cues.set_volume(2.0);
        for _ in 0..8 {
            cues.play(Cue::JoinChannel);
        }
        let mut output = vec![0.0_f32; 48_000 * 2];
        chain.render(&mut output, 0, &mut EchoStage::off());
        assert!(output.iter().all(|sample| (-1.0..=1.0).contains(sample)));
        let peak = output
            .iter()
            .fold(0.0_f32, |max, &sample| max.max(sample.abs()));
        assert_eq!(
            peak, 1.0,
            "eight cues at twice their level reach the limiter"
        );
        for frame in output.chunks_exact(2) {
            assert_eq!(frame[0], frame[1]);
        }
    }

    #[test]
    fn the_microphone_test_is_heard_and_is_not_in_the_reference() {
        // The user's own voice as the far end makes the canceller remove a
        // held sound from the microphone, then let go, about once a second.
        let packets = encode(EncoderConfig::VOICE, 10, 0.1);
        let mut chain = PlaybackChain::new(ChannelLayout::Mono);
        let far_end = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut echo = EchoStage::with(Box::new(RecordingEcho(Arc::clone(&far_end))));
        let mut played = Vec::new();
        let mut output = [0.0_f32; 2 * OPUS_FRAME_SIZE];
        for (seq, packet) in packets.iter().enumerate() {
            chain.push_monitor(&header(7, seq), packet);
            chain.render(&mut output, 0, &mut echo);
            played.extend_from_slice(&output);
        }
        assert!(played.iter().any(|&sample| sample != 0.0), "the test plays");
        let far_end = far_end.lock().expect("far end");
        assert_eq!(far_end.len(), played.len());
        assert!(
            far_end.iter().all(|&sample| sample == 0.0),
            "the reference holds nothing of the test"
        );
    }

    #[test]
    fn the_far_end_is_exactly_what_is_played_voices_and_cues() {
        let packets = encode(EncoderConfig::VOICE, 10, 0.1);
        let bank = Arc::new(SoundBank::embedded().expect("cues"));
        let mut chain = PlaybackChain::new(ChannelLayout::Mono).with_cues(bank);
        let far_end = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut echo = EchoStage::with(Box::new(RecordingEcho(Arc::clone(&far_end))));
        let mut played = Vec::new();
        // Lengths that do not line up with the 10 ms blocks.
        let mut output = [0.0_f32; 2 * 777];
        for (seq, packet) in packets.iter().enumerate() {
            chain.push(MixKind::Voice, &header(1, seq), packet);
            chain.render(&mut output, 0, &mut echo);
            played.extend_from_slice(&output);
        }
        assert!(played.iter().any(|&sample| sample != 0.0));
        // A cue on top of nothing: it is in the reference too.
        let silent_until = played.len();
        chain.voice_mut().clear();
        chain.render(&mut output, 0, &mut echo);
        played.extend_from_slice(&output);
        chain.cues_mut().expect("cues").play(Cue::JoinChannel);
        chain.render(&mut output, 0, &mut echo);
        played.extend_from_slice(&output);
        assert!(output.iter().any(|&sample| sample != 0.0), "the cue plays");

        // Whole blocks reached the canceller; less than one waits.
        let far_end = far_end.lock().expect("far end");
        assert_eq!(far_end.len(), played.len() / FAR_END_BLOCK * FAR_END_BLOCK);
        assert_eq!(far_end[..], played[..far_end.len()]);
        assert!(
            far_end[silent_until + 2 * 777..]
                .iter()
                .any(|&sample| sample != 0.0),
            "the cue is in the reference"
        );
    }

    #[test]
    fn with_echo_cancellation_off_the_far_end_goes_nowhere() {
        let packets = encode(EncoderConfig::VOICE, 10, 0.1);
        let mut chain = PlaybackChain::new(ChannelLayout::Mono);
        let far_end = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = Arc::clone(&far_end);
        let mut slot = Some(Box::new(RecordingEcho(recorder)) as Box<dyn EchoCanceller>);
        let mut echo = EchoStage::new(Box::new(move || slot.take()));
        let mut output = [0.0_f32; FRAME_SIZE * 2];
        for (seq, packet) in packets.iter().enumerate() {
            chain.push(MixKind::Voice, &header(1, seq), packet);
            chain.render(&mut output, 0, &mut echo);
        }
        assert_eq!(echo.stats().far_end_blocks, 0);
        assert!(far_end.lock().expect("far end").is_empty());
    }
}
