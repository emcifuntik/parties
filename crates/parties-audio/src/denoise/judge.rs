//! Is it speech? Shutting out somebody who speaks is worse than letting a
//! key through that is 25 dB quieter already, so whatever lasts is let in,
//! and only what is as short as a key has to be a voice.
//!
//! - **Something is held.** A key is loudest when it is struck and falls from
//!   then on; a voice, whispering and laughing too, stays near its loudest
//!   for a tenth of a second. So the blocks are counted that are
//!   [near the loudest](NEAR) of the last [`WINDOW`], and [`HELD_BLOCKS`] of
//!   them are enough. Echoes in the room make a key longer, and not flatter.
//!   What the network [takes most away of](KEPT) does not count: it is noise.
//! - **A voice is heard.** Waiting that long for every word would make the
//!   listener hear all of it later. Where the network finds a voice above the
//!   noise and RNNoise hears one in the block as it came, [`AGREED_BLOCKS`]
//!   are enough. RNNoise is hardly ever taken in by a key, but late or deaf
//!   for whispering, for short words and under a fan: alone it would lose
//!   them. It is asked about the block that comes in, 30 ms before the block
//!   that goes out. Its own suppression is not used.
//!
//! Music that is plucked or struck falls like a key and may be taken for one.
//! What was measured is in `docs/spikes/007-deep-filter-net.md`.

use nnnoiseless::DenoiseState;

use crate::constants::FRAME_SIZE;
use crate::level::rms;

/// How many blocks are looked back on.
pub const WINDOW: usize = 12;

/// How many of them have to be held.
pub const HELD_BLOCKS: u32 = 7;

/// A block is near the loudest of the last [`WINDOW`] when its root mean
/// square is at least this part of it: 7 dB below.
const NEAR: f32 = 0.447;

/// The network has to leave at least this part of a block: 20 dB below what
/// came. Of a fan it leaves less, of whispering often no more.
const KEPT: f32 = 0.1;

/// What is quieter than this after suppression is not looked at: -60 dB, the
/// lowest threshold of the gate. The rest of a quiet room is held as well.
const FLOOR: f32 = 0.001;

/// The signal-to-noise ratio of a block, as the network hears it, from which
/// there may be a voice, in dB.
pub const VOICE_SNR_DB: f32 = 0.0;

/// The probability of a voice, as RNNoise hears it, from which there may be
/// one.
pub const VOICE_PROBABILITY: f32 = 0.8;

/// How many blocks in a row both have to hear a voice.
pub const AGREED_BLOCKS: u32 = 4;

/// The scale RNNoise works on: that of 16-bit samples.
const RNNOISE_SCALE: f32 = 32_768.0;

pub(super) struct SpeechJudge {
    rnnoise: Box<DenoiseState<'static>>,
    /// Blocks in a row in which both heard a voice.
    agreed: u32,
    /// The levels of the last blocks after suppression.
    levels: [f32; WINDOW],
    oldest: usize,
    /// Which of the last blocks were held, the newest in the lowest bit.
    held: u32,
}

impl SpeechJudge {
    pub(super) fn new() -> Self {
        Self {
            rnnoise: DenoiseState::new(),
            agreed: 0,
            levels: [0.0; WINDOW],
            oldest: 0,
            held: 0,
        }
    }

    /// The next block starts a new sound.
    pub(super) fn forget_sound(&mut self) {
        self.agreed = 0;
        self.levels = [0.0; WINDOW];
        self.held = 0;
    }

