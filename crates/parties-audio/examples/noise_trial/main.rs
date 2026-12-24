//! What noise suppression leaves of typing and does to speech, what the gate
//! sends of both, and what it costs: nothing, RNNoise (which the client had
//! before) and DeepFilterNet3 on the same input. The numbers are in
//! `docs/spikes/007-deep-filter-net.md`.
//!
//! The input is made here (`signals.rs`) and read from files of speech, 48 kHz
//! mono, 16 bits. Nothing is played or recorded.
//!
//! ```text
//! cargo run --release -p parties-audio --example noise_trial -- \
//!     speech.wav [more.wav] [--also other0.wav other1.wav] [--gate] \
//!     [--threshold -54] [--draw 1] [--dump directory]
//! ```
//!
//! Whispering, shouting and laughing are made from the speech (`voices.rs`).
//! The voices after `--also` are only sent through the gate; those whose names
//! differ in a number at the end are one row. `--gate` leaves out everything
//! else, `--threshold` all thresholds of the gate but one, and `--draw` gives it
//! other noises, rooms and breaths. With `--dump` every output and every verdict
//! is written there as `f32`.

mod gate;
mod measure;
mod signals;
mod voices;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::str::FromStr;
use std::time::{Duration, Instant};

use nnnoiseless::DenoiseState;
use parties_audio::constants::FRAME_SIZE;
use parties_audio::deep_filter::DeepFilter;
use parties_audio::level::rms;
use parties_audio::sounds::decode_wav;

use crate::measure::{Damage, damage, decibels, delay};
use crate::signals::{Random, fan, hiss, typing};

/// Silence before the speech: the noise is alone for two seconds.
const LEAD: usize = 2 * 48_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Nothing,
    RnNoise,
    DeepFilter,
}

impl Kind {
    const ALL: [Self; 3] = [Self::Nothing, Self::RnNoise, Self::DeepFilter];

    const fn name(self) -> &'static str {
        match self {
            Self::Nothing => "nothing",
            Self::RnNoise => "RNNoise",
            Self::DeepFilter => "DeepFilterNet3",
        }
    }
}

/// What a suppressor gave back.
struct Cleaned {
    samples: Vec<f32>,
    /// Its opinion of each block: a probability of speech or a local
    /// signal-to-noise ratio in dB.
    verdicts: Vec<f32>,
    /// The time each block took, in ms.
    milliseconds: Vec<f64>,
}

fn suppress(kind: Kind, input: &[f32]) -> Cleaned {
    run(kind, input, |_| {})
}

/// The time of each block when one comes every 10 ms.
fn in_real_time(kind: Kind, input: &[f32]) -> Vec<f64> {
    let start = Instant::now();
    let wait = |index: usize| {
        let due = Duration::from_millis(10) * index as u32;
        std::thread::sleep(due.saturating_sub(start.elapsed()));
    };
    run(kind, input, wait).milliseconds
}

fn run(kind: Kind, input: &[f32], before_block: impl Fn(usize)) -> Cleaned {
    let mut rnnoise = DenoiseState::new();
    let mut deep_filter = (kind == Kind::DeepFilter).then(|| DeepFilter::new().expect("the model"));
    let mut cleaned = Cleaned {
        samples: Vec::with_capacity(input.len()),
        verdicts: Vec::new(),
        milliseconds: Vec::new(),
    };
    for (index, block) in input.as_chunks::<FRAME_SIZE>().0.iter().enumerate() {
        before_block(index);
        let mut block = *block;
        let start = Instant::now();
        let verdict = match kind {
            Kind::Nothing => 0.0,
            Kind::RnNoise => {
                let scaled = block.map(|sample| sample * 32_768.0);
                let probability = rnnoise.process_frame(&mut block, &scaled);
                block = block.map(|sample| sample / 32_768.0);
                probability
            }
            Kind::DeepFilter => deep_filter
                .as_mut()
                .map_or(0.0, |filter| filter.process(&mut block).expect("a frame")),
        };
        cleaned
            .milliseconds
            .push(start.elapsed().as_secs_f64() * 1_000.0);
        cleaned.verdicts.push(verdict);
        cleaned.samples.extend_from_slice(&block);
    }
    cleaned
}

fn write_floats(path: &Path, values: &[f32]) {
    let bytes: Vec<u8> = values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    std::fs::write(path, bytes).expect("the dump");
}

