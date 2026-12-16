//! Why a watched stream froze: the freeze classifier of the C++ client
//! (`DiagnosticsRecorder` in `client/src/diagnostics.cpp`), as a pure
//! state machine.
//!
//! [`FreezeDetector`](crate::meter::FreezeDetector) counts the gaps between
//! two pictures. This says what each of them was, from what the frames
//! around it tell:
//!
//! | Cause | What the frames say |
//! |---|---|
//! | [`FreezeCause::Sender`] | The capture times jump as far as the arrivals do: the one who shares produced no frames (a screen that does not change, a game or a capture that stalled, its own congestion control skipping frames) |
//! | [`FreezeCause::Network`] | The capture times are continuous but the frames reached the decoder late: they waited on the way (retransmissions, a queue, Wi-Fi) |
//! | [`FreezeCause::Lost`] | Frames are missing from the sequence: the server dropped them for this viewer, or their streams were reset; playback went on at a keyframe. Also when the frames kept arriving but the decoder had to wait for that keyframe |
//! | [`FreezeCause::Decode`] | Frames reached the decoder on time and no picture came out |
//!
//! A stall of the window that draws the pictures is not seen here: the
//! pipeline ends at the picture slot.
//!
//! A freeze is a gap of [`FREEZE_US`]. A gap at the sender counts from
//! [`SENDER_FREEZE_US`]: a screen that does not change makes its capture
//! deliver nothing, and a short pause in a picture that stands still is
//! not seen.
//!
//! Delivery gaps are measured where frames leave the reorder buffer and
//! the playout clock for the decoder ([`FreezeClassifier::on_delivered`]),
//! presentation gaps where a picture reaches the picture slot
//! ([`FreezeClassifier::on_presented`]). Time is an argument; nothing here
//! allocates.

use crate::limits::{FREEZE_LOG_LEN, FREEZE_US, SENDER_FREEZE_US};

/// A delivery gap whose capture times jumped by at least this share of it,
/// in tenths, was a gap at the sender and not a delay on the way
/// (`SENDER_GAP_SHARE = 0.6`).
const SENDER_GAP_TENTHS: i64 = 6;

/// What a freeze of a watched stream was. See the
/// [module documentation](self).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FreezeCause {
    /// The one who shares produced no frames.
    Sender,
    /// The frames waited on the way.
    #[default]
    Network,
    /// Frames were missing, and playback went on at a keyframe.
    Lost,
    /// The frames were there and no picture came out.
    Decode,
}

impl FreezeCause {
    /// Every cause.
    pub const ALL: [Self; 4] = [Self::Sender, Self::Network, Self::Lost, Self::Decode];
}

/// One freeze that ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Freeze {
    /// When it ended, with the frame or the picture that resumed
    /// playback, in microseconds ([`crate::clock::now_us`]).
    pub at_us: i64,
    /// How long it lasted, in microseconds.
    pub duration_us: i64,
    /// What it was.
    pub cause: FreezeCause,
    /// For [`FreezeCause::Lost`]: how many frames were missing.
    pub frames_lost: u32,
}

/// The last freezes of a stream, oldest first: at most
/// [`FREEZE_LOG_LEN`]. Plain data, copied with the statistics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FreezeLog {
    records: [Freeze; FREEZE_LOG_LEN],
    len: usize,
    total: u64,
}

impl FreezeLog {
    /// A log without a freeze.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a freeze; the oldest leaves when the log is full.
    pub fn push(&mut self, freeze: Freeze) {
        if self.len == FREEZE_LOG_LEN {
            self.records.copy_within(1.., 0);
            self.len -= 1;
        }
        self.records[self.len] = freeze;
        self.len += 1;
        self.total = self.total.saturating_add(1);
    }

    /// The freezes the log holds, oldest first.
    #[must_use]
    pub fn records(&self) -> &[Freeze] {
        &self.records[..self.len]
    }

    /// How many freezes were logged since the start, the ones that left
    /// the log included.
    #[must_use]
    pub const fn total(&self) -> u64 {
        self.total
    }

    /// The freezes that ended within `window_us` before `now_us`, oldest
    /// first.
    pub fn within(&self, now_us: i64, window_us: i64) -> impl Iterator<Item = &Freeze> + '_ {
        self.records()
            .iter()
            .filter(move |freeze| now_us.saturating_sub(freeze.at_us) <= window_us)
    }
}

