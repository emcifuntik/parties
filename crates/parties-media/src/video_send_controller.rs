//! The publisher's congestion control for video: admission before encode
//! and bitrate adaptation.
//!
//! Port of `common/include/parties/video_send_controller.h` and
//! `common/src/video_send_controller.cpp`.
//!
//! Two coupled controls, both required:
//!
//! - **Admission** (latency control): a captured frame is encoded only when
//!   the bytes still queued or in flight toward the server would not add
//!   more than a small queueing delay on top of the round-trip time.
//!   Skipping at capture keeps the encoder's reference chain intact
//!   (`frame_seq` is stamped after encode), so a skipped frame costs
//!   nothing and needs no keyframe.
//! - **Bitrate adaptation** (bandwidth control): with a rate-controlled
//!   encoder, halving the input frame rate roughly doubles the size of a
//!   frame, so admission alone cannot reduce bandwidth. A **standing**
//!   queue (the window's minimum queueing delay stays high: the link never
//!   drained) or a high share of admission drops lowers the bitrate,
//!   straight to just below the goodput measured in that window (bytes
//!   acknowledged per second) when that is lower than the multiplicative
//!   step; clean windows raise it again toward the user's target.
//!
//! Deliberately **not** congestion signals: packet loss (the transport
//! retransmits; random Wi-Fi or mobile loss says nothing about capacity,
//! and treating it as congestion pinned streams at the floor), a single
//! admission drop, and a short queue spike (a keyframe drains by itself).
//! Loss is still used to know how much unacknowledged data is normal: each
//! lost packet costs about one more round trip before it is acknowledged.
//!
//! # Who calls what
//!
//! The C++ controller is shared by four threads without a lock. Its
//! accounting face is atomics; the window state belongs to the main thread:
//!
//! | C++ thread | C++ calls |
//! |---|---|
//! | Any (transport worker, capture, encode) | `on_enqueued`, `on_completed`, `on_send_failed`, `on_encoder_drop`, `outstanding_bytes`, `bitrate_bps` |
//! | Capture | `admit_frame`: atomics only, never blocks |
//! | Encode | `take_bitrate_update`, `take_keyframe_request` |
//! | Main | `reset`, `clear_outstanding`, `set_target_bitrate`, `on_connection_stats`, `tick`, `stats` |
//!
//! This port is a plain value with `&mut self` methods and no atomics: the
//! caller owns it and serialises the calls. A caller whose capture thread
//! must not wait keeps the property the C++ has by owning the controller in
//! one place and publishing what the other threads need from there (the
//! admission answer, the bitrate update, the keyframe request).
//!
//! # Time
//!
//! `now_us` is a reading of a monotonic clock in microseconds. Nothing here
//! allocates.

use crate::video_common::{VIDEO_ADAPT_MIN_BITRATE, VIDEO_DEFAULT_BITRATE};

/// Admission: the longest queueing delay beyond the expected in-flight
/// time, in milliseconds: 120 (`VideoSendControllerConfig::queue_budget_ms`,
/// `video_send_controller.h`).
pub const SEND_QUEUE_BUDGET_MS: u32 = 120;

/// The standing queue (the minimum of a window) that counts as congestion,
/// in milliseconds: 100 (`VideoSendControllerConfig::congestion_queue_ms`,
/// `video_send_controller.h`).
///
/// It is measured beyond the expected in-flight time, so it still contains
/// the peer's acknowledgement delay and the send granularity (a frame is
/// queued whole), which never drain: a smaller value reads a healthy link
/// as congested, at any bitrate, and walks the stream down to the floor.
pub const SEND_CONGESTION_QUEUE_MS: u32 = 100;

/// The share of frames skipped by admission in a window that counts as
/// congestion: more than 0.2
/// (`VideoSendControllerConfig::admission_drop_ratio`,
/// `video_send_controller.h`).
pub const SEND_ADMISSION_DROP_RATIO: f64 = 0.2;

