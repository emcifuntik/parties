//! The capture of the system's sound, through its public interface.
//!
//! The tests that are not ignored open no audio device: they drive the pure
//! parts as an owner sees them, and ask for captures that are refused
//! before a device is touched.
//!
//! The ignored tests are the real capture: on Windows with process loopback
//! (Windows 10 2004 or later) and a running audio service, on macOS where the
//! user lets the program that runs them record the screen:
//!
//! ```text
//! cargo test -p parties-audio --test system_capture -- --ignored --nocapture --test-threads 1
//! ```
//!
//! - `the_system_scope_runs_for_a_second` and
//!   `the_own_process_tree_runs_for_a_second_in_silence` play nothing and
//!   keep nothing: what the system plays meanwhile is counted and dropped.
//! - `the_exit_of_the_target_ends_the_capture` starts a console process
//!   without a window and waits for it to exit. It plays nothing.
//! - `a_tone_this_process_plays_is_what_its_process_tree_gives` **plays a
//!   quiet tone on the default speakers for about two seconds.** Windows.
//! - `another_program_is_heard_and_this_one_is_not` **plays two quiet tones
//!   there for about two seconds.** macOS.
//! - `an_application_is_heard_until_it_exits` listens to the application
//!   with the process id `PARTIES_SOUND_OF`, which plays a tone of 440 Hz
//!   and then exits. macOS.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use parties_audio::system_capture::format::{Input, SampleEncoding};
use parties_audio::system_capture::pipeline::{Counters, Pipeline};
use parties_audio::system_capture::silence::SILENCE_HOLD_FRAMES;
use parties_audio::system_capture::{
    self, CHANNELS, CaptureEvent, CaptureScope, CaptureState, MAX_BLOCK_FRAMES, SAMPLE_RATE,
    SourceFormat, SystemCaptureError, Unsupported,
};

/// A share of ten seconds as a sender would see it: music, a pause, music,
/// then nothing. Everything the device would deliver goes through the
/// pipeline; the sink and the events are what the sender gets.
#[test]
fn a_sender_gets_sound_and_is_told_when_there_is_none() {
    const PACKET: usize = 480;
    let counters = Arc::new(Counters::new());
    let mut pipeline =
        Pipeline::new(SourceFormat::WANTED, Arc::clone(&counters)).expect("a pipeline");

    let music: Vec<u8> = (0..PACKET * CHANNELS)
        .flat_map(|n| (0.4 * ((n / CHANNELS) as f32 * 0.06).sin() + 0.1).to_le_bytes())
        .collect();
    let nothing = vec![0_u8; PACKET * SourceFormat::WANTED.bytes_per_frame()];

    let mut delivered = 0_usize;
    let mut silences = 0_usize;
    let mut step = |pipeline: &mut Pipeline, bytes: &[u8], packets: usize| {
        for _ in 0..packets {
            pipeline.packet(
                Input::Samples(bytes),
                false,
                &mut |block| {
                    assert!(!block.is_empty());
                    assert_eq!(block.len() % CHANNELS, 0);
                    assert!(block.len() / CHANNELS <= MAX_BLOCK_FRAMES);
                    delivered += block.len() / CHANNELS;
                },
                &mut |event| {
                    assert_eq!(event, CaptureEvent::Silence);
                    silences += 1;
                },
            );
        }
    };

    // Nothing plays yet: two seconds of zeros reach nobody.
    step(&mut pipeline, &nothing, 200);
    assert!(counters.is_silent());
    // Three seconds of music.
    step(&mut pipeline, &music, 300);
    assert!(!counters.is_silent());
    // A pause of half a second: shorter than the hold, delivered whole.
    step(&mut pipeline, &nothing, 50);
    assert!(!counters.is_silent());
    // A second of music, then the player stops for good.
    step(&mut pipeline, &music, 100);
    step(&mut pipeline, &nothing, 350);
    assert!(counters.is_silent());

    let hold = SILENCE_HOLD_FRAMES as usize;
    assert_eq!(delivered, (300 + 50 + 100) * PACKET + hold);
    assert_eq!(silences, 1);
    let stats = counters.snapshot();
    assert_eq!(stats.packets, 1_000);
    assert_eq!(stats.frames_captured, 1_000 * PACKET as u64);
    assert_eq!(stats.frames_delivered, delivered as u64);
    assert_eq!(
        stats.frames_delivered + stats.frames_withheld,
        stats.frames_captured
    );
}

