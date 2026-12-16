//! The mixer: one jitter buffer and one decoder per source, mixed into one
//! signal. A port of `client/src/voice_mixer.cpp` (`VoiceMixer`).
//!
//! A mixer takes the packets of every track of one kind as they arrive
//! ([`VoiceMixer::push_packet`]) and is pulled for output by whoever plays
//! it ([`VoiceMixer::mix_output`]). Each source has a [`JitterBuffer`]
//! that decides, per 20 ms frame, whether to decode, to rebuild from
//! forward error correction, to conceal or to stay silent; the mixer does
//! that with the source's Opus decoder, applies the source's volume and
//! optional compression, sums, applies the make-up gain and the master
//! volume, and clips.
//!
//! The client has two: the voice mix, with make-up gain
//! ([`MixerConfig::VOICE`]), and the auxiliary mix for music and sounds,
//! without it ([`MixerConfig::AUX`]).
//!
//! # What changed in the port
//!
//! - A source is a [`TrackId`], the 2.0 name of a stream, not a user id.
//! - No lock. The C++ mixer was shared between the network thread and the
//!   playback callback behind a mutex. This one is owned by the audio
//!   worker, which does both.
//! - No callback. `on_stream_created` became the `created` flag of
//!   [`MixerPush::Buffered`]: the caller applies the saved volume of that
//!   member when it sees it.
//! - Time is an argument: [`VoiceMixer::mix_output`] takes `now_us` for the
//!   "recently audible" indicator, which the C++ read from the steady
//!   clock.
//! - A mixer may be stereo (auxiliary audio may be; the C++ mixers were
//!   mono).
//! - Bounds: at most [`MAX_MIXER_STREAMS`] sources, and the fixed memory of
//!   a [`JitterBuffer`] per source. The first packet of a source allocates
//!   its decoder and buffers; mixing and queuing never allocate.
//! - A setting that is not a number is ignored.

use parties_proto::ids::TrackId;

use crate::codec::{ChannelLayout, CodecError, Decoder};
use crate::constants::{
    OPUS_FRAME_SIZE, SILENCE_RMS, VOICE_OUTPUT_GAIN_DB, VOLUME_MAX_POSITION, clamp_position,
    db_to_gain, volume_position_to_gain,
};
use crate::jitter::{DecodeStats, DropStats, JitterBuffer, JitterDepth, Playout, PushOutcome};
use crate::level::{AudioActivity, rms};

/// The most sources a mixer holds. A packet of a further source is
/// refused. The C++ had no bound.
pub const MAX_MIXER_STREAMS: usize = 64;

/// The compression target of a source that has none set, as a slider
/// position (`compress_target = 0.8f`).
pub const DEFAULT_COMPRESSION_TARGET: f32 = 0.8;

/// How fast the compression gain follows the level: the share of the
/// distance covered per mixed chunk (`alpha = 0.05f`).
const COMPRESSION_SMOOTHING: f32 = 0.05;

/// The range of the compression gain (`std::clamp(desired_gain, 0.1f,
/// 10.0f)`).
const COMPRESSION_GAIN_RANGE: (f32, f32) = (0.1, 10.0);

/// How a mixer is set up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MixerConfig {
    /// Whether the mix gets the make-up gain of
    /// [`VOICE_OUTPUT_GAIN_DB`]: yes for voice, which decodes well below
    /// full scale; no for auxiliary audio, which is already at its level
    /// (`apply_makeup`).
    pub apply_makeup: bool,
    /// Mono or stereo output.
    pub channels: ChannelLayout,
    /// The depth of the jitter buffer of each source.
    pub jitter: JitterDepth,
}

impl MixerConfig {
    /// The voice mix: mono, with make-up gain.
    pub const VOICE: Self = Self {
        apply_makeup: true,
        channels: ChannelLayout::Mono,
        jitter: JitterDepth::VOICE,
    };

    /// The auxiliary mix of the C++ client: mono, without make-up gain.
    pub const AUX: Self = Self {
        apply_makeup: false,
        channels: ChannelLayout::Mono,
        jitter: JitterDepth::VOICE,
    };

    /// The auxiliary mix in stereo.
    pub const AUX_STEREO: Self = Self {
        apply_makeup: false,
        channels: ChannelLayout::Stereo,
        jitter: JitterDepth::VOICE,
    };