/// The length of an evaluation window, in milliseconds: 500
/// (`VideoSendControllerConfig::window_ms`, `video_send_controller.h`).
pub const SEND_WINDOW_MS: u32 = 500;

/// How many congested windows in a row lower the bitrate: 2
/// (`VideoSendControllerConfig::congested_windows`,
/// `video_send_controller.h`).
pub const SEND_CONGESTED_WINDOWS: u32 = 2;

/// How many clean windows in a row raise the bitrate: 2, that is 1 s
/// (`VideoSendControllerConfig::clean_windows`, `video_send_controller.h`).
pub const SEND_CLEAN_WINDOWS: u32 = 2;

/// The factor of a decrease: 0.85
/// (`VideoSendControllerConfig::decrease_factor`, `video_send_controller.h`).
pub const SEND_DECREASE_FACTOR: f64 = 0.85;

/// A decrease goes at least this far below the measured goodput: 0.9 of it
/// (`VideoSendControllerConfig::goodput_factor`, `video_send_controller.h`).
pub const SEND_GOODPUT_FACTOR: f64 = 0.9;

/// The factor of an increase: 1.10
/// (`VideoSendControllerConfig::increase_factor`, `video_send_controller.h`).
pub const SEND_INCREASE_FACTOR: f64 = 1.10;

/// The round-trip time assumed until the first connection statistics, in
/// microseconds: 50 ms (`VideoSendControllerConfig::default_rtt_us`,
/// `video_send_controller.h`).
pub const SEND_DEFAULT_RTT_US: u32 = 50_000;

/// Bitrate updates are never published faster than this, in milliseconds:
/// 500 (`VideoSendControllerConfig::min_reconfigure_ms`,
/// `video_send_controller.h`).
pub const SEND_MIN_RECONFIGURE_MS: u32 = 500;

/// Bitrate updates smaller than this share of the published bitrate are
/// not published: 0.10 (`VideoSendControllerConfig::min_reconfigure_delta`,
/// `video_send_controller.h`).
pub const SEND_MIN_RECONFIGURE_DELTA: f64 = 0.10;

/// The base round-trip time is the minimum over two blocks of this length,
/// in microseconds: 5 s (`BLOCK_US` in
/// `VideoSendController::on_connection_stats`, `video_send_controller.cpp`).
pub const SEND_RTT_BLOCK_US: i64 = 5_000_000;

/// How many round trips of extra in-flight time a loss ratio of 1 would
/// add: 30, so 3 % of loss adds about one (`loss_ratio * 30.0` in
/// `VideoSendController::in_flight_time_us`, `video_send_controller.cpp`).
pub const SEND_LOSS_RTTS_PER_UNIT_LOSS: f64 = 30.0;

/// The most round trips loss adds to the in-flight time: 1.5, for 2.5 in
/// all (`std::clamp(..., 0.0, 1.5)` in
/// `VideoSendController::in_flight_time_us`, `video_send_controller.cpp`).
pub const SEND_MAX_LOSS_RTTS: f64 = 1.5;

/// `u32::MAX` as a double: where the C++ saturates its conversions.
const MAX_U32: f64 = 4_294_967_295.0;

/// The settings of a [`VideoSendController`] (`VideoSendControllerConfig`,
/// `video_send_controller.h`).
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

/// One reading of the connection's statistics, for
/// [`VideoSendController::on_connection_stats`]. The counters are absolute
/// and monotonic; the controller computes the deltas. (The C++ takes the
/// four values as arguments, in this order.)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ConnectionStatsSample {
    /// The **smoothed** round-trip time, in microseconds. 0: unknown.
    ///
    /// The controller keeps its own windowed minimum of it (about 10 s) as
    /// the base round-trip time. A transport's lifetime minimum keeps a
    /// value from the handshake or from before a path change forever, and
    /// every byte in flight on the longer path then looks like queueing.
    pub rtt_us: u32,
    /// Packets the transport suspected lost.
    pub suspected_lost_packets: u64,
    /// Suspected losses that were acknowledged after all. Pass 0 when the
    /// transport does not report them.
    pub spurious_lost_packets: u64,
    /// Packets sent.
    pub sent_packets: u64,
}

