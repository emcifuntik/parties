//! The media controller as pure logic: a model of the path in the BBR
//! family, driven by time (microseconds) and the events of the QUIC
//! library, with no clock and no socket of its own.
//!
//! # What it follows, and where it departs
//!
//! | Part | Follows | Departure, and why |
//! |---|---|---|
//! | Delivery-rate samples | draft-cheng-iccrg-delivery-rate-estimation, as in Linux BBR ([`super::sampler`]) | A record per transmission, found again by its send instant, because the library passes nothing per packet from send to acknowledgement |
//! | Bottleneck bandwidth | BBR v1: windowed maximum of the samples over 10 round trips; an application-limited sample enters only when it is above the maximum | None. It is what keeps a video that sends less than the path carries from talking its estimate down |
//! | Round-trip time | BBR v1 takes the smallest sample and refreshes it every 10 s with ProbeRTT | A windowed minimum over 10 s of every sample ([`MIN_RTT_WINDOW_US`]). An application-limited flow drains its own queue between frames, so its samples refresh the minimum by themselves |
//! | ProbeRTT | BBR v2/v3 and the C++ line's MsQuic patch 0004: the window drops to about one BDP, not four packets | Entered only when the flow has not been *quiet* (application-limited, or no more than one BDP in flight) for [`PROBE_RTT_INTERVAL_US`]: a media flow that is quiet between frames never needs it, so it never freezes |
//! | Start-up | BBR v1: window gain 2/ln 2, left after three rounds without 25 % growth of the estimate; the window grows only up to its target (quinn's BBR has no such cap: its start-up window grew to megabytes) | Also left after [`STARTUP_APP_LIMITED_ROUNDS`] application-limited rounds: the application, not the path, is the limit, and the window of ProbeBW still lets a sender that wants more find more |
//! | Drain, ProbeBW | BBR v1, window gain 2 | No pacing-gain cycle: quinn paces at 1.25 × window / smoothed RTT and asks the controller for nothing but the window. Probing is the window's headroom: a sender that fills two BDPs on a path with room measures a higher rate at once |
//! | Ack aggregation | BBR v1 (Linux `bbr_update_ack_aggregation`): the windowed maximum over 10 rounds of what was acknowledged beyond the estimate, added to the window once the pipe is full | Capped at one BDP instead of 100 ms of the estimate, so that the window stays within three BDPs and a collapsing path is noticed |
//! | Loss | MsQuic patch 0003 of the C++ line: random loss is not congestion; the window does not shrink on it | On persistent congestion (RFC 9002: everything lost for three PTOs, which the library reports when the path answers again) the window is held at one BDP for one round instead of four packets: on a media path that is an outage or a handover far more often than a full queue, and the queue guard below catches a path that came back slower |
//! | Queue guard | Not in BBR v1; it plays the part of BBR v2's short-term lower bound (`bw_lo`), with delay instead of loss as the signal | When every round-trip sample of [`QUEUE_GUARD_ROUNDS`] whole rounds is longer than the window explains (the whole window, queued at the estimated rate, plus a quarter of the minimum and at least [`QUEUE_GUARD_FLOOR_US`]), the path delivers less than the estimate: the estimate is set to what those rounds delivered, and the model drains through ProbeRTT. The window's own standing queue (one BDP in ProbeBW) never trips it. A path whose rate collapses is followed within a few rounds, instead of after ten rounds of a queue the window keeps full. A longer path looks the same as a queue; if the drain to one BDP does not bring the round-trip time down, it was the path, and the minimum takes what ProbeRTT measured instead of shrinking the window round after round |
//! | Smallest window | BBR: four packets | Outside ProbeRTT and recovery, the target never falls below the initial window. A connection that carried only control traffic before its video started has an estimate of what it was offered; from four packets its first second of video needed a round trip more to reach the path |
//! | Stall probing | Not in BBR; it plays the part of a sender that is not limited by its window during an outage (quinn's BBR, whose window had grown without bound, came back within 80 ms) | When a full window has gone unacknowledged for [`STALL_ROUNDS`] round trips (at least [`STALL_FLOOR_US`]), one packet beyond the window may leave every [`STALL_PROBE_INTERVAL_US`] ([`Model::window_at`]). The library's timeout probes back off exponentially, so without this a window-limited flow came back 1.6 s after a 2 s outage, as CUBIC did |
//!
//! Everything is bounded: three entries per windowed filter, and the
//! sampler's [`MAX_SEND_RECORDS`](super::sampler::MAX_SEND_RECORDS).