/// The noises each voice is mixed with.
fn noises(len: usize) -> Vec<(&'static str, Vec<f32>)> {
    let random = &mut Random::new(0x1357_2468);
    vec![
        ("no noise", vec![0.0; len]),
        ("typing at -40 dB", typing(random, len, -40.0)),
        ("typing at -30 dB", typing(random, len, -30.0)),
        ("typing at -20 dB", typing(random, len, -20.0)),
        ("typing at -10 dB", typing(random, len, -10.0)),
        ("fan at -35 dB", fan(random, len, -35.0)),
        ("hiss at -30 dB", hiss(random, len, -30.0)),
    ]
}

fn compare(name: &str, speech: &[f32], delays: [usize; 3], dump: Option<&Path>) {
    for (noise_name, noise) in noises(speech.len()) {
        let mixed: Vec<f32> = speech.iter().zip(&noise).map(|(a, b)| a + b).collect();
        for (kind, delay) in Kind::ALL.into_iter().zip(delays) {
            let cleaned = suppress(kind, &mixed);
            let Damage {
                noise_in_pauses_db,
                noise_under_words_db,
                si_sdr_db,
            } = damage(speech, &noise, &cleaned.samples, delay);
            println!(
                "| {name} | {noise_name} | {} | {noise_in_pauses_db:.1} | {noise_under_words_db:.1} | {si_sdr_db:.1} |",
                kind.name()
            );
            if let Some(directory) = dump {
                let file = format!("{name}_{noise_name}_{}", kind.name()).replace(' ', "_");
                write_floats(&directory.join(format!("{file}.f32")), &cleaned.samples);
                write_floats(
                    &directory.join(format!("{file}.verdict")),
                    &cleaned.verdicts,
                );
            }
        }
        if let Some(directory) = dump {
            let file = format!("{name}_{noise_name}_noise.f32").replace(' ', "_");
            write_floats(&directory.join(file), &noise);
        }
    }
    if let Some(directory) = dump {
        write_floats(&directory.join(format!("{name}_speech.f32")), speech);
    }
}

/// The noises with nobody speaking: how loud the loudest 10 ms are after it.
fn noise_alone(dump: Option<&Path>) {
    println!(
        "\n| Noise alone | Suppressor | Energy left, dB | Loudest 10 ms, dB |\n|---|---|---|---|"
    );
    for (noise_name, noise) in noises(30 * 48_000).into_iter().skip(1) {
        for kind in Kind::ALL {
            let cleaned = suppress(kind, &noise);
            // The first second is not measured.
            let (out, came) = (&cleaned.samples[48_000..], &noise[48_000..]);
            let loudest = out.chunks_exact(FRAME_SIZE).map(rms).fold(0.0, f32::max);
            println!(
                "| {noise_name} | {} | {:.1} | {:.1} |",
                kind.name(),
                decibels(rms(out)) - decibels(rms(came)),
                decibels(loudest)
            );
            if let Some(directory) = dump {
                let file = format!("alone_{noise_name}_{}", kind.name()).replace(' ', "_");
                write_floats(&directory.join(format!("{file}.f32")), &cleaned.samples);
                write_floats(
                    &directory.join(format!("{file}.verdict")),
                    &cleaned.verdicts,
                );
            }
        }
    }
}

fn print_times(kind: Kind, pace: &str, run: u32, mut times: Vec<f64>) {
    times.sort_by(f64::total_cmp);
    let at = |part: f64| times[((times.len() - 1) as f64 * part) as usize];
    println!(
        "| {} | {pace} | {run} | {:.3} | {:.3} | {:.3} |",
        kind.name(),
        at(0.5),
        at(0.99),
        at(1.0)
    );
}

/// The time of a block, several times over: other programs disturb a run.
/// As fast as it goes, and one block every 10 ms as in a call, where the
/// processor rests in between and is slower for it.
fn times(input: &[f32]) {
    println!(
        "\n| Suppressor | Blocks | Run | Median, ms | 99th, ms | Worst, ms |\n|---|---|---|---|---|---|"
    );
    for kind in [Kind::RnNoise, Kind::DeepFilter] {
        for run in 1..=6 {
            print_times(kind, "at once", run, suppress(kind, input).milliseconds);
        }
        for run in 1..=2 {
            let in_a_call = &input[..15 * 48_000];
            print_times(kind, "every 10 ms", run, in_real_time(kind, in_a_call));
        }
    }
    let start = Instant::now();
    drop(DeepFilter::new().expect("the model"));
    println!(
        "\nThe network is read and built in {:.0} ms.",
        start.elapsed().as_secs_f64() * 1_000.0
    );
}

