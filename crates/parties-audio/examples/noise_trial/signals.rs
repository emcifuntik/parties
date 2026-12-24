//! The noises of the trial, computed: nothing here was recorded.
//!
//! A key is heard three times: the finger meets the cap (a click of a few
//! milliseconds with resonances between 1.5 and 7 kHz), the cap meets the
//! plate a few milliseconds later (a thump between 120 and 400 Hz with more
//! clicks), and 60 to 130 ms after that the key comes back, weaker. Every
//! key has its own resonances and strength; keys come 90 to 260 ms apart in
//! words, with pauses between them.

use std::f32::consts::TAU;

use parties_audio::constants::{FRAME_SIZE, SAMPLE_RATE};
use parties_audio::level::rms;

/// Two sounds at once.
pub fn add(a: &[f32], b: &[f32]) -> Vec<f32> {
    a.iter().zip(b).map(|(a, b)| a + b).collect()
}

/// A small generator with a fixed seed (xorshift): each run hears the same.
pub struct Random(u32);

impl Random {
    pub const fn new(seed: u32) -> Self {
        Self(seed)
    }

    /// Between 0 and 1.
    pub fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32
    }

    pub fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.unit()
    }

    pub fn noise(&mut self) -> f32 {
        self.unit() * 2.0 - 1.0
    }
}

const fn samples(milliseconds: f32) -> usize {
    (milliseconds * SAMPLE_RATE as f32 / 1_000.0) as usize
}

/// Adds a struck resonator: a sine that dies away, roughened by noise.
fn strike(out: &mut [f32], random: &mut Random, hz: f32, decay_ms: f32, amplitude: f32) {
    let phase = random.between(0.0, TAU);
    let decay = decay_ms * SAMPLE_RATE as f32 / 1_000.0;
    for (index, sample) in out.iter_mut().take((decay * 7.0) as usize).enumerate() {
        let time = index as f32;
        let envelope = amplitude * (-time / decay).exp() * (time / 12.0).min(1.0);
        let tone = (phase + TAU * hz * time / SAMPLE_RATE as f32).sin();
        *sample += envelope * (0.6 * tone + 0.4 * random.noise());
    }
}

fn click(out: &mut [f32], random: &mut Random, strength: f32) {
    for _ in 0..3 {
        let hz = random.between(1_500.0, 7_000.0);
        let decay = random.between(1.5, 6.0);
        let amplitude = strength * random.between(0.3, 1.0);
        strike(out, random, hz, decay, amplitude);
    }
}

/// Typing of the given length whose loudest 10 ms are at `peak_db`.
pub fn typing(random: &mut Random, len: usize, peak_db: f32) -> Vec<f32> {
    let mut out = vec![0.0; len];
    let mut at = samples(120.0);
    let mut left_in_word = 5;
    while at + samples(300.0) < len {
        let strength = random.between(0.35, 1.0);
        click(&mut out[at..], random, 0.5 * strength);
        let bottom = at + samples(random.between(4.0, 14.0));
        click(&mut out[bottom..], random, strength);
        let thump = random.between(120.0, 400.0);
        strike(&mut out[bottom..], random, thump, 9.0, 0.7 * strength);
        let release = bottom + samples(random.between(60.0, 130.0));
        click(&mut out[release..], random, 0.35 * strength);
        at += samples(random.between(90.0, 260.0));
        left_in_word -= 1;
        if left_in_word == 0 {
            left_in_word = 2 + (random.unit() * 8.0) as u32;
            at += samples(random.between(150.0, 900.0));
        }
    }
    let loudest = out
        .chunks_exact(FRAME_SIZE)
        .map(rms)
        .fold(f32::MIN_POSITIVE, f32::max);
    scale(&mut out, 10.0_f32.powf(peak_db / 20.0) / loudest);
    out
}

/// The same in a room: 24 echoes of the walls in the first 60 ms, and a tail
/// that takes 0.4 s to fall by 60 dB, together about as strong as what comes
/// straight from the keyboard. The loudest 10 ms are at `peak_db` again.
pub fn in_a_room(random: &mut Random, dry: &[f32], peak_db: f32) -> Vec<f32> {
    let mut out = dry.to_vec();
    for _ in 0..24 {
        let late_ms = random.between(3.0, 60.0);
        let strength = 0.35 * (-late_ms / 58.0).exp() * random.noise();
        let late = samples(late_ms);
        for (out, dry) in out[late..].iter_mut().zip(dry) {
            *out += strength * dry;
        }
    }
    // The tail: combs with gaps that have no common divisor, each falling
    // as fast, through one another.
    let mut tail = vec![0.0; dry.len()];
    for gap in [1_423_usize, 1_777, 2_017, 2_311, 2_633, 2_909] {
        let keep = 10.0_f32.powf(-3.0 * gap as f32 / (0.4 * SAMPLE_RATE as f32));
        let mut comb = dry.to_vec();
        for at in gap..comb.len() {
            comb[at] += keep * comb[at - gap];
        }
        for (tail, comb) in tail[gap..].iter_mut().zip(&comb) {
            *tail += comb;
        }
    }
    for gap in [241_usize, 557, 113] {
        let mut last = tail.clone();
        for at in gap..tail.len() {
            last[at] = -0.6 * tail[at] + tail[at - gap] + 0.6 * last[at - gap];
        }
        tail = last;
    }
    for (out, tail) in out.iter_mut().zip(&tail) {
        *out += 0.18 * tail;
    }
    let loudest = out
        .chunks_exact(FRAME_SIZE)
        .map(rms)
        .fold(f32::MIN_POSITIVE, f32::max);
    scale(&mut out, 10.0_f32.powf(peak_db / 20.0) / loudest);
    out
}

/// A fan: noise that falls towards the high frequencies, and the tones of
/// its blades. Its root mean square is at `level_db`.
pub fn fan(random: &mut Random, len: usize, level_db: f32) -> Vec<f32> {
    let mut low = 0.0;
    let mut out: Vec<f32> = (0..len)
        .map(|index| {
            low += 0.06 * (random.noise() - low);
            let time = TAU * index as f32 / SAMPLE_RATE as f32;
            let blades = (time * 117.0).sin() + 0.5 * (time * 234.0).sin();
            low + 0.02 * random.noise() + 0.01 * blades
        })
        .collect();
    let level = rms(&out);
    scale(&mut out, 10.0_f32.powf(level_db / 20.0) / level);
    out
}

/// Noise that is equally strong at every frequency.
pub fn hiss(random: &mut Random, len: usize, level_db: f32) -> Vec<f32> {
    let mut out: Vec<f32> = (0..len).map(|_| random.noise()).collect();
    let level = rms(&out);
    scale(&mut out, 10.0_f32.powf(level_db / 20.0) / level);
    out
}

pub fn scale(signal: &mut [f32], factor: f32) {
    for sample in signal {
        *sample *= factor;
    }
}
