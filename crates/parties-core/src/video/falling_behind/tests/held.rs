//! Encoders that hold frames and give each with a later one, by the measure
//! of the pipeline: what the watch makes of steady, slow and still sources.

use parties_video::handover::HandoverMeter;
use parties_video::limits::ENCODER_HELD_FRAMES;

use super::*;

/// What an encoder that takes 4 ms for each frame and gives it with a
/// later one makes of a source, as the pipeline measures it: `held` frames
/// inside, and `frames` a second for each of the seconds given.
fn with_frames_held(held: usize, seconds: &[u32]) -> Shared {
    let mut shared = Shared::starts(ShareKind::Screen);
    let mut meter = HandoverMeter::default();
    let mut captures = Vec::new();
    for &frames in seconds {
        let quarter = i64::from(frames) / 4;
        for _ in 0..4 {
            for index in 0..quarter {
                let at_us = shared.now_us + index * STATS_INTERVAL_US / quarter;
                captures.push(at_us);
                let out = captures.len().checked_sub(held + 1);
                meter.on_encoded(at_us, at_us, at_us + 4_000, out.is_none());
                if let Some(out) = out {
                    meter.add(at_us + 4_000, captures[out]);
                }
            }
            shared.stats.frames_paced += quarter.unsigned_abs();
            shared.stats.frames_submitted += quarter.unsigned_abs();
            shared.now_us += STATS_INTERVAL_US;
            shared.stats.handover = meter.stats(shared.now_us);
            shared.stats.at_us = shared.now_us;
            shared.ask();
        }
    }
    shared
}

#[test]
fn an_old_frame_that_comes_out_when_a_still_window_moves_is_no_stall() {
    for held in 0..=ENCODER_HELD_FRAMES {
        let mut seconds = vec![60; 10];
        seconds.extend([0; 6]);
        seconds.extend([60; 10]);
        let shared = with_frames_held(held, &seconds);
        assert!(shared.turns.is_empty(), "{held}: {:?}", shared.turns);
        assert_eq!(shared.watch.state(), KeepingUp::default(), "{held}");
    }
}

#[test]
fn a_still_window_that_begins_to_move_is_not_behind() {
    for held in 0..=ENCODER_HELD_FRAMES {
        for frames in [12, 16, 20, 24, 32, 60] {
            // Still from the start, and after it had moved.
            for before in [0, frames] {
                let mut seconds = vec![before; 10];
                seconds.extend([0; 10]);
                seconds.extend([frames; 20]);
                let shared = with_frames_held(held, &seconds);
                let what = format!("{held} held, {before} then {frames}");
                assert!(shared.turns.is_empty(), "{what}: {:?}", shared.turns);
                assert_eq!(shared.watch.state(), KeepingUp::default(), "{what}");
            }
        }
    }
}

#[test]
fn a_slow_source_is_not_behind_whatever_the_encoder_holds() {
    for held in 0..=ENCODER_HELD_FRAMES {
        for frames in [12, 16, 20, 24] {
            let shared = with_frames_held(held, &[frames; 30]);
            assert!(
                shared.turns.is_empty(),
                "{held} held of {frames}: {:?}",
                shared.turns
            );
        }
    }
}

#[test]
fn an_encoder_that_keeps_more_than_its_queue_holds_is_told() {
    for frames in [16, 20, 32, 60] {
        let shared = with_frames_held(2 * ENCODER_HELD_FRAMES, &[frames; 20]);
        assert_eq!(shared.turned(), [Turn::Began], "{frames}");
    }
}
