//! The cues: the short sounds the client plays when something happens.
//!
//! The thirteen cues are the files in `sounds/` of the repository, 16-bit
//! mono at 48 kHz, built into the crate (about 1 MiB) and decoded once
//! into a [`SoundBank`]. A [`CuePlayer`] plays up to
//! [`MAX_PLAYING_CUES`] of them at a time into a signal it is given.
//!
//! The player is one more source of the playback chain
//! ([`crate::playback::PlaybackChain`]), so the client needs one output stream
//! only. Cues have their own volume and are heard while deafened.

use std::sync::Arc;

use thiserror::Error;

use crate::constants::{SAMPLE_RATE, VOLUME_MAX_POSITION, clamp_position, volume_position_to_gain};

/// How many cues play at the same time. A cue asked for while all are busy is
/// not played.
pub const MAX_PLAYING_CUES: usize = 8;

/// A cue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cue {
    /// The microphone was muted.
    Mute,
    /// The microphone was unmuted.
    Unmute,
    /// Sound was turned off.
    Deafen,
    /// Sound was turned on again.
    Undeafen,
    /// You joined a voice channel.
    JoinChannel,
    /// You left a voice channel.
    LeaveChannel,
    /// Someone joined your voice channel.
    UserJoined,
    /// Someone left your voice channel.
    UserLeft,
    /// The connection to a server is up.
    ServerConnected,
    /// The connection to a server is lost.
    ServerDisconnected,
    /// Someone in your channel started to share a screen.
    StreamStarted,
    /// Someone started to watch your screen.
    ViewerJoined,
    /// Someone mentioned you.
    Mentioned,
}

impl Cue {
    /// Every cue.
    pub const ALL: [Self; 13] = [
        Self::Mute,
        Self::Unmute,
        Self::Deafen,
        Self::Undeafen,
        Self::JoinChannel,
        Self::LeaveChannel,
        Self::UserJoined,
        Self::UserLeft,
        Self::ServerConnected,
        Self::ServerDisconnected,
        Self::StreamStarted,
        Self::ViewerJoined,
        Self::Mentioned,
    ];

    const fn index(self) -> usize {
        self as usize
    }

    /// The file of the cue, as built into the crate.
    const fn wav(self) -> &'static [u8] {
        match self {
            Self::Mute => include_bytes!("../../../sounds/parties-mute.wav"),
            Self::Unmute => include_bytes!("../../../sounds/parties-unmute.wav"),
            Self::Deafen => include_bytes!("../../../sounds/parties-deafen.wav"),
            Self::Undeafen => include_bytes!("../../../sounds/parties-undeafen.wav"),
            Self::JoinChannel => include_bytes!("../../../sounds/parties-join-self.wav"),
            Self::LeaveChannel => include_bytes!("../../../sounds/parties-leave-self.wav"),
            Self::UserJoined => include_bytes!("../../../sounds/parties-join-other.wav"),
            Self::UserLeft => include_bytes!("../../../sounds/parties-leave-other.wav"),
            Self::ServerConnected => {
                include_bytes!("../../../sounds/parties-server-connected.wav")
            }
            Self::ServerDisconnected => {
                include_bytes!("../../../sounds/parties-server-disconnected.wav")
            }
            Self::StreamStarted => include_bytes!("../../../sounds/parties-stream-started.wav"),
            Self::ViewerJoined => include_bytes!("../../../sounds/parties-viewer-joined.wav"),
            Self::Mentioned => include_bytes!("../../../sounds/parties-mentioned.wav"),
        }
    }
}

