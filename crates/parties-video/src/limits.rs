//! Every queue, pool, buffer and rate of the crate, with what happens when
//! it is reached (`docs/rust-rewrite/02-target-architecture.md` section 10,
//! "Every buffer has an owner and a bound").
//!
//! The bounds of the ported flow control live with it in `parties-media`
//! (the reorder buffer: [`parties_media::REORDER_MAX_HELD_FRAMES`] frames and
//! [`parties_media::REORDER_MAX_BYTES`]; the playout queue:
//! [`parties_media::MAX_PENDING_FRAMES`]) and those of the codecs in
//! `parties-encdec` ([`parties_encdec::limits`]). The ones here are the
//! pipelines' own.
//!
//! | Bound | Value | When it is reached |
//! |---|---|---|
//! | [`CAPTURE_SLOT_FRAMES`] | 1 | The newer captured frame replaces the older one, which is counted as [`SendDrop::Superseded`](crate::stats::SendDrop::Superseded) |
//! | [`MIN_FPS`], [`MAX_FPS`] | 1, 120 | A requested frame rate outside is clamped |
//! | [`MIN_ENCODE_DIMENSION`] | 64 | A smaller encode size is raised to it; a captured frame smaller than it is dropped as [`SendDrop::TooSmall`](crate::stats::SendDrop::TooSmall) |
//! | [`ENCODE_TICK`] | 10 ms | The encode thread wakes at least this often to tick the send controller |
//! | [`ENCODER_REINIT_MIN_INTERVAL_US`] | 2 s | An encoder that asks to be made anew for a bitrate change waits until then |
//! | [`ENCODER_RETRY_INTERVAL_US`] | 1 s | After a failed encoder creation, frames are dropped ([`SendDrop::NoEncoder`](crate::stats::SendDrop::NoEncoder)) until then |
//! | [`MAX_CONSECUTIVE_ENCODE_FAILURES`] | 10 | The encoder is dropped and made anew from the software codecs |
//! | [`SCALE_POOL_TARGETS`](crate::scale::SCALE_POOL_TARGETS), [`MAX_CONSECUTIVE_SCALE_FAILURES`](crate::scale::MAX_CONSECUTIVE_SCALE_FAILURES) | 4, 10 | The GPU scaler writes its oldest target again; the scaler is given up and frames on the GPU go at their captured size ([`crate::scale`]) |
//! | [`PREVIEW_MAX_WIDTH`](crate::preview::PREVIEW_MAX_WIDTH) x [`PREVIEW_MAX_HEIGHT`](crate::preview::PREVIEW_MAX_HEIGHT), [`PREVIEW_MAX_FPS`](crate::preview::PREVIEW_MAX_FPS) | 1280 x 720, 15 | The user's own preview of a capture on the GPU is read back no larger and no more often ([`crate::preview`]) |
//! | [`PREVIEW_READBACK_SLOTS`](crate::preview::PREVIEW_READBACK_SLOTS), [`PREVIEW_POOL_BUFFERS`](crate::preview::PREVIEW_POOL_BUFFERS) | 2, 3 | A frame is not submitted while both staging buffers wait for the GPU; a read-back picture is dropped while every buffer of the pool is out; both counted ([`PreviewStats`](crate::preview::PreviewStats)) |
//! | [`REFUSAL_HOLD_US`](crate::refusal::REFUSAL_HOLD_US), [`REFUSAL_HOLD_MAX_US`](crate::refusal::REFUSAL_HOLD_MAX_US), [`REFUSAL_PROBE_US`](crate::refusal::REFUSAL_PROBE_US) | 1 s, 4 s, 2 s | After the server refused a frame for a limit nothing is sent for the hold ([`SendDrop::LimitHold`](crate::stats::SendDrop::LimitHold)), then one keyframe; a refusal within the probe time after it doubles the next hold, up to the longest |
//! | [`RECEIVE_EVENT_QUEUE`] | 512 | A transport event beyond it is dropped and counted ([`ReceiveDrop::EventQueueFull`](crate::stats::ReceiveDrop::EventQueueFull)); the reorder buffer then sees a gap |
//! | [`ROUTER_TICK_US`] | 5 ms | How often the router expires gaps and retries keyframe requests |
//! | [`ROUTER_POLL_STEP`] | 1 ms | The longest the router thread sleeps while a deadline is near |
//! | [`DECODE_BACKLOG_WARNING_FRAMES`], [`DECODE_BACKLOG_HARD_LIMIT_FRAMES`], [`DECODE_BACKLOG_MAX_AGE_US`] | 10, 60, 500 ms | The decode backlog rules of the C++ ([`decode_backlog`](crate::receive::decode_backlog)) |
//! | [`DECODE_QUEUE_MAX_FRAMES`] | 120 | The queue is flushed and a keyframe is requested ([`ReceiveDrop::DecodeQueueFull`](crate::stats::ReceiveDrop::DecodeQueueFull)) |
//! | [`MAX_PICTURE_QUEUE`] | 1024 | A larger capacity asked for is clamped; a full queue drops its oldest picture ([`ReceiveDrop::PictureQueueFull`](crate::stats::ReceiveDrop::PictureQueueFull)) |
//! | [`STATS_INTERVAL_US`] | 250 ms | Statistics are published at most this often |
//! | [`RATE_WINDOW_US`] | 1 s | Rates (frames and bits per second) are counted over this window |
//! | [`FREEZE_US`] | 100 ms | A gap between two pictures this long is a freeze |
//! | [`MAX_SOURCE_WAIT`] | 100 ms | The longest a capture thread waits on its source before it looks at its stop flag |
//! | [`MAX_SHARE_TARGETS`] | 256 | Enumeration lists at most this many screens, windows or cameras of each kind |