/// A snapshot of a [`VideoSendController`] (`VideoSendController::Stats`,
/// `video_send_controller.h`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VideoSendStats {
    /// The adapted bitrate, in bits per second.
    pub bitrate_bps: u32,
    /// Bytes queued and in flight.
    pub outstanding_bytes: i64,
    /// The base round-trip time, in microseconds.
    pub rtt_us: u32,
    /// The queueing delay beyond the expected in-flight time as of the last
    /// tick, in milliseconds.
    pub queue_delay_ms: u32,
    /// The goodput of the last window, in bits per second.
    pub goodput_bps: u32,
    /// The packet loss of the last window, 0 to 1.
    pub loss_ratio: f64,
    /// Frames skipped by admission since the last reset.
    pub admission_drops: u32,
    /// Sends that failed since the last reset.
    pub send_failures: u32,
    /// Decreases of the bitrate since the last reset.
    pub decreases: u32,
}

/// The send controller of one published video track
/// (`VideoSendController`, `video_send_controller.h`). See the
/// [module documentation](self).
#[derive(Clone, Debug)]
pub struct VideoSendController {
    cfg: VideoSendControllerConfig,

    // The accounting face: atomics in C++.
    /// Bytes queued and in flight. Never negative here.
    outstanding: i64,
    /// A frame is admitted while `outstanding <= allowance_bytes`.
    allowance_bytes: i64,
    bitrate_bps: u32,
    /// The update the encoder has not taken yet. 0: nothing pending.
    pending_bitrate: u32,
    admission_drops: u32,
    admission_drops_window: u32,
    admitted_window: u32,
    completed_bytes_window: i64,
    send_failures: u32,
    /// Encoder drops and send failures of the current window.
    encoder_drops_window: u32,
    keyframe_request: bool,

    // The window state: main thread only in C++.
    /// The base round-trip time: the windowed minimum of the samples.
    rtt_us: u32,
    /// The minimum of the current block. 0: no sample yet.
    rtt_block_min_us: u32,
    /// The minimum of the previous block. 0: there was none.
    rtt_prev_block_min_us: u32,
    rtt_block_start_us: Option<i64>,
    /// `None`: no window is open yet.
    window_start_us: Option<i64>,
    congested_windows: u32,
    clean_windows: u32,
    last_queue_delay_ms: u32,
    /// Within the current window: the standing queue.
    min_queue_delay_ms: u32,
    /// `min_queue_delay_ms` holds a sample.
    queue_sampled: bool,
    last_goodput_bps: u32,
    last_loss_ratio: f64,
    have_stats: bool,
    last_suspected_lost: u64,
    last_spurious_lost: u64,
    last_sent_packets: u64,
    window_lost: u64,
    window_sent: u64,
    /// The bitrate last handed to the encoder. 0: none since the reset.
    published_bitrate: u32,
    /// The last publish made by `tick`. `None`: none since the reset; the
    /// forced publishes of `reset` and `set_target_bitrate` do not count.
    last_publish_us: Option<i64>,
    decreases: u32,
}

impl Default for VideoSendController {
    /// A controller with the default settings.
    fn default() -> Self {
        Self::new(VideoSendControllerConfig::default())
    }
}