use super::filter::{Extremum, WindowedFilter};
use super::sampler::DeliveryRateSampler;

/// How many round trips the bandwidth estimate holds a maximum (BBR v1).
pub(crate) const BW_FILTER_ROUNDS: u64 = 10;

/// How long the round-trip estimate holds a minimum, in microseconds
/// (BBR v1's `MinRTTFilterLen`).
pub(crate) const MIN_RTT_WINDOW_US: u64 = 10_000_000;

/// How long a flow may go without being quiet before it probes for the
/// round-trip time, in microseconds (BBR v2's `ProbeRTTInterval`). Shorter
/// than [`MIN_RTT_WINDOW_US`], so that the minimum always holds a sample of
/// a drained path.
pub(crate) const PROBE_RTT_INTERVAL_US: u64 = 5_000_000;

/// How long ProbeRTT keeps the window down once it has drained, in
/// microseconds (BBR's `ProbeRTTDuration`).
pub(crate) const PROBE_RTT_DURATION_US: u64 = 200_000;

/// How many round trips the ack-aggregation estimate holds a maximum.
pub(crate) const EXTRA_ACKED_ROUNDS: u64 = 10;

/// Start-up ends after this many round trips in which the estimate grew
/// less than [`STARTUP_GROWTH_PERMILLE`] (BBR v1).
pub(crate) const FULL_BW_ROUNDS: u32 = 3;

/// Start-up ends after this many application-limited round trips.
pub(crate) const STARTUP_APP_LIMITED_ROUNDS: u32 = 3;

/// The growth of the estimate per round that keeps start-up going, in
/// thousandths (BBR v1: 1.25).
pub(crate) const STARTUP_GROWTH_PERMILLE: u64 = 1250;

/// The window gains, in thousandths of the BDP.
pub(crate) const STARTUP_GAIN_PERMILLE: u64 = 2885;
/// See [`STARTUP_GAIN_PERMILLE`]. ProbeBW keeps two BDPs (BBR v1).
pub(crate) const PROBE_BW_GAIN_PERMILLE: u64 = 2000;
/// See [`STARTUP_GAIN_PERMILLE`]. Drain and ProbeRTT keep one BDP.
pub(crate) const ONE_BDP_PERMILLE: u64 = 1000;

/// The least extra round-trip time that counts as a standing queue, in
/// microseconds. Above the 15.6 ms by which a Windows timer can be late,
/// and above the jitter of the paths the product is tested on.
pub(crate) const QUEUE_GUARD_FLOOR_US: u64 = 15_000;

/// How many consecutive rounds a queue must stand before the guard acts.
/// One round can be a burst of delayed acknowledgements.
pub(crate) const QUEUE_GUARD_ROUNDS: u32 = 2;

/// The smallest window, in packets (BBR, RFC 9002).
pub(crate) const MIN_WINDOW_PACKETS: u64 = 4;

/// A full window with nothing acknowledged for this many smallest round
/// trips is a stall: the path may be gone, or back already.
pub(crate) const STALL_ROUNDS: u64 = 3;

/// The least time without an acknowledgement that counts as a stall, in
/// microseconds.
pub(crate) const STALL_FLOOR_US: u64 = 200_000;

/// During a stall, one packet beyond the window may leave this often, in
/// microseconds: about 190 kbit/s of 1,200-byte packets.
pub(crate) const STALL_PROBE_INTERVAL_US: u64 = 50_000;

/// The phase of the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Growing toward the path's bandwidth.
    Startup,
    /// Draining the queue start-up may have built.
    Drain,
    /// Steady state: two BDPs.
    ProbeBw,
    /// About one BDP, for long enough to see the path's round-trip time.
    ProbeRtt,
}

/// The window after persistent congestion, until a packet sent after it is
/// acknowledged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Recovery {
    /// The largest packet number sent when it began.
    end_packet: Option<u64>,
}