    /// Whether the block that goes out belongs to speech. `came` is it before
    /// suppression and `left` after it, `snr_db` what the network said of
    /// it; `next` is the block that came in just now.
    pub(super) fn is_speech(
        &mut self,
        next: &[f32; FRAME_SIZE],
        came: &[f32; FRAME_SIZE],
        left: &[f32; FRAME_SIZE],
        snr_db: f32,
    ) -> bool {
        // Asked in any case: what it did not hear it cannot remember.
        let probability = self.voice_probability(next);
        let voice = snr_db >= VOICE_SNR_DB && probability >= VOICE_PROBABILITY;
        self.agreed = if voice {
            self.agreed.saturating_add(1)
        } else {
            0
        };

        let level = rms(left);
        self.levels[self.oldest] = level;
        self.oldest = (self.oldest + 1) % WINDOW;
        let loudest = self.levels.iter().copied().fold(0.0, f32::max);
        let held = level >= FLOOR && level >= loudest * NEAR && level >= rms(came) * KEPT;
        self.held = (self.held << 1 | u32::from(held)) & ((1 << WINDOW) - 1);

        self.agreed >= AGREED_BLOCKS || self.held.count_ones() >= HELD_BLOCKS
    }

    /// RNNoise has to be asked about every block. A sample far beyond full
    /// scale would stay in its filters for good.
    fn voice_probability(&mut self, block: &[f32; FRAME_SIZE]) -> f32 {
        let scaled = block.map(|sample| sample.clamp(-1.0, 1.0) * RNNOISE_SCALE);
        let mut unused = [0.0; FRAME_SIZE];
        self.rnnoise.process_frame(&mut unused, &scaled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The verdicts on blocks of these levels after suppression, by the level
    /// alone: RNNoise hears no voice in the silence it is given.
    fn verdicts(levels: impl IntoIterator<Item = f32>, came_louder: f32) -> Vec<bool> {
        let mut judge = SpeechJudge::new();
        levels
            .into_iter()
            .map(|level| {
                let came = [level * came_louder; FRAME_SIZE];
                judge.is_speech(&[0.0; FRAME_SIZE], &came, &[level; FRAME_SIZE], 35.0)
            })
            .collect()
    }

    #[test]
    fn what_stays_near_its_loudest_is_speech_after_seven_blocks() {
        let verdicts = verdicts([0.1, 0.05, 0.1, 0.06, 0.08, 0.05, 0.09, 0.1], 1.0);
        let first = HELD_BLOCKS as usize - 1;
        assert_eq!(verdicts.iter().position(|&speech| speech), Some(first));
        assert!(verdicts[first..].iter().all(|&speech| speech));
    }

    /// Keys every 130 ms, each with a return, in a room in which 0.4 s take
    /// 60 dB: over -54 dB without a pause.
    #[test]
    fn keys_are_not_speech_however_long_their_echo() {
        let struck = [0.3, 0.2, 0.05, 0.04, 0.03, 0.025, 0.1, 0.03, 0.02];
        let key = |_| {
            let tail = (0..4).map(|block| 0.015 * 0.84_f32.powi(block));
            struck.into_iter().chain(tail)
        };
        assert!(!verdicts((0..20).flat_map(key), 1.0).contains(&true));
    }

    #[test]
    fn what_the_network_takes_away_is_not_speech_and_neither_is_what_nobody_hears() {
        assert!(!verdicts([0.01; 50], 11.0).contains(&true));
        assert!(verdicts([0.01; 50], 9.0).contains(&true));
        assert!(!verdicts([FLOOR * 0.9; 50], 1.0).contains(&true));
    }

    #[test]
    fn a_new_sound_has_to_be_held_itself() {
        let mut judge = SpeechJudge::new();
        let block = [0.1; FRAME_SIZE];
        let mut speech = false;
        for _ in 0..HELD_BLOCKS {
            speech = judge.is_speech(&[0.0; FRAME_SIZE], &block, &block, 0.0);
        }
        assert!(speech);
        judge.forget_sound();
        assert!(!judge.is_speech(&[0.0; FRAME_SIZE], &block, &block, 0.0));
    }

    #[test]
    fn a_sample_beyond_all_measure_does_not_deafen_it() {
        let mut judge = SpeechJudge::new();
        judge.voice_probability(&[f32::MAX; FRAME_SIZE]);
        for _ in 0..10 {
            let probability = judge.voice_probability(&[0.0; FRAME_SIZE]);
            assert!(probability.is_finite(), "{probability}");
        }
    }
}
