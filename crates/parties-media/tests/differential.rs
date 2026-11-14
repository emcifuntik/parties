//! Differential test: the port against the C++ it was ported from.
//!
//! Generates random scripts of operations for every unit of the crate, runs
//! them against the port here and against the C++ units through a small
//! reference driver, and compares the answers operation by operation: the
//! return values, what was delivered, requested and reported lost, and the
//! observable state after every call.
//!
//! The test is ignored by default, because it needs the driver, which is
//! built from the C++ tree (`tests/cpp/driver.cpp`). While that tree
//! exists, run it like this from the repository root:
//!
//! ```text
//! clang++ -std=c++20 -O1 -ffp-contract=off -I common/include \
//!     crates/parties-media/tests/cpp/driver.cpp \
//!     common/src/video_frame_reorder.cpp common/src/video_playout.cpp \
//!     common/src/video_receive_router.cpp common/src/video_send_controller.cpp \
//!     -o target/media-driver.exe
//! PARTIES_MEDIA_CPP_DRIVER=target/media-driver.exe \
//!     cargo test -p parties-media --test differential -- --ignored --nocapture
//! ```
//!
//! (In PowerShell: `$env:PARTIES_MEDIA_CPP_DRIVER = 'target\media-driver.exe'`.)
//! `PARTIES_MEDIA_DIFF_SCRIPTS` sets the number of scripts per unit
//! (default 300) and `PARTIES_MEDIA_DIFF_SEED` the seed (default 1).
//!
//! The scripts stay inside what the C++ defines, because outside it there
//! is nothing to compare with:
//!
//! - clock readings are positive (the C++ reads 0, and -1 in one place, as
//!   "never"); they may stand still and, except for the send controller,
//!   step back a little;
//! - the send controller's clock starts 10 s from zero or later (the C++
//!   stamps its first publish at time 0, which a clock that close to zero
//!   would mistake for a recent one);
//! - numbers stay where the C++ arithmetic does not overflow, and the
//!   playout percentile within 0..=1.
//!
//! The router is compared with `playout` off: with it on, the C++ router
//! reads the clock itself in a thread of its own.

use std::fmt::Write as _;
use std::io::{BufWriter, Write as _};
use std::path::Path;
use std::process::{Command, Stdio};

use parties_media::{
    Coalescer, ConnectionStatsSample, DatagramBacklogLimits, DatagramSendBacklog, RateEstimator,
    ReorderSink, TokenBucket, VideoFrameReorderBuffer, VideoFrameReorderConfig, VideoPlayoutClock,
    VideoPlayoutConfig, VideoReceiveRouter, VideoReceiveRouterConfig, VideoReceiveSink,
    VideoSendController, VideoSendControllerConfig, ViewerVideoGate, video_backlog_threshold_bytes,
    video_backlog_threshold_bytes_loss_aware, video_backlog_threshold_bytes_rtt,
    video_seq_distance, video_seq_newer,
};
use parties_proto::ids::TrackId;
use parties_proto::media::{VideoCodecId, VideoFlags, VideoFrameHeader, VideoLayer};

/// A small generator, so that a seed names the same scripts on every
/// machine and with every version of every dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A number in `0..n`.
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next() % n }
    }

    /// A number in `lo..=hi`.
    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.below((hi - lo + 1) as u64) as i64
    }

    /// A number in `lo..=hi` that fits 32 bits.
    fn range_u32(&mut self, lo: u32, hi: u32) -> u32 {
        self.range(i64::from(lo), i64::from(hi)) as u32
    }

    fn any_u32(&mut self) -> u32 {
        (self.next() >> 32) as u32
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    /// A number in `0.0..1.0`.
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn f64_in(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }
}

/// A clock that mostly moves forward by a few milliseconds, sometimes by
/// seconds, sometimes not at all, and now and then a little backwards. It
/// starts 10 s from zero or later and never reads 0 or less.
struct Clock {
    now: i64,
    backwards: bool,
}

impl Clock {
    fn new(rng: &mut Rng, backwards: bool) -> Self {
        Self {
            now: rng.range(10_000_000, 1_000_000_000),
            backwards,
        }
    }

    fn step(&mut self, rng: &mut Rng) -> i64 {
        match rng.below(20) {
            0 | 1 => {}
            2 if self.backwards => self.now = (self.now - rng.range(1, 50_000)).max(1),
            3 | 4 => self.now += rng.range(0, 3_000_000),
            _ => self.now += rng.range(0, 40_000),
        }
        self.now
    }
}

/// A flag as the driver prints it.
fn bit(flag: bool) -> u8 {
    u8::from(flag)
}

fn header(seq: u32, keyframe: bool) -> VideoFrameHeader {
    VideoFrameHeader {
        frame_seq: seq,
        capture_ts_ms: seq,
        flags: if keyframe {
            VideoFlags::KEYFRAME
        } else {
            VideoFlags::EMPTY
        },
        layer: VideoLayer::BASE,
        codec: VideoCodecId::AV1,
        width: 1920,
        height: 1080,
    }
}