/// A frame as it reached the decoder.
#[derive(Clone, Copy, Debug)]
struct FrameMark {
    at_us: i64,
    frame_seq: u32,
    /// The capture time, unwrapped, in milliseconds.
    capture_ms: i64,
}

/// The last noticeable delivery gap (half of [`FREEZE_US`] or longer), so
/// that the presentation gap it causes is classified by it and not counted
/// twice.
#[derive(Clone, Copy, Debug, Default)]
struct DeliveryGap {
    end_us: i64,
    duration_us: i64,
    cause: FreezeCause,
    recorded: bool,
}

/// Classifies the freezes of one watched stream. See the
/// [module documentation](self).
#[derive(Clone, Copy, Debug, Default)]
pub struct FreezeClassifier {
    last_delivery: Option<FrameMark>,
    last_capture_raw: u32,
    last_present_us: Option<i64>,
    frames_lost: u64,
    lost_since_present: u32,
    delivery_gap: DeliveryGap,
    log: FreezeLog,
}

impl FreezeClassifier {
    /// A classifier that has seen nothing.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A frame was handed to the decoder at `now_us`: its number in the
    /// stream and its capture time as the header carries them (both wrap).
    pub fn on_delivered(&mut self, frame_seq: u32, capture_ts_ms: u32, now_us: i64) {
        let capture_ms = match self.last_delivery {
            // The difference of two wrapping stamps, signed: a frame that
            // was captured before the last one moves the time back.
            Some(prev) => prev.capture_ms.saturating_add(i64::from(
                capture_ts_ms
                    .wrapping_sub(self.last_capture_raw)
                    .cast_signed(),
            )),
            None => i64::from(capture_ts_ms),
        };
        self.last_capture_raw = capture_ts_ms;
        let mark = FrameMark {
            at_us: now_us,
            frame_seq,
            capture_ms,
        };
        if let Some(prev) = self.last_delivery {
            let gap = now_us.saturating_sub(prev.at_us);
            // Negative: the sequence started over (a new encoder, a new
            // share); not a loss.
            let skipped = frame_seq.wrapping_sub(prev.frame_seq).cast_signed() - 1;
            let skipped = u32::try_from(skipped).unwrap_or(0);
            if skipped > 0 {
                self.frames_lost = self.frames_lost.saturating_add(u64::from(skipped));
                self.lost_since_present = self.lost_since_present.saturating_add(skipped);
            }
            if gap >= FREEZE_US / 2 {
                let captured_us = mark
                    .capture_ms
                    .saturating_sub(prev.capture_ms)
                    .saturating_mul(1000);
                let cause = if skipped > 0 {
                    FreezeCause::Lost
                } else if captured_us.saturating_mul(10) >= gap.saturating_mul(SENDER_GAP_TENTHS) {
                    FreezeCause::Sender
                } else {
                    FreezeCause::Network
                };
                let threshold = if cause == FreezeCause::Sender {
                    SENDER_FREEZE_US
                } else {
                    FREEZE_US
                };
                let recorded = gap >= threshold;
                self.delivery_gap = DeliveryGap {
                    end_us: now_us,
                    duration_us: gap,
                    cause,
                    recorded,
                };
                if recorded {
                    self.log.push(Freeze {
                        at_us: now_us,
                        duration_us: gap,
                        cause,
                        frames_lost: skipped,
                    });
                }
            }
        }
        self.last_delivery = Some(mark);
    }

    /// A picture reached the picture slot at `now_us`.
    pub fn on_presented(&mut self, now_us: i64) {
        if let Some(last) = self.last_present_us {
            let gap = now_us.saturating_sub(last);
            if gap >= FREEZE_US {
                // A delivery gap that ended inside this gap and covers
                // most of it explains it.
                let by_delivery = self.delivery_gap.end_us >= last
                    && self.delivery_gap.duration_us.saturating_mul(2) >= gap;
                let explained = by_delivery
                    && (self.delivery_gap.recorded
                        || self.delivery_gap.cause == FreezeCause::Sender);
                // Recorded with its cause already, or a short pause of a
                // picture that stands still.
                if !explained {
                    let (cause, frames_lost) = if self.lost_since_present > 0 {
                        // Frames went missing, perhaps without a long
                        // delivery gap, and the decoder waited for the
                        // keyframe that resumed playback.
                        (FreezeCause::Lost, self.lost_since_present)
                    } else if by_delivery {
                        (self.delivery_gap.cause, 0)
                    } else {
                        (FreezeCause::Decode, 0)
                    };
                    self.log.push(Freeze {
                        at_us: now_us,
                        duration_us: gap,
                        cause,
                        frames_lost,
                    });
                }
            }
        }
        self.last_present_us = Some(now_us);
        self.lost_since_present = 0;
    }

