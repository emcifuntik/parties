//! The role limits on forwarded video (`docs/rust-rewrite/06-server-design.md`
//! section 6.2, `docs/rust-rewrite/05-permissions.md` on `RoleLimits`).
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
//! | Frame rate | The arrival of frames | [`LimitReason::FrameRate`]: over `max_video_fps` by more than [`VIDEO_FRAME_RATE_TOLERANCE`], with a burst of one second |
//! | Bitrate | The lengths of the frames that passed | [`LimitReason::Bitrate`]: over `max_video_bitrate` by more than [`VIDEO_BITRATE_TOLERANCE`], with a burst of [`VIDEO_BITRATE_WINDOW`] |
//!
//! Every check is made on the frame header, before the payload is read.
//! A refused frame's stream is stopped with `LIMIT_EXCEEDED`, and each
//! refusal is counted by reason. The frames that follow a refusal depend on
//! a frame the viewers never got, so every delta frame is refused (under
//! the same reason) until a keyframe passes.
//!
//! How the publisher learns of it: the stop is the protocol's signal for a
//! refused stream (`docs/rust-rewrite/03-protocol-v2.md` section 2.4,
//! `LIMIT_EXCEEDED`). QUIC delivers it only while the frame is not yet
//! acknowledged whole; a small frame that arrived whole before the server
//! looked at it is acknowledged, and its publisher sees nothing but the
//! viewers' keyframe requests. A signal the publisher always gets needs a
//! field in the protocol (a count of refused frames in `LinkReportResult`,
//! for example); this crate does not change the protocol.
//!
//! What needs the client's cooperation: the server cannot make an encoder
//! lower its rate, only refuse what is over it. A publisher that is told
//! `LIMIT_EXCEEDED` should lower its target and send a keyframe; one that
//! changes its size or codec announces it with `UpdateTrack` before the
//! first frame of the new kind. A publisher that does neither only loses
//! its own frames: nothing over the limit reaches a viewer.

use parties_proto::media::video::VideoFrameHeader;

use crate::routing::VideoLimits;

use super::limits::{VIDEO_BITRATE_TOLERANCE, VIDEO_BITRATE_WINDOW, VIDEO_FRAME_RATE_TOLERANCE};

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
            self.frames.refill(per_second, MICROS, now_us);
            if self.frames.level < MICROS {
                return Err(self.refuse(LimitReason::FrameRate));
            }
            self.frames.charge(1, per_second, MICROS);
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
