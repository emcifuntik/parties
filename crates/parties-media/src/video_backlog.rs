//! The server's per-viewer video backlog policy, and three small rate
//! helpers.
//!
//! Port of `common/include/parties/video_backlog.h`. Everything here is a
//! pure helper with no transport dependency.
//!
//! Root cause of the "slow motion" bug: video was written to a reliable
//! QUIC stream with no accounting, so when a link carried less than the
//! encoder produced the queue grew without bound and every frame arrived
//! late. The fix is to measure the bytes queued and in flight per viewer
//! (written minus acknowledged) and to drop **whole frames** for that
//! viewer once the backlog exceeds a rate-relative threshold. After a drop
//! the viewer needs a keyframe before it can use anything else.
//!
//! | Item | What it is |
//! |---|---|
//! | [`video_backlog_threshold_bytes_loss_aware`] | The byte budget the server uses |
//! | [`video_backlog_threshold_bytes_rtt`], [`video_backlog_threshold_bytes`] | Its two simpler forms |
//! | [`ViewerVideoGate`] | Forward or drop, per viewer and track |
//! | [`TokenBucket`] | Rate limit of keyframe requests per session |
//! | [`RateEstimator`] | A track's send rate, which feeds the threshold |
//! | [`Coalescer`] | One keyframe request to the publisher per interval |
//!
//! # Time
//!
//! `now_us` is a reading of a monotonic clock in microseconds. The C++
//! helpers use the reading 0 for "never" and so need a clock that never
//! yields it (`server/src/server.cpp`, `now_us`). The port keeps "never" in
//! an `Option`, so every reading is an ordinary instant; for every reading
//! other than 0 the decisions are the same.
//!
//! # Who calls what
//!
//! None of these types is thread-safe, in C++ as here. The C++ server
//! mutates a gate only under its subscriptions lock; here the owner of the
//! track forwarder owns the gates.

use parties_proto::limits::RateLimit;

/// The smallest byte budget toward one viewer: 64 KiB
/// (`VIDEO_BACKLOG_MIN_THRESHOLD_BYTES`, `video_backlog.h`). Very low rates
/// must not degenerate into seconds of queue.
pub const VIDEO_BACKLOG_MIN_THRESHOLD_BYTES: i64 = 64 * 1024;

/// The largest byte budget toward one viewer: 2 MiB
/// (`VIDEO_BACKLOG_MAX_THRESHOLD_BYTES`, `video_backlog.h`). Very high
/// rates keep a bounded queue.
pub const VIDEO_BACKLOG_MAX_THRESHOLD_BYTES: i64 = 2 * 1024 * 1024;

/// The queue allowance of the two simpler forms, in seconds of the viewer's
/// rate: 250 ms (`VIDEO_BACKLOG_QUEUE_SECONDS`, `video_backlog.h`).
pub const VIDEO_BACKLOG_QUEUE_SECONDS: f64 = 0.25;

/// The queue allowance of the loss-aware form, in seconds of the viewer's
/// rate: 400 ms (`VIDEO_BACKLOG_BURST_QUEUE_SECONDS`, `video_backlog.h`).
/// It is larger because frames reach the server in clumps: the publisher's
/// own retransmissions, the ingress reorder buffer releasing what it held.
pub const VIDEO_BACKLOG_BURST_QUEUE_SECONDS: f64 = 0.4;

/// The round-trip time to assume toward a viewer until the first sample,
/// in microseconds: 50 ms (`VIDEO_BACKLOG_DEFAULT_RTT_US`,
/// `video_backlog.h`).
pub const VIDEO_BACKLOG_DEFAULT_RTT_US: u32 = 50_000;

/// The largest round-trip time the threshold takes into account, in
/// microseconds: 1 s (`VIDEO_BACKLOG_MAX_RTT_US`, `video_backlog.h`).
pub const VIDEO_BACKLOG_MAX_RTT_US: u32 = 1_000_000;

