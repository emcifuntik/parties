//! How long a frame takes in this computer, from its capture to its
//! hand-over to the transport: what a computer that is busy with something
//! else draws out.
//!
//! The encode time alone does not say it. While something else holds the
//! graphics card, a frame may wait for the encode thread, for the scaler
//! and inside the encoder before one comes out, and what comes out may be
//! a frame that went in long before. The time here is taken from the
//! capture time the encoder carried through, so all of that is in it. The
//! network is not: [`FrameTransport`](crate::FrameTransport) takes a frame
//! without waiting for the connection, and a frame the send controller did
//! not admit was never encoded.
//!
//! # What waiting for the source is not
//!
//! An encoder may hold frames by itself
//! ([`VideoEncoder::encode`](parties_encdec::VideoEncoder::encode)) and
//! give one only when the next goes in. What a frame inside waits for then
//! is the source, however idle the computer is: 66 ms a frame from a source
//! of 15 a second, and minutes in front of a window that stands still. So
//! the encode thread says when it took each frame and when the encoder was
//! done with it ([`HandoverMeter::on_encoded`]), and the time in between,
//! in which it had nothing to do, is left out of the time of a frame that
//! was inside the encoder
//!
//! - up to the [`ENCODER_HELD_FRAMES`]th frame that followed it, and
//! - whenever the source stood still, for more than [`STILL_GAP_US`].
//!
//! So is the time from the last call to a hand-over that no call gave: the
//! encode thread takes what the encoder finished without a frame too
//! ([`VideoEncoder::take_finished`](parties_encdec::VideoEncoder::take_finished)).
//! It is no longer than it would be with the next frame, which is what the
//! limits of the watch were set by.
//!
//! A call that gives nothing says that no frame inside was ready then. What
//! those had waited until then, they waited for the encoder, and only the
//! second of the two applies to it: that tells an encoder that is slower
//! than the source from an idle one that got behind once.
//!
//! The encodes of those that followed fill a part of the same wait, and
//! are left out with it where the encoder kept step with the source: it
//! was done before the next frame came. Eight encodes of 15 ms are 120 ms,
//! and no lag in a share of 30 frames a second.
//!
//! Everything else counts: the frame's own encode and the one it comes out
//! with, an encode the next frame had to wait for, and an encoder that
//! keeps a frame while more than those follow, also one that answers each
//! of them at once.
//!
//! Pure: time is an argument.

use std::collections::VecDeque;

use crate::delivery::STILL_GAP_US;
use crate::limits::{ENCODER_HELD_FRAMES, HANDOVER_STALL_US, MAX_ENCODED_KEPT};
use crate::meter::DurationMeter;

/// When the encode thread had to wait at least this long for the next
/// frame, in microseconds, the encoder was done before that one came: 1 ms.
/// It goes on with a frame that is there already in far less.
const KEPT_STEP_US: i64 = 1_000;

/// The time from capture to hand-over, as the statistics of a send
/// pipeline carry it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HandoverStats {
    /// The mean of the last window, in microseconds.
    pub mean_us: i64,
    /// The longest of the last window, in microseconds.
    pub max_us: i64,
    /// Frames handed over since the start.
    pub frames: u64,
    /// The times of all of them together, in microseconds: with
    /// [`frames`](Self::frames), what the mean between two snapshots is
    /// made of ([`mean_since`](Self::mean_since)).
    pub total_us: i64,
    /// How many of them took longer than [`HANDOVER_STALL_US`].
    pub stalls: u64,
}

impl HandoverStats {
    /// The mean over the frames handed over since `before`, an earlier
    /// snapshot of the same share, in microseconds; 0 when there were
    /// none.
    #[must_use]
    pub fn mean_since(&self, before: &Self) -> i64 {
        let frames = self.frames.saturating_sub(before.frames);
        let total = self.total_us.saturating_sub(before.total_us);
        total
            .checked_div(i64::try_from(frames).unwrap_or(i64::MAX))
            .unwrap_or(0)
    }
}