/// Why a sound file was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum WavError {
    /// The file does not start with a RIFF header of type WAVE.
    #[error("not a WAVE file")]
    NotWave,
    /// The file ends inside a chunk header.
    #[error("the file ends inside a chunk")]
    Truncated,
    /// There is no format chunk before the samples.
    #[error("no format chunk")]
    NoFormat,
    /// The samples are not 16-bit mono PCM at 48 kHz.
    #[error(
        "unsupported format: tag {format_tag}, {channels} channels, {sample_rate} Hz, {bits} bits"
    )]
    UnsupportedFormat {
        /// The format tag; 1 is PCM.
        format_tag: u16,
        /// The number of channels.
        channels: u16,
        /// The sample rate.
        sample_rate: u32,
        /// Bits per sample.
        bits: u16,
    },
    /// There is no data chunk.
    #[error("no data chunk")]
    NoData,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let pair = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([pair[0], pair[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let quad = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([quad[0], quad[1], quad[2], quad[3]]))
}

/// Decodes a WAVE file of 16-bit mono PCM at 48 kHz into samples between -1
/// and 1. A data chunk that claims more bytes than the file has is cut at the
/// end of the file. The chunks are walked and the format is checked, so a file
/// of another format is an error and not noise.
pub fn decode_wav(bytes: &[u8]) -> Result<Vec<f32>, WavError> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(WavError::NotWave);
    }
    let mut position = 12;
    let mut format_seen = false;
    while position < bytes.len() {
        let id = bytes
            .get(position..position + 4)
            .ok_or(WavError::Truncated)?;
        let size = u32_at(bytes, position + 4).ok_or(WavError::Truncated)? as usize;
        let body = position + 8;
        match id {
            b"fmt " => {
                let format_tag = u16_at(bytes, body).ok_or(WavError::Truncated)?;
                let channels = u16_at(bytes, body + 2).ok_or(WavError::Truncated)?;
                let sample_rate = u32_at(bytes, body + 4).ok_or(WavError::Truncated)?;
                let bits = u16_at(bytes, body + 14).ok_or(WavError::Truncated)?;
                if format_tag != 1 || channels != 1 || sample_rate != SAMPLE_RATE || bits != 16 {
                    return Err(WavError::UnsupportedFormat {
                        format_tag,
                        channels,
                        sample_rate,
                        bits,
                    });
                }
                format_seen = true;
            }
            b"data" => {
                if !format_seen {
                    return Err(WavError::NoFormat);
                }
                let end = body.saturating_add(size).min(bytes.len());
                let samples = bytes[body..end]
                    .chunks_exact(2)
                    .map(|pair| f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0)
                    .collect();
                return Ok(samples);
            }
            _ => {}
        }
        // Chunks are padded to an even length.
        position = body.saturating_add(size).saturating_add(size & 1);
    }
    Err(WavError::NoData)
}

/// The decoded cues: about 2 MiB of samples, made once and shared.
pub struct SoundBank {
    sounds: [Box<[f32]>; Cue::ALL.len()],
}

impl core::fmt::Debug for SoundBank {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SoundBank").finish_non_exhaustive()
    }
}

impl SoundBank {
    /// Decodes the cues built into the crate.
    pub fn embedded() -> Result<Self, WavError> {
        let mut sounds: [Box<[f32]>; Cue::ALL.len()] = Default::default();
        for cue in Cue::ALL {
            sounds[cue.index()] = decode_wav(cue.wav())?.into_boxed_slice();
        }
        Ok(Self { sounds })
    }

    /// The samples of a cue: mono, 48 kHz.
    #[must_use]
    pub fn samples(&self, cue: Cue) -> &[f32] {
        &self.sounds[cue.index()]
    }
}

/// Plays cues into a signal. Asking for a cue and mixing never allocate.
#[derive(Debug)]
pub struct CuePlayer {
    bank: Arc<SoundBank>,
    /// The cue in each voice and how far it has played.
    playing: [Option<(Cue, usize)>; MAX_PLAYING_CUES],
    /// The position of the volume slider, 0 to 2.
    volume: f32,
}

impl CuePlayer {
    /// A player of the cues of `bank`, at unity volume.
    #[must_use]
    pub fn new(bank: Arc<SoundBank>) -> Self {
        Self {
            bank,
            playing: [None; MAX_PLAYING_CUES],
            volume: 1.0,
        }
    }

    /// Starts a cue. Returns `false` when [`MAX_PLAYING_CUES`] cues are
    /// playing already: the cue is dropped.
    pub fn play(&mut self, cue: Cue) -> bool {
        match self.playing.iter_mut().find(|voice| voice.is_none()) {
            Some(voice) => {
                *voice = Some((cue, 0));
                true
            }
            None => false,
        }
    }

    /// Sets the volume of all cues as a slider position from 0 to 2
    /// (`set_volume`). A value that is not a number is ignored.
    pub fn set_volume(&mut self, position: f32) {
        if let Some(position) = clamp_position(position, VOLUME_MAX_POSITION) {
            self.volume = position;
        }
    }

    /// The volume of the cues as a slider position.
    #[must_use]
    pub const fn volume(&self) -> f32 {
        self.volume
    }