/// How many round trips of the viewer's rate the loss-aware form allows:
/// 2.5 (`VIDEO_BACKLOG_RTT_FACTOR`, `video_backlog.h`). A frame stays
/// counted until its last packet is acknowledged; on a lossy path some
/// packet of most frames is retransmitted, which costs about one more round
/// trip, sometimes two. At 5 % loss and 300 ms RTT a single round trip
/// would throttle a viewer whose link has room to spare.
pub const VIDEO_BACKLOG_RTT_FACTOR: f64 = 2.5;

/// The packet loss, in permille, that adds one round trip to the loss-aware
/// form: 30, that is 3 % (`loss_permille / 30.0` in `video_backlog.h`).
pub const VIDEO_BACKLOG_LOSS_PERMILLE_PER_RTT: f64 = 30.0;

/// The most round trips loss can add to the loss-aware form: 2
/// (`if (loss_rtts > 2.0)` in `video_backlog.h`).
pub const VIDEO_BACKLOG_MAX_LOSS_RTTS: f64 = 2.0;

/// The bytes `rate` sends in `window_s` seconds, truncated; 0 for a
/// product that is not positive. A product beyond `i64` saturates (the C++
/// conversion is undefined there).
const fn window_bytes(rate_bytes_per_s: f64, window_s: f64) -> i64 {
    let raw = rate_bytes_per_s * window_s;
    // Truncation toward zero is the C++ conversion.
    if raw <= 0.0 { 0 } else { raw as i64 }
}

/// Adds the keyframe headroom, when positive, and clamps to
/// [`VIDEO_BACKLOG_MIN_THRESHOLD_BYTES`]..=[`VIDEO_BACKLOG_MAX_THRESHOLD_BYTES`].
const fn with_headroom_clamped(bytes: i64, keyframe_headroom_bytes: i64) -> i64 {
    let bytes = if keyframe_headroom_bytes > 0 {
        bytes.saturating_add(keyframe_headroom_bytes)
    } else {
        bytes
    };
    if bytes < VIDEO_BACKLOG_MIN_THRESHOLD_BYTES {
        VIDEO_BACKLOG_MIN_THRESHOLD_BYTES
    } else if bytes > VIDEO_BACKLOG_MAX_THRESHOLD_BYTES {
        VIDEO_BACKLOG_MAX_THRESHOLD_BYTES
    } else {
        bytes
    }
}

/// The byte budget toward a viewer on a link without round-trip time:
/// `rate x 250 ms`, clamped to 64 KiB..=2 MiB (the one-argument
/// `video_backlog_threshold_bytes`, `video_backlog.h`).
///
/// Kept for callers and tests that model a zero-RTT link; the server uses
/// [`video_backlog_threshold_bytes_loss_aware`].
#[must_use]
pub const fn video_backlog_threshold_bytes(send_rate_bytes_per_s: f64) -> i64 {
    with_headroom_clamped(
        window_bytes(send_rate_bytes_per_s, VIDEO_BACKLOG_QUEUE_SECONDS),
        0,
    )
}

