//! Automatic gain control for the microphone: a digital gain that brings
//! speech to one level, whoever speaks and however far from the
//! microphone, and a limiter that keeps the result below full scale.
//!
//! The C++ client had nothing of the kind on the microphone; its
//! "normalise" worked on what was received
//! ([`PlaybackChain::set_normalize`](crate::playback::PlaybackChain::set_normalize)).
//! This is the "Gain" stage of `docs/rust-rewrite/08-client-design.md`
//! section 4, and it sits where that section puts it: after echo
//! cancellation and noise suppression, before the gate.
//!
//! ```text
//! block -> is it speech? -> level of the speech -> wanted gain -> gain, ramped -> limiter -> block
//! ```
//!
//! # How it decides
//!
//! - **Only speech moves the gain.** A block counts as speech when the
//!   noise suppressor says so (its probability is at least
//!   [`AGC_SPEECH_PROBABILITY`]). Without the suppressor the stage has a
//!   detector of its own, by level: a block is speech when it stands
//!   [`AGC_SPEECH_ABOVE_FLOOR_DB`] above the quietest quarter second of the
//!   last [`AGC_FLOOR_WINDOW_MS`]. That one is cruder: it takes a noise
//!   that starts suddenly for speech until the noise has lasted that long,
//!   and it does not hear speech that never pauses.
//!   The gate of the chain is not asked: it sits after this stage and
//!   looks at what this stage produced, so a gain that waited for the gate
//!   could never open it for a quiet talker.
//! - **The level is that of the louder blocks of speech**: a mean square
//!   that follows a louder block within about 50 ms and a quieter one over
//!   about half a second.
//! - **The gain** is what brings that level to [`AGC_TARGET_DBFS`], within
//!   [`AGC_MIN_GAIN_DB`] and [`AGC_MAX_GAIN_DB`]. It falls by at most
//!   [`AGC_FALL_DB_PER_S`] and rises by at most [`AGC_RISE_DB_PER_S`], and
//!   it rises only during speech: between words it stands still, so noise
//!   is not pumped up. Until speech has been heard it is 0 dB: silence and
//!   noise pass as they are.
//! - **The limiter** looks at the block in sub-blocks of 1 ms and lowers
//!   the gain where a peak would pass [`LIMITER_CEILING`], starting one
//!   sub-block early; it lets go over [`LIMITER_RELEASE_MS`]. Nothing leaves
//!   above the ceiling.
//!
//! The stage adds no delay and allocates nothing.

use crate::constants::FRAME_SIZE;

/// The level speech is brought to, as the root mean square of its louder
/// blocks, in dB relative to full scale. Peaks of speech stand 12 to 15 dB
/// above that and stay clear of the limiter, and the receiving side adds
/// [`VOICE_OUTPUT_GAIN_DB`](crate::constants::VOICE_OUTPUT_GAIN_DB) on top.
pub const AGC_TARGET_DBFS: f32 = -23.0;

/// The most the gain raises a quiet microphone, in dB.
pub const AGC_MAX_GAIN_DB: f32 = 30.0;

/// The most the gain lowers a loud microphone, in dB (a negative gain).
pub const AGC_MIN_GAIN_DB: f32 = -20.0;

/// How fast the gain rises, in dB per second: the release. A talker 20 dB
/// too quiet is at the target after two seconds of speech. A talker who
/// was loud and becomes quiet is followed more slowly, because the level
/// forgets its louder blocks over half a second at a time: 25 dB quieter
/// takes four seconds of speech.
pub const AGC_RISE_DB_PER_S: f32 = 10.0;

/// How fast the gain falls, in dB per second: the attack. A talker who
/// becomes 20 dB louder is back at the target after a third of a second;
/// until then the limiter holds the peaks.
pub const AGC_FALL_DB_PER_S: f32 = 60.0;

/// The speech probability of the noise suppressor from which a block
/// counts as speech.
pub const AGC_SPEECH_PROBABILITY: f32 = 0.5;

/// Without the noise suppressor: how far above the noise floor a block
/// must stand to count as speech, in dB.
pub const AGC_SPEECH_ABOVE_FLOOR_DB: f32 = 10.0;

/// Without the noise suppressor: how far back the noise floor looks, in
/// milliseconds.
pub const AGC_FLOOR_WINDOW_MS: u32 = 1_500;