/// A frame the encoder was given and did not give back yet.
#[derive(Clone, Copy, Debug)]
struct Inside {
    capture_us: i64,
    /// Until it was taken.
    since_last: SinceLast,
    /// The encoder gave nothing when it was given this one.
    nothing_ready: bool,
}

/// What passed from the last call of the encoder to a later moment.
#[derive(Clone, Copy, Debug)]
struct SinceLast {
    /// How long the encode thread had nothing to encode: from the end of
    /// that call.
    awaited_us: i64,
    /// The same, and the call too if it kept step with the source
    /// ([`KEPT_STEP_US`]).
    step_us: i64,
}

/// A call of the encoder.
#[derive(Clone, Copy, Debug)]
struct Call {
    taken_us: i64,
    done_us: i64,
}

/// Measures [`HandoverStats`].
#[derive(Clone, Debug, Default)]
pub struct HandoverMeter {
    /// What went into the encoder since the frame it gave last, in order:
    /// at most [`MAX_ENCODED_KEPT`].
    inside: VecDeque<Inside>,
    /// The last call of the encoder.
    last: Option<Call>,
    window: DurationMeter,
    frames: u64,
    total_us: i64,
    stalls: u64,
}

impl HandoverMeter {
    /// The encoder was given the frame captured at `capture_us`, which the
    /// encode thread took at `taken_us`, and was done with the call at
    /// `done_us`. `nothing_ready`: it took the frame and gave none.
    pub fn on_encoded(
        &mut self,
        capture_us: i64,
        taken_us: i64,
        done_us: i64,
        nothing_ready: bool,
    ) {
        let since_last = self.since_last(taken_us);
        self.last = Some(Call { taken_us, done_us });
        if self.inside.len() >= MAX_ENCODED_KEPT {
            self.inside.pop_front();
        }
        self.inside.push_back(Inside {
            capture_us,
            since_last,
            nothing_ready,
        });
    }

    /// What passed from the last call of the encoder to `now_us`.
    fn since_last(&self, now_us: i64) -> SinceLast {
        let since = |from_us: i64| now_us.saturating_sub(from_us).max(0);
        let awaited_us = self.last.map_or(0, |call| since(call.done_us));
        let step_us = if awaited_us >= KEPT_STEP_US {
            self.last.map_or(0, |call| since(call.taken_us))
        } else {
            awaited_us
        };
        SinceLast {
            awaited_us,
            step_us,
        }
    }

    /// The frame captured at `capture_us` is handed over at `now_us`.
    pub fn add(&mut self, now_us: i64, capture_us: i64) {
        let took_us = now_us
            .saturating_sub(capture_us)
            .saturating_sub(self.awaited_since(capture_us, now_us))
            .max(0);
        self.window.add(now_us, took_us);
        self.frames = self.frames.saturating_add(1);
        self.total_us = self.total_us.saturating_add(took_us);
        if took_us > HANDOVER_STALL_US {
            self.stalls = self.stalls.saturating_add(1);
        }
    }

    /// How long the frame captured at `capture_us`, which leaves the
    /// encoder at `now_us`, waited in it for the source alone. The frames
    /// before it are forgotten: an encoder gives frames in the order it got
    /// them, and one it skipped does not come.
    fn awaited_since(&mut self, capture_us: i64, now_us: i64) -> i64 {
        let place = self
            .inside
            .iter()
            .position(|frame| frame.capture_us == capture_us);
        let Some(place) = place else {
            return 0;
        };
        self.inside.drain(..=place);
        // The first of those that followed after the last call in vain, or
        // after the frame's own: what that call took is no wait for the
        // source.
        let first = self
            .inside
            .iter()
            .rposition(|frame| frame.nothing_ready)
            .map_or(0, |last| last + 1);
        let followed = self.inside.iter().map(|frame| frame.since_last);
        // The next frame did not come yet.
        let since = followed.chain([self.since_last(now_us)]);
        let waits = since.enumerate().map(|(later, wait)| {
            if (first..ENCODER_HELD_FRAMES).contains(&later) {
                if later == first {
                    wait.awaited_us
                } else {
                    wait.step_us
                }
            } else if wait.awaited_us > STILL_GAP_US {
                wait.awaited_us
            } else {
                0
            }
        });
        waits.fold(0, i64::saturating_add)
    }