/// The byte budget toward a viewer with a round-trip term:
/// `viewer_rate x (min_rtt + 250 ms) + keyframe headroom`, clamped to
/// 64 KiB..=2 MiB (the three-argument `video_backlog_threshold_bytes`,
/// `video_backlog.h`).
///
/// The counter the budget is compared with also holds the bytes that are
/// merely in flight: a frame stays counted until it is acknowledged, never
/// less than one round trip. Without a round-trip term a viewer far away is
/// throttled on a lossless link.
///
/// - `viewer_rate_bytes_per_s`: the **sum** of the rates of every track the
///   viewer watches; they all share the one counter.
/// - `min_rtt_us`: the minimum round-trip time of the viewer's connection,
///   not the smoothed one, which already contains the queueing the gate is
///   trying to detect. Capped at [`VIDEO_BACKLOG_MAX_RTT_US`].
/// - `keyframe_headroom_bytes`: the largest keyframe recently seen from
///   those tracks, so that one admitted keyframe does not by itself trip
///   the gate for the deltas behind it. Ignored unless positive.
#[must_use]
pub const fn video_backlog_threshold_bytes_rtt(
    viewer_rate_bytes_per_s: f64,
    min_rtt_us: u32,
    keyframe_headroom_bytes: i64,
) -> i64 {
    let rtt = if min_rtt_us > VIDEO_BACKLOG_MAX_RTT_US {
        VIDEO_BACKLOG_MAX_RTT_US
    } else {
        min_rtt_us
    };
    // Lossless: u32 to f64.
    let window_s = VIDEO_BACKLOG_QUEUE_SECONDS + rtt as f64 / 1e6;
    with_headroom_clamped(
        window_bytes(viewer_rate_bytes_per_s, window_s),
        keyframe_headroom_bytes,
    )
}

/// The byte budget the server uses:
/// `viewer_rate x (400 ms + (2.5 + loss round trips) x rtt) + keyframe
/// headroom`, clamped to 64 KiB..=2 MiB (the five-argument
/// `video_backlog_threshold_bytes`, `video_backlog.h`; called from
/// `Server::viewer_backlog_threshold`, `server/src/server.cpp`).
///
/// `rtt` is the larger of `min_rtt_us` and half of `smoothed_rtt_us`,
/// capped at [`VIDEO_BACKLOG_MAX_RTT_US`]. The minimum never rises (a path
/// that changed from Wi-Fi to LTE keeps the old minimum), while half the
/// smoothed round-trip time follows such a change without letting queueing
/// on the path inflate the budget one for one.
///
/// `loss_permille` is the packet loss toward the viewer. Under loss more
/// frames wait for a retransmission at any moment, so the round-trip term
/// grows with it: one round trip more per 3 % of loss
/// ([`VIDEO_BACKLOG_LOSS_PERMILLE_PER_RTT`]), at most 2 more
/// ([`VIDEO_BACKLOG_MAX_LOSS_RTTS`]). The C++ parameter defaults to 0.
///
/// The other arguments are those of [`video_backlog_threshold_bytes_rtt`].
#[must_use]
pub const fn video_backlog_threshold_bytes_loss_aware(
    viewer_rate_bytes_per_s: f64,
    min_rtt_us: u32,
    keyframe_headroom_bytes: i64,
    smoothed_rtt_us: u32,
    loss_permille: u32,
) -> i64 {
    let half_smoothed = smoothed_rtt_us / 2;
    let mut rtt = if min_rtt_us > half_smoothed {
        min_rtt_us
    } else {
        half_smoothed
    };
    if rtt > VIDEO_BACKLOG_MAX_RTT_US {
        rtt = VIDEO_BACKLOG_MAX_RTT_US;
    }
    // Lossless: u32 to f64, here and below.
    let mut loss_rtts = loss_permille as f64 / VIDEO_BACKLOG_LOSS_PERMILLE_PER_RTT;
    if loss_rtts > VIDEO_BACKLOG_MAX_LOSS_RTTS {
        loss_rtts = VIDEO_BACKLOG_MAX_LOSS_RTTS;
    }
    let window_s = VIDEO_BACKLOG_BURST_QUEUE_SECONDS
        + (VIDEO_BACKLOG_RTT_FACTOR + loss_rtts) * rtt as f64 / 1e6;
    with_headroom_clamped(
        window_bytes(viewer_rate_bytes_per_s, window_s),
        keyframe_headroom_bytes,
    )
}