/// A block quieter than this is never speech, in dB relative to full
/// scale: the floor of the input meter.
pub const AGC_QUIETEST_SPEECH_DBFS: f32 = -60.0;

/// The highest absolute value a sample leaves with: -1 dB.
pub const LIMITER_CEILING: f32 = 0.891_250_9;

/// How long the limiter takes to let go after a peak, in milliseconds
/// (the time in which its envelope falls to 1/e).
pub const LIMITER_RELEASE_MS: f32 = 60.0;

/// The sub-blocks the limiter divides a block into: 1 ms each.
const SUB_BLOCKS: usize = 10;
const SUB_BLOCK: usize = FRAME_SIZE / SUB_BLOCKS;
const _: () = assert!(SUB_BLOCK * SUB_BLOCKS == FRAME_SIZE);

/// How fast the level follows a louder block and a quieter one, per block
/// of speech.
const LEVEL_UP: f32 = 0.2;
const LEVEL_DOWN: f32 = 0.02;

/// The noise floor of the level detector: the minimum of this many
/// stretches of [`FLOOR_STRETCH_BLOCKS`] blocks.
const FLOOR_STRETCHES: usize = 6;
const FLOOR_STRETCH_BLOCKS: u32 = AGC_FLOOR_WINDOW_MS / 10 / FLOOR_STRETCHES as u32;

/// Blocks per second.
const BLOCKS_PER_S: f32 = 100.0;

/// The decibel value of digital silence, for the arithmetic here.
const SILENCE_DB: f32 = -120.0;

fn mean_square_db(mean_square: f32) -> f32 {
    if mean_square > 1e-12 {
        10.0 * mean_square.log10()
    } else {
        SILENCE_DB
    }
}

/// What the stage did with one block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GainOutcome {
    /// The gain at the end of the block, in dB.
    pub gain_db: f32,
    /// Whether the block counted as speech.
    pub speech: bool,
    /// Whether the limiter lowered any sample of the block.
    pub limited: bool,
}

/// Automatic gain control and its limiter. See the module documentation.
#[derive(Clone, Debug)]
pub struct AutomaticGain {
    /// The mean square of the louder blocks of speech; `None` until speech
    /// was heard.
    level: Option<f32>,
    /// The gain at the end of the last block, in dB and as a factor.
    gain_db: f32,
    gain: f32,
    /// The minima of the last stretches of blocks, in dB, and the stretch
    /// being filled.
    floor: [f32; FLOOR_STRETCHES],
    floor_filled: usize,
    stretch_min: f32,
    stretch_blocks: u32,
    stretch_index: usize,
    /// The envelope of the limiter and its gain at the end of the last
    /// block.
    envelope: f32,
    limiter_gain: f32,
}

impl Default for AutomaticGain {
    fn default() -> Self {
        Self::new()
    }
}