    /// The mix of the sound of watched streams (`StreamAudioPlayer` of the
    /// C++ client, which held one stream): stereo, without make-up gain,
    /// with the deeper jitter buffer of [`JitterDepth::STREAM`].
    pub const STREAM: Self = Self {
        apply_makeup: false,
        channels: ChannelLayout::Stereo,
        jitter: JitterDepth::STREAM,
    };
}

/// What became of a packet given to [`VoiceMixer::push_packet`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixerPush {
    /// The packet reached the jitter buffer of its source.
    Buffered {
        /// This packet created the source (`on_stream_created`): the
        /// caller applies saved settings for it now.
        created: bool,
        /// What the jitter buffer did with it.
        outcome: PushOutcome,
    },
    /// The mixer holds [`MAX_MIXER_STREAMS`] sources and this packet
    /// belongs to another one.
    TooManySources,
    /// libopus did not give a decoder for a new source.
    NoDecoder(CodecError),
}

impl MixerPush {
    /// Whether the packet is queued for playing.
    #[must_use]
    pub const fn is_queued(self) -> bool {
        matches!(self, Self::Buffered { outcome, .. } if outcome.is_queued())
    }

    /// Whether the packet created its source.
    #[must_use]
    pub const fn created(self) -> bool {
        matches!(self, Self::Buffered { created: true, .. })
    }
}

/// What one source of a mixer did so far ([`VoiceMixer::sources`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SourceStats {
    /// The track of the source.
    pub track: TrackId,
    /// How its frames were produced: from their own packet, from the
    /// forward error correction of the next one, or concealed.
    pub decode: DecodeStats,
    /// The packets it did not play, by reason.
    pub drops: DropStats,
    /// How many packets wait in its jitter buffer right now: its depth,
    /// in frames of 20 ms.
    pub queued: usize,
    /// The root mean square of its last decoded frame, before any volume.
    pub level: f32,
}

/// One source (`VoiceMixer::UserStream`).
struct Stream {
    track: TrackId,
    decoder: Decoder,
    jitter: JitterBuffer,
    /// The position of the source's volume slider, 0 to 2.
    volume: f32,
    /// The last decoded frame, and how much of it has been mixed.
    pcm: Box<[f32]>,
    pcm_pos: usize,
    /// When the first sample of that frame was captured, in samples at
    /// 48 kHz on the sender's capture clock, when its packets say
    /// ([`JitterBuffer::frame_stamp`]). A concealed frame follows the one
    /// before it; a silent one has none.
    frame_stamp: Option<u32>,
    /// The root mean square of the last decoded frame.
    level: f32,
    activity: AudioActivity,
    /// What [`VoiceMixer::activity_changes`] last said about this source.
    reported_active: bool,
    compress: bool,
    compress_target: f32,
    compress_gain: f32,
}

impl Stream {
    fn new(track: TrackId, config: MixerConfig) -> Result<Self, CodecError> {
        let channels = config.channels;
        Ok(Self {
            track,
            decoder: Decoder::new(channels)?,
            jitter: JitterBuffer::with_depth(config.jitter),
            volume: 1.0,
            pcm: vec![0.0; channels.frame_len()].into_boxed_slice(),
            // Empty: the first read decodes.
            pcm_pos: OPUS_FRAME_SIZE,
            frame_stamp: None,
            level: 0.0,
            activity: AudioActivity::new(),
            reported_active: false,
            compress: false,
            compress_target: DEFAULT_COMPRESSION_TARGET,
            compress_gain: 1.0,
        })
    }

    /// Produces the next 20 ms frame in `pcm`. Returns whether there is
    /// sound; without it `pcm` is silence.
    fn decode_frame(&mut self) -> Result<bool, CodecError> {
        self.pcm.fill(0.0);
        let (decoded, concealed) = match self.jitter.next_frame() {
            Playout::Silence => {
                self.frame_stamp = None;
                return Ok(false);
            }
            Playout::Normal { payload, .. } => (self.decoder.decode(payload, &mut self.pcm), false),
            Playout::Fec { next_payload, .. } => {
                (self.decoder.decode_fec(next_payload, &mut self.pcm), false)
            }
            Playout::Conceal { .. } => (self.decoder.conceal(&mut self.pcm), true),
        };
        // What is heard now was captured then: a frame made of a packet
        // says so itself, a concealed one stands where the frame after
        // the last one would.
        self.frame_stamp = if concealed {
            self.frame_stamp
                .map(|stamp| stamp.wrapping_add(OPUS_FRAME_SIZE as u32))
        } else {
            self.jitter.frame_stamp()
        };
        match decoded {
            Ok(samples) if samples > 0 => Ok(true),
            Ok(_) => Ok(false),
            Err(error) => {
                // A packet libopus refuses plays as silence.
                self.pcm.fill(0.0);
                Err(error)
            }
        }
    }
}

