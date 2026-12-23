//! The role limits on forwarded video (`docs/architecture/06-server-design.md`
//! section 6.2, `docs/architecture/05-permissions-and-roles.md` on `RoleLimits`).
//!
//! The world checks what a track announces when it is published or updated:
//! the number of video tracks and the height. [`VideoPolicer`] checks the
//! frames themselves, on the way in, against the owner's limits in the
//! channel and against the announcement, without decoding anything:
//!
//! | Check | Read from | Refusal |
//! |---|---|---|
//! | Codec and size | The frame header: the codec byte, width and height | [`LimitReason::Announced`]: a frame of another codec, or larger than the track announced |
//! | Height | The frame header | [`LimitReason::Height`]: higher than `max_video_height` |
//! | Frame rate | The arrival of frames | [`LimitReason::FrameRate`]: over `max_video_fps` by more than [`VIDEO_FRAME_RATE_TOLERANCE`], with a burst of [`VIDEO_FRAME_RATE_WINDOW`] |
//! | Bitrate | The lengths of the frames that passed | [`LimitReason::Bitrate`]: over `max_video_bitrate` by more than [`VIDEO_BITRATE_TOLERANCE`], with a burst of [`VIDEO_BITRATE_WINDOW`] |
//!
//! Every check is made on the frame header, before the payload is read.
//! A refused frame's stream is stopped with `LIMIT_EXCEEDED`, and each
//! refusal is counted by reason. The frames that follow a refusal depend on
//! a frame the viewers never got, so every delta frame is refused (under
//! the same reason) until a keyframe passes.
//!
//! How the publisher learns of it, in two ways:
//!
//! - **The stop** is the protocol's signal for a refused stream
//!   (`docs/architecture/03-protocol-v2.md` section 2.4, `LIMIT_EXCEEDED`).
//!   QUIC delivers it only while the frame is not yet acknowledged whole;
//!   a small frame that arrived whole before the server looked at it is
//!   acknowledged, and on a fast path that is nearly every frame.
//! - **The event** `FramesRefused` always arrives (section 6.3 of the same
//!   document): it goes to the session that publishes the track, on the
//!   control stream, through the session's outbox like every other event,
//!   so video cannot starve it. It says the reason of the first refused
//!   frame, how many frames were refused, and the sequence number of the
//!   newest of them. [`RefusalReports`] coalesces: the first refusal of a
//!   track is reported at once, and what is refused within
//!   [`FRAMES_REFUSED_INTERVAL`] after a report is reported together when
//!   that time is over. However many frames a publisher has refused, one
//!   report per track waits and one event per track and interval is sent,
//!   so the outbox of a publisher that does not read grows by one small
//!   frame a second per track until its bound closes it, like any other
//!   slow consumer. A report the world's queue has no room for is kept and
//!   handed over with the next tick; nothing is lost but the split of the
//!   count over events.
//!
//! What needs the client's cooperation: the server cannot make an encoder
//! lower its rate, only refuse what is over it. A publisher that is told
//! of a refusal should lower its target and send a keyframe; one that
//! changes its size or codec announces it with `UpdateTrack` before the
//! first frame of the new kind. A publisher that does neither only loses
//! its own frames: nothing over the limit reaches a viewer.
//!
//! The frame rate and the bitrate are measured in the time of a
//! [`VideoClock`]: when each frame's header arrived ([`ArrivalClock`]),
//! unless the host that starts the server gives another
//! (`Server::start_with_video_clock`).

use std::collections::HashMap;

use parties_media::video_seq_newer;
use parties_proto::ids::{SessionId, TrackId};
use parties_proto::media::video::{VideoFrameHeader, VideoStreamHeader};
use parties_proto::v2::FrameRefusalReason;

use crate::routing::VideoLimits;

use super::limits::{
    FRAMES_REFUSED_INTERVAL, VIDEO_BITRATE_TOLERANCE, VIDEO_BITRATE_WINDOW,
    VIDEO_FRAME_RATE_TOLERANCE, VIDEO_FRAME_RATE_WINDOW,
};

/// How many reasons a frame is refused for.
pub const LIMIT_REASONS: usize = 4;

/// Why a video frame was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LimitReason {
    /// Over the role's bitrate.
    Bitrate,
    /// Over the role's frame rate.
    FrameRate,
    /// Higher than the role's height.
    Height,
    /// Another codec than announced, or larger than announced.
    Announced,
}