impl VideoSendController {
    /// A controller at the target bitrate, with nothing outstanding. The
    /// first [`take_bitrate_update`](Self::take_bitrate_update) returns the
    /// target.
    #[must_use]
    pub fn new(cfg: VideoSendControllerConfig) -> Self {
        let mut controller = Self {
            cfg,
            outstanding: 0,
            allowance_bytes: 0,
            bitrate_bps: 0,
            pending_bitrate: 0,
            admission_drops: 0,
            admission_drops_window: 0,
            admitted_window: 0,
            completed_bytes_window: 0,
            send_failures: 0,
            encoder_drops_window: 0,
            keyframe_request: false,
            rtt_us: 0,
            rtt_block_min_us: 0,
            rtt_prev_block_min_us: 0,
            rtt_block_start_us: None,
            window_start_us: None,
            congested_windows: 0,
            clean_windows: 0,
            last_queue_delay_ms: 0,
            min_queue_delay_ms: 0,
            queue_sampled: false,
            last_goodput_bps: 0,
            last_loss_ratio: 0.0,
            have_stats: false,
            last_suspected_lost: 0,
            last_spurious_lost: 0,
            last_sent_packets: 0,
            window_lost: 0,
            window_sent: 0,
            published_bitrate: 0,
            last_publish_us: None,
            decreases: 0,
        };
        controller.reset_with(cfg);
        controller
    }

    /// A share starts: takes new settings and starts over with the adapted
    /// bitrate at the target (published at once, so that the encoder starts
    /// at the right rate), empty windows and zeroed counters. The C++
    /// `reset(cfg)`.
    ///
    /// Does **not** touch the outstanding byte count: sends of a previous
    /// share may still be in flight on the same connection, and their
    /// completions must keep matching what was added.
    pub fn reset_with(&mut self, cfg: VideoSendControllerConfig) {
        self.cfg = cfg;
        // A ceiling of zero makes no sense (the queue math divides by it);
        // keep the controller usable by forcing at least one bit per
        // second.
        if self.cfg.target_bitrate_bps == 0 {
            self.cfg.target_bitrate_bps = 1;
        }
        if self.cfg.window_ms == 0 {
            self.cfg.window_ms = 1;
        }
        if self.cfg.congested_windows == 0 {
            self.cfg.congested_windows = 1;
        }
        if self.cfg.clean_windows == 0 {
            self.cfg.clean_windows = 1;
        }

        self.admission_drops = 0;
        self.admission_drops_window = 0;
        self.send_failures = 0;
        self.encoder_drops_window = 0;
        self.keyframe_request = false;
        self.bitrate_bps = self.cfg.target_bitrate_bps;
        self.pending_bitrate = 0;

        self.rtt_us = self.cfg.default_rtt_us;
        self.rtt_block_min_us = 0;
        self.rtt_prev_block_min_us = 0;
        self.rtt_block_start_us = None;
        self.window_start_us = None;
        self.congested_windows = 0;
        self.clean_windows = 0;
        self.last_queue_delay_ms = 0;
        self.min_queue_delay_ms = 0;
        self.queue_sampled = false;
        self.last_goodput_bps = 0;
        self.admitted_window = 0;
        self.completed_bytes_window = 0;
        self.last_loss_ratio = 0.0;
        self.have_stats = false;
        self.last_suspected_lost = 0;
        self.last_spurious_lost = 0;
        self.last_sent_packets = 0;
        self.window_lost = 0;
        self.window_sent = 0;
        self.published_bitrate = 0;
        self.decreases = 0;

        self.refresh_allowance();

        // Publish the starting bitrate unconditionally, so that the encoder
        // is configured for the user's target as soon as the share starts.
        // This publish never delays a real update: the rate gate counts
        // from the publishes of `tick` only.
        self.last_publish_us = None;
        self.force_publish();
    }

    /// A share starts with the settings the controller already has, the
    /// target set by [`set_target_bitrate`](Self::set_target_bitrate)
    /// included. The C++ `reset()`.
    pub fn reset(&mut self) {
        self.reset_with(self.cfg);
    }

    /// The connection is gone: the transport has completed or cancelled
    /// every send, so the outstanding byte count is meaningless and is
    /// zeroed. Nothing else changes.
    pub const fn clear_outstanding(&mut self) {
        self.outstanding = 0;
    }