/// What one round trip saw, for the queue guard and start-up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Round {
    /// The smallest round-trip sample of the round.
    min_rtt_us: Option<u64>,
    /// The largest delivery-rate sample of the round.
    max_rate: u64,
}

/// See the [module documentation](self).
#[derive(Clone, Debug)]
pub(crate) struct Model {
    mode: Mode,
    mtu: u64,
    initial_window: u64,
    cwnd: u64,
    /// Bytes in flight as the library last reported them, plus what was
    /// sent since.
    in_flight: u64,
    sampler: DeliveryRateSampler,
    max_bw: WindowedFilter,
    min_rtt: WindowedFilter,
    extra_acked: WindowedFilter,
    ack_epoch_start_us: u64,
    ack_epoch_acked: u64,
    round_count: u64,
    /// The largest packet number sent when the current round began: the
    /// round ends when a later packet is acknowledged.
    round_end_packet: Option<u64>,
    max_sent_packet: Option<u64>,
    round: Round,
    filled_pipe: bool,
    full_bw: u64,
    full_bw_rounds: u32,
    app_limited_rounds: u32,
    /// When the flow was last quiet: application-limited, or no more than
    /// one BDP in flight.
    last_quiet_us: u64,
    probe_rtt_done_us: Option<u64>,
    probe_rtt_round_done: bool,
    /// The smallest round-trip sample since ProbeRTT drained.
    probe_min_rtt_us: Option<u64>,
    /// Consecutive rounds with a standing queue, and the most they
    /// delivered.
    guard_rounds: u32,
    guard_max_rate: u64,
    recovery: Option<Recovery>,
    /// What the current batch of acknowledgements carried.
    batch_acked: u64,
    batch_min_rtt_us: Option<u64>,
    /// How often the queue guard cut the estimate.
    queue_guard_cuts: u64,
    /// How often the model entered ProbeRTT.
    probe_rtt_entries: u64,
    /// When something was last acknowledged, and last sent.
    last_ack_us: u64,
    last_send_us: u64,
}

impl Model {
    /// A model for a path whose datagrams carry `mtu` bytes, starting with
    /// a window of `initial_window` bytes.
    pub(crate) fn new(initial_window: u64, mtu: u64) -> Self {
        let mtu = mtu.max(1);
        let initial_window = initial_window.max(MIN_WINDOW_PACKETS * mtu);
        Self {
            mode: Mode::Startup,
            mtu,
            initial_window,
            cwnd: initial_window,
            in_flight: 0,
            sampler: DeliveryRateSampler::new(),
            max_bw: WindowedFilter::new(Extremum::Max, BW_FILTER_ROUNDS),
            min_rtt: WindowedFilter::new(Extremum::Min, MIN_RTT_WINDOW_US),
            extra_acked: WindowedFilter::new(Extremum::Max, EXTRA_ACKED_ROUNDS),
            ack_epoch_start_us: 0,
            ack_epoch_acked: 0,
            round_count: 0,
            round_end_packet: None,
            max_sent_packet: None,
            round: Round::default(),
            filled_pipe: false,
            full_bw: 0,
            full_bw_rounds: 0,
            app_limited_rounds: 0,
            last_quiet_us: 0,
            probe_rtt_done_us: None,
            probe_rtt_round_done: false,
            probe_min_rtt_us: None,
            guard_rounds: 0,
            guard_max_rate: 0,
            recovery: None,
            batch_acked: 0,
            batch_min_rtt_us: None,
            queue_guard_cuts: 0,
            probe_rtt_entries: 0,
            last_ack_us: 0,
            last_send_us: 0,
        }
    }

    // -----------------------------------------------------------------
    // What the model knows
    // -----------------------------------------------------------------

    /// The phase.
    #[cfg(test)]
    pub(crate) const fn mode(&self) -> Mode {
        self.mode
    }

    /// The bottleneck bandwidth estimate in bytes per second, once there is
    /// a sample.
    pub(crate) fn bandwidth(&self) -> Option<u64> {
        self.max_bw.get()
    }

    /// The round-trip estimate in microseconds, once there is a sample.
    #[cfg(test)]
    pub(crate) fn min_rtt_us(&self) -> Option<u64> {
        self.min_rtt.get()
    }

