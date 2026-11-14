//! The media-transport logic of Parties 2.0.
//!
//! A faithful port of the pure media-transport logic of the C++ client and
//! server (`docs/rust-rewrite/10-migration-plan.md` section 4). This
//! behaviour was tuned against real networks, so it is ported, not
//! reinvented: the same decisions for the same inputs, the same constants,
//! and the C++ tests carried over case by case
//! (`docs/rust-rewrite/03-protocol-v2.md` section 6.4;
//! `docs/video-pipeline.md`, "Transport and latency", describes the C++).
//!
//! | Module | C++ unit | What it holds |
//! |---|---|---|
//! | [`video_common`] | `common/include/parties/video_common.h` | Wrap-safe sequence comparison, bitrate and keyframe constants |
//! | [`datagram_backlog`] | `common/include/parties/datagram_backlog.h` | The gate that keeps real-time datagrams from piling up in the send queue |
//! | [`video_backlog`] | `common/include/parties/video_backlog.h` | The server's per-viewer byte budget and forwarding gate; token bucket, rate estimator, coalescer |
//! | [`video_frame_reorder`] | `video_frame_reorder.h`, `common/src/video_frame_reorder.cpp` | The reorder buffer for frames of per-frame streams |
//! | [`video_playout`] | `video_playout.h`, `common/src/video_playout.cpp` | The playout (jitter) clock |
//! | [`video_receive_router`] | `video_receive_router.h`, `common/src/video_receive_router.cpp` | The viewer's reorder buffers, keyframe-request pacing and playout queue |
//! | [`video_send_controller`] | `video_send_controller.h`, `common/src/video_send_controller.cpp` | The publisher's admission and bitrate adaptation |
//!
//! The mixer logic that `docs/rust-rewrite/02-target-architecture.md`
//! section 3 also lists for this crate is not here yet; it comes with the
//! audio work.
//!
//! # Shape
//!
//! Everything here is a plain value or a pure function
//! (`docs/rust-rewrite/02-target-architecture.md` section 2, principle 4):
//!
//! - **No clock.** Time is an argument: `now_us`, a reading of a monotonic
//!   clock in microseconds, as an `i64`. All readings given to one value
//!   come from the same clock. Any reading is an ordinary instant, 0 and
//!   negative ones included.
//! - **No threads, locks or atomics.** Every type is owned by its caller
//!   and mutated through `&mut self`. Where the C++ type was shared
//!   between threads, the module documentation says who called what, and
//!   the locking, or better the single owning task, is the caller's.
//! - **No I/O and no logging.** What a type decides goes to a sink the
//!   caller passes in ([`ReorderSink`], [`VideoReceiveSink`]) or comes back
//!   as the return value.
//! - **No panics.** No input makes a function here panic, and nothing here
//!   is `unsafe`.
//! - **Bounded.** Every queue has a bound that is checked as it grows; the
//!   module documentation of each type says what allocates and when.
//!
//! # Where the port differs from the C++ on purpose
//!
//! For every input the C++ tests cover, and for every input within the
//! contract of the C++ (a clock that reads neither 0 nor less, arithmetic
//! that does not overflow), the decisions are the same. The differences
//! are outside that contract:
//!
//! - **"Never" is an `Option`, not a time.** The C++ uses a clock reading
//!   of 0 (and -1 in one place) for "never happened" or "no deadline", and
//!   so needs a clock that never reads that value
//!   (`server/src/server.cpp`: "which steady_clock never yields"). Here
//!   such state is an `Option`, so a clock may start at 0.
//! - **Arithmetic that is undefined in C++ is defined here.** Signed
//!   overflow of times and byte counts saturates. A conversion from a
//!   floating-point number that does not fit the integer saturates, and
//!   one from a value that is not a number gives 0. Unsigned counters wrap,
//!   as they do in C++.
//! - **1.4 wire details are the 2.0 ones.** A stream is named by its
//!   [`TrackId`](parties_proto::ids::TrackId), not by a user id with the
//!   source packed into its top bits. The frame header is the 16-byte
//!   [`VideoFrameHeader`](parties_proto::media::VideoFrameHeader), in
//!   which the capture time is always present.
//!
//! Where the C++ does something questionable inside its contract, the port
//! does the same and the documentation of the item says so.
//!
//! # Tests
//!
//! | File in `tests/` | What it holds |
//! |---|---|
//! | `datagram_backlog.rs`, `video_backlog.rs`, `video_frame_reorder.rs`, `video_receive_router.rs`, `video_send_controller.rs` | The C++ tests of the same names (`tests/*_test.cpp`), case by case, each under the name of its C++ function; then cases for paths the C++ tests leave uncovered |
//! | `properties.rs` | Property tests: wrap-safe sequence comparison, bounds and order of the reorder buffer, limits of the send controller, caps of the gates |
//! | `extremes.rs` | Nothing panics at the ends of every integer |
//! | `differential.rs` | The port against the compiled C++, on random scripts. Ignored by default: it needs a driver built from the C++ tree |
//!
//! # Example
//!
//! A reorder buffer puts frames that finished out of order back in order:
//!
//! ```
//! use parties_media::{ReorderSink, VideoFrameReorderBuffer};
//! use parties_proto::media::{VideoCodecId, VideoFlags, VideoFrameHeader, VideoLayer};
//!
//! /// Takes what the buffer decides.
//! #[derive(Default)]
//! struct Decoder {
//!     decoded: Vec<u32>,
//!     keyframe_requests: u32,
//! }
//!
//! impl ReorderSink<Vec<u8>> for Decoder {
//!     fn deliver(&mut self, header: &VideoFrameHeader, _frame: Vec<u8>) {
//!         self.decoded.push(header.frame_seq);
//!     }
//!
//!     fn lost(&mut self, _first_missing_seq: u32) {
//!         self.keyframe_requests += 1;
//!     }
//! }
//!
//! let header = |frame_seq, keyframe| VideoFrameHeader {
//!     frame_seq,
//!     capture_ts_ms: frame_seq * 16,
//!     flags: if keyframe { VideoFlags::KEYFRAME } else { VideoFlags::EMPTY },
//!     layer: VideoLayer::BASE,
//!     codec: VideoCodecId::AV1,
//!     width: 1920,
//!     height: 1080,
//! };
//!
//! let mut buffer = VideoFrameReorderBuffer::default();
//! let mut decoder = Decoder::default();
//! // The clock: microseconds, from wherever the caller counts.
//! let now_us = 0;
//!
//! buffer.on_frame(&header(10, true), vec![0; 900], now_us, &mut decoder);
//! // Frame 12 finished before frame 11, which lost a packet: it is held.
//! buffer.on_frame(&header(12, false), vec![0; 300], now_us + 16_000, &mut decoder);
//! assert_eq!(decoder.decoded, [10]);
//! // 150 ms is the shortest hold: nothing is given up yet.
//! buffer.poll(now_us + 100_000, &mut decoder);
//! assert_eq!(decoder.keyframe_requests, 0);
//! // The retransmission arrives, and both frames go to the decoder.
//! buffer.on_frame(&header(11, false), vec![0; 300], now_us + 120_000, &mut decoder);
//! assert_eq!(decoder.decoded, [10, 11, 12]);
//! ```