    /// Whether no cue is playing.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.playing.iter().all(Option::is_none)
    }

    /// Stops every cue.
    #[cfg(test)]
    pub fn stop_all(&mut self) {
        self.playing = [None; MAX_PLAYING_CUES];
    }

    /// Adds the playing cues to `output`, which holds interleaved frames of
    /// `channels` samples at 48 kHz; every channel gets the cue. Nothing is
    /// clipped here: the playback chain limits the sum.
    pub fn mix_into(&mut self, output: &mut [f32], channels: usize) {
        if channels == 0 {
            return;
        }
        let frames = output.len() / channels;
        let gain = volume_position_to_gain(self.volume);
        for voice in &mut self.playing {
            let Some((cue, position)) = *voice else {
                continue;
            };
            let samples = self.bank.samples(cue);
            let remaining = &samples[position.min(samples.len())..];
            let count = frames.min(remaining.len());
            for (frame, &sample) in output.chunks_exact_mut(channels).zip(&remaining[..count]) {
                let scaled = sample * gain;
                for channel in frame {
                    *channel += scaled;
                }
            }
            let position = position + count;
            *voice = if position >= samples.len() {
                None
            } else {
                Some((cue, position))
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(format_tag: u16, channels: u16, sample_rate: u32, bits: u16, data: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&format_tag.to_le_bytes());
        bytes.extend_from_slice(&channels.to_le_bytes());
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&bits.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(data);
        bytes
    }

    #[test]
    fn every_built_in_cue_decodes() {
        let bank = SoundBank::embedded().expect("the cues of the repository");
        for cue in Cue::ALL {
            let samples = bank.samples(cue);
            // Between half a second and a second and a half.
            assert!(
                (24_000..72_000).contains(&samples.len()),
                "{cue:?} has {} samples",
                samples.len()
            );
            assert!(samples.iter().all(|sample| (-1.0..=1.0).contains(sample)));
            assert!(
                samples.iter().any(|sample| sample.abs() > 0.01),
                "{cue:?} is silent"
            );
        }
    }

    #[test]
    fn a_mention_is_as_loud_as_the_other_sounds_of_what_others_do() {
        let bank = SoundBank::embedded().expect("the cues of the repository");
        // The loudest 50 ms, which is what a short sound is heard as.
        let level = |cue| {
            let energy = |part: &[f32]| part.iter().map(|sample| sample * sample).sum::<f32>();
            let parts = bank.samples(cue).windows(2400).step_by(480);
            (parts.map(energy).fold(0.0, f32::max) / 2400.0).sqrt()
        };
        let peak = |cue| {
            bank.samples(cue)
                .iter()
                .fold(0.0, |most: f32, s| most.max(s.abs()))
        };
        for other in [Cue::UserJoined, Cue::UserLeft, Cue::StreamStarted] {
            assert!(
                (peak(Cue::Mentioned) - peak(other)).abs() < 0.001,
                "{other:?}"
            );
            let ratio = level(Cue::Mentioned) / level(other);
            assert!((0.67..1.5).contains(&ratio), "{other:?}: {ratio}");
        }
    }

    #[test]
    fn a_wave_file_decodes_to_samples() {
        let bytes = wav(1, 1, 48_000, 16, &[0x00, 0x40, 0x00, 0xC0, 0xFF, 0x7F]);
        assert_eq!(decode_wav(&bytes), Ok(vec![0.5, -0.5, 32_767.0 / 32_768.0]));
    }

    #[test]
    fn chunks_before_the_data_are_skipped() {
        let mut bytes = wav(1, 1, 48_000, 16, &[0x00, 0x40]);
        // Put a chunk of odd length, which mentions "data", before the
        // samples.
        let data_at = bytes.len() - 10;
        let tail = bytes.split_off(data_at);
        bytes.extend_from_slice(b"LIST");
        bytes.extend_from_slice(&5u32.to_le_bytes());
        bytes.extend_from_slice(b"data!");
        bytes.push(0);
        bytes.extend_from_slice(&tail);
        assert_eq!(decode_wav(&bytes), Ok(vec![0.5]));
    }

    #[test]
    fn files_that_are_not_what_the_player_needs_are_errors() {
        assert_eq!(decode_wav(b""), Err(WavError::NotWave));
        assert_eq!(decode_wav(b"RIFF\0\0\0\0AVI "), Err(WavError::NotWave));
        assert_eq!(decode_wav(b"RIFF\0\0\0\0WAVE"), Err(WavError::NoData));
        assert_eq!(decode_wav(b"RIFF\0\0\0\0WAVEfm"), Err(WavError::Truncated));
        assert_eq!(
            decode_wav(b"RIFF\0\0\0\0WAVEdata\x02\0\0\0\0\0"),
            Err(WavError::NoFormat)
        );
        assert!(matches!(
            decode_wav(&wav(1, 2, 48_000, 16, &[0; 8])),
            Err(WavError::UnsupportedFormat { channels: 2, .. })
        ));
        assert!(matches!(
            decode_wav(&wav(1, 1, 44_100, 16, &[0; 8])),
            Err(WavError::UnsupportedFormat {
                sample_rate: 44_100,
                ..
            })
        ));
        assert!(matches!(
            decode_wav(&wav(3, 1, 48_000, 32, &[0; 8])),
            Err(WavError::UnsupportedFormat { format_tag: 3, .. })
        ));
    }

    #[test]
    fn a_data_chunk_longer_than_the_file_is_cut() {
        let mut bytes = wav(1, 1, 48_000, 16, &[0x00, 0x40, 0x00, 0x40]);
        let size_at = bytes.len() - 8;
        bytes[size_at..size_at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(decode_wav(&bytes), Ok(vec![0.5, 0.5]));
    }

    #[test]
    fn no_slice_of_a_cue_file_panics() {
        let bytes = Cue::Mute.wav();
        for end in (0..200).chain([bytes.len() - 1]) {
            let _ = decode_wav(&bytes[..end]);
        }
    }

    fn player() -> CuePlayer {
        CuePlayer::new(Arc::new(SoundBank::embedded().expect("cues")))
    }

    #[test]
    fn a_cue_plays_once_to_its_end() {
        let mut player = player();
        let expected: Vec<f32> = player.bank.samples(Cue::UserJoined).to_vec();
        assert!(player.is_idle());
        assert!(player.play(Cue::UserJoined));
        let mut played = Vec::new();
        let mut block = [0.0_f32; 480];
        while !player.is_idle() {
            block.fill(0.0);
            player.mix_into(&mut block, 1);
            played.extend_from_slice(&block);
        }
        assert_eq!(&played[..expected.len()], &expected[..]);
        assert!(played[expected.len()..].iter().all(|&sample| sample == 0.0));
        // Nothing more comes.
        block.fill(0.0);
        player.mix_into(&mut block, 1);
        assert!(block.iter().all(|&sample| sample == 0.0));
    }

    #[test]
    fn a_cue_goes_to_every_channel_and_adds_to_what_is_there() {
        let mut player = player();
        let expected = player.bank.samples(Cue::Mute)[..4].to_vec();
        player.play(Cue::Mute);
        let mut block = [0.25_f32; 8];
        player.mix_into(&mut block, 2);
        for (frame, sample) in block.chunks_exact(2).zip(expected) {
            assert_eq!(frame, [0.25 + sample, 0.25 + sample]);
        }
    }

    #[test]
    fn at_most_eight_cues_play_at_once() {
        let mut player = player();
        for _ in 0..MAX_PLAYING_CUES {
            assert!(player.play(Cue::Deafen));
        }
        assert!(!player.play(Cue::Deafen));
        player.stop_all();
        assert!(player.is_idle());
        assert!(player.play(Cue::Deafen));
    }

    #[test]
    fn the_volume_scales_the_cue() {
        let mut quiet = player();
        quiet.set_volume(0.0);
        quiet.play(Cue::Unmute);
        let mut block = [0.0_f32; 4800];
        quiet.mix_into(&mut block, 1);
        assert!(block.iter().all(|&sample| sample == 0.0));

        let mut loud = player();
        loud.set_volume(9.0);
        assert_eq!(loud.volume(), 2.0);
        loud.set_volume(f32::NAN);
        assert_eq!(loud.volume(), 2.0);
        loud.play(Cue::Unmute);
        let mut boosted = [0.0_f32; 4800];
        loud.mix_into(&mut boosted, 1);
        let source = &loud.bank.samples(Cue::Unmute)[..4800];
        let gain = volume_position_to_gain(2.0);
        for (&got, &sample) in boosted.iter().zip(source) {
            assert!((got - sample * gain).abs() < 1e-6);
        }
    }
}