    /// The initial window in bytes.
    pub(crate) const fn initial_window(&self) -> u64 {
        self.initial_window
    }

    /// How often the queue guard cut the estimate.
    pub(crate) const fn queue_guard_cuts(&self) -> u64 {
        self.queue_guard_cuts
    }

    /// How often the model entered ProbeRTT.
    pub(crate) const fn probe_rtt_entries(&self) -> u64 {
        self.probe_rtt_entries
    }

    /// The smallest window.
    const fn min_window(&self) -> u64 {
        MIN_WINDOW_PACKETS * self.mtu
    }

    /// `gain` thousandths of the bandwidth-delay product, once both
    /// estimates exist.
    fn bdp(&self, gain_permille: u64) -> Option<u64> {
        let bw = u128::from(self.max_bw.get()?);
        let rtt = u128::from(self.min_rtt.get()?);
        let bdp = bw * rtt * u128::from(gain_permille) / 1_000_000 / 1000;
        Some(u64::try_from(bdp).unwrap_or(u64::MAX))
    }

    /// What the window adds for sending in bursts: MsQuic's three send
    /// quanta, one or two packets below 24 MB/s.
    fn quanta(&self) -> u64 {
        const LOW_RATE: u64 = 1_200_000;
        const HIGH_RATE: u64 = 24_000_000;
        let rate = self.max_bw.get().unwrap_or(0);
        let quantum = if rate < LOW_RATE {
            self.mtu
        } else if rate < HIGH_RATE {
            2 * self.mtu
        } else {
            (rate / 1000).min(64 * 1024)
        };
        3 * quantum
    }

    /// The window the model aims at with this gain.
    fn target_window(&self, gain_permille: u64) -> u64 {
        let Some(bdp) = self.bdp(gain_permille) else {
            // No estimate yet: the initial window, scaled like the BDP.
            let scaled = u128::from(self.initial_window) * u128::from(gain_permille) / 1000;
            return u64::try_from(scaled)
                .unwrap_or(u64::MAX)
                .max(self.initial_window);
        };
        let mut target = bdp.saturating_add(self.quanta());
        if self.filled_pipe {
            let one_bdp = self.bdp(ONE_BDP_PERMILLE).unwrap_or(0);
            let extra = self.extra_acked.get().unwrap_or(0).min(one_bdp);
            target = target.saturating_add(extra);
        }
        // Never below the initial window: a flow that was quiet has
        // measured only what it was offered, and a new flow may send that
        // much before it has measured anything (RFC 9002 section 7.2).
        target.max(self.initial_window)
    }

    /// The gain of the current phase.
    const fn gain(&self) -> u64 {
        match self.mode {
            Mode::Startup => STARTUP_GAIN_PERMILLE,
            Mode::ProbeBw => PROBE_BW_GAIN_PERMILLE,
            Mode::Drain | Mode::ProbeRtt => ONE_BDP_PERMILLE,
        }
    }

    /// The window during ProbeRTT: about one BDP.
    fn probe_rtt_window(&self) -> u64 {
        self.bdp(ONE_BDP_PERMILLE)
            .map_or(self.min_window(), |bdp| bdp.saturating_add(self.quanta()))
            .max(self.min_window())
    }

    /// How many bytes may be in flight.
    pub(crate) fn window(&self) -> u64 {
        let mut window = self.cwnd;
        if self.mode == Mode::ProbeRtt {
            window = window.min(self.probe_rtt_window());
        }
        if self.recovery.is_some() {
            window = window.min(self.probe_rtt_window());
        }
        window.max(self.min_window())
    }