impl LimitReason {
    /// Every reason, in the order of [`LimitReason::index`].
    pub const ALL: [Self; LIMIT_REASONS] = [
        Self::Bitrate,
        Self::FrameRate,
        Self::Height,
        Self::Announced,
    ];

    /// The reason's place in a table of counters.
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Bitrate => 0,
            Self::FrameRate => 1,
            Self::Height => 2,
            Self::Announced => 3,
        }
    }

    /// The reason as a metric label.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bitrate => "bitrate",
            Self::FrameRate => "frame_rate",
            Self::Height => "height",
            Self::Announced => "announced",
        }
    }

    /// The reason as the `FramesRefused` event says it.
    #[must_use]
    pub const fn wire(self) -> FrameRefusalReason {
        match self {
            Self::Bitrate => FrameRefusalReason::Bitrate,
            Self::FrameRate => FrameRefusalReason::FrameRate,
            Self::Height => FrameRefusalReason::Height,
            Self::Announced => FrameRefusalReason::Announced,
        }
    }
}

/// What a publisher is told of refused frames of one track: the content of
/// one `FramesRefused` event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefusalReport {
    /// The session that publishes the track: the only one that is told.
    pub publisher: SessionId,
    /// The track.
    pub track: TrackId,
    /// Why the first of the frames was refused.
    pub reason: LimitReason,
    /// How many frames were refused since the last report; at least 1.
    pub count: u32,
    /// The `frame_seq` of the newest of them.
    pub last_frame_seq: u32,
}

/// The refusals of one track that no report has told yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PendingReport {
    publisher: SessionId,
    /// 0: nothing waits.
    count: u32,
    reason: LimitReason,
    last_frame_seq: u32,
    /// When the last report was made. `None`: never, or the last one could
    /// not be handed over.
    reported_us: Option<i64>,
}

/// Coalesces the refusals of every track into reports: at most one per
/// track per [`FRAMES_REFUSED_INTERVAL`]. Pure: time is an argument. See
/// the [module documentation](self).
///
/// One entry per track that had a frame refused, forgotten with the
/// track's route ([`RefusalReports::retain`]).
#[derive(Clone, Debug, Default)]
pub struct RefusalReports {
    tracks: HashMap<TrackId, PendingReport>,
}

impl RefusalReports {
    const INTERVAL_US: i64 = FRAMES_REFUSED_INTERVAL.as_micros() as i64;

    /// A frame of `track` with this sequence number was refused at
    /// `now_us`. Returns the report to make now: the first refusal of a
    /// track, and the first after an interval without a report, are told
    /// at once.
    pub fn refused(
        &mut self,
        publisher: SessionId,
        track: TrackId,
        reason: LimitReason,
        frame_seq: u32,
        now_us: i64,
    ) -> Option<RefusalReport> {
        let pending = self.tracks.entry(track).or_insert(PendingReport {
            publisher,
            count: 0,
            reason,
            last_frame_seq: frame_seq,
            reported_us: None,
        });
        if pending.count == 0 {
            // The first of a span gives its reason.
            pending.reason = reason;
            pending.last_frame_seq = frame_seq;
        } else if video_seq_newer(frame_seq, pending.last_frame_seq) {
            // Frames are read next to each other: the newest number stays.
            pending.last_frame_seq = frame_seq;
        }
        pending.publisher = publisher;
        pending.count = pending.count.saturating_add(1);
        Self::take(track, pending, now_us)
    }

    /// The reports that became due by `now_us`: what was refused within an
    /// interval after a report. Called on every tick of the media task.
    pub fn due(&mut self, now_us: i64, reports: &mut Vec<RefusalReport>) {
        for (track, pending) in &mut self.tracks {
            reports.extend(Self::take(*track, pending, now_us));
        }
    }

    /// A report could not be handed over: its frames wait again, and are
    /// due at once.
    pub fn put_back(&mut self, report: &RefusalReport) {
        let Some(pending) = self.tracks.get_mut(&report.track) else {
            // The track ended meanwhile: nobody is left to tell.
            return;
        };
        if pending.count == 0 || !video_seq_newer(pending.last_frame_seq, report.last_frame_seq) {
            pending.last_frame_seq = report.last_frame_seq;
        }
        pending.reason = report.reason;
        pending.count = pending.count.saturating_add(report.count);
        pending.reported_us = None;
    }

    /// Forgets the tracks `keep` does not name: their routes ended.
    pub fn retain(&mut self, mut keep: impl FnMut(TrackId) -> bool) {
        self.tracks.retain(|track, _| keep(*track));
    }

