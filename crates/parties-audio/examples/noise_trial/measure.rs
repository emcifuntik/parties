//! What a suppressor did to a signal whose parts are known.

use parties_audio::constants::FRAME_SIZE;
use parties_audio::level::rms;

/// Blocks at the start that are not measured: the suppressors settle.
const SETTLE_BLOCKS: usize = 150;
/// A block of clean speech louder than this counts as a word.
const WORD_DB: f32 = -45.0;
/// Quieter than this, with its neighbours: a pause.
const PAUSE_DB: f32 = -75.0;
/// How far around a block a pause has to last: 60 ms.
const PAUSE_MARGIN: usize = 6;

/// `NaN` where the signal has nothing to measure.
pub struct Damage {
    /// What is left of the noise in the pauses, against what came in, dB.
    pub noise_in_pauses_db: f64,
    /// The same under the words: how much of the noise, as it was, is in the
    /// output for each part of the speech that is in it.
    pub noise_under_words_db: f64,
    /// Scale-invariant signal-to-distortion ratio of the words, dB.
    pub si_sdr_db: f64,
}

pub fn decibels(value: f32) -> f32 {
    20.0 * value.max(1e-9).log10()
}

fn dot(a: &[f32], b: &[f32]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(&a, &b)| f64::from(a) * f64::from(b))
        .sum()
}

/// By how many samples `output` is late against `input`: where the two are
/// most alike, up to 50 ms.
pub fn delay(input: &[f32], output: &[f32]) -> usize {
    let len = input.len().min(output.len()) - 2_400;
    (0..2_400)
        .max_by(|&a, &b| {
            let alike = |late: usize| dot(&input[..len], &output[late..late + len]);
            alike(a).total_cmp(&alike(b))
        })
        .unwrap_or(0)
}

/// Compares the output, late by `delay`, with the parts it was made of.
pub fn damage(speech: &[f32], noise: &[f32], output: &[f32], delay: usize) -> Damage {
    let blocks = (output.len() - delay) / FRAME_SIZE;
    let block = |signal: &[f32], index: usize, late: usize| -> Vec<f32> {
        signal[index * FRAME_SIZE + late..][..FRAME_SIZE].to_vec()
    };
    let levels: Vec<f32> = (0..blocks)
        .map(|index| decibels(rms(&block(speech, index, 0))))
        .collect();
    let (mut kept, mut came) = (0.0, 0.0);
    let [mut ss, mut nn, mut sn, mut os, mut on, mut oo] = [0.0; 6];
    for index in SETTLE_BLOCKS..blocks {
        let out = block(output, index, delay);
        let noise = block(noise, index, 0);
        let around = &levels[index - PAUSE_MARGIN..(index + PAUSE_MARGIN + 1).min(blocks)];
        if around.iter().all(|&level| level < PAUSE_DB) {
            kept += dot(&out, &out);
            came += dot(&noise, &noise);
        } else if levels[index] > WORD_DB {
            let speech = block(speech, index, 0);
            ss += dot(&speech, &speech);
            nn += dot(&noise, &noise);
            sn += dot(&speech, &noise);
            os += dot(&out, &speech);
            on += dot(&out, &noise);
            oo += dot(&out, &out);
        }
    }
    // The output as a * speech + b * noise + the rest, by least squares.
    let determinant = ss * nn - sn * sn;
    let a = (os * nn - on * sn) / determinant;
    let b = (on * ss - os * sn) / determinant;
    let target = os * os / ss;
    Damage {
        noise_in_pauses_db: 10.0 * (kept / came).log10(),
        noise_under_words_db: 20.0 * (b / a).abs().log10(),
        si_sdr_db: 10.0 * (target / (oo - target)).log10(),
    }
}
