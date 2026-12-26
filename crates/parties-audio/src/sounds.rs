//! The cues: the short sounds the client plays when something happens.
//!
//! The sounds of the cues are the thirteen files in `sounds/` of the
//! repository, 16-bit mono at 48 kHz, built into the crate (about 1 MiB)
//! and decoded once into a [`SoundBank`]. A [`CuePlayer`] plays up to
//! [`MAX_PLAYING_CUES`] of them at a time into a signal it is given.
//!
//! The player is one more source of the playback chain
//! ([`crate::playback::PlaybackChain`]), so the client needs one output stream
//! only. Cues have their own volume and are heard while deafened.

use std::sync::Arc;

pub use self::wav::{WavError, decode_wav};
use crate::constants::{VOLUME_MAX_POSITION, clamp_position, volume_position_to_gain};

mod wav;

/// How many cues play at the same time. A cue asked for while all are busy is
/// not played. One about what others do takes one of them at most
/// ([`CuePlayer::play`]).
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
    /// Your own screen share is live. It sounds as [`Self::StreamStarted`]
    /// does, and is a cue of its own because it is not about others.
    ShareLive,
    /// Someone started to watch your screen.
    ViewerJoined,
    /// Someone mentioned you.
    Mentioned,
}

impl Cue {
    /// Every cue.
    pub const ALL: [Self; 14] = [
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
        Self::ShareLive,
        Self::ViewerJoined,
        Self::Mentioned,
    ];

    /// Whether the cue is about what others do. Then it is not for the user
    /// to say how often it is asked for: whoever may write, join a room or
    /// share in it can do so many times in a moment.
    const fn is_of_others(self) -> bool {
        matches!(
            self,
            Self::UserJoined
                | Self::UserLeft
                | Self::StreamStarted
                | Self::ViewerJoined
                | Self::Mentioned
        )
    }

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
            Self::StreamStarted | Self::ShareLive => {
                include_bytes!("../../../sounds/parties-stream-started.wav")
            }
            Self::ViewerJoined => include_bytes!("../../../sounds/parties-viewer-joined.wav"),
            Self::Mentioned => include_bytes!("../../../sounds/parties-mentioned.wav"),
        }
    }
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

    /// Starts a cue. Returns `false` when it is dropped: when
    /// [`MAX_PLAYING_CUES`] cues are playing already, and when it is about
    /// what others do and still sounds. So a burst of messages is no louder
    /// than one of them, and others cannot take every voice from the sounds
    /// of what the user does.
    pub fn play(&mut self, cue: Cue) -> bool {
        let sounds = |voice: &Option<(Cue, usize)>| voice.is_some_and(|(other, _)| other == cue);
        if cue.is_of_others() && self.playing.iter().any(sounds) {
            return false;
        }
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
        let peak = |cue| peak(bank.samples(cue));
        for other in [Cue::UserJoined, Cue::UserLeft, Cue::StreamStarted] {
            assert!(
                (peak(Cue::Mentioned) - peak(other)).abs() < 0.001,
                "{other:?}"
            );
            let ratio = level(Cue::Mentioned) / level(other);
            assert!((0.67..1.5).contains(&ratio), "{other:?}: {ratio}");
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

    /// What is heard of `asked`, each cue at its frame: one second of it.
    fn heard(player: &mut CuePlayer, asked: &[(usize, Cue)]) -> Vec<f32> {
        let mut output = vec![0.0_f32; 48_000];
        let mut from = 0;
        for &(at, cue) in asked {
            player.mix_into(&mut output[from..at], 1);
            player.play(cue);
            from = at;
        }
        player.mix_into(&mut output[from..], 1);
        output
    }

    fn peak(samples: &[f32]) -> f32 {
        samples
            .iter()
            .fold(0.0, |most, sample| most.max(sample.abs()))
    }

    #[test]
    fn a_burst_of_what_others_do_is_no_louder_than_one() {
        for cue in [
            Cue::Mentioned,
            Cue::UserJoined,
            Cue::UserLeft,
            Cue::StreamStarted,
        ] {
            let one = heard(&mut player(), &[(0, cue)]);
            // Twelve messages at once, the most a server takes from one
            // member, 1.5 ms apart.
            let twelve: Vec<_> = (0..12).map(|n| (n * 72, cue)).collect();
            let burst = heard(&mut player(), &twelve);
            assert!(
                burst == one,
                "{cue:?}: {} against {}",
                peak(&burst),
                peak(&one)
            );
        }
    }

    #[test]
    fn a_sound_of_others_plays_again_once_it_has_ended() {
        let mut player = player();
        assert!(player.play(Cue::Mentioned));
        assert!(!player.play(Cue::Mentioned), "it still sounds");
        // Another sound is another matter.
        assert!(player.play(Cue::UserJoined));
        let length = player.bank.samples(Cue::Mentioned).len();
        player.mix_into(&mut vec![0.0_f32; length - 1], 1);
        assert!(!player.play(Cue::Mentioned), "a sample is left");
        player.mix_into(&mut [0.0], 1);
        assert!(player.play(Cue::Mentioned));
    }

    #[test]
    fn whatever_others_do_there_is_room_for_the_users_own_sounds() {
        let mut player = player();
        for _ in 0..MAX_PLAYING_CUES {
            for cue in Cue::ALL.into_iter().filter(|cue| cue.is_of_others()) {
                player.play(cue);
            }
        }
        let taken = player.playing.iter().flatten().count();
        assert_eq!(taken, 5, "a voice for each sound of others");
        for own in [Cue::Mute, Cue::JoinChannel, Cue::ShareLive] {
            assert!(player.play(own), "{own:?}");
        }
        // The user's own go over each other, as they always did.
        player.stop_all();
        assert!(player.play(Cue::Mute) && player.play(Cue::Mute));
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