/// A mixer. See the module documentation.
pub struct VoiceMixer {
    config: MixerConfig,
    streams: Vec<Stream>,
    /// The position of the master volume slider, 0 to 2.
    master_volume: f32,
    /// The counts of sources that were removed.
    retired_stats: DecodeStats,
    retired_drops: DropStats,
    decode_errors: u64,
    refused_sources: u64,
}

impl core::fmt::Debug for VoiceMixer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("VoiceMixer")
            .field("config", &self.config)
            .field("sources", &self.streams.len())
            .field("master_volume", &self.master_volume)
            .finish_non_exhaustive()
    }
}

impl VoiceMixer {
    /// An empty mixer. It reserves room for [`MAX_MIXER_STREAMS`] sources,
    /// so that a new source never moves the others.
    #[must_use]
    pub fn new(config: MixerConfig) -> Self {
        Self {
            config,
            streams: Vec::with_capacity(MAX_MIXER_STREAMS),
            master_volume: 1.0,
            retired_stats: DecodeStats::default(),
            retired_drops: DropStats::default(),
            decode_errors: 0,
            refused_sources: 0,
        }
    }

    /// How the mixer was set up.
    #[must_use]
    pub const fn config(&self) -> MixerConfig {
        self.config
    }

    /// How many sources the mixer holds.
    #[must_use]
    pub fn source_count(&self) -> usize {
        self.streams.len()
    }

    fn find(&self, track: TrackId) -> Option<&Stream> {
        self.streams.iter().find(|stream| stream.track == track)
    }

    fn find_mut(&mut self, track: TrackId) -> Option<&mut Stream> {
        self.streams.iter_mut().find(|stream| stream.track == track)
    }

    /// Takes a packet of `track` as it arrives, with its sequence number
    /// (`push_packet`). The first packet of a track creates its source.
    pub fn push_packet(&mut self, track: TrackId, seq: u16, payload: &[u8]) -> MixerPush {
        self.push_packet_stamped(track, seq, None, payload)
    }

    /// [`push_packet`](Self::push_packet) for a packet that says when its
    /// first sample was captured, in samples at 48 kHz on its sender's
    /// capture clock (`AudioFlags::CAPTURE_CLOCK`): the mixer then knows
    /// which moment of the source it plays ([`VoiceMixer::playheads`]).
    pub fn push_packet_stamped(
        &mut self,
        track: TrackId,
        seq: u16,
        stamp: Option<u32>,
        payload: &[u8],
    ) -> MixerPush {
        let (created, position) = match self.streams.iter().position(|s| s.track == track) {
            Some(position) => (false, position),
            None => {
                if self.streams.len() >= MAX_MIXER_STREAMS {
                    self.refused_sources = self.refused_sources.wrapping_add(1);
                    return MixerPush::TooManySources;
                }
                match Stream::new(track, self.config) {
                    Ok(stream) => self.streams.push(stream),
                    Err(error) => return MixerPush::NoDecoder(error),
                }
                (true, self.streams.len() - 1)
            }
        };
        let outcome = self.streams[position]
            .jitter
            .push_stamped(seq, stamp, payload);
        MixerPush::Buffered { created, outcome }
    }