/// A device that refused the wanted format still feeds the sink 48 kHz
/// stereo.
#[test]
fn a_device_at_another_rate_feeds_the_sink_48_khz() {
    let format = SourceFormat {
        sample_rate: 44_100,
        channels: 2,
        encoding: SampleEncoding::Int16,
    };
    assert!(!format.is_wanted());
    let counters = Arc::new(Counters::new());
    let mut pipeline = Pipeline::new(format, Arc::clone(&counters)).expect("a pipeline");
    let packet: Vec<u8> = (0..441 * 2)
        .map(|n| (((n / 2) as f32 * 0.07).sin() * 9_000.0) as i16)
        .flat_map(i16::to_le_bytes)
        .collect();
    let mut frames = 0_usize;
    for _ in 0..200 {
        pipeline.packet(
            Input::Samples(&packet),
            false,
            &mut |block| frames += block.len() / CHANNELS,
            &mut |_| {},
        );
    }
    // Two seconds, but for the delay of the filter.
    let expected = 2 * SAMPLE_RATE as usize;
    assert!(
        (expected - 100..=expected).contains(&frames),
        "{frames} frames"
    );
}

#[test]
fn process_zero_is_refused() {
    let result = system_capture::start(CaptureScope::ProcessTree { process_id: 0 }, |_| {});
    if cfg!(any(windows, target_os = "macos")) {
        assert_eq!(
            result.map(|_| ()),
            Err(SystemCaptureError::NoSuchProcess { process_id: 0 })
        );
    } else {
        assert_eq!(
            result.map(|_| ()),
            Err(SystemCaptureError::Unsupported(Unsupported::Platform))
        );
    }
}

/// No audio device is opened: the process is looked for first.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn a_process_that_does_not_exist_is_refused() {
    // Process ids are small, and multiples of four on Windows; this one is
    // neither.
    let process_id = u32::MAX - 2;
    let result = system_capture::start(CaptureScope::ProcessTree { process_id }, |_| {});
    assert_eq!(
        result.map(|_| ()),
        Err(SystemCaptureError::NoSuchProcess { process_id })
    );
}

#[test]
fn support_is_answered_without_a_device() {
    for scope in [
        CaptureScope::System,
        CaptureScope::ProcessTree {
            process_id: std::process::id(),
        },
    ] {
        let built = cfg!(any(windows, target_os = "macos"));
        match system_capture::support(scope) {
            Ok(()) => assert!(built, "nothing is built for this system"),
            Err(Unsupported::Platform) => assert!(!built, "something is built for it"),
            Err(Unsupported::NotAllowed) if cfg!(target_os = "macos") => {}
            Err(Unsupported::WindowsBuild { build, needed }) => assert!(build < needed),
            Err(other) => panic!("unexpected: {other}"),
        }
    }
}

/// What a sink of the ignored tests counts. Nothing else is kept of the
/// samples.
#[derive(Default)]
struct Counted {
    calls: AtomicU64,
    frames: AtomicU64,
    /// A block that broke the contract of the sink: empty, an odd number
    /// of samples, or larger than the bound.
    malformed: AtomicBool,
}

impl Counted {
    fn sink(self: &Arc<Self>) -> impl FnMut(&[f32]) + Send + 'static {
        let counted = Arc::clone(self);
        move |block: &[f32]| {
            counted.calls.fetch_add(1, Ordering::Relaxed);
            counted
                .frames
                .fetch_add((block.len() / CHANNELS) as u64, Ordering::Relaxed);
            if block.is_empty()
                || !block.len().is_multiple_of(CHANNELS)
                || block.len() / CHANNELS > MAX_BLOCK_FRAMES
            {
                counted.malformed.store(true, Ordering::Relaxed);
            }
        }
    }
}

