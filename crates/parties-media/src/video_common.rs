//! Wrap-safe comparison of frame sequence numbers, and the bitrate and
//! keyframe constants of the video plane.
//!
//! Port of the parts of `common/include/parties/video_common.h` that are
//! policy, not wire format. The wire format of 2.0 is in `parties-proto`:
//!
//! | `video_common.h` | In 2.0 |
//! |---|---|
//! | `VideoFrameHeader` (14 bytes) | [`parties_proto::media::VideoFrameHeader`] (16 bytes: a `layer` byte and a reserved byte were added) |
//! | `VideoCodecId` | [`parties_proto::media::VideoCodecId`], same numbers |
//! | `VIDEO_FLAG_KEYFRAME` (bit 0) | [`parties_proto::media::VideoFlags::KEYFRAME`], same bit |
//! | `VIDEO_FLAG_CAPTURE_TIME` (bit 1) | Dropped: `capture_ts_ms` always holds the capture time. Bit 1 now means "discardable" |
//! | `VIDEO_FRAME_MAX_BYTES` (4 MiB) | [`parties_proto::limits::MAX_VIDEO_FRAME_STREAM_LEN`], same value |
//! | `VIDEO_FRAME_MAX_PAYLOAD_BYTES` (4 MiB - 5) | Dropped: the 2.0 server forwards the publisher's bytes unchanged, so there is no forwarding prefix to leave room for |
//! | `VIDEO_NONCE_HIGH_BIT` | Dropped: media is encrypted by QUIC only |

/// Whether sequence number `a` is newer than `b`, across the wrap of the
/// 32-bit counter (`video_seq_newer`, `video_common.h`).
///
/// `a` is newer when it is 1 to 2^31 - 1 steps ahead of `b`. Two numbers
/// exactly 2^31 apart are each "not newer" than the other.
#[must_use]
pub const fn video_seq_newer(a: u32, b: u32) -> bool {
    video_seq_distance(a, b) > 0
}

/// How many steps `a` is ahead of `b` (negative: behind), across the wrap
/// of the 32-bit counter (`video_seq_distance`, `video_common.h`).
#[must_use]
pub const fn video_seq_distance(a: u32, b: u32) -> i32 {
    a.wrapping_sub(b).cast_signed()
}

/// The highest bitrate of a video track, in bits per second: 50 Mbps. The
/// C++ client stops at 20 (`VIDEO_MAX_BITRATE`, `video_common.h`), which is
/// little for 2160 lines at 60 frames a second.
pub const VIDEO_MAX_BITRATE: u32 = 50_000_000;

/// The bitrate of a video track unless the user chooses another, in bits
/// per second: 2 Mbps (`VIDEO_DEFAULT_BITRATE`, `video_common.h`).
pub const VIDEO_DEFAULT_BITRATE: u32 = 2_000_000;

/// The lowest bitrate the user can choose, in bits per second: 200 kbps
/// (`VIDEO_MIN_BITRATE`, `video_common.h`).
pub const VIDEO_MIN_BITRATE: u32 = 200_000;

/// The floor of automatic congestion adaptation, in bits per second:
/// 800 kbps (`VIDEO_ADAPT_MIN_BITRATE`, `video_common.h`). Below it a 1080p
/// screen share is unreadable, so the sender drops frames instead of going
/// lower.
pub const VIDEO_ADAPT_MIN_BITRATE: u32 = 800_000;

/// The encoders' own keyframe interval in milliseconds: 120 s
/// (`VIDEO_KEYFRAME_INTERVAL_MS`, `video_common.h`). A safety net only:
/// keyframes are sent on request.
pub const VIDEO_KEYFRAME_INTERVAL_MS: u32 = 120_000;

/// The shortest time between two keyframes a publisher forces on request,
/// in milliseconds: 1 s (`VIDEO_KEYFRAME_REQUEST_COOLDOWN_MS`,
/// `video_common.h`). A keyframe takes more than a round trip to land on a
/// lossy path; forcing them faster only replaces one keyframe in flight
/// with the next, for every viewer.
pub const VIDEO_KEYFRAME_REQUEST_COOLDOWN_MS: u32 = 1000;
