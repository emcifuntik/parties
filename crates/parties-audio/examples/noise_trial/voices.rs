//! Voices a gate that asks for speech could shut out, computed from recorded
//! or synthetic speech, or from nothing: whispering, shouting, laughing.
//! They stand in for people and are not recordings of any.

use std::f32::consts::{PI, TAU};

use parties_audio::constants::SAMPLE_RATE;
use parties_audio::level::rms;

use crate::signals::Random;

const RATE: f32 = SAMPLE_RATE as f32;

/// A frame of the whisper, 20 ms, and half of it, by which frames overlap.
const FRAME: usize = 960;
const HOP: usize = FRAME / 2;
/// Coefficients of the filter that stands for the mouth.
const ORDER: usize = 40;

/// The same words whispered: the filter of the mouth is taken from every
/// frame (linear prediction), and breath is sent through it instead of the
/// voice. Whispering has little below 500 Hz.
pub fn whisper(speech: &[f32], random: &mut Random) -> Vec<f32> {
    let mut out = vec![0.0_f32; speech.len()];
    let window: Vec<f32> = (0..FRAME)
        .map(|at| 0.5 - 0.5 * (TAU * at as f32 / FRAME as f32).cos())
        .collect();
    for start in (0..speech.len().saturating_sub(FRAME)).step_by(HOP) {
        let frame: Vec<f32> = speech[start..start + FRAME]
            .iter()
            .zip(&window)
            .map(|(sample, window)| sample * window)
            .collect();
        let Some((mouth, strength)) = mouth(&frame) else {
            continue;
        };
        let mut past = [0.0_f32; ORDER];
        // The filter settles for half a frame before it is heard.
        for at in 0..HOP + FRAME {
            let breath = strength * random.noise() * 3.0_f32.sqrt();
            let heard = breath
                - mouth
                    .iter()
                    .zip(&past)
                    .map(|(factor, past)| factor * past)
                    .sum::<f32>();
            past.copy_within(0..ORDER - 1, 1);
            past[0] = heard;
            if let Some(at) = at.checked_sub(HOP) {
                out[start + at] += heard * window[at];
            }
        }
    }
    high_pass(&mut out, 500.0);
    out
}

/// The coefficients of the filter, and how strong the breath through it has to
/// be (Levinson and Durbin). `None` for silence.
fn mouth(frame: &[f32]) -> Option<([f32; ORDER], f32)> {
    let alike = |late: usize| -> f64 {
        frame[late..]
            .iter()
            .zip(frame)
            .map(|(&a, &b)| f64::from(a) * f64::from(b))
            .sum()
    };
    let mut error = alike(0) * 1.0001;
    if error < 1e-9 {
        return None;
    }
    let correlation: Vec<f64> = (0..=ORDER).map(alike).collect();
    let mut factors = [0.0_f64; ORDER];
    for order in 0..ORDER {
        let known: f64 = (0..order)
            .map(|at| factors[at] * correlation[order - at])
            .sum();
        let reflection = -(correlation[order + 1] + known) / error;
        let before = factors;
        for at in 0..order {
            factors[at] = before[at] + reflection * before[order - 1 - at];
        }
        factors[order] = reflection;
        error *= 1.0 - reflection * reflection;
    }
    // The mean of the squared window is 3/8.
    let strength = (error / (FRAME as f64 * 0.375)).max(0.0).sqrt();
    Some((factors.map(|factor| factor as f32), strength as f32))
}

/// Shouted: a third higher, and so loud that the microphone clips at full
/// scale.
pub fn shout(speech: &[f32]) -> Vec<f32> {
    const HIGHER: f32 = 1.3;
    let len = (speech.len() as f32 / HIGHER) as usize;
    (0..len.saturating_sub(1))
        .map(|index| {
            let at = index as f32 * HIGHER;
            let (before, part) = (at as usize, at.fract());
            let sample = speech[before] * (1.0 - part) + speech[before + 1] * part;
            (sample * 8.0).clamp(-1.0, 1.0)
        })
        .collect()
}

/// Laughing, "ha ha ha": four to seven bursts, each breath and then a vowel
/// whose pitch falls, quieter one after the other. The loudest 10 ms are at
/// about -10 dB.
pub fn laughter(random: &mut Random, len: usize) -> Vec<f32> {
    let mut source = vec![0.0_f32; len];
    let mut at = SAMPLE_RATE as usize;
    while at + 3 * (SAMPLE_RATE as usize) < len {
        let bursts = 4 + (random.unit() * 4.0) as u32;
        let mut pitch = random.between(220.0, 340.0);
        let mut strength = 1.0;
        for _ in 0..bursts {
            let breath = (random.between(0.05, 0.09) * RATE) as usize;
            let vowel = (random.between(0.07, 0.12) * RATE) as usize;
            let mut phase = 0.0_f32;
            for index in 0..breath + vowel {
                let sample = if index < breath {
                    let part = index as f32 / breath as f32;
                    0.12 * part * random.noise()
                } else {
                    let part = (index - breath) as f32 / vowel as f32;
                    phase = (phase + pitch * (1.0 - 0.15 * part) / RATE).fract();
                    (part * PI).sin() * (phase * phase * (1.0 - phase) * 6.7 - 0.55)
                };
                source[at + index] = strength * sample;
            }
            at += breath + vowel + (random.between(0.02, 0.06) * RATE) as usize;
            strength *= 0.85;
            pitch *= 0.95;
        }
        at += (random.between(0.7, 1.5) * RATE) as usize;
    }
    let mut out = vec![0.0; len];
    for (hz, strength) in [
        (850.0, 1.0),
        (1_250.0, 0.7),
        (2_700.0, 0.3),
        (3_700.0, 0.15),
    ] {
        resonate(&source, &mut out, hz, strength);
    }
    let loudest = out.chunks(480).map(rms).fold(f32::MIN_POSITIVE, f32::max);
    for sample in &mut out {
        *sample *= 0.3 / loudest;
    }
    out
}

/// Adds what a resonance of the mouth makes of the source.
fn resonate(source: &[f32], out: &mut [f32], hz: f32, strength: f32) {
    let radius = (-PI * 110.0 / RATE).exp();
    let (mut last, mut before) = (0.0_f32, 0.0_f32);
    let bend = 2.0 * radius * (TAU * hz / RATE).cos();
    for (sample, out) in source.iter().zip(out) {
        let next = bend * last - radius * radius * before + sample * (1.0 - radius);
        *out += strength * (next - before);
        before = last;
        last = next;
    }
}

/// Two poles that take away what is below `hz`.
fn high_pass(signal: &mut [f32], hz: f32) {
    let keep = (-TAU * hz / RATE).exp();
    for _ in 0..2 {
        let (mut came, mut left) = (0.0, 0.0);
        for sample in &mut *signal {
            left = keep * (left + *sample - came);
            came = *sample;
            *sample = left;
        }
    }
}