    /// Frames that were missing from the sequence since the start: the
    /// gaps in the numbers of the frames that reached the decoder.
    #[must_use]
    pub const fn frames_lost(&self) -> u64 {
        self.frames_lost
    }

    /// The last freezes, with what each was.
    #[must_use]
    pub const fn log(&self) -> FreezeLog {
        self.log
    }

    /// How many freezes were recorded since the start.
    #[must_use]
    pub const fn recorded(&self) -> u64 {
        self.log.total()
    }

    /// The freeze that was recorded last, when `before` is no longer how
    /// many there are ([`Self::recorded`]): what a step added, for the
    /// one who writes it down.
    #[must_use]
    pub fn recorded_since(&self, before: u64) -> Option<Freeze> {
        if self.log.total() > before {
            self.log.records().last().copied()
        } else {
            None
        }
    }

    /// How long the stream has shown nothing new, in microseconds, when
    /// that is a freeze by now; 0 otherwise, and before the first picture.
    #[must_use]
    pub fn stalled_us(&self, now_us: i64) -> i64 {
        self.last_present_us.map_or(0, |last| {
            let gap = now_us.saturating_sub(last);
            if gap >= FREEZE_US { gap } else { 0 }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME_US: i64 = 16_667;

    /// Frames `from..to` of a stream at 60 a second, delivered and shown
    /// as they were captured, starting at `start_us`. Returns the time
    /// after the last.
    fn steady(
        classifier: &mut FreezeClassifier,
        frames: core::ops::Range<u32>,
        start_us: i64,
    ) -> i64 {
        let mut now = start_us;
        for seq in frames {
            classifier.on_delivered(seq, (now / 1000) as u32, now);
            classifier.on_presented(now + 2_000);
            now += FRAME_US;
        }
        now
    }

    #[test]
    fn a_steady_stream_has_no_freeze() {
        let mut classifier = FreezeClassifier::new();
        let end = steady(&mut classifier, 0..600, 0);
        assert_eq!(classifier.log().total(), 0);
        assert_eq!(classifier.frames_lost(), 0);
        assert_eq!(classifier.stalled_us(end), 0);
    }

    #[test]
    fn frames_that_waited_on_the_way_are_the_network() {
        let mut classifier = FreezeClassifier::new();
        let now = steady(&mut classifier, 0..60, 0);
        // The next frame was captured on time and arrives 300 ms late.
        let capture_ms = (now / 1000) as u32;
        let late = now + 300_000;
        let before = classifier.recorded();
        assert_eq!(classifier.recorded_since(before), None);
        classifier.on_delivered(60, capture_ms, late);
        // The step that recorded it can say which one it was, once.
        let recorded = classifier.recorded_since(before);
        assert_eq!(classifier.recorded_since(classifier.recorded()), None);
        classifier.on_presented(late + 2_000);
        let log = classifier.log();
        assert_eq!(log.total(), 1, "counted once, not at the picture again");
        let freeze = log.records()[0];
        assert_eq!(recorded, Some(freeze));
        assert_eq!(freeze.cause, FreezeCause::Network);
        assert_eq!(freeze.frames_lost, 0);
        assert!(freeze.duration_us >= 300_000);
        assert_eq!(freeze.at_us, late);
    }

    #[test]
    fn a_pause_of_the_one_who_shares_is_the_sender_and_counts_from_its_own_threshold() {
        let mut classifier = FreezeClassifier::new();
        let now = steady(&mut classifier, 0..60, 0);
        // The capture stood still for 150 ms: under the sender's
        // threshold, and not a freeze although the pictures were 150 ms
        // apart.
        let resumed = now + 150_000;
        let now = steady(&mut classifier, 60..120, resumed);
        assert_eq!(classifier.log().total(), 0);
        // 400 ms: a freeze, of the sender.
        let resumed = now + 400_000;
        steady(&mut classifier, 120..180, resumed);
        let log = classifier.log();
        assert_eq!(log.total(), 1);
        assert_eq!(log.records()[0].cause, FreezeCause::Sender);
        assert!(log.records()[0].duration_us >= 400_000);
    }

    #[test]
    fn missing_frames_are_lost_and_counted() {
        let mut classifier = FreezeClassifier::new();
        let now = steady(&mut classifier, 0..60, 0);
        // Twelve frames never arrive; the stream goes on 200 ms later.
        let resumed = now + 200_000;
        steady(&mut classifier, 72..130, resumed);
        assert_eq!(classifier.frames_lost(), 12);
        let log = classifier.log();
        assert_eq!(log.total(), 1);
        assert_eq!(log.records()[0].cause, FreezeCause::Lost);
        assert_eq!(log.records()[0].frames_lost, 12);
    }

    #[test]
    fn frames_lost_without_a_long_gap_freeze_at_the_decoder_and_are_lost() {
        let mut classifier = FreezeClassifier::new();
        let mut now = steady(&mut classifier, 0..60, 0);
        // One frame is missing; the next ones arrive on time, and the
        // decoder shows nothing until a keyframe, 250 ms later.
        for seq in 61..76 {
            classifier.on_delivered(seq, (now / 1000) as u32, now);
            now += FRAME_US;
        }
        classifier.on_presented(now);
        assert_eq!(classifier.frames_lost(), 1);
        let log = classifier.log();
        assert_eq!(log.total(), 1);
        assert_eq!(log.records()[0].cause, FreezeCause::Lost);
        assert_eq!(log.records()[0].frames_lost, 1);
    }

    #[test]
    fn frames_that_arrive_and_are_not_shown_are_the_decoder() {
        let mut classifier = FreezeClassifier::new();
        let mut now = steady(&mut classifier, 0..60, 0);
        for seq in 60..80 {
            classifier.on_delivered(seq, (now / 1000) as u32, now);
            now += FRAME_US;
        }
        classifier.on_presented(now);
        let log = classifier.log();
        assert_eq!(log.total(), 1);
        assert_eq!(log.records()[0].cause, FreezeCause::Decode);
    }

    #[test]
    fn a_sequence_that_starts_over_is_not_a_loss() {
        let mut classifier = FreezeClassifier::new();
        let now = steady(&mut classifier, 500..560, 0);
        steady(&mut classifier, 0..60, now);
        assert_eq!(classifier.frames_lost(), 0);
        assert_eq!(classifier.log().total(), 0);
    }

    #[test]
    fn the_capture_time_wraps_without_a_freeze() {
        let mut classifier = FreezeClassifier::new();
        // Capture stamps around the wrap of 32 bits of milliseconds.
        let mut now = 0_i64;
        let mut stamp = u32::MAX - 500;
        for seq in 0..120_u32 {
            classifier.on_delivered(seq, stamp, now);
            classifier.on_presented(now + 1_000);
            now += FRAME_US;
            stamp = stamp.wrapping_add(17);
        }
        assert_eq!(classifier.log().total(), 0);
    }

    #[test]
    fn the_log_keeps_the_newest_and_counts_all() {
        let mut log = FreezeLog::new();
        let extra = 5;
        for index in 0..FREEZE_LOG_LEN + extra {
            log.push(Freeze {
                at_us: index as i64 * 1_000_000,
                duration_us: 100_000,
                cause: FreezeCause::Network,
                frames_lost: 0,
            });
        }
        assert_eq!(log.records().len(), FREEZE_LOG_LEN);
        assert_eq!(log.total(), (FREEZE_LOG_LEN + extra) as u64);
        assert_eq!(log.records()[0].at_us, extra as i64 * 1_000_000);
        let newest = (FREEZE_LOG_LEN + extra - 1) as i64 * 1_000_000;
        assert_eq!(log.records().last().unwrap().at_us, newest);
        // Of the last ten seconds.
        assert_eq!(log.within(newest, 10_000_000).count(), 11);
    }

    #[test]
    fn a_stream_that_shows_nothing_is_stalled() {
        let mut classifier = FreezeClassifier::new();
        assert_eq!(classifier.stalled_us(5_000_000), 0, "nothing shown yet");
        classifier.on_presented(1_000_000);
        assert_eq!(classifier.stalled_us(1_050_000), 0);
        assert_eq!(classifier.stalled_us(1_700_000), 700_000);
    }
}