impl AutomaticGain {
    /// A stage that has heard nothing: its gain is 0 dB.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            level: None,
            gain_db: 0.0,
            gain: 1.0,
            floor: [0.0; FLOOR_STRETCHES],
            floor_filled: 0,
            stretch_min: f32::INFINITY,
            stretch_blocks: 0,
            stretch_index: 0,
            envelope: 0.0,
            limiter_gain: 1.0,
        }
    }

    /// The gain right now, in dB.
    #[must_use]
    pub const fn gain_db(&self) -> f32 {
        self.gain_db
    }

    /// The level of speech the stage works from, in dB relative to full
    /// scale; `None` until speech was heard.
    #[cfg(test)]
    #[must_use]
    pub fn speech_level_dbfs(&self) -> Option<f32> {
        self.level.map(mean_square_db)
    }

    /// Forgets everything: the gain is 0 dB again. For a new microphone.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Whether a block of this level is speech by the level detector, and
    /// the bookkeeping of its noise floor.
    fn speech_by_level(&mut self, block_db: f32) -> bool {
        // The floor as it was before this block.
        let known = self.floor_filled == FLOOR_STRETCHES;
        let floor = self.floor[..self.floor_filled]
            .iter()
            .fold(self.stretch_min, |min, &value| min.min(value));

        self.stretch_min = self.stretch_min.min(block_db);
        self.stretch_blocks += 1;
        if self.stretch_blocks >= FLOOR_STRETCH_BLOCKS {
            self.floor[self.stretch_index] = self.stretch_min;
            self.stretch_index = (self.stretch_index + 1) % FLOOR_STRETCHES;
            self.floor_filled = (self.floor_filled + 1).min(FLOOR_STRETCHES);
            self.stretch_min = f32::INFINITY;
            self.stretch_blocks = 0;
        }

        known && block_db >= floor + AGC_SPEECH_ABOVE_FLOOR_DB
    }

    /// Takes one 10 ms block of the microphone, after echo cancellation
    /// and noise suppression, and brings it to level in place.
    /// `speech_probability` is what the noise suppressor said of the
    /// block, or `None` when it is off: the stage then judges by level.
    /// A probability that is not a number counts as no speech.
    pub fn process(
        &mut self,
        block: &mut [f32; FRAME_SIZE],
        speech_probability: Option<f32>,
    ) -> GainOutcome {
        let mean_square =
            block.iter().map(|&sample| sample * sample).sum::<f32>() / FRAME_SIZE as f32;
        let block_db = mean_square_db(mean_square);

        let loud_enough = block_db >= AGC_QUIETEST_SPEECH_DBFS;
        let speech = match speech_probability {
            Some(probability) => probability >= AGC_SPEECH_PROBABILITY && loud_enough,
            None => self.speech_by_level(block_db) && loud_enough,
        };

        if speech {
            let level = self.level.map_or(mean_square, |level| {
                let rate = if mean_square > level {
                    LEVEL_UP
                } else {
                    LEVEL_DOWN
                };
                level + rate * (mean_square - level)
            });
            self.level = Some(level);
        }

        let from = self.gain;
        if let Some(level) = self.level {
            let wanted =
                (AGC_TARGET_DBFS - mean_square_db(level)).clamp(AGC_MIN_GAIN_DB, AGC_MAX_GAIN_DB);
            if wanted < self.gain_db {
                self.gain_db = wanted.max(self.gain_db - AGC_FALL_DB_PER_S / BLOCKS_PER_S);
            } else if speech {
                self.gain_db = wanted.min(self.gain_db + AGC_RISE_DB_PER_S / BLOCKS_PER_S);
            }
            self.gain = 10.0_f32.powf(self.gain_db / 20.0);
        }

        // The gain, ramped across the block so that a change is not heard
        // as a step.
        let to = self.gain;
        if from.to_bits() != 1.0_f32.to_bits() || to.to_bits() != 1.0_f32.to_bits() {
            let step = (to - from) / FRAME_SIZE as f32;
            for (index, sample) in block.iter_mut().enumerate() {
                *sample *= from + step * (index + 1) as f32;
            }
        }

        let limited = self.limit(block);
        GainOutcome {
            gain_db: self.gain_db,
            speech,
            limited,
        }
    }

    /// The limiter. Returns whether it lowered anything.
    fn limit(&mut self, block: &mut [f32; FRAME_SIZE]) -> bool {
        // What the envelope keeps of itself from one sub-block to the next.
        let decay = (-1.0 / LIMITER_RELEASE_MS).exp();
        let mut gains = [1.0_f32; SUB_BLOCKS];
        let mut idle = self.limiter_gain >= 1.0;
        for (gain, samples) in gains.iter_mut().zip(block.chunks_exact(SUB_BLOCK)) {
            let peak = samples
                .iter()
                .fold(0.0_f32, |peak, &sample| peak.max(sample.abs()));
            self.envelope = peak.max(self.envelope * decay);
            if self.envelope > LIMITER_CEILING {
                *gain = LIMITER_CEILING / self.envelope;
                idle = false;
            }
        }
        if idle {
            return false;
        }

        // The gain at the edges of the sub-blocks: at each edge the lower
        // of its two neighbours, so that the gain is already down when a
        // peak arrives and never above what a sub-block allows inside it.
        let mut edge = self.limiter_gain.min(gains[0]);
        for (index, samples) in block.chunks_exact_mut(SUB_BLOCK).enumerate() {
            let next = gains
                .get(index + 1)
                .map_or(gains[index], |&after| after.min(gains[index]));
            let step = (next - edge) / SUB_BLOCK as f32;
            for (offset, sample) in samples.iter_mut().enumerate() {
                // The clamp takes care of the last bit of rounding.
                *sample = (*sample * (edge + step * (offset + 1) as f32))
                    .clamp(-LIMITER_CEILING, LIMITER_CEILING);
            }
            edge = next;
        }
        self.limiter_gain = edge;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::rms;

    /// A voice as far as this stage is concerned: three harmonics under an
    /// envelope that the caller sets, at a root mean square of `level`.
    struct Voice {
        phase: f32,
        level: f32,
    }

    impl Voice {
        const fn new(level: f32) -> Self {
            Self { phase: 0.0, level }
        }

        fn block(&mut self) -> [f32; FRAME_SIZE] {
            let mut block = [0.0; FRAME_SIZE];
            for sample in &mut block {
                // 200 Hz: two whole periods in a block, so every block has
                // the same level.
                self.phase += 2.0 * std::f32::consts::PI * 200.0 / 48_000.0;
                // 1, 1/2 and 1/4: a root mean square of 0.81 before the
                // level.
                let wave = self.phase.sin()
                    + 0.5 * (2.0 * self.phase).sin()
                    + 0.25 * (3.0 * self.phase).sin();
                *sample = wave * self.level / 0.810_1;
            }
            block
        }
    }

    fn noise_block(state: &mut u32, level: f32) -> [f32; FRAME_SIZE] {
        let mut block = [0.0; FRAME_SIZE];
        for sample in &mut block {
            *state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let white = (*state >> 8) as f32 / 8_388_608.0 - 1.0;
            // White noise between -1 and 1 has a root mean square of 0.577.
            *sample = white * level / 0.577_35;
        }
        block
    }

    fn db(rms: f32) -> f32 {
        20.0 * rms.max(1e-9).log10()
    }

    /// Runs `blocks` of a voice at `level_dbfs` through the stage, as
    /// speech, and returns the level of each block that came out.
    fn speak(agc: &mut AutomaticGain, level_dbfs: f32, blocks: usize) -> Vec<f32> {
        let mut voice = Voice::new(10.0_f32.powf(level_dbfs / 20.0));
        (0..blocks)
            .map(|_| {
                let mut block = voice.block();
                agc.process(&mut block, Some(0.9));
                assert!(block.iter().all(|sample| sample.abs() <= LIMITER_CEILING));
                db(rms(&block))
            })
            .collect()
    }

    #[test]
    fn a_quiet_talker_is_brought_to_the_target_within_the_release_time() {
        let mut agc = AutomaticGain::new();
        // 22 dB below the target: 2.2 s at the release rate.
        let levels = speak(&mut agc, -45.0, 400);
        let needed = ((AGC_TARGET_DBFS + 45.0) / AGC_RISE_DB_PER_S * BLOCKS_PER_S) as usize;
        assert_eq!(needed, 220);
        // It rises steadily and does not pass the target on the way.
        for pair in levels[..needed].windows(2) {
            assert!(pair[1] >= pair[0] - 0.05, "{} then {}", pair[0], pair[1]);
        }
        for &level in &levels {
            assert!(
                level <= AGC_TARGET_DBFS + 0.5,
                "{level} dB passes the target"
            );
        }
        // Within a quarter second after the release time it is there.
        for &level in &levels[needed + 25..] {
            assert!((level - AGC_TARGET_DBFS).abs() < 0.5, "{level} dB");
        }
        assert!((agc.gain_db() - 22.0).abs() < 0.5, "{} dB", agc.gain_db());
    }

    #[test]
    fn a_loud_talker_is_brought_down_without_clipping() {
        let mut agc = AutomaticGain::new();
        // A root mean square of -6 dB: the peaks of this voice reach full
        // scale. `speak` checks every sample against the ceiling.
        let levels = speak(&mut agc, -6.0, 200);
        // 17 dB at the attack rate: 0.29 s.
        let needed = ((-6.0 - AGC_TARGET_DBFS) / AGC_FALL_DB_PER_S * BLOCKS_PER_S) as usize;
        for &level in &levels[needed + 10..] {
            assert!((level - AGC_TARGET_DBFS).abs() < 0.5, "{level} dB");
        }
        assert!((agc.gain_db() + 17.0).abs() < 0.5, "{} dB", agc.gain_db());
    }

    #[test]
    fn silence_and_noise_are_not_amplified() {
        // With the suppressor's verdict: never speech.
        let mut agc = AutomaticGain::new();
        let mut state = 5;
        for _ in 0..500 {
            let mut block = noise_block(&mut state, 0.003);
            let before = block;
            let outcome = agc.process(&mut block, Some(0.02));
            assert!(!outcome.speech);
            assert_eq!(block, before);
        }
        for _ in 0..100 {
            let mut block = [0.0; FRAME_SIZE];
            agc.process(&mut block, Some(0.9));
            assert_eq!(block, [0.0; FRAME_SIZE]);
        }
        assert_eq!(agc.gain_db(), 0.0);

        // Judged by level: steady noise is its own floor.
        let mut agc = AutomaticGain::new();
        for _ in 0..1_000 {
            let mut block = noise_block(&mut state, 0.01);
            let before = block;
            let outcome = agc.process(&mut block, None);
            assert!(!outcome.speech);
            assert_eq!(block, before);
        }
        assert_eq!(agc.gain_db(), 0.0);
    }

    #[test]
    fn the_gain_stands_still_between_words() {
        let mut agc = AutomaticGain::new();
        // Half a second of a quiet voice: the gain is on its way up.
        speak(&mut agc, -45.0, 50);
        let reached = agc.gain_db();
        assert!((reached - 5.0).abs() < 0.2, "{reached} dB");
        // Two seconds of noise at -50 dB between the words.
        let mut state = 9;
        let mut out = 0.0;
        let mut input = 0.0;
        for _ in 0..200 {
            let mut block = noise_block(&mut state, 0.003);
            input += rms(&block);
            agc.process(&mut block, Some(0.0));
            out += rms(&block);
        }
        assert_eq!(agc.gain_db(), reached, "the pause moved the gain");
        // The noise got the gain the voice had, and no more.
        let raised = db(out / input);
        assert!((raised - reached).abs() < 0.1, "{raised} dB");
    }

    #[test]
    fn a_step_in_level_does_not_overshoot() {
        let mut agc = AutomaticGain::new();
        // Settled on a quiet voice.
        speak(&mut agc, -40.0, 300);
        assert!((agc.gain_db() - 17.0).abs() < 0.5);

        // The talker moves to the microphone: 25 dB louder.
        let up = speak(&mut agc, -15.0, 150);
        // The first blocks are too loud by the step; the limiter holds
        // their peaks (checked in `speak`), and the level comes down
        // without ever going under the target by more than 1 dB.
        let settle = (25.0 / AGC_FALL_DB_PER_S * BLOCKS_PER_S) as usize + 10;
        for &level in &up {
            assert!(level >= AGC_TARGET_DBFS - 1.0, "undershoot to {level} dB");
        }
        for &level in &up[settle..] {
            assert!((level - AGC_TARGET_DBFS).abs() < 0.5, "{level} dB");
        }
        for pair in up[..settle].windows(2) {
            assert!(pair[1] <= pair[0] + 0.05, "{} then {}", pair[0], pair[1]);
        }

        // And back: 25 dB quieter. The level comes up without ever
        // passing the target, and more slowly than the release rate
        // alone would have it: the stage first has to believe that the
        // talker stays that quiet.
        let down = speak(&mut agc, -40.0, 600);
        for &level in &down {
            assert!(level <= AGC_TARGET_DBFS + 0.5, "overshoot to {level} dB");
        }
        for pair in down.windows(2) {
            assert!(pair[1] >= pair[0] - 0.05, "{} then {}", pair[0], pair[1]);
        }
        // Half the way in dB after two seconds, all of it after four.
        assert!(down[200] > AGC_TARGET_DBFS - 12.5, "{} dB", down[200]);
        for &level in &down[400..] {
            assert!((level - AGC_TARGET_DBFS).abs() < 0.5, "{level} dB");
        }
    }

    #[test]
    fn nothing_leaves_above_the_ceiling() {
        let mut agc = AutomaticGain::new();
        // The gain is driven to its maximum by a very quiet voice.
        speak(&mut agc, -70.0 + 12.0, 600);
        assert!(
            agc.gain_db() > AGC_MAX_GAIN_DB - 0.5,
            "{} dB",
            agc.gain_db()
        );

        // Then everything that could go wrong at +30 dB: full-scale
        // noise, a click in a silent block, a click at the very first
        // sample, full-scale square waves.
        let mut state = 77;
        let mut limited = 0;
        for index in 0..300 {
            let mut block = match index % 4 {
                0 => noise_block(&mut state, 0.577),
                1 => {
                    let mut block = [0.0; FRAME_SIZE];
                    block[(index * 37) % FRAME_SIZE] = 1.0;
                    block
                }
                2 => {
                    let mut block = [0.0; FRAME_SIZE];
                    block[0] = -1.0;
                    block
                }
                _ => {
                    let mut block = [0.0; FRAME_SIZE];
                    for (i, sample) in block.iter_mut().enumerate() {
                        *sample = if (i / 24) % 2 == 0 { 1.0 } else { -1.0 };
                    }
                    block
                }
            };
            // Not speech: the gain stays where it is, and only the limiter
            // stands between it and full scale.
            let outcome = agc.process(&mut block, Some(0.0));
            limited += usize::from(outcome.limited);
            for &sample in &block {
                assert!(sample.abs() <= LIMITER_CEILING, "{sample} in block {index}");
                assert!(sample.is_finite());
            }
        }
        assert!(limited > 250, "the limiter worked on {limited} blocks");
    }

    #[test]
    fn the_limiter_lets_go_after_a_peak() {
        let mut agc = AutomaticGain::new();
        speak(&mut agc, -53.0, 400);
        let gain = 10.0_f32.powf(agc.gain_db() / 20.0);
        // One loud click, then a quiet steady signal that needs no
        // limiting.
        let mut click = [0.0; FRAME_SIZE];
        click[100] = 1.0;
        assert!(agc.process(&mut click, Some(0.0)).limited);
        let mut last = 0.0;
        for index in 0..40 {
            let mut block = [0.001_f32; FRAME_SIZE];
            agc.process(&mut block, Some(0.0));
            last = block[FRAME_SIZE - 1];
            // It only ever lets go.
            assert!(block[0] <= block[FRAME_SIZE - 1] + 1e-9, "block {index}");
        }
        // 400 ms later, more than six release times, the gain is back.
        assert!((last - 0.001 * gain).abs() < 0.001 * gain * 0.01, "{last}");
    }

    #[test]
    fn the_level_detector_follows_words_and_ignores_the_noise_between_them() {
        let mut agc = AutomaticGain::new();
        let mut voice = Voice::new(10.0_f32.powf(-43.0 / 20.0));
        let mut state = 3;
        let mut speech_blocks = 0;
        let mut noise_as_speech = 0;
        // Ten seconds: words of 300 ms, pauses of 200 ms, noise at -60 dB
        // throughout.
        for index in 0..1_000 {
            let word = index % 50 < 30;
            let mut block = noise_block(&mut state, 0.001);
            if word {
                for (sample, voiced) in block.iter_mut().zip(voice.block()) {
                    *sample += voiced;
                }
            }
            let outcome = agc.process(&mut block, None);
            if index >= 200 {
                speech_blocks += usize::from(outcome.speech && word);
                noise_as_speech += usize::from(outcome.speech && !word);
            }
        }
        assert_eq!(noise_as_speech, 0);
        assert_eq!(speech_blocks, 800 * 30 / 50);
        // 20 dB of gain were wanted; the words made up six of the ten
        // seconds, enough for all of it.
        assert!((agc.gain_db() - 20.0).abs() < 1.0, "{} dB", agc.gain_db());
    }

    #[test]
    fn a_probability_that_is_not_a_number_is_no_speech() {
        let mut agc = AutomaticGain::new();
        let mut voice = Voice::new(0.01);
        for _ in 0..100 {
            let mut block = voice.block();
            assert!(!agc.process(&mut block, Some(f32::NAN)).speech);
        }
        assert_eq!(agc.gain_db(), 0.0);
        agc.process(&mut voice.block(), Some(0.9));
        assert!(agc.speech_level_dbfs().is_some());
        agc.reset();
        assert_eq!(agc.speech_level_dbfs(), None);
    }
}