    /// How many bytes may be in flight at `now_us`: [`Self::window`], and
    /// during a stall room for one more packet every
    /// [`STALL_PROBE_INTERVAL_US`].
    ///
    /// The library's own probe after a timeout (PTO) backs off
    /// exponentially: after an outage of two seconds the next one can be
    /// more than a second away, and until it is acknowledged a full window
    /// blocks video and voice alike. One packet every 50 ms finds a path
    /// that came back within 50 ms, and costs a dead path little.
    pub(crate) fn window_at(&self, now_us: u64) -> u64 {
        let window = self.window();
        let Some(min_rtt) = self.min_rtt.get() else {
            return window;
        };
        let stall_after = min_rtt.saturating_mul(STALL_ROUNDS).max(STALL_FLOOR_US);
        let stalled = self.in_flight.saturating_add(self.mtu) >= window
            && now_us.saturating_sub(self.last_ack_us) > stall_after
            && now_us.saturating_sub(self.last_send_us) >= STALL_PROBE_INTERVAL_US;
        if stalled {
            // The library sends while what is in flight plus a full packet
            // stays below the window.
            window.max(self.in_flight.saturating_add(2 * self.mtu + 1))
        } else {
            window
        }
    }

    // -----------------------------------------------------------------
    // Events
    // -----------------------------------------------------------------

    /// `bytes` left at `now_us`; `last_packet` is the largest packet number
    /// among them.
    pub(crate) fn on_sent(&mut self, now_us: u64, bytes: u64, last_packet: u64) {
        self.sampler.on_sent(now_us, self.in_flight);
        self.in_flight = self.in_flight.saturating_add(bytes);
        self.last_send_us = now_us;
        self.max_sent_packet = Some(
            self.max_sent_packet
                .map_or(last_packet, |sent| sent.max(last_packet)),
        );
    }

    /// `bytes` of a packet sent at `sent_us` were acknowledged at `now_us`.
    pub(crate) fn on_ack(&mut self, now_us: u64, sent_us: u64, bytes: u64) {
        self.sampler.on_ack(now_us, sent_us, bytes);
        self.batch_acked = self.batch_acked.saturating_add(bytes);
        let rtt = now_us.saturating_sub(sent_us);
        self.batch_min_rtt_us = Some(self.batch_min_rtt_us.map_or(rtt, |min| min.min(rtt)));
    }

    /// A batch of acknowledgements is complete. `in_flight` is what the
    /// library counts in flight now; `app_limited` whether the sender had
    /// nothing more to send before the batch; `largest_acked` the largest
    /// packet number acknowledged so far.
    pub(crate) fn on_end_acks(
        &mut self,
        now_us: u64,
        in_flight: u64,
        app_limited: bool,
        largest_acked: Option<u64>,
    ) {
        self.in_flight = in_flight;
        let acked = core::mem::take(&mut self.batch_acked);
        let batch_rtt = self.batch_min_rtt_us.take();

        if let Some(rtt) = batch_rtt {
            self.min_rtt.update(now_us, rtt);
            self.round.min_rtt_us = Some(self.round.min_rtt_us.map_or(rtt, |min| min.min(rtt)));
            if self.mode == Mode::ProbeRtt && self.probe_rtt_done_us.is_some() {
                self.probe_min_rtt_us = Some(self.probe_min_rtt_us.map_or(rtt, |min| min.min(rtt)));
            }
        }

        // The round trip: it ends when a packet sent after it began is
        // acknowledged.
        let round_start = match (largest_acked, self.round_end_packet) {
            (Some(largest), Some(end)) => largest > end,
            (Some(_), None) => true,
            (None, _) => false,
        };
        if round_start {
            self.round_count += 1;
            self.round_end_packet = self.max_sent_packet;
        }

        // The bandwidth estimate. An application-limited sample says what
        // was offered, not what the path carries: it may raise the estimate
        // but never lower it.
        let min_interval = self.min_rtt.get().unwrap_or(0);
        let sample = self.sampler.end_acks(min_interval);
        if let Some(sample) = sample {
            let max = self.max_bw.get().unwrap_or(0);
            if !sample.app_limited || sample.rate >= max {
                self.max_bw.update(self.round_count, sample.rate);
            }
            self.round.max_rate = self.round.max_rate.max(sample.rate);
        }
        let round_app_limited = sample.map_or(app_limited, |sample| sample.app_limited);

        if app_limited && in_flight < self.window() {
            self.sampler.mark_app_limited(in_flight);
        }
        if app_limited
            || self
                .bdp(ONE_BDP_PERMILLE)
                .is_some_and(|bdp| in_flight <= bdp)
        {
            self.last_quiet_us = now_us;
        }

        if acked > 0 {
            self.last_ack_us = now_us;
            self.update_ack_aggregation(now_us, acked);
        }

        if round_start {
            self.end_round(round_app_limited);
        }

        // Persistent congestion holds the window until a packet sent after
        // it is acknowledged.
        if let Some(recovery) = self.recovery {
            let over = match (largest_acked, recovery.end_packet) {
                (Some(largest), Some(end)) => largest > end,
                (Some(_), None) => true,
                (None, _) => false,
            };
            if over {
                self.recovery = None;
            }
        }

        self.update_mode(now_us, round_start);
        self.update_window(acked);
    }