#![warn(missing_docs)]

pub mod datagram_backlog;
pub mod video_backlog;
pub mod video_common;
pub mod video_frame_reorder;
pub mod video_playout;
pub mod video_receive_router;
pub mod video_send_controller;

pub use datagram_backlog::{
    DATAGRAM_BACKLOG_HOLDOFF_US, DATAGRAM_BACKLOG_MAX_DELAY_US, DATAGRAM_BACKLOG_MAX_QUEUED_CLIENT,
    DATAGRAM_BACKLOG_MAX_QUEUED_SERVER, DatagramBacklogLimits, DatagramSendBacklog,
};
pub use video_backlog::{
    Coalescer, RateEstimator, TokenBucket, VIDEO_BACKLOG_BURST_QUEUE_SECONDS,
    VIDEO_BACKLOG_DEFAULT_RTT_US, VIDEO_BACKLOG_LOSS_PERMILLE_PER_RTT, VIDEO_BACKLOG_MAX_LOSS_RTTS,
    VIDEO_BACKLOG_MAX_RTT_US, VIDEO_BACKLOG_MAX_THRESHOLD_BYTES, VIDEO_BACKLOG_MIN_THRESHOLD_BYTES,
    VIDEO_BACKLOG_QUEUE_SECONDS, VIDEO_BACKLOG_RTT_FACTOR, ViewerGateDecision, ViewerVideoGate,
    video_backlog_threshold_bytes, video_backlog_threshold_bytes_loss_aware,
    video_backlog_threshold_bytes_rtt,
};
pub use video_common::{
    VIDEO_ADAPT_MIN_BITRATE, VIDEO_DEFAULT_BITRATE, VIDEO_KEYFRAME_INTERVAL_MS,
    VIDEO_KEYFRAME_REQUEST_COOLDOWN_MS, VIDEO_MAX_BITRATE, VIDEO_MIN_BITRATE, video_seq_distance,
    video_seq_newer,
};
pub use video_frame_reorder::{
    KEYFRAME_IN_FLIGHT_TRUST_HOLDS, KEYFRAME_IN_FLIGHT_TRUST_MIN_US, MAX_ABORTED_TRACKED,
    REORDER_HOLD_EXTRA_MS, REORDER_MAX_BYTES, REORDER_MAX_HELD_FRAMES, REORDER_MAX_HOLD_MS,
    REORDER_MIN_HOLD_MS, REORDER_RTT_HOLD_FACTOR, ReorderSink, VideoFrameReorderBuffer,
    VideoFrameReorderConfig,
};
pub use video_playout::{
    PLAYOUT_DECAY_MS_PER_S, PLAYOUT_MAX_DELAY_MS, PLAYOUT_PERCENTILE, PLAYOUT_WINDOW_MS,
    VideoPlayoutClock, VideoPlayoutConfig,
};
pub use video_receive_router::{
    KEYFRAME_REQUEST_BASE_BACKOFF_MS, KEYFRAME_REQUEST_MAX_BACKOFF_MS, MAX_PENDING_FRAMES,
    VideoReceiveRouter, VideoReceiveRouterConfig, VideoReceiveSink, VideoReceiveStats,
};
pub use video_send_controller::{
    ConnectionStatsSample, SEND_ADMISSION_DROP_RATIO, SEND_CLEAN_WINDOWS, SEND_CONGESTED_WINDOWS,
    SEND_CONGESTION_QUEUE_MS, SEND_DECREASE_FACTOR, SEND_DEFAULT_RTT_US, SEND_GOODPUT_FACTOR,
    SEND_INCREASE_FACTOR, SEND_LOSS_RTTS_PER_UNIT_LOSS, SEND_MAX_LOSS_RTTS,
    SEND_MIN_RECONFIGURE_DELTA, SEND_MIN_RECONFIGURE_MS, SEND_QUEUE_BUDGET_MS, SEND_RTT_BLOCK_US,
    SEND_WINDOW_MS, VideoSendController, VideoSendControllerConfig, VideoSendStats,
};
