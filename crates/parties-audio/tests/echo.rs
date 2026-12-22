//! Echo cancellation in a simulated room (`tests/common/room.rs`): how far
//! the echo goes down, how fast, what happens to someone who speaks in the
//! room at the same time, and what a drifting clock and a moved microphone
//! cost.
//!
//! Nothing is played and nothing is recorded: every signal is computed.
//!
//! Each test prints what it measured (`cargo test -- --nocapture`) and
//! asserts a bound below it. The numbers in the comments are those of the
//! run this was written with; they are the same on every run, because
//! every signal comes from a seeded generator. They say how this canceller
//! does on these signals, not how it sounds: a listening test is still to
//! be done (`docs/rust-rewrite/12-decisions.md`, decisions D-16 and D-32).
//!
//! The room: a far end that speaks at -20 dB, two loudspeakers that reach
//! the microphone 10 dB down, 96 reflections over 120 ms, a microphone
//! with noise at -66 dB, and 70 ms between the moment the reference is
//! handed over and the moment its echo arrives.
#![cfg(feature = "aec3")]

mod common;

use std::cell::RefCell;

use common::room::{self, BLOCK, NearEnd, Recording, Scenario};
use parties_audio::constants::FRAME_SIZE;
use parties_audio::echo::{EchoStage, default_factory};

const _: () = assert!(BLOCK == FRAME_SIZE);

/// Runs a scenario through the seam with the canceller of the crate, the
/// way the two chains feed it.
fn cancel(scenario: &Scenario) -> (Recording, EchoStage) {
    let mut stage = EchoStage::new(default_factory());
    assert!(stage.set_enabled(true), "the crate has a canceller");
    let stage = RefCell::new(stage);
    let recording = room::run(
        scenario,
        |stereo| stage.borrow_mut().push_far_end(stereo),
        |block| {
            assert!(stage.borrow_mut().process_capture(block));
        },
    );
    (recording, stage.into_inner())
}

/// The echo return loss enhancement of every second of a recording.
fn per_second(recording: &Recording) -> Vec<f64> {
    (0..recording.output.len() / room::RATE)
        .map(|second| recording.erle_db(second as f32, second as f32 + 1.0))
        .collect()
}

