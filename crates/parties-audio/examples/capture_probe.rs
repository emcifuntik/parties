//! Listens to what one process tree plays and says, once a second, how
//! loud each channel is and how much of given tones is in it.
//!
//! A tool for trials on a real machine: point it at a client that watches
//! a stream to see what that client hands to the speakers, without a
//! microphone and without anybody's ears. Nothing it captures is kept: each
//! second is measured and dropped.
//!
//! ```text
//! cargo run -p parties-audio --example capture_probe -- --pid 1234 --seconds 10 --tone 440 --tone 1000
//! ```
//!
//! Windows only (`parties_audio::system_capture`).

use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use parties_audio::system_capture::{self, CHANNELS, CaptureScope, SAMPLE_RATE};

/// The most samples kept between two reports: two seconds of stereo.
const MAX_HELD_SAMPLES: usize = SAMPLE_RATE as usize * CHANNELS * 2;

struct Arguments {
    process_id: u32,
    seconds: u32,
    tones: Vec<f64>,
}

fn arguments() -> Option<Arguments> {
    let mut process_id = None;
    let mut seconds = 5;
    let mut tones = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(name) = args.next() {
        let value = args.next()?;
        match name.as_str() {
            "--pid" => process_id = Some(value.parse().ok()?),
            "--seconds" => seconds = value.parse().ok()?,
            "--tone" => tones.push(value.parse().ok()?),
            _ => return None,
        }
    }
    Some(Arguments {
        process_id: process_id?,
        seconds,
        tones,
    })
}

/// The level of `samples` in dBFS (root mean square), or `None` for none.
fn level_db(samples: &[f32]) -> Option<f64> {
    if samples.is_empty() {
        return None;
    }
    let power = samples
        .iter()
        .map(|sample| f64::from(*sample).powi(2))
        .sum::<f64>()
        / samples.len() as f64;
    Some(10.0 * power.max(1e-12).log10())
}

/// The amplitude of the tone of `frequency` in `samples` (Goertzel), as a
/// peak value: a sine of amplitude 0.25 gives 0.25.
fn tone_amplitude(samples: &[f32], frequency: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let coefficient = 2.0 * (std::f64::consts::TAU * frequency / f64::from(SAMPLE_RATE)).cos();
    let (mut previous, mut before) = (0.0_f64, 0.0_f64);
    for sample in samples {
        let next = f64::from(*sample) + coefficient * previous - before;
        before = previous;
        previous = next;
    }
    let power = previous * previous + before * before - coefficient * previous * before;
    2.0 * power.max(0.0).sqrt() / samples.len() as f64
}

fn main() -> ExitCode {
    let Some(arguments) = arguments() else {
        eprintln!("usage: capture_probe --pid <process id> [--seconds <n>] [--tone <hertz>]...");
        return ExitCode::from(2);
    };
    let held = Arc::new(Mutex::new(Vec::<f32>::new()));
    let sink = Arc::clone(&held);
    let capture = system_capture::start(
        CaptureScope::ProcessTree {
            process_id: arguments.process_id,
        },
        move |block: &[f32]| {
            let mut held = sink.lock().unwrap_or_else(PoisonError::into_inner);
            let room = MAX_HELD_SAMPLES.saturating_sub(held.len());
            held.extend_from_slice(&block[..block.len().min(room)]);
        },
    );
    let capture = match capture {
        Ok(capture) => capture,
        Err(error) => {
            eprintln!("the capture did not start: {error}");
            return ExitCode::FAILURE;
        }
    };
    for second in 1..=arguments.seconds {
        std::thread::sleep(Duration::from_secs(1));
        let samples = std::mem::take(&mut *held.lock().unwrap_or_else(PoisonError::into_inner));
        let mut line = format!("{second:>3}s frames {:>6}", samples.len() / CHANNELS);
        for (channel, name) in ["left", "right"].into_iter().enumerate() {
            let side: Vec<f32> = samples
                .iter()
                .skip(channel)
                .step_by(CHANNELS)
                .copied()
                .collect();
            match level_db(&side) {
                Some(level) => line.push_str(&format!("  {name} {level:>6.1} dBFS")),
                None => line.push_str(&format!("  {name} silent")),
            }
            for tone in &arguments.tones {
                line.push_str(&format!(" {tone:.0}Hz {:.4}", tone_amplitude(&side, *tone)));
            }
        }
        println!("{line}");
    }
    let stats = capture.stats();
    println!(
        "state {:?}, captured {} frames, delivered {}, withheld as silence {}",
        capture.state(),
        stats.frames_captured,
        stats.frames_delivered,
        stats.frames_withheld
    );
    ExitCode::SUCCESS
}