    /// Raises or lowers the ceiling. A lower ceiling clamps the adapted
    /// bitrate at once and publishes it; a higher one only widens the room
    /// for later increases. 0 is ignored.
    pub fn set_target_bitrate(&mut self, bps: u32) {
        if bps == 0 {
            return; // a zero ceiling is meaningless
        }
        self.cfg.target_bitrate_bps = bps;
        if self.bitrate_bps > bps {
            // The encoder must not keep producing more than the user asked
            // for.
            self.bitrate_bps = bps;
            self.refresh_allowance();
            // Forced, and initiated by the user: it does not gate later
            // updates.
            self.force_publish();
        }
    }

    // -- Accounting -----------------------------------------------------------

    /// `bytes` were handed to the transport.
    pub fn on_enqueued(&mut self, bytes: usize) {
        self.outstanding = self.outstanding.saturating_add(byte_count(bytes));
    }

    /// The transport reports `bytes` acknowledged. Feeds the goodput.
    pub fn on_completed(&mut self, bytes: usize) {
        let delta = byte_count(bytes);
        self.completed_bytes_window = self.completed_bytes_window.saturating_add(delta);
        // A completion for bytes that were never counted (a send issued
        // before `clear_outstanding`, for example) must not leave the
        // counter negative, or later sends would be under-counted.
        self.outstanding = self.outstanding.saturating_sub(delta).max(0);
    }

    /// Handing a frame to the transport failed: nothing was queued, so the
    /// outstanding bytes are untouched, but the frame is lost for every
    /// viewer. The next encoded frame has to be a keyframe, and the current
    /// window counts as congested.
    pub const fn on_send_failed(&mut self) {
        self.send_failures = self.send_failures.wrapping_add(1);
        // It shares the window counter of the encoder drops: both mean "a
        // frame was lost on the sender before reaching the network".
        self.encoder_drops_window = self.encoder_drops_window.wrapping_add(1);
        self.keyframe_request = true;
    }

    /// The encoder could not accept a frame. The current window counts as
    /// congested.
    pub const fn on_encoder_drop(&mut self) {
        self.encoder_drops_window = self.encoder_drops_window.wrapping_add(1);
    }

    /// Bytes queued and in flight.
    #[must_use]
    pub const fn outstanding_bytes(&self) -> i64 {
        if self.outstanding < 0 {
            0
        } else {
            self.outstanding
        }
    }

    /// Admission, asked for each captured frame. `true`: encode it.
    /// `false`: skip it, which counts as an admission drop.
    #[must_use = "a skipped frame must not be encoded"]
    pub const fn admit_frame(&mut self) -> bool {
        if self.outstanding <= self.allowance_bytes {
            self.admitted_window = self.admitted_window.wrapping_add(1);
            return true;
        }
        self.admission_drops = self.admission_drops.wrapping_add(1);
        self.admission_drops_window = self.admission_drops_window.wrapping_add(1);
        false
    }

    // -- Windows --------------------------------------------------------------

    /// Takes a reading of the connection's statistics. Call it once per
    /// tick when one is available.
    pub fn on_connection_stats(&mut self, now_us: i64, sample: &ConnectionStatsSample) {
        if self.have_stats {
            // Absolute counters: only the deltas since the previous reading
            // matter. A counter that went backwards counts as no change.
            let suspected = sample
                .suspected_lost_packets
                .saturating_sub(self.last_suspected_lost);
            let spurious = sample
                .spurious_lost_packets
                .saturating_sub(self.last_spurious_lost);
            let sent = sample.sent_packets.saturating_sub(self.last_sent_packets);
            // Spurious losses are suspected losses that turned out to be
            // acknowledged after all: only real loss counts.
            self.window_lost = self
                .window_lost
                .wrapping_add(suspected.saturating_sub(spurious));
            self.window_sent = self.window_sent.wrapping_add(sent);
        }
        self.have_stats = true;
        self.last_suspected_lost = sample.suspected_lost_packets;
        self.last_spurious_lost = sample.spurious_lost_packets;
        self.last_sent_packets = sample.sent_packets;
        if sample.rtt_us != 0 {
            // The minimum over two blocks of about 5 s: it follows a path
            // that got longer within 5 to 10 s and ignores queueing spikes
            // inside the window.
            let block_start_us = *self.rtt_block_start_us.get_or_insert(now_us);
            if now_us.saturating_sub(block_start_us) >= SEND_RTT_BLOCK_US {
                self.rtt_prev_block_min_us = self.rtt_block_min_us;
                self.rtt_block_min_us = 0;
                self.rtt_block_start_us = Some(now_us);
            }
            if self.rtt_block_min_us == 0 || sample.rtt_us < self.rtt_block_min_us {
                self.rtt_block_min_us = sample.rtt_us;
            }
            self.rtt_us = if self.rtt_prev_block_min_us == 0 {
                self.rtt_block_min_us
            } else {
                self.rtt_block_min_us.min(self.rtt_prev_block_min_us)
            };
        }
        self.refresh_allowance();
    }