    /// How many tracks have an entry.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    /// Whether no track has an entry.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    fn take(track: TrackId, pending: &mut PendingReport, now_us: i64) -> Option<RefusalReport> {
        if pending.count == 0
            || pending
                .reported_us
                .is_some_and(|last| now_us.saturating_sub(last) < Self::INTERVAL_US)
        {
            return None;
        }
        let report = RefusalReport {
            publisher: pending.publisher,
            track,
            reason: pending.reason,
            count: pending.count,
            last_frame_seq: pending.last_frame_seq,
        };
        pending.count = 0;
        pending.reported_us = Some(now_us);
        Some(report)
    }
}

/// The time the frame rate and the bitrate of video tracks are measured
/// in ([`VideoPolicer`]).
///
/// A server measures in [`ArrivalClock`]: when a frame's header arrived.
/// The tests of a share that the server holds to its limits measure in
/// the time of the frames themselves (their capture times and the share's
/// frame interval), which a machine too busy to run the publisher's
/// threads in time does not move: frames that arrive in a burst after
/// such a delay were not sent in one.
pub trait VideoClock: Send + Sync + core::fmt::Debug {
    /// The time of the frame whose header this is, in microseconds, given
    /// when it arrived (`arrival_us`, on the monotonic clock of the
    /// network part). Each track's frames are measured on one clock.
    fn frame_us(&self, header: &VideoStreamHeader, arrival_us: i64) -> i64;
}

/// Measures video in the time its frames' headers arrive: what a server
/// does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArrivalClock;

impl VideoClock for ArrivalClock {
    fn frame_us(&self, _header: &VideoStreamHeader, arrival_us: i64) -> i64 {
        arrival_us
    }
}

const MICROS: i128 = 1_000_000;

/// A token bucket in integer arithmetic: the level is in units times
/// microseconds, so that refilling never rounds. The level may go below
/// zero by what a frame cost after it was let in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Bucket {
    level: i128,
    last_us: i64,
}

impl Bucket {
    /// A full bucket.
    const fn full(now_us: i64) -> Self {
        Self {
            level: i128::MAX,
            last_us: now_us,
        }
    }

    /// Refills for the time since the last call, up to `burst_us` of
    /// `per_second`.
    fn refill(&mut self, per_second: i128, burst_us: i128, now_us: i64) {
        let capacity = per_second.saturating_mul(burst_us);
        let elapsed = i128::from(now_us.saturating_sub(self.last_us).max(0));
        self.last_us = self.last_us.max(now_us);
        self.level = self
            .level
            .saturating_add(elapsed.saturating_mul(per_second))
            .min(capacity);
    }

    /// Takes `cost` units, down to at most one burst below zero.
    fn charge(&mut self, cost: i128, per_second: i128, burst_us: i128) {
        let floor = per_second.saturating_mul(burst_us).saturating_neg();
        self.level = self
            .level
            .saturating_sub(cost.saturating_mul(MICROS))
            .max(floor);
    }
}

/// `value` times a tolerance (numerator, denominator).
fn tolerated(value: u32, (numerator, denominator): (u64, u64)) -> i128 {
    i128::from(value).saturating_mul(i128::from(numerator)) / i128::from(denominator.max(1))
}

/// The checks of one video track.
///
/// Every check is made on the header, before a byte of the payload is
/// read, so that the stop reaches the publisher while its frame is still
/// on the way. The bitrate is a bucket a frame may overdraw: a frame is let
/// in while the bucket is not below zero, and its length is charged when it
/// has arrived ([`VideoPolicer::charge`]). What passes is at most the burst,
/// the tolerated rate over the time, and one frame.
#[derive(Clone, Debug)]
pub struct VideoPolicer {
    limits: VideoLimits,
    bytes: Bucket,
    frames: Bucket,
    /// Set by a refusal: delta frames are refused for this reason until a
    /// keyframe passes.
    waiting: Option<LimitReason>,
}

impl VideoPolicer {
    /// The checks of a track whose first frame arrives at `now_us`: both
    /// buckets start full.
    #[must_use]
    pub const fn new(limits: VideoLimits, now_us: i64) -> Self {
        Self {
            limits,
            bytes: Bucket::full(now_us),
            frames: Bucket::full(now_us),
            waiting: None,
        }
    }