    /// For every source, the capture time of the sample it mixes next, in
    /// samples at 48 kHz on its sender's capture clock: which moment of
    /// the source is heard once that sample is. `None` for a source that
    /// plays nothing, whose packets carry no capture stamp, or that is
    /// turned down to nothing (its own volume or the mix's): nobody hears
    /// it, so nothing has to keep time with it.
    pub fn playheads(&self) -> impl Iterator<Item = (TrackId, Option<u32>)> + '_ {
        let audible = self.master_volume > 0.0;
        self.streams.iter().map(move |stream| {
            let playhead = stream
                .frame_stamp
                .filter(|_| audible && stream.volume > 0.0)
                .map(|stamp| stamp.wrapping_add(stream.pcm_pos as u32));
            (stream.track, playhead)
        })
    }

    /// Fills `output` with the mix (`mix_output`). `output` holds whole
    /// frames of the mixer's layout, interleaved when stereo; it is
    /// overwritten. `now_us` is a reading of a monotonic clock in
    /// microseconds, for [`VoiceMixer::active_tracks`].
    ///
    /// The length of `output` is free: every source keeps its own position
    /// in its last decoded frame, so the mix does not depend on how the
    /// output is cut into calls, nor on when a source joined.
    pub fn mix_output(&mut self, output: &mut [f32], now_us: i64) {
        output.fill(0.0);
        let channels = self.config.channels.count();
        let frame_count = output.len() / channels;
        let mut decode_errors = 0u64;

        for stream in &mut self.streams {
            let mut written = 0;
            while written < frame_count {
                if stream.pcm_pos >= OPUS_FRAME_SIZE {
                    match stream.decode_frame() {
                        Ok(true) => {
                            stream.level = rms(&stream.pcm);
                            stream.activity.observe_level(stream.level, now_us);
                        }
                        Ok(false) => stream.level = 0.0,
                        Err(_) => {
                            stream.level = 0.0;
                            decode_errors += 1;
                        }
                    }
                    stream.pcm_pos = 0;
                }

                let chunk = (frame_count - written).min(OPUS_FRAME_SIZE - stream.pcm_pos);

                // Compression: steer the gain towards the level that brings
                // this source to its target.
                if stream.compress && stream.level > SILENCE_RMS {
                    let target = stream.compress_target.powi(3);
                    let desired = (target / stream.level)
                        .clamp(COMPRESSION_GAIN_RANGE.0, COMPRESSION_GAIN_RANGE.1);
                    stream.compress_gain +=
                        COMPRESSION_SMOOTHING * (desired - stream.compress_gain);
                }

                // The volume is a slider position on the curve in decibels;
                // the compression gain is linear.
                let gain = volume_position_to_gain(stream.volume)
                    * if stream.compress {
                        stream.compress_gain
                    } else {
                        1.0
                    };
                let source = &stream.pcm[stream.pcm_pos * channels..][..chunk * channels];
                let target = &mut output[written * channels..][..chunk * channels];
                for (mixed, &sample) in target.iter_mut().zip(source) {
                    *mixed += sample * gain;
                }
                stream.pcm_pos += chunk;
                written += chunk;
            }
        }
        self.decode_errors = self.decode_errors.wrapping_add(decode_errors);

        // Make-up gain for voice, the master volume, then clip.
        let makeup = if self.config.apply_makeup {
            db_to_gain(VOICE_OUTPUT_GAIN_DB)
        } else {
            1.0
        };
        let master = makeup * volume_position_to_gain(self.master_volume);
        for sample in output.iter_mut() {
            *sample = (*sample * master).clamp(-1.0, 1.0);
        }
    }

    /// Removes a source, for example when its member left the channel
    /// (`remove_user`). Its counts stay in the totals.
    pub fn remove(&mut self, track: TrackId) {
        if let Some(position) = self.streams.iter().position(|s| s.track == track) {
            let stream = self.streams.remove(position);
            self.retired_stats.add(&stream.jitter.stats());
            self.retired_drops.add(&stream.jitter.drops());
        }
    }

    /// Throws away the sound every source has left: what its jitter
    /// buffer holds and the rest of the frame it was playing. For a mix
    /// that was not played for a while and is played again: what it has
    /// is from before the pause, and played now it would be old sound in
    /// front of the new, with a playhead ([`VoiceMixer::playheads`]) that
    /// names a moment long past. The sources stay, with their volumes
    /// and counts.
    pub fn flush(&mut self) {
        for stream in &mut self.streams {
            stream.jitter.flush();
            stream.pcm.fill(0.0);
            // Empty: the next read asks the jitter buffer.
            stream.pcm_pos = OPUS_FRAME_SIZE;
            stream.frame_stamp = None;
            stream.level = 0.0;
        }
    }

    /// Removes every source (`clear`).
    pub fn clear(&mut self) {
        for stream in self.streams.drain(..) {
            self.retired_stats.add(&stream.jitter.stats());
            self.retired_drops.add(&stream.jitter.drops());
        }
    }

    /// Sets the volume of a source as a slider position from 0 to 2
    /// (`set_user_volume`). Nothing happens for a track without a source:
    /// apply saved volumes when [`MixerPush::Buffered`] says `created`.
    pub fn set_track_volume(&mut self, track: TrackId, position: f32) {
        if let (Some(stream), Some(position)) = (
            self.find_mut(track),
            clamp_position(position, VOLUME_MAX_POSITION),
        ) {
            stream.volume = position;
        }
    }

    /// The volume of a source; 1 for a track without one
    /// (`get_user_volume`).
    #[must_use]
    pub fn track_volume(&self, track: TrackId) -> f32 {
        self.find(track).map_or(1.0, |stream| stream.volume)
    }

    /// Sets the volume of the whole mix as a slider position from 0 to 2
    /// (`set_master_volume`). It multiplies with the volume of each source.
    pub fn set_master_volume(&mut self, position: f32) {
        if let Some(position) = clamp_position(position, VOLUME_MAX_POSITION) {
            self.master_volume = position;
        }
    }

    /// The volume of the whole mix (`get_master_volume`).
    #[must_use]
    pub const fn master_volume(&self) -> f32 {
        self.master_volume
    }

    /// Turns compression of a source on or off (`set_user_compression`):
    /// when on, the gain of the source follows its level so that it plays
    /// at `target`, a slider position between 0 and 1.
    pub fn set_track_compression(&mut self, track: TrackId, enabled: bool, target: f32) {
        let Some(stream) = self.find_mut(track) else {
            return;
        };
        stream.compress = enabled;
        if let Some(target) = clamp_position(target, 1.0) {
            stream.compress_target = target;
        }
        if !enabled {
            stream.compress_gain = 1.0;
        }
    }

    /// Whether a source is compressed (`get_user_compression`).
    #[must_use]
    pub fn track_compression(&self, track: TrackId) -> bool {
        self.find(track).is_some_and(|stream| stream.compress)
    }

    /// The compression target of a source; 0.8 for a track without one
    /// (`get_user_compression_target`).
    #[cfg(test)]
    #[must_use]
    pub fn track_compression_target(&self, track: TrackId) -> f32 {
        self.find(track)
            .map_or(DEFAULT_COMPRESSION_TARGET, |stream| stream.compress_target)
    }

    /// Every source with the root mean square of its last decoded frame,
    /// before any volume (`get_user_levels`).
    pub fn levels(&self) -> impl Iterator<Item = (TrackId, f32)> + '_ {
        self.streams
            .iter()
            .map(|stream| (stream.track, stream.level))
    }

    /// Every source with what its jitter buffer did so far: how its
    /// frames were produced, which packets it did not play, how many
    /// packets wait in it right now and how loud its last frame was. For
    /// a diagnostics view; it reads plain fields and allocates nothing.
    pub fn sources(&self) -> impl Iterator<Item = SourceStats> + '_ {
        self.streams.iter().map(|stream| SourceStats {
            track: stream.track,
            decode: stream.jitter.stats(),
            drops: stream.jitter.drops(),
            queued: stream.jitter.len(),
            level: stream.level,
        })
    }

    /// The sources that were audible within the last 500 ms before
    /// `now_us` (`get_active_users`). It expires by time, also while
    /// nothing is being played.
    pub fn active_tracks(&self, now_us: i64) -> impl Iterator<Item = TrackId> + '_ {
        self.streams
            .iter()
            .filter(move |stream| stream.activity.active(now_us))
            .map(|stream| stream.track)
    }

    /// Tells `changed` about every source that became audible or stopped
    /// being audible since the last call: the track and whether it is
    /// audible now. For a speaking indicator that is told of changes
    /// instead of asking.
    pub fn activity_changes<F>(&mut self, now_us: i64, mut changed: F)
    where
        F: FnMut(TrackId, bool),
    {
        for stream in &mut self.streams {
            let active = stream.activity.active(now_us);
            if active != stream.reported_active {
                stream.reported_active = active;
                changed(stream.track, active);
            }
        }
    }

    /// Whether `track` was audible within the last 500 ms before `now_us`.
    #[must_use]
    pub fn is_active(&self, track: TrackId, now_us: i64) -> bool {
        self.find(track)
            .is_some_and(|stream| stream.activity.active(now_us))
    }

    /// How frames were produced, over all sources this mixer ever had
    /// (`decode_stats`).
    #[must_use]
    pub fn decode_stats(&self) -> DecodeStats {
        let mut total = self.retired_stats;
        for stream in &self.streams {
            total.add(&stream.jitter.stats());
        }
        total
    }

    /// Packets that were not played, over all sources this mixer ever had.
    #[must_use]
    pub fn drop_stats(&self) -> DropStats {
        let mut total = self.retired_drops;
        for stream in &self.streams {
            total.add(&stream.jitter.drops());
        }
        total
    }

    /// The most packets any source has queued right now: how far behind
    /// its sender the slowest source plays, in 20 ms frames.
    #[must_use]
    pub fn longest_queue(&self) -> usize {
        self.streams
            .iter()
            .map(|stream| stream.jitter.len())
            .max()
            .unwrap_or(0)
    }

    /// Frames libopus refused to decode; they played as silence.
    #[must_use]
    pub const fn decode_errors(&self) -> u64 {
        self.decode_errors
    }

    /// Packets refused because the mixer was full.
    #[must_use]
    pub const fn refused_sources(&self) -> u64 {
        self.refused_sources
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{Encoder, EncoderConfig};
    use crate::constants::{MAX_OPUS_PACKET, SAMPLE_RATE};

    fn encode_tone(frames: usize, config: EncoderConfig) -> Vec<Vec<u8>> {
        let mut encoder = Encoder::new(config).expect("encoder");
        let channels = config.channels.count();
        let mut packets = Vec::new();
        let mut packet = [0u8; MAX_OPUS_PACKET];
        for frame in 0..frames {
            let mut pcm = vec![0.0; config.channels.frame_len()];
            for i in 0..OPUS_FRAME_SIZE {
                let n = (frame * OPUS_FRAME_SIZE + i) as f32;
                let left =
                    0.2 * (n * 2.0 * std::f32::consts::PI * 220.0 / SAMPLE_RATE as f32).sin();
                pcm[i * channels] = left;
                if channels == 2 {
                    // The right channel is silent.
                    pcm[i * channels + 1] = 0.0;
                }
            }
            let len = encoder.encode(&pcm, &mut packet).expect("encode");
            packets.push(packet[..len].to_vec());
        }
        packets
    }

    #[test]
    fn a_stereo_mixer_keeps_the_channels_apart() {
        let packets = encode_tone(30, EncoderConfig::AUX_STEREO);
        let mut mixer = VoiceMixer::new(MixerConfig::AUX_STEREO);
        let mut output = vec![0.0; OPUS_FRAME_SIZE * 2];
        let (mut left, mut right) = (0.0_f64, 0.0_f64);
        for (seq, packet) in packets.iter().enumerate() {
            assert!(
                mixer
                    .push_packet(TrackId(1), seq as u16, packet)
                    .is_queued()
            );
            mixer.mix_output(&mut output, 0);
            for frame in output.chunks_exact(2) {
                left += f64::from(frame[0]) * f64::from(frame[0]);
                right += f64::from(frame[1]) * f64::from(frame[1]);
            }
        }
        assert!(left > 1.0, "left energy {left}");
        assert!(right < left * 0.01, "right energy {right} against {left}");
    }

    #[test]
    fn the_first_packet_of_a_track_creates_its_source() {
        let packets = encode_tone(2, EncoderConfig::VOICE);
        let mut mixer = VoiceMixer::new(MixerConfig::VOICE);
        assert!(mixer.push_packet(TrackId(9), 0, &packets[0]).created());
        assert!(!mixer.push_packet(TrackId(9), 1, &packets[1]).created());
        assert!(mixer.push_packet(TrackId(10), 0, &packets[0]).created());
        assert_eq!(mixer.source_count(), 2);
        assert_eq!(
            mixer.push_packet(TrackId(9), 1, &packets[1]),
            MixerPush::Buffered {
                created: false,
                outcome: PushOutcome::Duplicate
            }
        );
    }

    #[test]
    fn the_number_of_sources_is_bounded() {
        let mut mixer = VoiceMixer::new(MixerConfig::VOICE);
        for track in 0..MAX_MIXER_STREAMS as u32 {
            assert!(mixer.push_packet(TrackId(track), 0, &[]).created());
        }
        assert_eq!(
            mixer.push_packet(TrackId(1_000), 0, &[]),
            MixerPush::TooManySources
        );
        assert_eq!(mixer.refused_sources(), 1);
        // A known source still gets its packets.
        assert!(mixer.push_packet(TrackId(3), 1, &[]).is_queued());
        mixer.remove(TrackId(3));
        assert!(mixer.push_packet(TrackId(1_000), 0, &[]).created());
    }

    #[test]
    fn garbage_plays_as_silence_and_is_counted() {
        let mut mixer = VoiceMixer::new(MixerConfig::VOICE);
        // A packet that announces a list of frames and then says the list
        // is empty: libopus refuses it.
        for seq in 0..6 {
            mixer.push_packet(TrackId(1), seq, &[0x03, 0x00]);
        }
        let mut output = [1.0_f32; OPUS_FRAME_SIZE];
        for _ in 0..6 {
            mixer.mix_output(&mut output, 0);
            assert!(output.iter().all(|sample| sample.is_finite()));
        }
        assert!(mixer.decode_errors() > 0);
        assert!(mixer.active_tracks(0).next().is_none());
    }

    #[test]
    fn settings_of_an_unknown_track_have_the_c_plus_plus_defaults() {
        let mut mixer = VoiceMixer::new(MixerConfig::VOICE);
        mixer.set_track_volume(TrackId(5), 0.3);
        mixer.set_track_compression(TrackId(5), true, 0.5);
        assert_eq!(mixer.track_volume(TrackId(5)), 1.0);
        assert!(!mixer.track_compression(TrackId(5)));
        assert_eq!(mixer.track_compression_target(TrackId(5)), 0.8);
        assert_eq!(mixer.master_volume(), 1.0);
    }

    #[test]
    fn settings_are_clamped_and_bad_values_refused() {
        let mut mixer = VoiceMixer::new(MixerConfig::VOICE);
        mixer.push_packet(TrackId(1), 0, &[]);
        mixer.set_track_volume(TrackId(1), 5.0);
        assert_eq!(mixer.track_volume(TrackId(1)), 2.0);
        mixer.set_track_volume(TrackId(1), f32::NAN);
        assert_eq!(mixer.track_volume(TrackId(1)), 2.0);
        mixer.set_master_volume(-1.0);
        assert_eq!(mixer.master_volume(), 0.0);
        mixer.set_master_volume(f32::NAN);
        assert_eq!(mixer.master_volume(), 0.0);
        mixer.set_track_compression(TrackId(1), true, 3.0);
        assert!(mixer.track_compression(TrackId(1)));
        assert_eq!(mixer.track_compression_target(TrackId(1)), 1.0);
    }

    #[test]
    fn compression_brings_a_quiet_source_up() {
        let packets = encode_tone(150, EncoderConfig::VOICE);
        let run = |compress: bool| {
            let mut mixer = VoiceMixer::new(MixerConfig::AUX);
            let mut output = [0.0_f32; OPUS_FRAME_SIZE];
            let mut energy = 0.0_f64;
            for (seq, packet) in packets.iter().enumerate() {
                if mixer.push_packet(TrackId(1), seq as u16, packet).created() {
                    mixer.set_track_compression(TrackId(1), compress, 0.8);
                }
                mixer.mix_output(&mut output, 0);
                if seq >= 100 {
                    energy += output
                        .iter()
                        .map(|&s| f64::from(s) * f64::from(s))
                        .sum::<f64>();
                }
            }
            energy
        };
        let plain = run(false);
        let compressed = run(true);
        // The tone plays at a root mean square of about 0.14; the target of
        // 0.8 cubed is 0.51.
        assert!(
            compressed > plain * 4.0,
            "compressed {compressed}, plain {plain}"
        );
    }

    #[test]
    fn totals_outlive_their_sources() {
        let packets = encode_tone(8, EncoderConfig::VOICE);
        let mut mixer = VoiceMixer::new(MixerConfig::VOICE);
        let mut output = [0.0_f32; OPUS_FRAME_SIZE];
        for (seq, packet) in packets.iter().enumerate() {
            mixer.push_packet(TrackId(1), seq as u16, packet);
        }
        for _ in 0..8 {
            mixer.mix_output(&mut output, 0);
        }
        let before = mixer.decode_stats();
        assert_eq!(before.normal, 8);
        mixer.remove(TrackId(1));
        assert_eq!(mixer.decode_stats(), before);
        mixer.clear();
        assert_eq!(mixer.decode_stats(), before);
        assert_eq!(mixer.source_count(), 0);
    }

    /// The playhead of the one source of `mixer`.
    fn playhead(mixer: &VoiceMixer) -> Option<u32> {
        let mut playheads = mixer.playheads();
        let (_, playhead) = playheads.next().expect("a source");
        assert!(playheads.next().is_none());
        playhead
    }

    #[test]
    fn a_source_says_which_moment_it_plays() {
        const FRAME: u32 = OPUS_FRAME_SIZE as u32;
        let packets = encode_tone(6, EncoderConfig::STREAM);
        let mut mixer = VoiceMixer::new(MixerConfig::STREAM);
        assert!(mixer.playheads().next().is_none());
        // Packets 0 to 3 and 5 of a stream that stamps them from 48,000
        // on; the fifth never comes.
        let stamp = |seq: u32| 48_000 + seq * FRAME;
        for seq in [0u32, 1, 2, 3, 5] {
            assert!(
                mixer
                    .push_packet_stamped(
                        TrackId(1),
                        seq as u16,
                        Some(stamp(seq)),
                        &packets[seq as usize]
                    )
                    .is_queued()
            );
        }
        // Nothing mixed yet: nothing is heard.
        assert_eq!(playhead(&mixer), None);
        // Output in pieces that do not line up with frames: after each,
        // the playhead is the stamp of the first frame plus what was
        // mixed, whatever the frames were made of (4 is rebuilt or
        // concealed).
        let mut output = vec![0.0_f32; 700 * 2];
        let mut mixed = 0u32;
        for _ in 0..8 {
            mixer.mix_output(&mut output, 0);
            mixed += 700;
            assert_eq!(playhead(&mixer), Some(stamp(0) + mixed), "after {mixed}");
        }
        assert!(mixed > 5 * FRAME);

        // Turned down to nothing, the source is not heard: no playhead.
        mixer.set_track_volume(TrackId(1), 0.0);
        assert_eq!(playhead(&mixer), None);
        mixer.set_track_volume(TrackId(1), 1.0);
        assert!(playhead(&mixer).is_some());
        mixer.set_master_volume(0.0);
        assert_eq!(playhead(&mixer), None);
        mixer.set_master_volume(1.0);

        // It runs dry: concealed frames go on counting, silence does not.
        let mut frame = vec![0.0_f32; OPUS_FRAME_SIZE * 2];
        let before = playhead(&mixer).expect("it plays");
        mixer.mix_output(&mut frame, 0);
        assert_eq!(playhead(&mixer), Some(before + FRAME));
        for _ in 0..crate::jitter::PLC_MAX_FRAMES + 2 {
            mixer.mix_output(&mut frame, 0);
        }
        assert_eq!(playhead(&mixer), None);
    }

    #[test]
    fn a_flushed_mix_plays_nothing_from_before() {
        const FRAME: u32 = OPUS_FRAME_SIZE as u32;
        let packets = encode_tone(12, EncoderConfig::STREAM);
        let mut mixer = VoiceMixer::new(MixerConfig::STREAM);
        for seq in 0u32..6 {
            mixer.push_packet_stamped(
                TrackId(1),
                seq as u16,
                Some(seq * FRAME),
                &packets[seq as usize],
            );
        }
        mixer.set_track_volume(TrackId(1), 0.5);
        // A frame and a half is played: half a frame of sound is left in
        // the source, and four packets in its jitter buffer.
        let mut output = vec![0.0_f32; OPUS_FRAME_SIZE * 3];
        mixer.mix_output(&mut output, 0);
        assert!(output.iter().any(|sample| sample.abs() > 0.01));
        assert_eq!(playhead(&mixer), Some(FRAME + FRAME / 2));
        let before = mixer.decode_stats();

        // The mix was not played for a while and is played again.
        mixer.flush();
        assert_eq!(mixer.source_count(), 1, "the source stays");
        assert_eq!(mixer.track_volume(TrackId(1)), 0.5, "with its volume");
        assert_eq!(playhead(&mixer), None);
        assert_eq!(mixer.drop_stats().evicted, 4);
        for _ in 0..4 {
            mixer.mix_output(&mut output, 0);
            assert!(
                output.iter().all(|&sample| sample == 0.0),
                "nothing from before is played"
            );
            assert_eq!(playhead(&mixer), None);
        }
        assert_eq!(mixer.decode_stats(), before, "and nothing is concealed");

        // The sound of now, stamped ten seconds later: it primes like a
        // new source and plays from its own first sample.
        let later = 480_000;
        for seq in 6u32..12 {
            mixer.push_packet_stamped(
                TrackId(1),
                200 + seq as u16,
                Some(later + (seq - 6) * FRAME),
                &packets[seq as usize],
            );
        }
        let mut frame = vec![0.0_f32; OPUS_FRAME_SIZE * 2];
        mixer.mix_output(&mut frame, 0);
        assert_eq!(playhead(&mixer), Some(later + FRAME));
    }

    #[test]
    fn a_source_without_stamps_has_no_playhead() {
        let packets = encode_tone(5, EncoderConfig::STREAM);
        let mut mixer = VoiceMixer::new(MixerConfig::STREAM);
        for (seq, packet) in packets.iter().enumerate() {
            mixer.push_packet(TrackId(1), seq as u16, packet);
        }
        let mut output = vec![0.0_f32; OPUS_FRAME_SIZE * 2];
        mixer.mix_output(&mut output, 0);
        assert_eq!(playhead(&mixer), None);
    }
}