    /// Packets were declared lost. Only persistent congestion changes
    /// anything: random loss is not a sign of a full queue.
    pub(crate) fn on_loss(&mut self, persistent: bool, lost_bytes: u64) {
        self.in_flight = self.in_flight.saturating_sub(lost_bytes);
        if persistent {
            self.recovery = Some(Recovery {
                end_packet: self.max_sent_packet,
            });
        }
    }

    /// The path's datagrams now carry `mtu` bytes.
    pub(crate) fn on_mtu(&mut self, mtu: u64) {
        self.mtu = mtu.max(1);
        self.cwnd = self.cwnd.max(self.min_window());
    }

    // -----------------------------------------------------------------
    // The steps of an acknowledgement
    // -----------------------------------------------------------------

    /// What was acknowledged beyond what the estimate explains: the burst
    /// the window must allow for when acknowledgements come in bunches.
    fn update_ack_aggregation(&mut self, now_us: u64, acked: u64) {
        let Some(bw) = self.max_bw.get() else {
            return;
        };
        let epoch = now_us.saturating_sub(self.ack_epoch_start_us);
        let mut expected =
            u64::try_from(u128::from(bw) * u128::from(epoch) / 1_000_000).unwrap_or(u64::MAX);
        if self.ack_epoch_acked <= expected {
            self.ack_epoch_acked = 0;
            self.ack_epoch_start_us = now_us;
            expected = 0;
        }
        self.ack_epoch_acked = self.ack_epoch_acked.saturating_add(acked);
        let extra = self.ack_epoch_acked.saturating_sub(expected).min(self.cwnd);
        self.extra_acked.update(self.round_count, extra);
    }

    /// The end of a round trip: the queue guard and the start-up check.
    fn end_round(&mut self, app_limited: bool) {
        let round = core::mem::take(&mut self.round);

        // A queue that stood for whole rounds, longer than the window
        // explains: even the whole window, queued at the estimated rate,
        // would have drained sooner. The path delivers less than the
        // estimate. Take what it delivered, and drain.
        let queued = match (round.min_rtt_us, self.min_rtt.get(), self.max_bw.get()) {
            (Some(round_min), Some(min), Some(bw)) if bw > 0 => {
                let window_us =
                    u64::try_from(u128::from(self.window()) * 1_000_000 / u128::from(bw))
                        .unwrap_or(u64::MAX);
                let explained = window_us.max(min);
                round_min > explained.saturating_add(guard_slack(min))
            }
            _ => false,
        };
        if queued && self.mode != Mode::ProbeRtt {
            self.guard_rounds += 1;
            self.guard_max_rate = self.guard_max_rate.max(round.max_rate);
            if self.guard_rounds >= QUEUE_GUARD_ROUNDS && self.guard_max_rate > 0 {
                self.max_bw.reset(self.round_count, self.guard_max_rate);
                self.queue_guard_cuts += 1;
                self.guard_rounds = 0;
                self.guard_max_rate = 0;
                // A full queue is a full pipe.
                self.filled_pipe = true;
                self.enter_probe_rtt();
            }
        } else {
            self.guard_rounds = 0;
            self.guard_max_rate = 0;
        }

        if self.filled_pipe {
            return;
        }
        if app_limited {
            self.app_limited_rounds += 1;
            if self.app_limited_rounds >= STARTUP_APP_LIMITED_ROUNDS {
                self.filled_pipe = true;
            }
            return;
        }
        let bw = self.max_bw.get().unwrap_or(0);
        let threshold = u128::from(self.full_bw) * u128::from(STARTUP_GROWTH_PERMILLE) / 1000;
        if u128::from(bw) >= threshold {
            self.full_bw = bw;
            self.full_bw_rounds = 0;
            return;
        }
        self.full_bw_rounds += 1;
        if self.full_bw_rounds >= FULL_BW_ROUNDS {
            self.filled_pipe = true;
        }
    }