/// What [`ViewerVideoGate::admit`] decided for one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewerGateDecision {
    /// Forward the frame to the viewer.
    Forward,
    /// Drop the frame: the viewer is over its byte budget. This alone asks
    /// for no keyframe; the request follows once the viewer is back under
    /// budget and a delta arrives.
    DropOverBudget,
    /// Drop the frame: the viewer waits for a keyframe and this is a delta.
    /// The publisher has not produced the keyframe yet, so the caller
    /// should request one, coalesced per track.
    DropAwaitingKeyframe,
}

impl ViewerGateDecision {
    /// Whether to forward the frame: the return value of the C++ `admit`.
    #[must_use]
    pub const fn forward(self) -> bool {
        matches!(self, Self::Forward)
    }

    /// Whether the caller should request a keyframe from the publisher: the
    /// `needs_keyframe` out-parameter of the C++ `admit`.
    #[must_use]
    pub const fn needs_keyframe(self) -> bool {
        matches!(self, Self::DropAwaitingKeyframe)
    }
}

/// The forwarding gate of one viewer for one track (`ViewerVideoGate`,
/// `video_backlog.h`).
///
/// Besides the forward-or-drop decision it paces the keyframe requests made
/// on behalf of this viewer: its own requests and the gate's recovery
/// requests. Every forced keyframe costs every viewer quality, so a viewer
/// whose link cannot carry the stream must not force one per second: its
/// requests back off from 1 s to 4 s, and the backoff only resets once the
/// viewer took [`Self::HEALTHY_FRAMES`] frames in a row without a drop. A
/// keyframe that reaches it is not enough: a viewer on a link that cannot
/// carry the stream gets every keyframe and loses what follows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewerVideoGate {
    /// A frame was dropped; only a keyframe may resume delivery.
    awaiting_keyframe: bool,
    /// No keyframe request before then. `None`: the next one passes.
    request_next_us: Option<i64>,
    /// The wait after the next request. 0: the backoff is at its start.
    request_backoff_us: i64,
    /// Frames forwarded in a row without a drop.
    healthy_frames: u32,
}

impl ViewerVideoGate {
    /// How many frames in a row a viewer must take without a drop before
    /// its keyframe-request backoff resets: 60
    /// (`ViewerVideoGate::HEALTHY_FRAMES`, `video_backlog.h`).
    pub const HEALTHY_FRAMES: u32 = 60;

    /// The wait after the first keyframe request of a viewer, in
    /// microseconds: 1 s (`request_backoff_us = 1'000'000` in
    /// `video_backlog.h`).
    pub const REQUEST_BACKOFF_BASE_US: i64 = 1_000_000;

    /// The longest wait between two keyframe requests of a viewer, in
    /// microseconds: 4 s (`int64_t{4'000'000}` in `video_backlog.h`).
    pub const REQUEST_BACKOFF_MAX_US: i64 = 4_000_000;