    /// Samples the queue, closes the evaluation window when it is full,
    /// adapts the bitrate, refreshes the admission allowance and publishes
    /// a bitrate update when one is due. Cheap; call it on every tick of
    /// the owner.
    pub fn tick(&mut self, now_us: i64) {
        let window_start_us = *self.window_start_us.get_or_insert(now_us);

        // Sample the queueing delay on every tick; keep the minimum of the
        // window (a queue that never drained in the whole window).
        self.last_queue_delay_ms = Self::queue_delay_ms(
            self.outstanding_bytes(),
            self.bitrate_bps,
            Self::in_flight_time_us(self.rtt_us, self.last_loss_ratio),
        );
        self.min_queue_delay_ms = if self.queue_sampled {
            self.min_queue_delay_ms.min(self.last_queue_delay_ms)
        } else {
            self.last_queue_delay_ms
        };
        self.queue_sampled = true;

        let window_us = i64::from(self.cfg.window_ms) * 1000;
        let elapsed_us = now_us.saturating_sub(window_start_us);
        if elapsed_us >= window_us {
            self.close_window(elapsed_us);
            self.window_start_us = Some(now_us);
        }

        self.refresh_allowance();
        self.publish_if_due(now_us);
    }

    /// The adapted bitrate, in bits per second.
    #[must_use]
    pub const fn bitrate_bps(&self) -> u32 {
        self.bitrate_bps
    }

    // -- Encoder side -----------------------------------------------------------

    /// The new encoder bitrate, once after each change that passed the two
    /// gates of `min_reconfigure_ms` and `min_reconfigure_delta`.
    pub const fn take_bitrate_update(&mut self) -> Option<u32> {
        let pending = self.pending_bitrate;
        self.pending_bitrate = 0;
        if pending == 0 { None } else { Some(pending) }
    }

    /// `true` once after a send failure: the next encoded frame must be a
    /// keyframe, because viewers lost a reference frame.
    pub const fn take_keyframe_request(&mut self) -> bool {
        let request = self.keyframe_request;
        self.keyframe_request = false;
        request
    }

    /// A snapshot for diagnostics.
    #[must_use]
    pub const fn stats(&self) -> VideoSendStats {
        VideoSendStats {
            bitrate_bps: self.bitrate_bps,
            outstanding_bytes: self.outstanding_bytes(),
            rtt_us: self.rtt_us,
            queue_delay_ms: self.last_queue_delay_ms,
            goodput_bps: self.last_goodput_bps,
            loss_ratio: self.last_loss_ratio,
            admission_drops: self.admission_drops,
            send_failures: self.send_failures,
            decreases: self.decreases,
        }
    }

    // -- Helpers ----------------------------------------------------------------

