//! Wrap-safe comparison of frame sequence numbers, and the bitrate and
//! keyframe constants of the video plane.
//!
//! Policy, not wire format: the wire format is in `parties-proto`.

/// Whether sequence number `a` is newer than `b`, across the wrap of the
/// 32-bit counter.
///
/// `a` is newer when it is 1 to 2^31 - 1 steps ahead of `b`. Two numbers
/// exactly 2^31 apart are each "not newer" than the other.
#[must_use]
pub const fn video_seq_newer(a: u32, b: u32) -> bool {
    video_seq_distance(a, b) > 0
}

/// How many steps `a` is ahead of `b` (negative: behind), across the wrap of
/// the 32-bit counter.
#[must_use]
pub const fn video_seq_distance(a: u32, b: u32) -> i32 {
    a.wrapping_sub(b).cast_signed()
}

/// The highest bitrate of a video track, in bits per second: 50 Mbps, for 2160
/// lines at 60 frames a second.
pub const VIDEO_MAX_BITRATE: u32 = 50_000_000;

/// The bitrate of a video track unless the user chooses another, in bits per
/// second: 2 Mbps.
pub const VIDEO_DEFAULT_BITRATE: u32 = 2_000_000;

/// The lowest bitrate the user can choose, in bits per second: 200 kbps.
pub const VIDEO_MIN_BITRATE: u32 = 200_000;

/// The floor of automatic congestion adaptation, in bits per second: 800 kbps.
/// Below it a 1080p screen share is unreadable, so the sender drops frames
/// instead of going lower.
pub const VIDEO_ADAPT_MIN_BITRATE: u32 = 800_000;

/// The encoders' own keyframe interval in milliseconds: 120 s. A safety net
/// only: keyframes are sent on request.
pub const VIDEO_KEYFRAME_INTERVAL_MS: u32 = 120_000;

/// The shortest time between two keyframes a publisher forces on request, in
/// milliseconds: 1 s. A keyframe takes more than a round trip to land on a
/// lossy path; forcing them faster only replaces one keyframe in flight with
/// the next, for every viewer.
pub const VIDEO_KEYFRAME_REQUEST_COOLDOWN_MS: u32 = 1000;