    fn byte_rate(&self) -> Option<(i128, i128)> {
        (self.limits.max_bitrate_kbps != u32::MAX).then(|| {
            // kbit/s to bytes/s: 1000 / 8.
            let per_second = tolerated(self.limits.max_bitrate_kbps, VIDEO_BITRATE_TOLERANCE)
                .saturating_mul(125);
            let window = i128::try_from(VIDEO_BITRATE_WINDOW.as_micros()).unwrap_or(i128::MAX);
            (per_second, window)
        })
    }

    /// Whether a frame with this header may pass: the announcement, the
    /// height, a wait for a keyframe, the frame rate, and whether the
    /// bitrate's bucket is overdrawn. A frame that passes is counted
    /// against the frame rate here.
    pub fn check_header(
        &mut self,
        header: &VideoFrameHeader,
        limits: VideoLimits,
        now_us: i64,
    ) -> Result<(), LimitReason> {
        self.limits = limits;
        let announced = (limits.codec != 0 && i32::from(header.codec.0) != limits.codec)
            || (limits.width != 0 && u32::from(header.width) > limits.width)
            || (limits.height != 0 && u32::from(header.height) > limits.height);
        if announced {
            return Err(self.refuse(LimitReason::Announced));
        }
        if u32::from(header.height) > limits.max_height {
            return Err(self.refuse(LimitReason::Height));
        }
        if let Some(reason) = self.waiting
            && !header.is_keyframe()
        {
            return Err(reason);
        }
        if let Some((per_second, window)) = self.byte_rate() {
            self.bytes.refill(per_second, window, now_us);
            if self.bytes.level < 0 {
                return Err(self.refuse(LimitReason::Bitrate));
            }
        }
        if limits.max_frame_rate != u32::MAX {
            let per_second = tolerated(limits.max_frame_rate, VIDEO_FRAME_RATE_TOLERANCE);
            let window = i128::try_from(VIDEO_FRAME_RATE_WINDOW.as_micros()).unwrap_or(i128::MAX);
            self.frames.refill(per_second, window, now_us);
            if self.frames.level < MICROS {
                return Err(self.refuse(LimitReason::FrameRate));
            }
            self.frames.charge(1, per_second, window);
        }
        self.waiting = None;
        Ok(())
    }

    /// Charges a frame that passed with its length, once it has arrived.
    pub fn charge(&mut self, len: usize) {
        if let Some((per_second, window)) = self.byte_rate() {
            let cost = i128::try_from(len).unwrap_or(i128::MAX);
            self.bytes.charge(cost, per_second, window);
        }
    }

    fn refuse(&mut self, reason: LimitReason) -> LimitReason {
        self.waiting = Some(reason);
        reason
    }
}
#[cfg(test)]
mod tests {
    use parties_proto::media::video::{VideoCodecId, VideoFlags, VideoLayer};

    use super::*;

    fn limits(bitrate: u32, fps: u32, height: u32) -> VideoLimits {
        VideoLimits {
            max_bitrate_kbps: bitrate,
            max_frame_rate: fps,
            max_height: height,
            codec: 1,
            width: 1920,
            height: 1080,
        }
    }

    fn header(keyframe: bool, height: u16) -> VideoFrameHeader {
        VideoFrameHeader {
            frame_seq: 0,
            capture_ts_ms: 0,
            flags: if keyframe {
                VideoFlags::KEYFRAME
            } else {
                VideoFlags::EMPTY
            },
            layer: VideoLayer::BASE,
            codec: VideoCodecId::AV1,
            width: 1280,
            height,
        }
    }

    /// Runs one frame through both checks.
    fn frame(
        policer: &mut VideoPolicer,
        limits: VideoLimits,
        keyframe: bool,
        len: usize,
        now_us: i64,
    ) -> Result<(), LimitReason> {
        policer.check_header(&header(keyframe, 720), limits, now_us)?;
        policer.charge(len);
        Ok(())
    }

    #[test]
    fn a_publisher_within_its_bitrate_is_never_refused() {
        // 4000 kbit/s is 500 000 bytes/s: 30 frames of 16 000 bytes a second.
        let limits = limits(4000, 60, 1080);
        let mut policer = VideoPolicer::new(limits, 0);
        for index in 0..300_i64 {
            let keyframe = index % 60 == 0;
            let len = if keyframe { 120_000 } else { 14_000 };
            assert_eq!(
                frame(&mut policer, limits, keyframe, len, index * 33_333),
                Ok(())
            );
        }
    }