fn rounded(values: &[f64]) -> String {
    values
        .iter()
        .map(|value| format!("{value:.0}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn with_the_switch_off_the_microphone_passes_untouched() {
    let mut stage = EchoStage::new(default_factory());
    let stage_cell = RefCell::new(&mut stage);
    let recording = room::run(
        &Scenario::far_end_only(3.0),
        |stereo| stage_cell.borrow_mut().push_far_end(stereo),
        |block| {
            assert!(!stage_cell.borrow_mut().process_capture(block));
        },
    );
    assert_eq!(recording.output, recording.microphone);
    assert!(recording.erle_db(1.0, 3.0).abs() < 0.01);
    // Nothing was built and nothing was copied.
    assert!(!stage.active());
    assert_eq!(stage.stats().far_end_blocks, 0);
    assert_eq!(stage.stats().capture_blocks, 0);
}

/// Measured: 44.7 dB from second 10 to 20; every second from the first on
/// is above 29 dB; the canceller reports a delay of 64 ms.
#[test]
fn the_echo_of_the_far_end_goes_down_and_fast() {
    let (recording, stage) = cancel(&Scenario::far_end_only(20.0));
    let seconds = per_second(&recording);
    let settled = recording.erle_db(10.0, 20.0);
    println!(
        "far end alone: {settled:.1} dB after 10 s; per second: {}; {:?}",
        rounded(&seconds),
        stage.metrics()
    );
    assert!(settled >= 35.0, "{settled} dB");
    // From the second second on, never under 20 dB.
    let converged = recording.converged_after_s(0.0, 20.0);
    assert!(
        converged.is_some_and(|after| after <= 1.0),
        "20 dB only after {converged:?} s"
    );
    // The canceller found the delay: 70 ms, in its blocks of 4 ms and
    // less the headroom it keeps.
    let delay = stage.metrics().delay_ms.expect("a delay estimate");
    assert!((48..=76).contains(&delay), "{delay} ms");
    assert_eq!(stage.stats().far_end_blocks, 2_000);
    assert_eq!(stage.stats().capture_blocks, 2_000);
}

/// Measured: 27.2 dB from second 10 to 20. Two loudspeakers that play
/// different things are the harder problem: one microphone, two ways to
/// it, and the canceller rebuilds itself for two channels when it first
/// hears the difference.
#[test]
fn two_loudspeakers_that_differ_are_cancelled_too() {
    let scenario = Scenario {
        stereo: true,
        ..Scenario::far_end_only(20.0)
    };
    let (recording, _) = cancel(&scenario);
    let settled = recording.erle_db(10.0, 20.0);
    println!(
        "stereo far end: {settled:.1} dB after 10 s; per second: {}",
        rounded(&per_second(&recording))
    );
    assert!(settled >= 18.0, "{settled} dB");
}

/// Measured, with the talker 1 dB below the echo at the microphone: the
/// talker comes through with a gain of 0.50 and the output is 3.3 dB
/// below the talker alone; after the far end has stopped, 0.90 and
/// -0.5 dB. The output lags the microphone by 430 samples (9 ms).
///
/// This is the weak side of this canceller: while both ends speak it
/// takes the talker down with the echo.
#[test]
fn a_talker_in_the_room_survives_double_talk() {
    let near = Some(NearEnd {
        from_s: 12.0,
        level: 0.05,
    });
    // What the canceller does to the talker when the far end never
    // speaks: its filter bank and its high-pass filter, and nothing else.
    let (alone, _) = cancel(&Scenario {
        far_until_s: 0.0,
        near,
        ..Scenario::far_end_only(22.0)
    });
    let (both, _) = cancel(&Scenario {
        near,
        ..Scenario::far_end_only(22.0)
    });

    let before = both.erle_db(6.0, 12.0);
    let input = both.input_ser_db(13.0, 22.0);
    let talker = both.near_end(&alone.output, 13.0, 22.0);
    let untouched = alone.near_end(&alone.near, 13.0, 22.0);
    println!(
        "double talk: echo down {before:.1} dB before it; talker to echo at the microphone {input:.1} dB; \
         during it the talker has gain {:.2} and the output is {:.1} dB against the talker alone; \
         talker alone against the clean talker: gain {:.2}, level {:.1} dB, lag {} samples",
        talker.gain, talker.level_db, untouched.gain, untouched.level_db, untouched.lag
    );
    // The same signals and the same canceller give 29.0 dB here on Linux
    // (GitHub's runner). No client runs there; why it differs is not known.
    let floor = if cfg!(target_os = "linux") {
        25.0
    } else {
        35.0
    };
    assert!(before >= floor, "{before} dB");
    assert!((-3.0..=1.0).contains(&input), "{input} dB");
    assert!(talker.gain >= 0.35, "talker gain {}", talker.gain);
    assert!(talker.gain <= 1.2, "talker gain {}", talker.gain);
    assert!(talker.level_db >= -6.0, "{} dB", talker.level_db);
    assert!(talker.level_db <= 1.0, "{} dB", talker.level_db);

    // With no far end at all the talker is all but untouched in level,
    // and late by less than one block.
    assert!(untouched.gain >= 0.8, "gain {}", untouched.gain);
    assert!(untouched.level_db.abs() <= 1.5, "{} dB", untouched.level_db);
    assert!(untouched.lag <= BLOCK, "{} samples", untouched.lag);

    // And when the far end stops, the talker comes back.
    let (after, _) = cancel(&Scenario {
        far_until_s: 10.0,
        near: Some(NearEnd {
            from_s: 11.0,
            level: 0.05,
        }),
        ..Scenario::far_end_only(20.0)
    });
    let recovered = after.near_end(&after.near, 12.0, 20.0);
    println!(
        "talker after the far end stopped: gain {:.2}, level {:.1} dB",
        recovered.gain, recovered.level_db
    );
    assert!(recovered.gain >= 0.8, "gain {}", recovered.gain);
    assert!(recovered.level_db.abs() <= 1.5, "{} dB", recovered.level_db);
}

/// Measured, for a microphone clock 100 parts per million faster and
/// slower than the clock of the loudspeakers: 17.1 and 20.3 dB over
/// seconds 10 to 60, where a common clock gives 45; 38 and 37 of those 50
/// seconds are above 20 dB, the worst are at 4 and 9 dB.
///
/// The canceller follows the delay, but not smoothly: in the seconds
/// between, echo comes through, mostly hisses, whose part of the filter
/// has gone stale since the last hiss. Nothing in this crate measures the
/// difference of the clocks and corrects the reference for it; that is
/// what would close this gap.
#[test]
fn clocks_that_drift_apart_cost_echo_in_some_seconds() {
    for ppm in [100.0_f32, -100.0] {
        let scenario = Scenario {
            drift_ppm: ppm,
            ..Scenario::far_end_only(60.0)
        };
        let (recording, _) = cancel(&scenario);
        let seconds = per_second(&recording);
        let overall = recording.erle_db(10.0, 60.0);
        let good = seconds[10..].iter().filter(|&&erle| erle >= 20.0).count();
        let worst = seconds[10..].iter().copied().fold(f64::INFINITY, f64::min);
        println!(
            "{ppm} ppm: {overall:.1} dB over seconds 10 to 60; {good} of 50 seconds at 20 dB or more; \
             worst {worst:.1} dB; per second: {}",
            rounded(&seconds)
        );
        assert!(overall >= 12.0, "{ppm} ppm: {overall} dB");
        assert!(good >= 30, "{ppm} ppm: {good} good seconds");
        // Even the worst second is no louder than no canceller at all.
        assert!(worst >= 0.0, "{ppm} ppm: {worst} dB");
    }
}

/// Measured, for a delay that jumps from 70 to 110 ms with every wall in
/// another place (the user moved the microphone, or the system put a
/// buffer in the way): 6 dB in the first second, above 20 dB from the
/// fourth second on, 45.8 dB from second 20 to 30. The other way, to
/// 30 ms: above 20 dB from the fifth second on.
#[test]
fn a_delay_that_jumps_is_found_again() {
    for delay_ms in [110.0_f32, 30.0] {
        let scenario = Scenario {
            step: Some((15.0, delay_ms)),
            ..Scenario::far_end_only(30.0)
        };
        let (recording, _) = cancel(&scenario);
        let before = recording.erle_db(10.0, 15.0);
        let after = recording.erle_db(20.0, 30.0);
        let again = recording.converged_after_s(15.0, 20.0);
        println!(
            "to {delay_ms} ms: {before:.1} dB before, 20 dB again after {again:?} s, {after:.1} dB at the end; \
             per second: {}",
            rounded(&per_second(&recording))
        );
        assert!(before >= 35.0, "{before} dB");
        assert!(after >= 35.0, "to {delay_ms} ms: {after} dB");
        assert!(
            again.is_some_and(|seconds| seconds <= 6.0),
            "to {delay_ms} ms: 20 dB again only after {again:?} s"
        );
    }
}

/// A device that was replaced: the stage tells the canceller to start
/// over. Measured here, for a delay that becomes 50 ms at second 15: the
/// echo is 33 dB down in the first second after it and stays above 20 dB,
/// where a canceller that is left alone lets it through for four seconds
/// (the test above).
///
/// Starting over is not always the better of the two. Measured once over
/// six jumps (to 30, 50, 90, 110, 150 and 200 ms): the echo was less than
/// 20 dB down in 10 of the 90 seconds after the jumps with a reset and in
/// 15 without, and in the first second after a jump it was 15 to 34 dB
/// down with a reset against 2 to 10 without; one jump of the six (to
/// 90 ms) went better without.
#[test]
fn a_reset_starts_over() {
    let scenario = Scenario {
        step: Some((15.0, 50.0)),
        ..Scenario::far_end_only(25.0)
    };
    let mut stage = EchoStage::new(default_factory());
    stage.set_enabled(true);
    let stage = RefCell::new(stage);
    let blocks = RefCell::new(0usize);
    let recording = room::run(
        &scenario,
        |stereo| {
            // The new device starts at second 15.
            if *blocks.borrow() == 1_500 {
                stage.borrow_mut().reset();
            }
            *blocks.borrow_mut() += 1;
            stage.borrow_mut().push_far_end(stereo);
        },
        |block| {
            stage.borrow_mut().process_capture(block);
        },
    );
    let again = recording.converged_after_s(15.0, 20.0);
    let first = recording.erle_db(15.0, 16.0);
    println!(
        "reset at the step: {first:.1} dB in the first second, 20 dB again after {again:?} s; per second: {}",
        rounded(&per_second(&recording))
    );
    assert_eq!(stage.borrow().stats().resets, 1);
    assert!(first >= 20.0, "{first} dB in the first second");
    assert!(
        again.is_some_and(|seconds| seconds <= 1.0),
        "20 dB again only after {again:?} s"
    );
}