    /// The queueing delay in milliseconds that `outstanding_bytes` implies
    /// at `bitrate_bps`: the time to drain them, minus `rtt_us`, the share
    /// that is merely in flight.
    #[must_use]
    pub fn queue_delay_ms(outstanding_bytes: i64, bitrate_bps: u32, rtt_us: u32) -> u32 {
        if bitrate_bps == 0 || outstanding_bytes <= 0 {
            return 0;
        }
        // Exact up to 2^53 bytes.
        let drain_ms = outstanding_bytes as f64 * 8.0 * 1000.0 / f64::from(bitrate_bps);
        let rtt_ms = f64::from(rtt_us) / 1000.0;
        let delay = drain_ms - rtt_ms;
        if delay <= 0.0 {
            return 0;
        }
        // Truncation is the C++ conversion; it saturates at `u32::MAX`.
        delay as u32
    }

    /// How long sent data normally stays unacknowledged, in microseconds:
    /// one round trip, plus the retransmission wait of the frames that lost
    /// a packet. A frame of a few packets loses one with a probability of
    /// about packets x loss, and then waits about one more round trip (more
    /// on a tail loss), so even 3 % of loss adds most of a round trip to
    /// the outstanding data. Capped at 2.5 round trips.
    #[must_use]
    pub fn in_flight_time_us(rtt_us: u32, loss_ratio: f64) -> u32 {
        let extra_rtts = (loss_ratio * SEND_LOSS_RTTS_PER_UNIT_LOSS).clamp(0.0, SEND_MAX_LOSS_RTTS);
        // Truncation is the C++ conversion. A product beyond `u32`, or a
        // loss ratio that is not a number, is undefined there; here the
        // first saturates and the second gives 0.
        (f64::from(rtt_us) * (1.0 + extra_rtts)) as u32
    }

    /// Classifies the window that just ended, `elapsed_us` after it
    /// started, adapts the bitrate and clears the window's counters.
    fn close_window(&mut self, elapsed_us: i64) {
        self.last_loss_ratio = if self.window_sent > 0 {
            // Exact up to 2^53 packets.
            self.window_lost as f64 / self.window_sent as f64
        } else {
            0.0
        };
        let admission_drops = core::mem::take(&mut self.admission_drops_window);
        let admitted = core::mem::take(&mut self.admitted_window);
        // Encoder drops and send failures.
        let sender_drops = core::mem::take(&mut self.encoder_drops_window);
        let completed = core::mem::take(&mut self.completed_bytes_window);
        let window_s = elapsed_us as f64 / 1e6;
        self.last_goodput_bps = if window_s > 0.0 {
            let bps = completed as f64 * 8.0 / window_s;
            // Truncated, and saturated at `u32::MAX` as in C++.
            (if bps < MAX_U32 { bps } else { MAX_U32 }) as u32
        } else {
            0
        };

        let frames = admission_drops.wrapping_add(admitted);
        let congested = (self.queue_sampled
            && self.min_queue_delay_ms >= self.cfg.congestion_queue_ms)
            || (frames > 0
                && f64::from(admission_drops) > self.cfg.admission_drop_ratio * f64::from(frames))
            || sender_drops > 0;

        let floor_bps = self.floor_bps();
        let current = self.bitrate_bps;

        if congested {
            self.clean_windows = 0;
            self.congested_windows = self.congested_windows.wrapping_add(1);
            if self.congested_windows >= self.cfg.congested_windows {
                self.congested_windows = 0;
                // A multiplicative decrease, or straight below what the
                // link actually delivered when that is lower; never below
                // the floor.
                let mut reduced = scale_bitrate(current, self.cfg.decrease_factor);
                if self.last_goodput_bps > 0 {
                    reduced = reduced.min(scale_bitrate(
                        self.last_goodput_bps,
                        self.cfg.goodput_factor,
                    ));
                }
                reduced = reduced.max(floor_bps);
                if reduced < current {
                    self.bitrate_bps = reduced;
                    self.decreases = self.decreases.wrapping_add(1);
                }
            }
        } else {
            self.congested_windows = 0;
            self.clean_windows = self.clean_windows.wrapping_add(1);
            if self.clean_windows >= self.cfg.clean_windows {
                self.clean_windows = 0;
                // Back up toward the user's ceiling.
                let mut raised = scale_bitrate(current, self.cfg.increase_factor);
                if raised <= current && current < self.cfg.target_bitrate_bps {
                    raised = current.saturating_add(1);
                }
                raised = raised.min(self.cfg.target_bitrate_bps);
                if raised > current {
                    self.bitrate_bps = raised;
                }
            }
        }

        // The next window starts empty.
        self.min_queue_delay_ms = 0;
        self.queue_sampled = false;
        self.window_lost = 0;
        self.window_sent = 0;
    }