    /// The statistics at `now_us`.
    pub fn stats(&mut self, now_us: i64) -> HandoverStats {
        self.window.roll(now_us);
        HandoverStats {
            mean_us: self.window.mean_us(),
            max_us: self.window.max_us(),
            frames: self.frames,
            total_us: self.total_us,
            stalls: self.stalls,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::RATE_WINDOW_US;

    #[test]
    fn the_window_gives_the_mean_and_the_longest_and_the_counts_go_on() {
        let mut meter = HandoverMeter::default();
        assert_eq!(meter.stats(0), HandoverStats::default());
        meter.add(20_000, 10_000);
        meter.add(80_000, 50_000);
        let first = meter.stats(RATE_WINDOW_US);
        assert_eq!((first.mean_us, first.max_us), (20_000, 30_000));
        assert_eq!((first.frames, first.total_us), (2, 40_000));

        // The next window forgets the first, the counts do not.
        meter.add(RATE_WINDOW_US + 70_000, RATE_WINDOW_US);
        let second = meter.stats(2 * RATE_WINDOW_US);
        assert_eq!((second.mean_us, second.max_us), (70_000, 70_000));
        assert_eq!((second.frames, second.total_us), (3, 110_000));
        assert_eq!(second.mean_since(&first), 70_000);
        assert_eq!(second.mean_since(&second), 0, "no frame, no time");
    }

    #[test]
    fn a_frame_that_took_longer_than_the_bound_is_a_stall() {
        let mut meter = HandoverMeter::default();
        meter.add(HANDOVER_STALL_US, 0);
        assert_eq!(meter.stats(HANDOVER_STALL_US).stalls, 0);
        meter.add(2 * HANDOVER_STALL_US + 2, HANDOVER_STALL_US + 1);
        assert_eq!(meter.stats(2 * HANDOVER_STALL_US + 2).stalls, 1);
    }

    /// An encoder that takes `encode_us` for each frame and gives the one
    /// from `held` calls before.
    struct Holding {
        meter: HandoverMeter,
        held: usize,
        encode_us: i64,
        done_us: i64,
        captures: Vec<i64>,
    }

    const ENCODE_US: i64 = 4_000;

    impl Holding {
        fn new(held: usize, encode_us: i64) -> Self {
            Self {
                meter: HandoverMeter::default(),
                held,
                encode_us,
                done_us: 0,
                captures: Vec::new(),
            }
        }

        /// `count` frames, `interval_us` apart, the first at `from_us`,
        /// each taken as soon as the encoder is done with the one before.
        /// Returns when the next one is due.
        fn frames(&mut self, from_us: i64, interval_us: i64, count: usize) -> i64 {
            let mut at_us = from_us;
            for _ in 0..count {
                let taken_us = at_us.max(self.done_us);
                self.done_us = taken_us + self.encode_us;
                self.captures.push(at_us);
                let out = self.captures.len().checked_sub(self.held + 1);
                self.meter
                    .on_encoded(at_us, taken_us, self.done_us, out.is_none());
                if let Some(out) = out {
                    self.meter.add(self.done_us, self.captures[out]);
                }
                at_us += interval_us;
            }
            at_us
        }
    }

    #[test]
    fn a_frame_the_encoder_holds_does_not_wait_for_the_computer() {
        // Whatever the rate of the source, for a quick encoder and for one
        // that has little time to spare.
        let paces = [
            (66_000, ENCODE_US),
            (66_000, 40_000),
            (33_333, 25_000),
            (16_667, ENCODE_US),
            (16_667, 14_000),
        ];
        for held in 0..=ENCODER_HELD_FRAMES {
            for (interval_us, encode_us) in paces {
                let mut share = Holding::new(held, encode_us);
                let _ = share.frames(0, interval_us, 200);
                let stats = share.meter.stats(share.done_us);
                // Its own encode, and the one it comes out with.
                assert!(
                    (encode_us..=2 * encode_us).contains(&stats.max_us),
                    "{held} at {interval_us}, {encode_us}: {stats:?}"
                );
            }
        }
    }

    #[test]
    fn an_encode_the_next_frame_had_to_wait_for_counts_for_every_frame_inside() {
        let encode_us = 20_000;
        let mut share = Holding::new(ENCODER_HELD_FRAMES, encode_us);
        // Every encode is longer than the interval of the source.
        let _ = share.frames(0, 16_667, 9);
        let stats = share.meter.stats(share.done_us);
        assert_eq!((stats.frames, stats.total_us), (1, 9 * encode_us));
    }

    #[test]
    fn a_window_that_stands_still_makes_no_stall_of_a_frame_inside_the_encoder() {
        for held in 0..=ENCODER_HELD_FRAMES {
            let mut share = Holding::new(held, ENCODE_US);
            let still_from = share.frames(0, 16_667, 60);
            let end = share.frames(still_from + 6_000_000, 16_667, 60);
            let stats = share.meter.stats(end);
            assert_eq!(stats.stalls, 0, "{held}");
            assert!(stats.max_us < 150_000, "{held}: {stats:?}");
        }
    }

    #[test]
    fn what_comes_out_while_the_source_stands_still_is_no_later_than_with_a_frame() {
        // The encoder held one back, and it is taken six seconds later:
        // without a frame, or as the unit of the next one.
        let still_us = 6_000_000;
        let longest = |takes_a_frame: bool| {
            let mut share = Holding::new(1, ENCODE_US);
            let _ = share.frames(0, 16_667, 60);
            let at_us = share.done_us + still_us;
            if takes_a_frame {
                let _ = share.frames(at_us, 16_667, 1);
            } else {
                share.meter.add(at_us, share.captures[59]);
            }
            let stats = share.meter.stats(at_us + 2 * RATE_WINDOW_US);
            assert_eq!(stats.stalls, 0);
            stats.max_us
        };
        assert!(longest(false) <= longest(true));
    }

    #[test]
    fn a_frame_kept_while_the_source_goes_on_is_late() {
        // The encoder answers each frame at once, and gives each three
        // seconds later.
        let interval_us = 16_667;
        let mut share = Holding::new(180, ENCODE_US);
        let _ = share.frames(0, interval_us, 600);
        let stats = share.meter.stats(share.done_us);
        let excused_us = i64::try_from(ENCODER_HELD_FRAMES).unwrap() * interval_us - ENCODE_US;
        assert_eq!(stats.max_us, 180 * interval_us + ENCODE_US - excused_us);
        assert!(stats.stalls > 0);
    }

    #[test]
    fn a_frame_that_was_not_ready_when_the_next_came_waits_for_the_computer() {
        // Every second call gives a frame, the one of three calls before.
        let interval_us = 33_333;
        let mut meter = HandoverMeter::default();
        for index in 0..30 {
            let at_us = index * interval_us;
            let gives = index % 2 == 1 && index >= 3;
            meter.on_encoded(at_us, at_us, at_us + ENCODE_US, !gives);
            if gives {
                meter.add(at_us + ENCODE_US, at_us - 3 * interval_us);
            }
        }
        let stats = meter.stats(30 * interval_us);
        // Only the wait for the last of the three is the source's.
        let waited_us = 3 * interval_us + ENCODE_US - (interval_us - ENCODE_US);
        assert_eq!(
            stats.total_us,
            waited_us * i64::try_from(stats.frames).unwrap()
        );
    }

    #[test]
    fn what_is_kept_of_the_frames_inside_is_bounded() {
        let mut meter = HandoverMeter::default();
        for index in 0..2 * i64::try_from(MAX_ENCODED_KEPT).unwrap() {
            meter.on_encoded(index, index, index, true);
        }
        assert_eq!(meter.inside.len(), MAX_ENCODED_KEPT);
        // One that is no longer known counts whole.
        meter.add(500_000, 0);
        assert_eq!(meter.stats(500_000).total_us, 500_000);
    }
}