fn read(file: &Path) -> Vec<f32> {
    let samples = decode_wav(&std::fs::read(file).expect("the file")).expect("48 kHz mono");
    let mut speech = vec![0.0; LEAD];
    speech.extend(samples);
    speech.truncate(speech.len() / FRAME_SIZE * FRAME_SIZE);
    speech
}

/// The voices by the names of their files without the number at the end.
fn together(files: &[PathBuf]) -> Vec<(String, Vec<Vec<f32>>)> {
    let mut kinds: Vec<(String, Vec<Vec<f32>>)> = Vec::new();
    for file in files {
        let stem = file.file_stem().unwrap_or_default().to_string_lossy();
        let name = stem.trim_end_matches(|c: char| c.is_ascii_digit());
        match kinds.iter_mut().find(|(kind, _)| kind == name) {
            Some((_, voices)) => voices.push(read(file)),
            None => kinds.push((name.to_owned(), vec![read(file)])),
        }
    }
    kinds
}

/// What is sent of typing and of every kind of voice.
fn through_the_gate(
    voices: &[Vec<f32>],
    also: &[(String, Vec<Vec<f32>>)],
    thresholds: &[f32],
    draw: u32,
) {
    gate::typing_after_quiet(thresholds, draw);
    gate::typing_after_speech(voices, thresholds, draw);
    let of_each = |make: &mut dyn FnMut(&Vec<f32>) -> Vec<f32>| voices.iter().map(make).collect();
    let quieter = |factor: f32| of_each(&mut |v| v.iter().map(|x| x * factor).collect());
    let random = &mut gate::drawn(0x5eed_1e55, draw);
    let mut kinds: Vec<(String, Vec<Vec<f32>>)> = vec![
        ("normal".into(), voices.to_vec()),
        ("15 dB lower".into(), quieter(0.178)),
        (
            "whisper".into(),
            of_each(&mut |v| voices::whisper(v, random)),
        ),
        ("shout, clipped".into(), of_each(&mut |v| voices::shout(v))),
        (
            "laughter".into(),
            of_each(&mut |v| voices::laughter(random, v.len())),
        ),
    ];
    kinds.extend_from_slice(also);
    gate::words_head();
    for &threshold in thresholds {
        for (name, voices) in &kinds {
            gate::words(name, voices, threshold, draw);
        }
    }
}

fn number<T: FromStr>(argument: Option<OsString>) -> Option<T> {
    argument?.to_str()?.parse().ok()
}

fn main() -> ExitCode {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut also = Vec::new();
    let mut to_the_gate = false;
    let mut gate_only = false;
    let mut thresholds = gate::THRESHOLDS_DB.to_vec();
    let mut draw = 0;
    let mut dump = None;
    let mut arguments = std::env::args_os().skip(1);
    while let Some(argument) = arguments.next() {
        if argument == "--dump" {
            dump = arguments.next().map(PathBuf::from);
        } else if argument == "--also" {
            to_the_gate = true;
        } else if argument == "--threshold" {
            thresholds = vec![number(arguments.next()).expect("a threshold in dB")];
        } else if argument == "--draw" {
            draw = number(arguments.next()).expect("the number of the draw");
        } else if argument == "--gate" {
            gate_only = true;
        } else if to_the_gate {
            also.push(PathBuf::from(argument));
        } else {
            files.push(argument.into());
        }
    }
    if files.is_empty() {
        eprintln!("noise_trial speech.wav [more.wav] [--dump directory]");
        return ExitCode::FAILURE;
    }
    let voices: Vec<Vec<f32>> = files.iter().map(|file| read(file)).collect();
    let also = together(&also);
    if gate_only {
        through_the_gate(&voices, &also, &thresholds, draw);
        return ExitCode::SUCCESS;
    }
    let delays = Kind::ALL.map(|kind| delay(&voices[0], &suppress(kind, &voices[0]).samples));
    for (kind, delay) in Kind::ALL.iter().zip(delays) {
        println!("{} is late by {delay} samples", kind.name());
    }
    println!(
        "\n| Voice | Noise | Suppressor | Noise left in the pauses, dB | Under the words, dB | SI-SDR of the words, dB |\n|---|---|---|---|---|---|"
    );
    for (index, speech) in voices.iter().enumerate() {
        compare(&format!("voice {index}"), speech, delays, dump.as_deref());
    }
    noise_alone(dump.as_deref());
    through_the_gate(&voices, &also, &thresholds, draw);
    times(&voices[0]);
    ExitCode::SUCCESS
}