    /// The floor of the adaptation: it follows a target below it.
    fn floor_bps(&self) -> u32 {
        self.cfg.min_bitrate_bps.min(self.cfg.target_bitrate_bps)
    }

    /// The bytes that may be queued or in flight before admission starts
    /// skipping: the normal in-flight time (one round trip, more under
    /// loss) plus `queue_budget_ms` of queueing, at the adapted bitrate.
    fn refresh_allowance(&mut self) {
        let bitrate = i64::from(self.bitrate_bps);
        let horizon_us = i64::from(Self::in_flight_time_us(self.rtt_us, self.last_loss_ratio))
            + i64::from(self.cfg.queue_budget_ms) * 1000;
        // bitrate / 8 bytes per second x horizon seconds
        self.allowance_bytes = bitrate.saturating_mul(horizon_us) / 8 / 1_000_000;
    }

    /// Hands the adapted bitrate to the encoder whatever the gates say.
    /// Leaves the time of the last periodic publish alone.
    fn force_publish(&mut self) {
        self.published_bitrate = self.bitrate_bps;
        self.pending_bitrate = self.bitrate_bps;
    }

    /// Hands the adapted bitrate to the encoder when it changed enough and
    /// the last periodic publish is old enough.
    fn publish_if_due(&mut self, now_us: i64) {
        let current = self.bitrate_bps;
        if current == self.published_bitrate {
            return;
        }
        // Delta gate: ignore changes smaller than `min_reconfigure_delta`,
        // unless the adapted bitrate sits on a bound it can no longer move
        // away from (the user's target or the floor). The last step onto a
        // bound is often small (1'866'240 -> 2'000'000 is 7 %), and since
        // nothing moves the bitrate any further, skipping it would strand
        // the encoder just below the target, or above the floor, for the
        // rest of the share.
        let at_bound = current == self.cfg.target_bitrate_bps || current == self.floor_bps();
        if self.published_bitrate != 0 && !at_bound {
            let published = f64::from(self.published_bitrate);
            let delta = (f64::from(current) - published).abs() / published;
            if delta < self.cfg.min_reconfigure_delta {
                return;
            }
        }
        // Rate gate: never reconfigure the encoder faster than
        // `min_reconfigure_ms`.
        let min_gap_us = i64::from(self.cfg.min_reconfigure_ms) * 1000;
        if self
            .last_publish_us
            .is_some_and(|last_us| now_us.saturating_sub(last_us) < min_gap_us)
        {
            return;
        }
        self.published_bitrate = current;
        self.last_publish_us = Some(now_us);
        self.pending_bitrate = current;
    }
}

/// A byte count as the signed integer the accounting uses. A count beyond
/// `i64` saturates.
fn byte_count(bytes: usize) -> i64 {
    i64::try_from(bytes).unwrap_or(i64::MAX)
}

/// `bps x factor`, rounded half away from zero, within `u32`
/// (`scale_bitrate`, `video_send_controller.cpp`). A factor that is not a
/// number gives 0.
fn scale_bitrate(bps: u32, factor: f64) -> u32 {
    let scaled = f64::from(bps) * factor;
    if scaled <= 0.0 {
        return 0;
    }
    if scaled >= MAX_U32 {
        return u32::MAX;
    }
    // In range, so the conversion is exact.
    scaled.round() as u32
}