    /// A gate for a viewer that has not dropped anything.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            awaiting_keyframe: false,
            request_next_us: None,
            request_backoff_us: 0,
            healthy_frames: 0,
        }
    }

    /// Whether the viewer waits for a keyframe: a frame was dropped and no
    /// keyframe was forwarded since.
    #[must_use]
    pub const fn awaiting_keyframe(&self) -> bool {
        self.awaiting_keyframe
    }

    /// A frame the gate admitted could not be handed to the transport, so
    /// the viewer missed it and can only resume at a keyframe.
    ///
    /// The C++ server sets the public field `awaiting_keyframe` for this
    /// (`Server::forward_video_frame`, `server/src/server.cpp`). As there,
    /// the count of healthy frames is left alone.
    pub const fn require_keyframe(&mut self) {
        self.awaiting_keyframe = true;
    }

    /// Whether a keyframe request on behalf of this viewer may go to the
    /// publisher at `now_us`. A request that passes starts the next wait:
    /// 1 s, then 2 s, then 4 s every time.
    #[must_use = "a refused request must not be sent"]
    pub fn allow_keyframe_request(&mut self, now_us: i64) -> bool {
        if self.request_next_us.is_some_and(|next| now_us < next) {
            return false;
        }
        if self.request_backoff_us == 0 {
            self.request_backoff_us = Self::REQUEST_BACKOFF_BASE_US;
        }
        self.request_next_us = Some(now_us.saturating_add(self.request_backoff_us));
        self.request_backoff_us = self
            .request_backoff_us
            .saturating_mul(2)
            .min(Self::REQUEST_BACKOFF_MAX_US);
        true
    }

    /// Decides whether to forward one frame.
    ///
    /// - `outstanding`: bytes queued and in flight toward this viewer.
    /// - `threshold`: the budget, from
    ///   [`video_backlog_threshold_bytes_loss_aware`].
    /// - `keyframe`: the keyframe flag of the frame.
    ///
    /// Over budget the frame is dropped whatever it is. Dropping a keyframe
    /// is deliberate: queueing it would only add more delay.
    #[must_use = "the decision says whether to forward the frame"]
    pub fn admit(
        &mut self,
        outstanding: i64,
        threshold: i64,
        keyframe: bool,
    ) -> ViewerGateDecision {
        if outstanding > threshold {
            self.awaiting_keyframe = true;
            self.healthy_frames = 0;
            return ViewerGateDecision::DropOverBudget;
        }
        if self.awaiting_keyframe {
            if !keyframe {
                return ViewerGateDecision::DropAwaitingKeyframe;
            }
            self.awaiting_keyframe = false;
        }
        self.healthy_frames = self.healthy_frames.wrapping_add(1);
        if self.healthy_frames >= Self::HEALTHY_FRAMES {
            self.request_backoff_us = 0;
            self.request_next_us = None;
        }
        ViewerGateDecision::Forward
    }
}

