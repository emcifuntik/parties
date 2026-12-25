//! The settings of a
//! [`VideoSendController`](super::VideoSendController) and their defaults.

use crate::video_common::{VIDEO_ADAPT_MIN_BITRATE, VIDEO_DEFAULT_BITRATE};

/// Admission: the longest queueing delay beyond the expected in-flight time,
/// in milliseconds: 120.
pub const SEND_QUEUE_BUDGET_MS: u32 = 120;

/// The most of a burst that is not held against the frames after it, as the
/// time it takes at the adapted bitrate, in milliseconds: 600. An encoder
/// keeps up to 8 finished frames, which are 533 ms of a source of 15 a
/// second.
pub const SEND_BURST_MS: u32 = 600;

/// The standing queue (the minimum of a window) that counts as congestion, in
/// milliseconds: 100.
///
/// It is measured beyond the expected in-flight time, so it still contains
/// the peer's acknowledgement delay and the send granularity (a frame is
/// queued whole), which never drain: a smaller value reads a healthy link
/// as congested, at any bitrate, and walks the stream down to the floor.
pub const SEND_CONGESTION_QUEUE_MS: u32 = 100;

/// The share of frames skipped by admission in a window that counts as
/// congestion: more than 0.2.
pub const SEND_ADMISSION_DROP_RATIO: f64 = 0.2;

/// The length of an evaluation window, in milliseconds: 500.
pub const SEND_WINDOW_MS: u32 = 500;

/// How many congested windows in a row lower the bitrate: 2.
pub const SEND_CONGESTED_WINDOWS: u32 = 2;

/// How many clean windows in a row raise the bitrate: 2, that is 1 s.
pub const SEND_CLEAN_WINDOWS: u32 = 2;

/// The factor of a decrease: 0.85.
pub const SEND_DECREASE_FACTOR: f64 = 0.85;

/// A decrease goes at least this far below the measured goodput: 0.9 of it.
pub const SEND_GOODPUT_FACTOR: f64 = 0.9;

/// The factor of an increase: 1.10.
pub const SEND_INCREASE_FACTOR: f64 = 1.10;

/// The round-trip time assumed until the first connection statistics, in
/// microseconds: 50 ms.
pub const SEND_DEFAULT_RTT_US: u32 = 50_000;

/// Bitrate updates are never published faster than this, in milliseconds: 500.
pub const SEND_MIN_RECONFIGURE_MS: u32 = 500;

/// Bitrate updates smaller than this share of the published bitrate are not
/// published: 0.10.
pub const SEND_MIN_RECONFIGURE_DELTA: f64 = 0.10;

/// The base round-trip time is the minimum over two blocks of this length, in
/// microseconds: 5 s.
pub const SEND_RTT_BLOCK_US: i64 = 5_000_000;

/// How many round trips of extra in-flight time a loss ratio of 1 would add:
/// 30, so 3 % of loss adds about one.
pub const SEND_LOSS_RTTS_PER_UNIT_LOSS: f64 = 30.0;

/// The most round trips loss adds to the in-flight time: 1.5, for 2.5 in all.
pub const SEND_MAX_LOSS_RTTS: f64 = 1.5;

/// The settings of a [`VideoSendController`](super::VideoSendController).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoSendControllerConfig {
    /// The user's ceiling, in bits per second. 0 is raised to 1.
    pub target_bitrate_bps: u32,
    /// The floor of the adaptation, in bits per second. A target below it
    /// lowers the floor to the target.
    pub min_bitrate_bps: u32,
    /// Admission: the longest queueing delay beyond the expected in-flight
    /// time, in milliseconds.
    pub queue_budget_ms: u32,
    /// The standing queue (window minimum) that counts as congestion, in
    /// milliseconds.
    pub congestion_queue_ms: u32,
    /// The share of frames skipped by admission that counts as congestion.
    pub admission_drop_ratio: f64,
    /// The length of an evaluation window, in milliseconds. 0 is raised to
    /// 1.
    pub window_ms: u32,
    /// Congested windows in a row before a decrease. 0 is raised to 1.
    pub congested_windows: u32,
    /// Clean windows in a row before an increase. 0 is raised to 1.
    pub clean_windows: u32,
    /// The factor of a decrease.
    pub decrease_factor: f64,
    /// A decrease goes at least this far below the measured goodput.
    pub goodput_factor: f64,
    /// The factor of an increase.
    pub increase_factor: f64,
    /// The round-trip time used until the first connection statistics
    /// arrive, in microseconds.
    pub default_rtt_us: u32,
    /// Never publish bitrate updates faster than this, in milliseconds.
    pub min_reconfigure_ms: u32,
    /// Never publish bitrate updates smaller than this share of the
    /// published bitrate.
    pub min_reconfigure_delta: f64,
}

impl Default for VideoSendControllerConfig {
    fn default() -> Self {
        Self {
            target_bitrate_bps: VIDEO_DEFAULT_BITRATE,
            min_bitrate_bps: VIDEO_ADAPT_MIN_BITRATE,
            queue_budget_ms: SEND_QUEUE_BUDGET_MS,
            congestion_queue_ms: SEND_CONGESTION_QUEUE_MS,
            admission_drop_ratio: SEND_ADMISSION_DROP_RATIO,
            window_ms: SEND_WINDOW_MS,
            congested_windows: SEND_CONGESTED_WINDOWS,
            clean_windows: SEND_CLEAN_WINDOWS,
            decrease_factor: SEND_DECREASE_FACTOR,
            goodput_factor: SEND_GOODPUT_FACTOR,
            increase_factor: SEND_INCREASE_FACTOR,
            default_rtt_us: SEND_DEFAULT_RTT_US,
            min_reconfigure_ms: SEND_MIN_RECONFIGURE_MS,
            min_reconfigure_delta: SEND_MIN_RECONFIGURE_DELTA,
        }
    }
}