/// A sequence number to start a script at: near the wrap, near zero, near
/// the half-range, or anywhere.
fn start_seq(rng: &mut Rng) -> u32 {
    match rng.below(4) {
        0 => u32::MAX - rng.range_u32(0, 40),
        1 => rng.range_u32(0, 40),
        2 => 0x7FFF_FFF0 + rng.range_u32(0, 40),
        _ => rng.any_u32(),
    }
}

/// The scripts of one unit and what the port answered, line for line.
#[derive(Default)]
struct Trace {
    script: Vec<String>,
    port: Vec<String>,
    /// The index of the first line of each script.
    starts: Vec<usize>,
}

impl Trace {
    fn begin(&mut self) {
        self.starts.push(self.script.len());
    }

    fn push(&mut self, operation: String, answer: String) {
        self.script.push(operation);
        self.port.push(answer);
    }
}

// ---------------------------------------------------------------------------
// video_common.h and the helpers of the send controller
// ---------------------------------------------------------------------------

fn helpers(rng: &mut Rng, t: &mut Trace) {
    t.begin();
    for _ in 0..200 {
        match rng.below(3) {
            0 => {
                let a = start_seq(rng);
                let b = match rng.below(4) {
                    0 => a.wrapping_add(0x8000_0000),
                    1 => a.wrapping_add_signed(rng.range(-5, 5) as i32),
                    _ => start_seq(rng),
                };
                t.push(
                    format!("H seq {a} {b}"),
                    format!(
                        "{} {}",
                        bit(video_seq_newer(a, b)),
                        video_seq_distance(a, b)
                    ),
                );
            }
            1 => {
                let outstanding = match rng.below(5) {
                    0 => rng.range(-1_000, 0),
                    1 => rng.range(0, 1 << 40),
                    _ => rng.range(0, 5_000_000),
                };
                let bitrate = match rng.below(6) {
                    0 => 0,
                    1 => rng.range_u32(1, 100),
                    _ => rng.range_u32(100_000, 30_000_000),
                };
                let rtt = rng.range_u32(0, 3_000_000);
                t.push(
                    format!("H qdelay {outstanding} {bitrate} {rtt}"),
                    VideoSendController::queue_delay_ms(outstanding, bitrate, rtt).to_string(),
                );
            }
            _ => {
                // Up to 1.5e9: two and a half times that still fits `u32`.
                let rtt = rng.range_u32(0, 1_500_000_000);
                let loss = match rng.below(5) {
                    0 => rng.f64_in(-1.0, 0.0),
                    1 => rng.f64_in(0.0, 5.0),
                    _ => rng.f64_in(0.0, 0.1),
                };
                t.push(
                    format!("H inflight {rtt} {}", loss.to_bits()),
                    VideoSendController::in_flight_time_us(rtt, loss).to_string(),
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// datagram_backlog.h
// ---------------------------------------------------------------------------

fn datagram_state(gate: &DatagramSendBacklog, result: &str, now: i64) -> String {
    format!(
        "{result} {} {} {}",
        gate.queued(),
        gate.head_wait_us(now),
        gate.dropped()
    )
}

fn datagram(rng: &mut Rng, t: &mut Trace) {
    let limits = DatagramBacklogLimits {
        max_queued: if rng.chance(10) {
            rng.range(-3, 3) as i32
        } else {
            rng.range(1, 40) as i32
        },
        max_delay_us: if rng.chance(5) {
            rng.range(-10, 10)
        } else {
            rng.range(0, 500_000)
        },
        holdoff_us: if rng.chance(20) {
            rng.range(-5, 0)
        } else {
            rng.range(0, 300_000)
        },
    };
    let mut gate = DatagramSendBacklog::new(limits);
    let mut clock = Clock::new(rng, true);
    t.begin();
    t.push(
        format!(
            "D new {} {} {}",
            limits.max_queued, limits.max_delay_us, limits.holdoff_us
        ),
        "ok".into(),
    );
    for _ in 0..rng.range(20, 250) {
        let now = clock.step(rng);
        match rng.below(100) {
            0..45 => {
                let admitted = gate.admit(now);
                t.push(
                    format!("D admit {now}"),
                    datagram_state(&gate, if admitted { "1" } else { "0" }, now),
                );
                if admitted && rng.chance(92) {
                    gate.on_queued(now);
                    t.push(format!("D queued {now}"), datagram_state(&gate, "-", now));
                }
            }
            45..50 => {
                gate.on_queued(now);
                t.push(format!("D queued {now}"), datagram_state(&gate, "-", now));
            }
            50..53 => {
                gate.on_send_failed();
                t.push(format!("D failed {now}"), datagram_state(&gate, "-", now));
            }
            53..97 => {
                // -1 is how the C++ caller says "left without being sent".
                let waited = match rng.below(10) {
                    0 => -1,
                    1 => rng.range(-5, 5),
                    2..5 => rng.range(0, 600_000),
                    _ => rng.range(0, 30_000),
                };
                gate.on_dequeued(now, (waited != -1).then_some(waited));
                t.push(
                    format!("D dequeued {now} {waited}"),
                    datagram_state(&gate, "-", now),
                );
            }
            _ => {
                gate.reset();
                t.push(format!("D reset {now}"), datagram_state(&gate, "-", now));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// video_backlog.h
// ---------------------------------------------------------------------------

fn thresholds(rng: &mut Rng, t: &mut Trace) {
    t.begin();
    for _ in 0..200 {
        let rate = match rng.below(10) {
            0 => 0.0,
            1 => rng.f64_in(-1.0e9, 0.0),
            2 => rng.f64_in(0.0, 1.0e12),
            3 => rng.range(0, 40_000_000) as f64,
            _ => rng.f64_in(0.0, 2.0e7),
        };
        let rtt = |rng: &mut Rng| match rng.below(8) {
            0 => 0,
            1 => rng.any_u32(),
            2 => rng.range_u32(900_000, 1_100_000),
            _ => rng.range_u32(0, 600_000),
        };
        let min_rtt = rtt(rng);
        let smoothed_rtt = rtt(rng);
        let headroom = match rng.below(6) {
            0 => rng.range(-1_000_000, 0),
            1 => rng.range(0, 10_000_000),
            _ => rng.range(0, 400_000),
        };
        let loss = match rng.below(6) {
            0 => rng.any_u32(),
            1 => 0,
            _ => rng.range_u32(0, 200),
        };
        t.push(
            format!(
                "T {} {min_rtt} {headroom} {smoothed_rtt} {loss}",
                rate.to_bits()
            ),
            format!(
                "{} {} {}",
                video_backlog_threshold_bytes(rate),
                video_backlog_threshold_bytes_rtt(rate, min_rtt, headroom),
                video_backlog_threshold_bytes_loss_aware(
                    rate,
                    min_rtt,
                    headroom,
                    smoothed_rtt,
                    loss
                )
            ),
        );
    }
}

fn viewer_gate(rng: &mut Rng, t: &mut Trace) {
    let mut gate = ViewerVideoGate::new();
    let mut clock = Clock::new(rng, true);
    t.begin();
    t.push("G new".into(), "ok".into());
    // How often the viewer is over its budget in this script.
    let over_percent = rng.range(0, 60) as u64;
    for _ in 0..rng.range(20, 400) {
        let now = clock.step(rng);
        match rng.below(100) {
            0..75 => {
                let threshold = rng.range(-5, 100_000);
                let outstanding = if rng.chance(over_percent) {
                    threshold + rng.range(1, 1000)
                } else {
                    threshold - rng.range(0, 1000)
                };
                let keyframe = rng.chance(15);
                let decision = gate.admit(outstanding, threshold, keyframe);
                t.push(
                    format!("G admit {outstanding} {threshold} {}", bit(keyframe)),
                    format!(
                        "{} {} {}",
                        bit(decision.forward()),
                        bit(decision.needs_keyframe()),
                        bit(gate.awaiting_keyframe())
                    ),
                );
            }
            75..97 => {
                let allowed = gate.allow_keyframe_request(now);
                t.push(format!("G allow {now}"), bit(allowed).to_string());
            }
            _ => {
                gate.require_keyframe();
                t.push(
                    "G require".into(),
                    bit(gate.awaiting_keyframe()).to_string(),
                );
            }
        }
    }
}

fn token_bucket(rng: &mut Rng, t: &mut Trace) {
    let rate = if rng.chance(10) {
        rng.f64_in(-2.0, 0.0)
    } else {
        rng.f64_in(0.0, 60.0)
    };
    let burst = if rng.chance(10) {
        rng.f64_in(-2.0, 0.5)
    } else {
        rng.f64_in(0.0, 20.0)
    };
    let mut bucket = TokenBucket::new(rate, burst);
    let mut clock = Clock::new(rng, true);
    t.begin();
    t.push(
        format!("B new {} {}", rate.to_bits(), burst.to_bits()),
        "ok".into(),
    );
    for _ in 0..rng.range(20, 300) {
        let now = clock.step(rng);
        let cost = match rng.below(10) {
            0 => 0.0,
            1 => 2.0,
            2 => rng.f64_in(0.0, 3.0),
            _ => 1.0,
        };
        let taken = bucket.try_take_cost(now, cost);
        t.push(
            format!("B take {now} {}", cost.to_bits()),
            bit(taken).to_string(),
        );
    }
}

fn rate_estimator(rng: &mut Rng, t: &mut Trace) {
    let window = match rng.below(6) {
        0 => 0.0,
        1 => 0.5,
        2 => rng.f64_in(0.0, 3.0),
        _ => 1.0,
    };
    let mut estimator = RateEstimator::new(window);
    let mut clock = Clock::new(rng, true);
    t.begin();
    t.push(format!("E new {}", window.to_bits()), "ok".into());
    for _ in 0..rng.range(20, 300) {
        let now = clock.step(rng);
        let bytes = if rng.chance(10) {
            0
        } else {
            rng.range(0, 400_000) as usize
        };
        estimator.add(now, bytes);
        t.push(
            format!("E add {now} {bytes}"),
            format!(
                "{} {}",
                bit(estimator.ready()),
                estimator.bytes_per_second(123.0).to_bits()
            ),
        );
    }
}

fn coalescer(rng: &mut Rng, t: &mut Trace) {
    let interval = if rng.chance(10) {
        rng.range(-10, 0)
    } else {
        rng.range(0, 2_000_000)
    };
    let mut coalescer = Coalescer::new(interval);
    let mut clock = Clock::new(rng, true);
    t.begin();
    t.push(format!("C new {interval}"), "ok".into());
    for _ in 0..rng.range(20, 200) {
        let now = clock.step(rng);
        let allowed = coalescer.allow(now);
        t.push(format!("C allow {now}"), bit(allowed).to_string());
    }
}

// ---------------------------------------------------------------------------
// video_frame_reorder
// ---------------------------------------------------------------------------

/// What a reorder buffer did during one operation: `D<seq>` for a delivery,
/// `L<seq>` for a reported loss, in order.
#[derive(Default)]
struct ReorderEvents(String);

impl ReorderEvents {
    fn add(&mut self, event: std::fmt::Arguments<'_>) {
        if !self.0.is_empty() {
            self.0.push(',');
        }
        let _ = self.0.write_fmt(event);
    }

    fn take(&mut self) -> String {
        if self.0.is_empty() {
            "-".into()
        } else {
            std::mem::take(&mut self.0)
        }
    }
}

impl ReorderSink<Vec<u8>> for ReorderEvents {
    fn deliver(&mut self, header: &VideoFrameHeader, _frame: Vec<u8>) {
        self.add(format_args!("D{}", header.frame_seq));
    }

    fn lost(&mut self, first_missing_seq: u32) {
        self.add(format_args!("L{first_missing_seq}"));
    }
}

fn reorder_config(rng: &mut Rng) -> VideoFrameReorderConfig {
    if rng.chance(30) {
        return VideoFrameReorderConfig::default();
    }
    VideoFrameReorderConfig {
        min_hold_ms: rng.range_u32(0, 400),
        max_hold_ms: rng.range_u32(0, 2_000),
        rtt_hold_factor: rng.range_u32(0, 5),
        hold_extra_ms: rng.range_u32(0, 200),
        max_held_frames: rng.range(0, 12) as usize,
        max_bytes: rng.range(0, 3_000) as usize,
    }
}

fn reorder_state(
    buffer: &VideoFrameReorderBuffer<Vec<u8>>,
    events: &mut ReorderEvents,
    now: i64,
) -> String {
    format!(
        "{} {} {} {} {} {} {} {} {}",
        events.take(),
        buffer.held_frames(),
        buffer.held_bytes(),
        bit(buffer.has_baseline()),
        bit(buffer.needs_keyframe()),
        bit(buffer.keyframe_in_flight(now)),
        bit(buffer.should_request_keyframe(now)),
        buffer.last_delivered(),
        buffer.hold_us()
    )
}

fn reorder(rng: &mut Rng, t: &mut Trace) {
    let cfg = reorder_config(rng);
    let mut buffer = VideoFrameReorderBuffer::new(cfg);
    let mut events = ReorderEvents::default();
    let mut clock = Clock::new(rng, true);
    let mut cursor = start_seq(rng);
    // How scrambled the arrivals of this script are, and how many of its
    // frames are keyframes.
    let spread = rng.range(0, 14);
    let key_percent = rng.range(2, 30) as u64;
    t.begin();
    t.push(
        format!(
            "R new {} {} {} {} {} {}",
            cfg.min_hold_ms,
            cfg.max_hold_ms,
            cfg.rtt_hold_factor,
            cfg.hold_extra_ms,
            cfg.max_held_frames,
            cfg.max_bytes
        ),
        "ok".into(),
    );
    if rng.chance(15) {
        // A keyframe, then more aborted frames ahead of it than the buffer
        // remembers: the script then runs into them one by one.
        let now = clock.step(rng);
        buffer.on_frame(&header(cursor, true), vec![0; 100], now, &mut events);
        t.push(
            format!("R frame {cursor} 1 100 {now}"),
            reorder_state(&buffer, &mut events, now),
        );
        for i in 0..rng.range_u32(40, 90) {
            let seq = cursor.wrapping_add(3 + 2 * i);
            buffer.on_frame_aborted(seq, now, &mut events);
            t.push(
                format!("R aborted {seq} {now}"),
                reorder_state(&buffer, &mut events, now),
            );
        }
        cursor = cursor.wrapping_add(1);
    }
    for _ in 0..rng.range(20, 300) {
        let now = clock.step(rng);
        let near =
            |rng: &mut Rng, cursor: u32| cursor.wrapping_add_signed(rng.range(-4, spread) as i32);
        let operation = match rng.below(100) {
            0..65 => {
                let (seq, keyframe) = if rng.chance(95) {
                    let seq = near(rng, cursor);
                    cursor = cursor.wrapping_add(1);
                    (seq, rng.chance(key_percent))
                } else {
                    (rng.any_u32(), rng.chance(50))
                };
                let len = rng.range(0, 500) as usize;
                buffer.on_frame(&header(seq, keyframe), vec![0; len], now, &mut events);
                format!("R frame {seq} {} {len} {now}", bit(keyframe))
            }
            65..73 => {
                let seq = near(rng, cursor);
                let keyframe = rng.chance(70);
                buffer.on_frame_started(&header(seq, keyframe), now);
                format!("R started {seq} {} {now}", bit(keyframe))
            }
            73..81 => {
                let seq = near(rng, cursor);
                buffer.on_frame_aborted(seq, now, &mut events);
                format!("R aborted {seq} {now}")
            }
            81..95 => {
                buffer.poll(now, &mut events);
                format!("R poll {now}")
            }
            95..98 => {
                let rtt = match rng.below(4) {
                    0 => 0,
                    1 => rng.any_u32(),
                    _ => rng.range_u32(0, 600_000),
                };
                buffer.set_rtt(rtt);
                format!("R rtt {rtt} {now}")
            }
            _ => {
                buffer.reset();
                format!("R reset {now}")
            }
        };
        t.push(operation, reorder_state(&buffer, &mut events, now));
    }
}

// ---------------------------------------------------------------------------
// video_playout
// ---------------------------------------------------------------------------

fn playout(rng: &mut Rng, t: &mut Trace) {
    let cfg = if rng.chance(40) {
        VideoPlayoutConfig::default()
    } else {
        VideoPlayoutConfig {
            max_delay_ms: rng.range_u32(0, 2_000),
            window_ms: rng.range_u32(0, 5_000),
            percentile: match rng.below(4) {
                0 => 0.0,
                1 => 1.0,
                _ => rng.unit(),
            },
            decay_ms_per_s: rng.range_u32(0, 1_000),
        }
    };
    let mut playout_clock = VideoPlayoutClock::new(cfg);
    let backwards = rng.chance(33);
    let mut clock = Clock::new(rng, backwards);
    t.begin();
    t.push(
        format!(
            "P new {} {} {} {}",
            cfg.max_delay_ms,
            cfg.window_ms,
            cfg.percentile.to_bits(),
            cfg.decay_ms_per_s
        ),
        "ok".into(),
    );
    // The sender's capture clock: it starts anywhere, right before its wrap
    // too, and runs with the receiver's clock, give or take the jitter of
    // this script.
    let capture_base = start_seq(rng);
    let start = clock.now;
    let jitter_ms = rng.range(0, 400);
    for _ in 0..rng.range(20, 300) {
        let now = clock.step(rng);
        if rng.chance(2) {
            playout_clock.reset();
            t.push("P reset".into(), format!("- {}", playout_clock.delay_us()));
            continue;
        }
        // 1.4 frames from older senders carry no capture time.
        let has_capture_time = !rng.chance(5);
        let capture = if rng.chance(5) {
            rng.any_u32()
        } else {
            let elapsed_ms = (now - start) / 1000;
            let late_ms = if rng.chance(25) {
                rng.range(0, jitter_ms)
            } else {
                0
            };
            capture_base.wrapping_add((elapsed_ms - late_ms) as u32)
        };
        let at = playout_clock.playout_time(has_capture_time.then_some(capture), now);
        t.push(
            format!("P time {} {capture} {now}", bit(has_capture_time)),
            format!("{at} {}", playout_clock.delay_us()),
        );
    }
}

// ---------------------------------------------------------------------------
// video_receive_router, frames delivered at once
// ---------------------------------------------------------------------------

/// What a router did during one operation: `D<track>:<seq>` for a delivery,
/// `R<track>` for a keyframe request.
#[derive(Default)]
struct RouterEvents(Vec<(u32, String)>);

impl RouterEvents {
    fn take(&mut self) -> String {
        if self.0.is_empty() {
            return "-".into();
        }
        // The C++ visits its streams in hash order, the port in the order
        // of the track ids: compare the events of each track, in order.
        self.0.sort_by_key(|(track, _)| *track);
        let events: Vec<String> = self.0.drain(..).map(|(_, event)| event).collect();
        events.join(",")
    }
}

impl VideoReceiveSink<Vec<u8>> for RouterEvents {
    fn deliver(&mut self, track: TrackId, header: &VideoFrameHeader, _frame: Vec<u8>) {
        self.0
            .push((track.0, format!("D{}:{}", track.0, header.frame_seq)));
    }

    fn send_keyframe_request(&mut self, track: TrackId) {
        self.0.push((track.0, format!("R{}", track.0)));
    }
}

fn router_state(
    router: &VideoReceiveRouter<Vec<u8>>,
    events: &mut RouterEvents,
    now: i64,
) -> String {
    let mut line = events.take();
    for track in (1..=3).map(TrackId) {
        let stats = router.stats(track);
        let _ = write!(
            line,
            " | {} {} {} {} {} {}",
            bit(router.is_open(track)),
            bit(router.should_request_keyframe(track, now)),
            stats.frames_delivered,
            stats.keyframes_delivered,
            stats.requests_sent,
            stats.requests_paced
        );
    }
    line
}

fn router(rng: &mut Rng, t: &mut Trace) {
    let reorder_cfg = reorder_config(rng);
    let cfg = VideoReceiveRouterConfig {
        reorder: reorder_cfg,
        base_backoff_ms: if rng.chance(50) {
            500
        } else {
            rng.range_u32(0, 1_000)
        },
        max_backoff_ms: if rng.chance(50) {
            4_000
        } else {
            rng.range_u32(0, 5_000)
        },
        playout: false,
        ..VideoReceiveRouterConfig::default()
    };
    let mut router = VideoReceiveRouter::new(cfg);
    let mut events = RouterEvents::default();
    let mut clock = Clock::new(rng, true);
    // Tracks 1 to 3; in 1.4 terms, three stream ids.
    let mut cursors = [0, start_seq(rng), start_seq(rng), start_seq(rng)];
    let spread = rng.range(0, 8);
    t.begin();
    t.push(
        format!(
            "V new {} {} {} {} {} {} {} {}",
            reorder_cfg.min_hold_ms,
            reorder_cfg.max_hold_ms,
            reorder_cfg.rtt_hold_factor,
            reorder_cfg.hold_extra_ms,
            reorder_cfg.max_held_frames,
            reorder_cfg.max_bytes,
            cfg.base_backoff_ms,
            cfg.max_backoff_ms
        ),
        "ok".into(),
    );
    for _ in 0..rng.range(20, 300) {
        let now = clock.step(rng);
        let id = rng.range_u32(1, 3);
        let track = TrackId(id);
        let cursor = &mut cursors[id as usize];
        let near =
            |rng: &mut Rng, cursor: u32| cursor.wrapping_add_signed(rng.range(-3, spread) as i32);
        let operation = match rng.below(100) {
            0..8 => {
                // The C++ takes a time of 0 for "no time".
                let timed = rng.chance(50);
                router.open(track, timed.then_some(now));
                format!("V open {id} {} {now}", bit(timed))
            }
            8..11 => {
                router.close(track);
                format!("V close {id} {now}")
            }
            11..12 => {
                router.close_all();
                format!("V closeall {now}")
            }
            12..14 => {
                let rtt = rng.range_u32(0, 500_000);
                router.set_rtt(rtt);
                format!("V rtt {rtt} {now}")
            }
            14..20 => {
                let seq = near(rng, *cursor);
                let keyframe = rng.chance(70);
                router.on_frame_started(track, &header(seq, keyframe), now);
                format!("V started {id} {seq} {} {now}", bit(keyframe))
            }
            20..65 => {
                let seq = near(rng, *cursor);
                *cursor = cursor.wrapping_add(1);
                let keyframe = rng.chance(20);
                // The C++ router reads the 14-byte header from the frame,
                // so a frame is at least that long.
                let len = rng.range(14, 400) as usize;
                router.on_frame(
                    track,
                    &header(seq, keyframe),
                    vec![0; len],
                    now,
                    &mut events,
                );
                format!("V frame {id} {seq} {} {len} {now}", bit(keyframe))
            }
            65..72 => {
                let seq = near(rng, *cursor);
                let have_seq = rng.chance(70);
                router.on_frame_aborted(track, have_seq.then_some(seq), now, &mut events);
                format!("V aborted {id} {seq} {} {now}", bit(have_seq))
            }
            72..78 => {
                router.request_keyframe(track, now, &mut events);
                format!("V request {id} {now}")
            }
            _ => {
                // Bit n: the decoder of track n wants a keyframe.
                let wants = if rng.chance(60) {
                    0
                } else {
                    rng.range_u32(0, 15)
                };
                router.tick(now, |track| (wants >> track.0) & 1 != 0, &mut events);
                format!("V tick {wants} {now}")
            }
        };
        t.push(operation, router_state(&router, &mut events, now));
    }
}

// ---------------------------------------------------------------------------
// video_send_controller
// ---------------------------------------------------------------------------

fn send_config(rng: &mut Rng) -> VideoSendControllerConfig {
    if rng.chance(25) {
        return VideoSendControllerConfig::default();
    }
    let bitrate = |rng: &mut Rng| match rng.below(10) {
        0 => 0,
        1 => rng.range_u32(1, 2_000),
        _ => rng.range_u32(100_000, 30_000_000),
    };
    VideoSendControllerConfig {
        target_bitrate_bps: bitrate(rng),
        min_bitrate_bps: bitrate(rng),
        queue_budget_ms: rng.range_u32(0, 600),
        congestion_queue_ms: rng.range_u32(0, 400),
        admission_drop_ratio: rng.f64_in(0.0, 1.0),
        window_ms: if rng.chance(50) {
            500
        } else {
            rng.range_u32(0, 1_500)
        },
        congested_windows: rng.range_u32(0, 3),
        clean_windows: rng.range_u32(0, 4),
        decrease_factor: if rng.chance(10) {
            rng.f64_in(0.0, 1.6)
        } else {
            rng.f64_in(0.5, 1.0)
        },
        goodput_factor: rng.f64_in(0.0, 1.5),
        increase_factor: if rng.chance(10) {
            rng.f64_in(0.0, 3.0)
        } else {
            rng.f64_in(1.0, 1.5)
        },
        default_rtt_us: rng.range_u32(0, 1_000_000),
        min_reconfigure_ms: rng.range_u32(0, 2_000),
        min_reconfigure_delta: rng.f64_in(0.0, 0.5),
    }
}

fn send_config_text(cfg: &VideoSendControllerConfig) -> String {
    format!(
        "{} {} {} {} {} {} {} {} {} {} {} {} {} {}",
        cfg.target_bitrate_bps,
        cfg.min_bitrate_bps,
        cfg.queue_budget_ms,
        cfg.congestion_queue_ms,
        cfg.admission_drop_ratio.to_bits(),
        cfg.window_ms,
        cfg.congested_windows,
        cfg.clean_windows,
        cfg.decrease_factor.to_bits(),
        cfg.goodput_factor.to_bits(),
        cfg.increase_factor.to_bits(),
        cfg.default_rtt_us,
        cfg.min_reconfigure_ms,
        cfg.min_reconfigure_delta.to_bits()
    )
}

fn send_state(controller: &VideoSendController, result: &str) -> String {
    let stats = controller.stats();
    format!(
        "{result} {} {} {} {} {} {} {} {} {}",
        controller.bitrate_bps(),
        controller.outstanding_bytes(),
        stats.rtt_us,
        stats.queue_delay_ms,
        stats.goodput_bps,
        stats.loss_ratio.to_bits(),
        stats.admission_drops,
        stats.send_failures,
        stats.decreases
    )
}

fn send(rng: &mut Rng, t: &mut Trace) {
    let cfg = send_config(rng);
    let mut controller = VideoSendController::new(cfg);
    // Never backwards, and 10 s from zero or later: see the module
    // documentation.
    let mut clock = Clock::new(rng, false);
    let (mut suspected, mut spurious, mut sent) = (0_u64, 0_u64, 0_u64);
    // The traffic of this script.
    let frame_bytes = rng.range(200, 60_000);
    let completion_percent = rng.range(40, 100) as u64;
    let loss_percent = rng.range(0, 30) as u64;
    t.begin();
    t.push(
        format!("S new {}", send_config_text(&cfg)),
        send_state(&controller, "-"),
    );
    for _ in 0..rng.range(30, 500) {
        let now = clock.step(rng);
        match rng.below(100) {
            0..22 => {
                let admitted = controller.admit_frame();
                t.push(
                    "S admit".into(),
                    send_state(&controller, if admitted { "1" } else { "0" }),
                );
                if admitted || rng.chance(20) {
                    let bytes = rng.range(0, frame_bytes) as usize;
                    controller.on_enqueued(bytes);
                    t.push(format!("S enq {bytes}"), send_state(&controller, "-"));
                }
            }
            22..40 => {
                if rng.chance(completion_percent) {
                    let bytes = rng.range(0, frame_bytes * 2) as usize;
                    controller.on_completed(bytes);
                    t.push(format!("S done {bytes}"), send_state(&controller, "-"));
                }
            }
            40..42 => {
                controller.on_send_failed();
                t.push("S fail".into(), send_state(&controller, "-"));
            }
            42..44 => {
                controller.on_encoder_drop();
                t.push("S encdrop".into(), send_state(&controller, "-"));
            }
            44..54 => {
                let rtt = match rng.below(8) {
                    0 => 0,
                    1 => rng.range_u32(1, 2_000_000),
                    _ => rng.range_u32(5_000, 300_000),
                };
                sent += rng.below(200);
                if rng.chance(loss_percent) {
                    suspected += rng.below(40);
                }
                if rng.chance(10) {
                    spurious += rng.below(10);
                }
                // Now and then a counter goes backwards.
                if rng.chance(2) {
                    sent = sent.saturating_sub(rng.below(300));
                    suspected = suspected.saturating_sub(rng.below(30));
                }
                controller.on_connection_stats(
                    now,
                    &ConnectionStatsSample {
                        rtt_us: rtt,
                        suspected_lost_packets: suspected,
                        spurious_lost_packets: spurious,
                        sent_packets: sent,
                    },
                );
                t.push(
                    format!("S stats {now} {rtt} {suspected} {spurious} {sent}"),
                    send_state(&controller, "-"),
                );
            }
            54..88 => {
                controller.tick(now);
                t.push(format!("S tick {now}"), send_state(&controller, "-"));
            }
            88..90 => {
                let bps = match rng.below(6) {
                    0 => 0,
                    1 => rng.range_u32(1, 2_000),
                    _ => rng.range_u32(100_000, 30_000_000),
                };
                controller.set_target_bitrate(bps);
                t.push(format!("S target {bps}"), send_state(&controller, "-"));
            }
            90..91 => {
                if rng.chance(50) {
                    controller.reset();
                    t.push("S reset".into(), send_state(&controller, "-"));
                } else {
                    let cfg = send_config(rng);
                    controller.reset_with(cfg);
                    t.push(
                        format!("S resetwith {}", send_config_text(&cfg)),
                        send_state(&controller, "-"),
                    );
                }
            }
            91..92 => {
                controller.clear_outstanding();
                t.push("S clear".into(), send_state(&controller, "-"));
            }
            92..98 => {
                let update = controller
                    .take_bitrate_update()
                    .map_or_else(|| "none".to_owned(), |bps| bps.to_string());
                t.push("S takebr".into(), send_state(&controller, &update));
            }
            _ => {
                let request = controller.take_keyframe_request();
                t.push(
                    "S takekf".into(),
                    send_state(&controller, if request { "1" } else { "0" }),
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Running the driver and comparing
// ---------------------------------------------------------------------------

type Generator = fn(&mut Rng, &mut Trace);

/// Every unit: the name the report uses, and the generator of one script.
const UNITS: [(&str, Generator); 11] = [
    ("video_common and helpers", helpers),
    ("datagram_backlog", datagram),
    ("video_backlog thresholds", thresholds),
    ("video_backlog viewer gate", viewer_gate),
    ("video_backlog token bucket", token_bucket),
    ("video_backlog rate estimator", rate_estimator),
    ("video_backlog coalescer", coalescer),
    ("video_frame_reorder", reorder),
    ("video_playout", playout),
    ("video_receive_router", router),
    ("video_send_controller", send),
];

/// Runs a script through the C++ driver and returns one answer per line.
fn run_driver(driver: &Path, script: &[String]) -> Vec<String> {
    let mut child = Command::new(driver)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap_or_else(|error| panic!("cannot run the driver {}: {error}", driver.display()));
    let stdin = child.stdin.take().expect("the driver's input is a pipe");
    // The driver answers while it reads, so write from a second thread.
    let output = std::thread::scope(|scope| {
        scope.spawn(move || {
            let mut stdin = BufWriter::new(stdin);
            for line in script {
                if writeln!(stdin, "{line}").is_err() {
                    break;
                }
            }
        });
        child.wait_with_output()
    })
    .expect("the driver's output");
    assert!(
        output.status.success(),
        "the driver failed: {}",
        output.status
    );
    String::from_utf8(output.stdout)
        .expect("the driver prints ASCII")
        .lines()
        .map(str::to_owned)
        .collect()
}

fn env_number(name: &str, default: u64) -> u64 {
    match std::env::var(name) {
        Ok(text) => text
            .parse()
            .unwrap_or_else(|_| panic!("{name} is not a number: {text}")),
        Err(_) => default,
    }
}

#[test]
#[ignore = "needs the C++ reference driver; see the documentation of this file"]
fn port_answers_like_the_cpp() {
    let driver = std::env::var("PARTIES_MEDIA_CPP_DRIVER").expect(
        "set PARTIES_MEDIA_CPP_DRIVER to the reference driver built from tests/cpp/driver.cpp",
    );
    let scripts = env_number("PARTIES_MEDIA_DIFF_SCRIPTS", 300);
    let seed = env_number("PARTIES_MEDIA_DIFF_SEED", 1);
    let mut differing_units = Vec::new();
    for (index, (unit, generate)) in (0_u64..).zip(UNITS) {
        // A stream of its own per unit; the state is never zero.
        let mut rng = Rng((seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (index << 56)) | 1);
        let mut trace = Trace::default();
        for _ in 0..scripts {
            generate(&mut rng, &mut trace);
        }
        let cpp = run_driver(Path::new(&driver), &trace.script);
        assert_eq!(
            cpp.len(),
            trace.port.len(),
            "{unit}: the driver did not answer every operation"
        );
        let mut differences = 0;
        for (line, (cpp, port)) in cpp.iter().zip(&trace.port).enumerate() {
            if cpp == port {
                continue;
            }
            differences += 1;
            // After the first difference of a script the two sides may be
            // in different states, so only the first few say something.
            if differences <= 3 {
                let script = trace.starts.partition_point(|&start| start <= line) - 1;
                let start = trace.starts[script];
                println!(
                    "{unit}: script {script}, operation {} differs",
                    line - start
                );
                println!("  {}", trace.script[start]);
                for i in (start + 1).max(line.saturating_sub(12))..line {
                    println!("  {:<56} -> {}", trace.script[i], trace.port[i]);
                }
                println!("  {}", trace.script[line]);
                println!("    C++:  {cpp}");
                println!("    port: {port}");
            }
        }
        println!(
            "{unit}: {scripts} scripts, {} operations, {differences} differences",
            trace.script.len()
        );
        if differences > 0 {
            differing_units.push(unit);
        }
    }
    assert!(
        differing_units.is_empty(),
        "the port and the C++ differ in: {differing_units:?}"
    );
}