use core::time::Duration;

/// How many captured frames wait for the encoder: one. The capture side
/// never waits; a newer frame replaces the one the encoder has not taken
/// yet ("latest frame wins", `02-target-architecture.md` section 6).
pub const CAPTURE_SLOT_FRAMES: usize = 1;

/// The lowest frame rate a pipeline is asked for.
pub const MIN_FPS: u32 = 1;

/// The highest frame rate a pipeline is asked for.
pub const MAX_FPS: u32 = 120;

/// The smallest side of an encoded picture, in pixels: 64, as the C++
/// (`if (tex_w < 64) tex_w = 64`, and captured frames below it are not
/// sent).
pub const MIN_ENCODE_DIMENSION: u32 = 64;

/// The longest the encode thread waits for a frame before it ticks the send
/// controller anyway.
pub const ENCODE_TICK: Duration = Duration::from_millis(10);

/// An encoder that asks to be made anew for a bitrate change
/// ([`VideoEncoder::needs_reinit`](parties_encdec::VideoEncoder::needs_reinit))
/// is made anew at most this often, in microseconds: 2 s, as the C++ encode
/// loop, so that a swinging controller cannot thrash it.
pub const ENCODER_REINIT_MIN_INTERVAL_US: i64 = 2_000_000;

/// After an encoder could not be made, the next attempt waits this long, in
/// microseconds: 1 s. Frames in between are dropped.
pub const ENCODER_RETRY_INTERVAL_US: i64 = 1_000_000;

/// Encode errors in a row (other than a lost device) after which the encoder
/// is dropped and made anew from the software codecs.
pub const MAX_CONSECUTIVE_ENCODE_FAILURES: u32 = 10;

/// How many transport events (frame started, complete, aborted) wait for a
/// receive pipeline's router thread.
pub const RECEIVE_EVENT_QUEUE: usize = 512;

/// How often the router expires the gaps of its reorder buffer and retries
/// keyframe requests, in microseconds: 5 ms, as the C++ viewer's ticker.
pub const ROUTER_TICK_US: i64 = 5_000;

/// The longest the router thread sleeps between two looks at its events
/// while a deadline is near. Condition-variable timeouts on Windows follow
/// the 15.6 ms system timer; a sleep follows the high-resolution timer.
pub const ROUTER_POLL_STEP: Duration = Duration::from_millis(1);

/// A decode queue longer than this is trimmed to its newest keyframe
/// (`kVideoDecodeBacklogWarningFrames`, `video_decode_backlog.h`).
pub const DECODE_BACKLOG_WARNING_FRAMES: usize = 10;

/// A contiguous delta chain longer than this (one second at 60 fps) is a
/// sustained overload: flush and resynchronise at a keyframe
/// (`kVideoDecodeBacklogHardLimitFrames`).
pub const DECODE_BACKLOG_HARD_LIMIT_FRAMES: usize = 60;

/// Once the oldest queued frame has waited this long, in microseconds, the
/// picture is visibly behind (`kVideoDecodeBacklogMaxAgeUs`).
pub const DECODE_BACKLOG_MAX_AGE_US: i64 = 500_000;

/// The decode queue never holds more frames than this. The rules above keep
/// it far shorter while the decoder makes progress; this bound holds when
/// it does not (a decoder stuck in its first keyframe).
pub const DECODE_QUEUE_MAX_FRAMES: usize = 2 * DECODE_BACKLOG_HARD_LIMIT_FRAMES;

/// The largest picture queue a receive pipeline keeps for a consumer that
/// wants every picture (tests, recording). The display reads the latest
/// picture slot instead.
pub const MAX_PICTURE_QUEUE: usize = 1024;

/// Statistics are published at most this often, in microseconds.
pub const STATS_INTERVAL_US: i64 = 250_000;

/// Rates are counted over windows of this length, in microseconds.
pub const RATE_WINDOW_US: i64 = 1_000_000;

/// A gap between two pictures of a stream this long, in microseconds, is a
/// freeze: 100 ms, `DiagnosticsRecorder::FREEZE_US` of the C++.
pub const FREEZE_US: i64 = 100_000;

/// The longest a capture thread waits on its source before it looks at its
/// stop flag again.
pub const MAX_SOURCE_WAIT: Duration = Duration::from_millis(100);

/// Enumeration lists at most this many targets of each kind.
pub const MAX_SHARE_TARGETS: usize = 256;