/// Runs a capture of `scope` for a second and checks what does not depend
/// on what the system plays. Returns the counts.
fn run_for_a_second(scope: CaptureScope) -> (system_capture::CaptureStats, Arc<Counted>) {
    system_capture::support(scope).expect("this system can");

    let counted = Arc::new(Counted::default());
    let ended = Arc::new(AtomicBool::new(false));
    let ended_flag = Arc::clone(&ended);
    let started = std::time::Instant::now();
    let mut capture = system_capture::start_with_events(scope, counted.sink(), move |event| {
        if matches!(event, CaptureEvent::Ended(_)) {
            ended_flag.store(true, Ordering::Relaxed);
        }
    })
    .expect("the capture starts");
    let start_took = started.elapsed();

    assert_eq!(capture.scope(), scope);
    assert_eq!(capture.source_format(), SourceFormat::WANTED);
    assert_eq!(capture.state(), CaptureState::Running);

    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(capture.state(), CaptureState::Running);

    let stopping = std::time::Instant::now();
    capture.stop();
    let stop_took = stopping.elapsed();
    assert_eq!(capture.state(), CaptureState::Stopped);
    let stats = capture.stats();
    // After the stop the sink is not called again.
    let frames_at_stop = counted.frames.load(Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(counted.frames.load(Ordering::Relaxed), frames_at_stop);
    // A second stop, and the drop, do nothing.
    capture.stop();
    drop(capture);

    assert!(!ended.load(Ordering::Relaxed), "it did not end by itself");
    assert!(!counted.malformed.load(Ordering::Relaxed));
    assert_eq!(stats.frames_delivered, frames_at_stop);
    // The device delivered the wanted format, so nothing was resampled:
    // every frame was either delivered or withheld.
    assert_eq!(
        stats.frames_delivered + stats.frames_withheld,
        stats.frames_captured
    );
    assert!(
        stop_took < Duration::from_secs(1),
        "stop took {stop_took:?}"
    );
    println!(
        "{scope:?}: start took {start_took:?}, stop took {stop_took:?}; format {:?}",
        SourceFormat::WANTED
    );
    (stats, counted)
}

#[test]
#[ignore = "listens to the system: run on purpose"]
fn the_system_scope_runs_for_a_second() {
    let (stats, _) = run_for_a_second(CaptureScope::System);
    // What the system played is nobody's business here: only how much the
    // device delivered is printed.
    println!(
        "system scope: {} packets, {} frames from the device in one second",
        stats.packets, stats.frames_captured
    );
}

#[cfg(windows)]
#[test]
#[ignore = "needs Windows with process loopback and a running audio service"]
fn the_own_process_tree_runs_for_a_second_in_silence() {
    let scope = CaptureScope::ProcessTree {
        process_id: std::process::id(),
    };
    let (stats, counted) = run_for_a_second(scope);
    // This process plays nothing, so the scope is silent: what the device
    // delivers for silence is what these counts show.
    println!(
        "own process tree, silent: {} packets, {} frames from the device in one second; \
         {} packets flagged silent; {} frames withheld; {} calls of the sink",
        stats.packets,
        stats.frames_captured,
        stats.packets_flagged_silent,
        stats.frames_withheld,
        counted.calls.load(Ordering::Relaxed),
    );
    assert_eq!(counted.calls.load(Ordering::Relaxed), 0, "nothing to hear");
    assert_eq!(stats.frames_delivered, 0);
    assert_eq!(stats.frames_withheld, stats.frames_captured);
}

#[cfg(windows)]
#[test]
#[ignore = "needs Windows with process loopback; starts a console process without a window"]
fn the_exit_of_the_target_ends_the_capture() {
    use std::os::windows::process::CommandExt;
    use std::sync::mpsc;

    /// `CREATE_NO_WINDOW`: the console process gets no console window.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    // About three seconds of doing nothing.
    let mut child = std::process::Command::new("cmd.exe")
        .args(["/c", "ping -n 4 127.0.0.1"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .expect("the child starts");
    let scope = CaptureScope::ProcessTree {
        process_id: child.id(),
    };

    let (events, received) = mpsc::channel();
    let capture = system_capture::start_with_events(
        scope,
        |_| {},
        move |event| {
            let _ = events.send(event);
        },
    )
    .expect("the capture starts");
    assert_eq!(capture.state(), CaptureState::Running);

    let event = received
        .recv_timeout(Duration::from_secs(20))
        .expect("the capture ends when the child exits");
    assert_eq!(
        event,
        CaptureEvent::Ended(system_capture::EndReason::TargetExited)
    );
    assert_eq!(
        capture.state(),
        CaptureState::Ended(system_capture::EndReason::TargetExited)
    );
    assert!(child.try_wait().expect("the child is waited for").is_some());
    drop(capture);

    // And a process that is gone is refused at the start.
    let _ = child.wait();
    let again = system_capture::start(scope, |_| {});
    // Its id may have been given to another process meanwhile; if not, it
    // does not exist.
    if let Err(error) = again {
        assert_eq!(
            error,
            SystemCaptureError::NoSuchProcess {
                process_id: child.id()
            }
        );
    }
}

/// Plays a tone from this process and captures the tree of this process:
/// what comes out must be that tone, and silence must be told after it.
#[cfg(windows)]
#[test]
#[ignore = "plays a quiet tone on the default speakers for two seconds; needs Windows with process loopback"]
fn a_tone_this_process_plays_is_what_its_process_tree_gives() {
    use std::sync::Mutex;
    use std::sync::mpsc;

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    const TONE_HZ: f64 = 440.0;
    const TONE_LEVEL: f32 = 0.05;

    let scope = CaptureScope::ProcessTree {
        process_id: std::process::id(),
    };
    let captured = Arc::new(Mutex::new(Vec::<f32>::new()));
    let (events, received) = mpsc::channel();
    let capture = {
        let captured = Arc::clone(&captured);
        system_capture::start_with_events(
            scope,
            move |block| {
                captured
                    .lock()
                    .expect("the test holds no lock")
                    .extend_from_slice(block);
            },
            move |event| {
                let _ = events.send(event);
            },
        )
        .expect("the capture starts")
    };
    assert!(capture.is_silent(), "nothing plays yet");

    // The tone, on every channel of the default output, at its own rate.
    let device = cpal::default_host()
        .default_output_device()
        .expect("a default output device");
    let default = device.default_output_config().expect("its configuration");
    assert_eq!(
        default.sample_format(),
        cpal::SampleFormat::F32,
        "WASAPI mixes in float"
    );
    let config = cpal::StreamConfig {
        channels: default.channels(),
        sample_rate: default.sample_rate(),
        buffer_size: cpal::BufferSize::Default,
    };
    let channels = usize::from(config.channels).max(1);
    let step = 2.0 * core::f64::consts::PI * TONE_HZ / f64::from(config.sample_rate);
    let mut phase = 0.0_f64;
    let stream = device
        .build_output_stream(
            config,
            move |output: &mut [f32], _: &cpal::OutputCallbackInfo| {
                for frame in output.chunks_mut(channels) {
                    let sample = phase.sin() as f32 * TONE_LEVEL;
                    phase = (phase + step) % (2.0 * core::f64::consts::PI);
                    frame.fill(sample);
                }
            },
            |_| {},
            None,
        )
        .expect("the output stream is built");
    stream.play().expect("the tone plays");
    std::thread::sleep(Duration::from_secs(2));
    assert!(!capture.is_silent(), "the tone is heard");
    drop(stream);

    // After the tone: a hold of quiet, then the event.
    let event = received
        .recv_timeout(Duration::from_secs(5))
        .expect("silence is told after the tone");
    assert_eq!(event, CaptureEvent::Silence);
    assert!(capture.is_silent());
    let stats = capture.stats();
    drop(capture);

    let samples = captured.lock().expect("the capture is gone");
    let frames = samples.len() / CHANNELS;
    println!(
        "captured {frames} frames; device delivered {} in {} packets, {} flagged silent",
        stats.frames_captured, stats.packets, stats.packets_flagged_silent
    );
    // Two seconds of tone and a second of hold, give or take the start.
    assert!(
        (2 * SAMPLE_RATE as usize..4 * SAMPLE_RATE as usize).contains(&frames),
        "{frames} frames"
    );

    // The middle second of the tone: its frequency by zero crossings, its
    // level by the root mean square, on both sides alike.
    let middle =
        &samples[SAMPLE_RATE as usize / 2 * CHANNELS..(SAMPLE_RATE as usize * 3 / 2) * CHANNELS];
    for side in 0..CHANNELS {
        let mut crossings = 0_u32;
        let mut squares = 0.0_f64;
        let mut last = 0.0_f32;
        for frame in middle.chunks_exact(CHANNELS) {
            let sample = frame[side];
            if last <= 0.0 && sample > 0.0 {
                crossings += 1;
            }
            last = sample;
            squares += f64::from(sample) * f64::from(sample);
        }
        let frequency = f64::from(crossings);
        let rms = (squares / f64::from(SAMPLE_RATE)).sqrt();
        println!("side {side}: {frequency} Hz, rms {rms:.4}");
        assert!((frequency - TONE_HZ).abs() <= 2.0, "{frequency} Hz");
        // The level of the tone as a sine, lowered at most by the volume
        // of this process in the mixer of the system.
        let played = f64::from(TONE_LEVEL) / core::f64::consts::SQRT_2;
        assert!(rms <= played * 1.1, "rms {rms}");
        assert!(rms >= played * 0.01, "rms {rms}");
    }
}

/// How loud the sine of `hertz` is in one side of `samples`.
#[cfg(target_os = "macos")]
fn level_of(hertz: f64, samples: &[f32], side: usize) -> f64 {
    let (mut sine, mut cosine, mut frames) = (0.0_f64, 0.0_f64, 0_u32);
    for frame in samples.chunks_exact(CHANNELS) {
        let angle = core::f64::consts::TAU * hertz * f64::from(frames) / f64::from(SAMPLE_RATE);
        sine += f64::from(frame[side]) * angle.sin();
        cosine += f64::from(frame[side]) * angle.cos();
        frames += 1;
    }
    2.0 * sine.hypot(cosine) / f64::from(frames.max(1))
}

/// Another program plays one tone on the left and another on the right, and
/// this one plays a third: the system without this program gives the first
/// two, each on its side, and not the third.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "plays two quiet tones on the default speakers for two seconds, and listens to the system"]
fn another_program_is_heard_and_this_one_is_not() {
    use std::sync::Mutex;

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    const LEFT_HZ: f64 = 440.0;
    const RIGHT_HZ: f64 = 550.0;
    const OWN_HZ: f64 = 660.0;
    const LEVEL: f64 = 0.03;

    // Two seconds of 16-bit stereo for the player of the system.
    let rate = f64::from(SAMPLE_RATE);
    let sound: Vec<u8> = (0..SAMPLE_RATE * 2)
        .flat_map(|n| [LEFT_HZ, RIGHT_HZ].map(|hertz| (n, hertz)))
        .flat_map(|(n, hertz)| {
            let sample = LEVEL * (core::f64::consts::TAU * hertz * f64::from(n) / rate).sin();
            ((sample * 32_767.0) as i16).to_le_bytes()
        })
        .collect();
    let mut wave = Vec::from(*b"RIFF");
    wave.extend((36 + sound.len() as u32).to_le_bytes());
    wave.extend(*b"WAVEfmt ");
    wave.extend(16_u32.to_le_bytes());
    wave.extend([1_u16, 2].map(u16::to_le_bytes).concat());
    wave.extend(
        [SAMPLE_RATE, SAMPLE_RATE * 4]
            .map(u32::to_le_bytes)
            .concat(),
    );
    wave.extend([4_u16, 16].map(u16::to_le_bytes).concat());
    wave.extend(*b"data");
    wave.extend((sound.len() as u32).to_le_bytes());
    wave.extend(sound);
    let file = std::env::temp_dir().join(format!("parties-tone-{}.wav", std::process::id()));
    std::fs::write(&file, wave).expect("the sound is written");

    let captured = Arc::new(Mutex::new(Vec::<f32>::new()));
    let capture = {
        let captured = Arc::clone(&captured);
        system_capture::start(CaptureScope::System, move |block| {
            captured
                .lock()
                .expect("no lock is held")
                .extend_from_slice(block);
        })
        .expect("the capture starts")
    };
    let device = cpal::default_host()
        .default_output_device()
        .expect("a default output device");
    let config = device
        .default_output_config()
        .expect("its configuration")
        .config();
    let channels = usize::from(config.channels).max(1);
    let step = core::f64::consts::TAU * OWN_HZ / f64::from(config.sample_rate);
    let mut phase = 0.0_f64;
    let own = device
        .build_output_stream(
            config,
            move |output: &mut [f32], _: &cpal::OutputCallbackInfo| {
                for frame in output.chunks_mut(channels) {
                    frame.fill((phase.sin() * LEVEL) as f32);
                    phase = (phase + step) % core::f64::consts::TAU;
                }
            },
            |_| {},
            None,
        )
        .expect("the output stream is built");
    own.play().expect("the own tone plays");
    let played = std::process::Command::new("/usr/bin/afplay")
        .arg(&file)
        .status();
    drop(own);
    let _ = std::fs::remove_file(&file);
    assert!(played.expect("the player starts").success());
    let stats = capture.stats();
    drop(capture);

    let samples = captured.lock().expect("the capture is gone");
    println!(
        "{} frames in {} blocks, {} breaks, {} delivered",
        stats.frames_captured,
        stats.packets,
        stats.discontinuities,
        samples.len() / CHANNELS,
    );
    // Half a second in the middle of what was heard.
    let middle = samples.len() / CHANNELS / 2 * CHANNELS;
    let half = SAMPLE_RATE as usize / 4 * CHANNELS;
    let middle = &samples[middle - half..middle + half];
    for (side, own, other) in [(0, LEFT_HZ, RIGHT_HZ), (1, RIGHT_HZ, LEFT_HZ)] {
        let levels = [own, other, OWN_HZ].map(|hertz| level_of(hertz, middle, side));
        println!("side {side}: {levels:.4?}");
        assert!(
            (LEVEL * 0.5..LEVEL * 1.5).contains(&levels[0]),
            "{levels:?}"
        );
        assert!(levels[1] < LEVEL * 0.2, "{levels:?}");
        assert!(levels[2] < LEVEL * 0.2, "{levels:?}");
    }
}

/// The sound of one application holds what it plays, and ends with it.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "listens to the application named by PARTIES_SOUND_OF"]
fn an_application_is_heard_until_it_exits() {
    use std::sync::{Mutex, mpsc};

    let Some(process_id) = std::env::var("PARTIES_SOUND_OF")
        .ok()
        .and_then(|id| id.parse().ok())
    else {
        println!("no application is named");
        return;
    };
    let captured = Arc::new(Mutex::new(Vec::<f32>::new()));
    let (events, received) = mpsc::channel();
    let capture = {
        let captured = Arc::clone(&captured);
        system_capture::start_with_events(
            CaptureScope::ProcessTree { process_id },
            move |block| {
                captured
                    .lock()
                    .expect("no lock is held")
                    .extend_from_slice(block);
            },
            move |event| {
                let _ = events.send(event);
            },
        )
        .expect("the capture starts")
    };
    let ended = CaptureEvent::Ended(system_capture::EndReason::TargetExited);
    let patience = std::time::Instant::now();
    while received
        .recv_timeout(Duration::from_secs(20))
        .expect("it exits")
        != ended
    {
        assert!(patience.elapsed() < Duration::from_secs(20));
    }
    println!("{:?}", capture.stats());
    drop(capture);
    let samples = captured.lock().expect("the capture is gone");
    let second = SAMPLE_RATE as usize * CHANNELS;
    let level = level_of(440.0, &samples[second / 2..second * 3 / 2], 0);
    let other = level_of(550.0, &samples[second / 2..second * 3 / 2], 0);
    println!("the tone {level:.4}, beside it {other:.4}");
    assert!(level > 0.01 && other < level / 10.0);
}