/// `std::min` of two doubles: `b` when `b < a`, else `a`. It differs from
/// [`f64::min`] only when one side is not a number.
fn cpp_min(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// The seconds from `earlier_us` to `later_us`; negative when the clock
/// went backwards.
fn seconds_between(earlier_us: i64, later_us: i64) -> f64 {
    // Exact up to 2^53 microseconds, which is 285 years.
    later_us.saturating_sub(earlier_us) as f64 / 1e6
}

/// A token bucket (`TokenBucket`, `video_backlog.h`). The server keeps one
/// per session to limit keyframe requests before doing any work for them.
#[derive(Clone, Debug, PartialEq)]
pub struct TokenBucket {
    rate: f64,
    burst: f64,
    tokens: f64,
    /// The last refill. `None`: nothing was taken yet.
    last_us: Option<i64>,
}

impl Default for TokenBucket {
    /// One token per second, a burst of one: the default-constructed C++
    /// bucket.
    fn default() -> Self {
        Self::new(1.0, 1.0)
    }
}

impl TokenBucket {
    /// A full bucket that holds `burst` tokens and gains `tokens_per_second`.
    #[must_use]
    pub const fn new(tokens_per_second: f64, burst: f64) -> Self {
        Self {
            rate: tokens_per_second,
            burst,
            tokens: burst,
            last_us: None,
        }
    }

    /// A full bucket for a rate class of `parties-proto`. The C++ server
    /// builds `TokenBucket(4.0, 4.0)` for keyframe requests
    /// (`Server::handle_video_control`, `server/src/server.cpp`), which is
    /// [`parties_proto::limits::RATE_KEYFRAME_REQUEST`].
    #[must_use]
    pub fn from_rate_limit(limit: RateLimit) -> Self {
        Self::new(
            f64::from(limit.count) / limit.period.as_secs_f64(),
            f64::from(limit.burst),
        )
    }

    /// Takes one token at `now_us`. `false`: the bucket has less than one.
    #[must_use = "a refused request must not be served"]
    pub fn try_take(&mut self, now_us: i64) -> bool {
        self.try_take_cost(now_us, 1.0)
    }

    /// Takes `cost` tokens at `now_us`. `false`: the bucket has fewer, and
    /// keeps what it has. The C++ `try_take` with its second argument.
    #[must_use = "a refused request must not be served"]
    pub fn try_take_cost(&mut self, now_us: i64, cost: f64) -> bool {
        self.refill(now_us);
        if self.tokens < cost {
            return false;
        }
        self.tokens -= cost;
        true
    }

    fn refill(&mut self, now_us: i64) {
        let Some(last_us) = self.last_us else {
            self.last_us = Some(now_us);
            return;
        };
        let dt = seconds_between(last_us, now_us);
        // A clock that went backwards refills nothing and is not recorded.
        if dt > 0.0 {
            self.tokens = cpp_min(self.burst, self.tokens + dt * self.rate);
            self.last_us = Some(now_us);
        }
    }
}

/// An exponentially weighted estimate of a send rate in bytes per second
/// (`RateEstimator`, `video_backlog.h`). The server keeps one per track;
/// the sum over a viewer's tracks feeds the backlog threshold.
#[derive(Clone, Debug, PartialEq)]
pub struct RateEstimator {
    window_s: f64,
    rate: f64,
    acc: f64,
    /// The start of the current window. `None`: nothing was added yet.
    last_us: Option<i64>,
    have: bool,
}

impl Default for RateEstimator {
    /// A window of one second: the default of the C++ constructor.
    fn default() -> Self {
        Self::new(1.0)
    }
}

impl RateEstimator {
    /// An estimator that closes a window every `window_seconds`.
    #[must_use]
    pub const fn new(window_seconds: f64) -> Self {
        Self {
            window_s: window_seconds,
            rate: 0.0,
            acc: 0.0,
            last_us: None,
            have: false,
        }
    }

    /// `bytes` were sent at `now_us`. Once a window is full its average
    /// becomes the estimate, or half of the new estimate from the second
    /// window on.
    pub fn add(&mut self, now_us: i64, bytes: usize) {
        let last_us = match self.last_us {
            Some(last_us) => last_us,
            None => {
                self.last_us = Some(now_us);
                self.acc = 0.0;
                now_us
            }
        };
        // Exact up to 2^53 bytes.
        self.acc += bytes as f64;
        let dt = seconds_between(last_us, now_us);
        if dt >= self.window_s {
            let inst = self.acc / dt;
            self.rate = if self.have {
                0.5 * self.rate + 0.5 * inst
            } else {
                inst
            };
            self.have = true;
            self.acc = 0.0;
            self.last_us = Some(now_us);
        }
    }

    /// The estimate, or `fallback` until a full window has been observed.
    #[must_use]
    pub const fn bytes_per_second(&self, fallback: f64) -> f64 {
        if self.have { self.rate } else { fallback }
    }

    /// Whether a full window has been observed.
    #[must_use]
    pub const fn ready(&self) -> bool {
        self.have
    }
}

/// Allows one event per interval (`Coalescer`, `video_backlog.h`). The
/// server keeps one per track for keyframe requests to the publisher, with
/// [`crate::VIDEO_KEYFRAME_REQUEST_COOLDOWN_MS`] as the interval.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Coalescer {
    interval_us: i64,
    /// The last event allowed. `None`: none yet.
    last_us: Option<i64>,
}

impl Coalescer {
    /// A coalescer that allows one event per `interval_us` microseconds.
    #[must_use]
    pub const fn new(interval_us: i64) -> Self {
        Self {
            interval_us,
            last_us: None,
        }
    }

    /// Whether an event is allowed at `now_us`. An allowed event is
    /// recorded: the interval restarts at it.
    #[must_use = "a suppressed event must not happen"]
    pub fn allow(&mut self, now_us: i64) -> bool {
        if self
            .last_us
            .is_some_and(|last_us| now_us.saturating_sub(last_us) < self.interval_us)
        {
            return false;
        }
        self.last_us = Some(now_us);
        true
    }
}