    #[test]
    fn a_publisher_over_its_bitrate_loses_the_excess_and_waits_for_a_keyframe() {
        let limits = limits(4000, u32::MAX, u32::MAX);
        let mut policer = VideoPolicer::new(limits, 0);
        let mut passed = 0_usize;
        let mut refused = 0_usize;
        // Ten seconds of four times the limit: 2 MB/s.
        for index in 0..300_i64 {
            let keyframe = index % 30 == 0;
            match frame(&mut policer, limits, keyframe, 66_000, index * 33_333) {
                Ok(()) => passed += 1,
                Err(reason) => {
                    assert_eq!(reason, LimitReason::Bitrate);
                    refused += 1;
                }
            }
        }
        // What passed is at most the burst and the tolerated rate over ten
        // seconds, (2 + 10) s of 625 000 bytes/s, and one frame.
        assert!(
            passed * 66_000 <= 12 * 625_000 + 66_000,
            "{passed} frames passed"
        );
        assert!(refused > 0);
        // A frame may overdraw the bucket; the next one waits for it to
        // refill, and after a refusal a delta frame is refused although
        // there is room again.
        let mut policer = VideoPolicer::new(limits, 0);
        assert_eq!(frame(&mut policer, limits, false, 2_000_000, 0), Ok(()));
        assert_eq!(
            frame(&mut policer, limits, false, 100, 1),
            Err(LimitReason::Bitrate)
        );
        assert_eq!(
            frame(&mut policer, limits, false, 100, 10_000_000),
            Err(LimitReason::Bitrate)
        );
        assert_eq!(frame(&mut policer, limits, true, 100, 10_000_000), Ok(()));
        assert_eq!(frame(&mut policer, limits, false, 100, 10_000_001), Ok(()));
    }

    #[test]
    fn the_frame_rate_is_a_bucket_of_one_second() {
        let limits = limits(u32::MAX, 30, u32::MAX);
        let mut policer = VideoPolicer::new(limits, 0);
        // 37 frames at once: the burst is 37.5 frames (30 times 5/4).
        for _ in 0..37 {
            assert_eq!(frame(&mut policer, limits, true, 10, 0), Ok(()));
        }
        assert_eq!(
            frame(&mut policer, limits, true, 10, 0),
            Err(LimitReason::FrameRate)
        );
        // A second later, there is room again.
        assert_eq!(frame(&mut policer, limits, true, 10, 1_000_000), Ok(()));
    }

    #[test]
    fn the_header_is_checked_against_the_role_and_the_announcement() {
        let limits = limits(u32::MAX, u32::MAX, 720);
        let mut policer = VideoPolicer::new(limits, 0);
        assert_eq!(policer.check_header(&header(true, 720), limits, 0), Ok(()));
        assert_eq!(
            policer.check_header(&header(true, 1080), limits, 0),
            Err(LimitReason::Height)
        );
        let small = VideoLimits {
            height: 480,
            max_height: u32::MAX,
            ..limits
        };
        assert_eq!(
            policer.check_header(&header(true, 720), small, 0),
            Err(LimitReason::Announced)
        );
        let other_codec = VideoLimits {
            codec: 3,
            max_height: u32::MAX,
            ..limits
        };
        assert_eq!(
            policer.check_header(&header(true, 720), other_codec, 0),
            Err(LimitReason::Announced)
        );
        assert_eq!(
            policer.check_header(&header(true, 720), VideoLimits::NONE, 0),
            Ok(())
        );
    }

    const SECOND: i64 = 1_000_000;

    fn report(count: u32, reason: LimitReason, last_frame_seq: u32) -> RefusalReport {
        RefusalReport {
            publisher: SessionId(7),
            track: TrackId(3),
            reason,
            count,
            last_frame_seq,
        }
    }