    /// The phase transitions.
    fn update_mode(&mut self, now_us: u64, round_start: bool) {
        if self.mode == Mode::Startup && self.filled_pipe {
            self.mode = Mode::Drain;
        }
        if self.mode == Mode::Drain
            && self
                .bdp(ONE_BDP_PERMILLE)
                .is_none_or(|bdp| self.in_flight <= bdp.saturating_add(self.quanta()))
        {
            self.mode = Mode::ProbeBw;
        }

        if self.mode != Mode::ProbeRtt
            && self.min_rtt.get().is_some()
            && now_us.saturating_sub(self.last_quiet_us) > PROBE_RTT_INTERVAL_US
        {
            self.enter_probe_rtt();
        }
        if self.mode != Mode::ProbeRtt {
            return;
        }
        // What is sent during ProbeRTT says nothing of the bandwidth.
        self.sampler.mark_app_limited(self.in_flight);
        match self.probe_rtt_done_us {
            None => {
                if self.in_flight <= self.probe_rtt_window().saturating_add(self.mtu) {
                    self.probe_rtt_done_us = Some(now_us.saturating_add(PROBE_RTT_DURATION_US));
                    self.probe_rtt_round_done = false;
                    // The round must start after the drain.
                    self.round_end_packet = self.max_sent_packet;
                }
            }
            Some(done) => {
                if round_start {
                    self.probe_rtt_round_done = true;
                }
                if self.probe_rtt_round_done && now_us >= done {
                    // With no more than one BDP in flight for a round and
                    // more, a round-trip time still well above the minimum
                    // is the path's, not a queue of this flow: take it.
                    if let (Some(probed), Some(min)) =
                        (self.probe_min_rtt_us.take(), self.min_rtt.get())
                        && probed > min.saturating_add(queue_allowance(min))
                    {
                        self.min_rtt.reset(now_us, probed);
                    }
                    self.last_quiet_us = now_us;
                    self.probe_rtt_done_us = None;
                    self.mode = if self.filled_pipe {
                        Mode::ProbeBw
                    } else {
                        Mode::Startup
                    };
                }
            }
        }
    }

    /// Starts ProbeRTT: the window drops to about one BDP.
    fn enter_probe_rtt(&mut self) {
        self.mode = Mode::ProbeRtt;
        self.probe_rtt_entries += 1;
        self.probe_rtt_done_us = None;
        self.probe_rtt_round_done = false;
        self.probe_min_rtt_us = None;
    }

    /// The window toward its target: down at once, up by what was
    /// acknowledged.
    fn update_window(&mut self, acked: u64) {
        if self.mode == Mode::ProbeRtt {
            return;
        }
        let target = self.target_window(self.gain());
        if self.filled_pipe {
            self.cwnd = self.cwnd.saturating_add(acked).min(target);
        } else if self.cwnd < target || self.sampler.delivered() < self.initial_window {
            self.cwnd = self.cwnd.saturating_add(acked);
        }
        self.cwnd = self.cwnd.max(self.min_window());
    }
}

/// How far above the minimum a round-trip time must be to count as a
/// standing queue: half the minimum, and at least [`QUEUE_GUARD_FLOOR_US`].
const fn queue_allowance(min_rtt_us: u64) -> u64 {
    let half = min_rtt_us / 2;
    if half > QUEUE_GUARD_FLOOR_US {
        half
    } else {
        QUEUE_GUARD_FLOOR_US
    }
}

/// How far above what the window explains the round-trip time must stay
/// for the queue guard: a quarter of the minimum, and at least
/// [`QUEUE_GUARD_FLOOR_US`].
const fn guard_slack(min_rtt_us: u64) -> u64 {
    let quarter = min_rtt_us / 4;
    if quarter > QUEUE_GUARD_FLOOR_US {
        quarter
    } else {
        QUEUE_GUARD_FLOOR_US
    }
}

#[cfg(test)]
mod tests;