    #[test]
    fn the_first_refusal_is_reported_at_once_and_the_rest_once_a_second() {
        let mut reports = RefusalReports::default();
        let refused = |reports: &mut RefusalReports, reason, seq, now| {
            reports.refused(SessionId(7), TrackId(3), reason, seq, now)
        };
        // The first refusal of a track: told at once, with its reason.
        assert_eq!(
            refused(&mut reports, LimitReason::Bitrate, 10, 0),
            Some(report(1, LimitReason::Bitrate, 10))
        );
        // A publisher that goes on: thirty frames a second for a second,
        // delta frames of a track that waits for a keyframe. Nothing is
        // told until the interval is over.
        let mut due = Vec::new();
        for frame in 1..30_u32 {
            let now = i64::from(frame) * 33_333;
            assert_eq!(
                refused(&mut reports, LimitReason::Bitrate, 10 + frame, now),
                None
            );
            reports.due(now, &mut due);
            assert!(due.is_empty());
        }
        // Then all of them in one report, by the tick.
        reports.due(SECOND, &mut due);
        assert_eq!(due, [report(29, LimitReason::Bitrate, 39)]);
        due.clear();
        // Nothing waits: nothing is told, however long.
        reports.due(10 * SECOND, &mut due);
        assert!(due.is_empty());
        // After a quiet interval the next refusal is told at once again,
        // with the reason of the first frame of its span.
        assert_eq!(
            refused(&mut reports, LimitReason::FrameRate, 80, 10 * SECOND),
            Some(report(1, LimitReason::FrameRate, 80))
        );
        assert_eq!(
            refused(&mut reports, LimitReason::Height, 82, 10 * SECOND + 1),
            None
        );
        // Frames are read next to each other: an older number that is
        // counted later does not become the newest.
        assert_eq!(
            refused(&mut reports, LimitReason::Bitrate, 81, 10 * SECOND + 2),
            None
        );
        reports.due(11 * SECOND, &mut due);
        assert_eq!(due, [report(2, LimitReason::Height, 82)]);
        assert_eq!(reports.len(), 1);
    }

    #[test]
    fn a_flood_of_refusals_is_one_report_a_second_per_track() {
        let mut reports = RefusalReports::default();
        let mut told = Vec::new();
        // Ten seconds of a thousand refused frames a second on each of
        // three tracks, with a tick every 100 ms.
        for millisecond in 0..10_000_i64 {
            let now = millisecond * 1_000;
            for track in 1..=3_u32 {
                told.extend(reports.refused(
                    SessionId(u64::from(track)),
                    TrackId(track),
                    LimitReason::Bitrate,
                    u32::try_from(millisecond).expect("small"),
                    now,
                ));
            }
            if millisecond % 100 == 0 {
                reports.due(now, &mut told);
            }
        }
        reports.due(10 * SECOND, &mut told);
        // Ten or eleven reports per track, and every frame counted once.
        for track in 1..=3_u32 {
            let of_track: Vec<&RefusalReport> = told
                .iter()
                .filter(|report| report.track == TrackId(track))
                .collect();
            assert!(
                (10..=11).contains(&of_track.len()),
                "{} reports",
                of_track.len()
            );
            assert!(
                of_track
                    .iter()
                    .all(|report| report.publisher == SessionId(u64::from(track)))
            );
            let frames: u64 = of_track.iter().map(|report| u64::from(report.count)).sum();
            assert_eq!(frames, 10_000);
        }
        // One entry per track, whatever was refused.
        assert_eq!(reports.len(), 3);
        reports.retain(|track| track == TrackId(2));
        assert_eq!(reports.len(), 1);
        reports.retain(|_| false);
        assert!(reports.is_empty());
    }

    #[test]
    fn a_report_that_was_not_handed_over_is_kept() {
        let mut reports = RefusalReports::default();
        let first = reports
            .refused(SessionId(7), TrackId(3), LimitReason::FrameRate, 5, 0)
            .expect("the first refusal is reported at once");
        // The world's queue is full: the report goes back.
        reports.put_back(&first);
        // More is refused meanwhile, for another reason.
        let more = reports.refused(SessionId(7), TrackId(3), LimitReason::Bitrate, 6, 1_000);
        // Due at once, as one report with the reason of the first frame.
        assert_eq!(more, Some(report(2, LimitReason::FrameRate, 6)));
        // Put back again with nothing new: the next tick takes it.
        reports.put_back(&more.expect("a report"));
        let mut due = Vec::new();
        reports.due(2_000, &mut due);
        assert_eq!(due, [report(2, LimitReason::FrameRate, 6)]);
        // A report of a track that ended meanwhile is nobody's.
        reports.retain(|_| false);
        reports.put_back(&due[0]);
        assert!(reports.is_empty());
    }

    #[test]
    fn reasons_cross_the_wire_by_name() {
        let wire: Vec<i32> = LimitReason::ALL
            .iter()
            .map(|reason| reason.wire() as i32)
            .collect();
        assert_eq!(wire, [1, 2, 3, 4]);
    }

    #[test]
    fn reasons_have_distinct_indices_and_names() {
        for (index, reason) in LimitReason::ALL.iter().enumerate() {
            assert_eq!(reason.index(), index);
        }
        let names: std::collections::BTreeSet<_> = LimitReason::ALL
            .iter()
            .map(|reason| reason.name())
            .collect();
        assert_eq!(names.len(), LIMIT_REASONS);
    }
}
