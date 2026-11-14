//! The model against a simulated path: a bottleneck of a given rate behind a
//! drop-tail queue, a fixed propagation delay, optional loss and outages,
//! and an application that either always has data or offers video frames.
//! Time advances in steps of [`STEP_US`]; nothing here reads a clock.

use std::collections::VecDeque;

use super::{Mode, Model, PROBE_RTT_DURATION_US, STALL_PROBE_INTERVAL_US};

const MTU: u64 = 1200;
const STEP_US: u64 = 250;
const INITIAL_WINDOW: u64 = 12_000;

/// What the application offers.
#[derive(Clone, Copy, Debug)]
enum App {
    /// Always more to send.
    Bulk,
    /// A frame of `bytes` every `interval_us`.
    Frames { bytes: u64, interval_us: u64 },
}

/// A video of `bits_per_second` at 60 frames a second.
const fn video(bits_per_second: u64) -> App {
    App::Frames {
        bytes: bits_per_second / 8 / 60,
        interval_us: 16_667,
    }
}

#[derive(Clone, Copy, Debug)]
struct Packet {
    number: u64,
    sent_us: u64,
    /// `None`: dropped on the way, or its acknowledgement was.
    ack_us: Option<u64>,
}

struct Sim {
    model: Model,
    now: u64,
    app: App,
    backlog: u64,
    next_frame_us: u64,
    /// Bottleneck rate in bytes per second.
    rate: u64,
    rtt_us: u64,
    queue_limit: u64,
    /// When the bottleneck is free again.
    link_free_us: u64,
    /// Drop every `n`th packet; 0 drops none.
    drop_every: u64,
    /// Nothing passes in `[start, end)`.
    outage: Option<(u64, u64)>,
    next_number: u64,
    in_flight: VecDeque<Packet>,
    in_flight_bytes: u64,
    largest_acked: Option<u64>,
    queue_drops: u64,
    /// Every mode the model was in, with when it entered it.
    modes: Vec<(u64, Mode)>,
    /// The largest queueing delay at the bottleneck in the last report
    /// period.
    max_queue_us: u64,
    /// When the last acknowledgement or loss probe happened.
    last_progress_us: u64,
    /// When the last acknowledgement arrived.
    last_ack_us: u64,
    /// The probe timeout: three round trips, doubled after every probe
    /// that brought nothing back (the library's PTO backs off the same way).
    pto_us: u64,
}

/// How much a video sender keeps queued at most: what the server's gate
/// lets wait before it drops frames.
const FRAME_BACKLOG_CAP: u64 = 200_000;

impl Sim {
    fn new(app: App, rate: u64, rtt_us: u64) -> Self {
        Self {
            model: Model::new(INITIAL_WINDOW, MTU),
            now: 0,
            app,
            backlog: 0,
            next_frame_us: 0,
            rate,
            rtt_us,
            // 200 ms of the rate, as the test relay has.
            queue_limit: rate / 5,
            link_free_us: 0,
            drop_every: 0,
            outage: None,
            next_number: 0,
            in_flight: VecDeque::new(),
            in_flight_bytes: 0,
            largest_acked: None,
            queue_drops: 0,
            modes: vec![(0, Mode::Startup)],
            max_queue_us: 0,
            last_progress_us: 0,
            last_ack_us: 0,
            pto_us: 3 * rtt_us,
        }
    }

    fn in_outage(&self, at: u64) -> bool {
        self.outage
            .is_some_and(|(start, end)| at >= start && at < end)
    }

    fn bdp(&self) -> u64 {
        self.rate * self.rtt_us / 1_000_000
    }

    /// Runs for `duration_us`.
    fn run(&mut self, duration_us: u64) {
        let end = self.now + duration_us;
        while self.now < end {
            self.step();
            self.now += STEP_US;
        }
    }

    fn step(&mut self) {
        let now = self.now;
        // Acknowledgements due by now, in send order.
        let mut acked_any = false;
        let mut lost = Vec::new();
        let mut index = 0;
        while index < self.in_flight.len() {
            let Some(&packet) = self.in_flight.get(index) else {
                break;
            };
            match packet.ack_us {
                Some(at) if at <= now => {
                    self.model.on_ack(now, packet.sent_us, MTU);
                    self.in_flight_bytes -= MTU;
                    self.largest_acked = Some(
                        self.largest_acked
                            .map_or(packet.number, |l| l.max(packet.number)),
                    );
                    self.in_flight.remove(index);
                    acked_any = true;
                }
                _ => index += 1,
            }
        }
        if acked_any {
            self.last_progress_us = now;
            self.last_ack_us = now;
            self.pto_us = 3 * self.rtt_us;
            // Loss detection: three later packets acknowledged.
            let largest = self.largest_acked.unwrap_or(0);
            self.in_flight.retain(|packet| {
                let gone = packet.ack_us.is_none() && packet.number + 3 <= largest;
                if gone {
                    lost.push(*packet);
                }
                !gone
            });
            for packet in &lost {
                self.in_flight_bytes -= MTU;
                let persistent = self.in_outage(packet.sent_us);
                self.model.on_loss(persistent, MTU);
                // What was lost is sent again.
                if self.backlog != u64::MAX {
                    self.backlog += MTU;
                }
            }
            let app_limited = self.backlog == 0;
            self.model
                .on_end_acks(now, self.in_flight_bytes, app_limited, self.largest_acked);
        }

        // The application.
        match self.app {
            App::Bulk => self.backlog = u64::MAX,
            App::Frames { bytes, interval_us } => {
                if self.backlog == u64::MAX {
                    self.backlog = 0;
                }
                while now >= self.next_frame_us {
                    self.backlog = (self.backlog + bytes).min(FRAME_BACKLOG_CAP);
                    self.next_frame_us += interval_us;
                }
            }
        }

        // Sending, as far as the window allows; a loss probe beyond it when
        // nothing has been heard for a probe timeout (the library's PTO).
        let mut probe =
            !self.in_flight.is_empty() && now.saturating_sub(self.last_progress_us) > self.pto_us;
        while self.backlog > 0 && (probe || self.in_flight_bytes + MTU < self.model.window_at(now))
        {
            if probe {
                probe = false;
                self.last_progress_us = now;
                self.pto_us *= 2;
            }
            let number = self.next_number;
            self.next_number += 1;
            self.model.on_sent(now, MTU, number);
            if self.backlog != u64::MAX {
                self.backlog = self.backlog.saturating_sub(MTU);
            }
            let start = self.link_free_us.max(now);
            let queued_bytes = (start - now) * self.rate / 1_000_000;
            let dropped_here =
                self.drop_every > 0 && number % self.drop_every == self.drop_every - 1;
            let ack_us = if queued_bytes + MTU > self.queue_limit {
                self.queue_drops += 1;
                None
            } else {
                self.link_free_us = start + MTU * 1_000_000 / self.rate;
                self.max_queue_us = self.max_queue_us.max(start - now);
                let at = self.link_free_us + self.rtt_us;
                if dropped_here || self.in_outage(now) || self.in_outage(at) {
                    None
                } else {
                    Some(at)
                }
            };
            self.in_flight.push_back(Packet {
                number,
                sent_us: now,
                ack_us,
            });
            self.in_flight_bytes += MTU;
        }

        let mode = self.model.mode();
        if self.modes.last().map(|&(_, last)| last) != Some(mode) {
            self.modes.push((now, mode));
        }
    }

    fn was_in(&self, mode: Mode, from_us: u64) -> bool {
        self.modes
            .iter()
            .any(|&(at, entered)| at >= from_us && entered == mode)
    }
}

fn mbps(megabits: u64) -> u64 {
    megabits * 1_000_000 / 8
}

fn within(value: u64, expected: u64, percent: u64) -> bool {
    value * 100 >= expected * (100 - percent) && value * 100 <= expected * (100 + percent)
}

#[test]
fn startup_ends_on_a_bulk_flow_with_the_bottleneck_found() {
    let mut sim = Sim::new(App::Bulk, mbps(10), 40_000);
    sim.run(3_000_000);
    let bw = sim.model.bandwidth().expect("an estimate");
    assert!(within(bw, sim.rate, 15), "estimate {bw}, path {}", sim.rate);
    assert_eq!(sim.model.mode(), Mode::ProbeBw, "{:?}", sim.modes);
    assert!(sim.was_in(Mode::Drain, 0));
    // Two BDPs and a little: not the megabytes of an unbounded start-up.
    let window = sim.model.window();
    assert!(
        window <= 3 * sim.bdp() + 10 * MTU,
        "window {window}, BDP {}",
        sim.bdp()
    );
    assert!(window >= sim.bdp(), "window {window}, BDP {}", sim.bdp());
}

#[test]
fn an_application_limited_flow_leaves_startup_with_a_bounded_window() {
    // A 4 Mbit/s video on a 100 Mbit/s path of 20 ms.
    let mut sim = Sim::new(video(4_000_000), mbps(100), 20_000);
    sim.run(3_000_000);
    assert_eq!(sim.model.mode(), Mode::ProbeBw, "{:?}", sim.modes);
    let window = sim.model.window();
    // The window follows what the video needs, not the path's 250 kB BDP.
    assert!(window < 100_000, "window {window}");
    // Quiet between frames: no ProbeRTT, so no freeze.
    assert!(!sim.was_in(Mode::ProbeRtt, 0), "{:?}", sim.modes);
}

#[test]
fn application_limited_samples_do_not_lower_the_estimate() {
    let mut sim = Sim::new(App::Bulk, mbps(10), 40_000);
    sim.run(2_000_000);
    let before = sim.model.bandwidth().expect("an estimate");
    // The application now offers a tenth of the path, for 200 rounds.
    sim.app = video(1_000_000);
    sim.backlog = 0;
    sim.next_frame_us = sim.now;
    sim.run(8_000_000);
    let after = sim.model.bandwidth().expect("an estimate");
    assert!(after >= before * 9 / 10, "before {before}, after {after}");
}

#[test]
fn probing_finds_the_bandwidth_when_the_application_wants_more() {
    let mut sim = Sim::new(video(4_000_000), mbps(40), 20_000);
    sim.run(3_000_000);
    let low = sim.model.bandwidth().expect("an estimate");
    assert!(low < mbps(40) / 2, "estimate {low} while offering 4 Mbit/s");
    sim.app = App::Bulk;
    sim.run(1_000_000);
    let high = sim.model.bandwidth().expect("an estimate");
    assert!(
        high >= mbps(40) * 8 / 10,
        "estimate {high} after a second of bulk"
    );
}

#[test]
fn a_quiet_flow_never_probes_for_the_round_trip_time() {
    // 22 s on a steady 50 ms path, as `steady-rtt-50ms`: longer than two
    // ProbeRTT intervals and two minimum-RTT windows.
    let mut sim = Sim::new(video(4_000_000), mbps(40), 50_000);
    sim.run(22_000_000);
    assert!(!sim.was_in(Mode::ProbeRtt, 0), "{:?}", sim.modes);
    let rtt = sim.model.min_rtt_us().expect("an estimate");
    assert!((50_000..52_000).contains(&rtt), "min RTT {rtt}");
}

#[test]
fn the_minimum_rtt_follows_a_longer_path_without_starving_the_flow() {
    let mut sim = Sim::new(video(4_000_000), mbps(40), 20_000);
    sim.run(3_000_000);
    assert!(sim.model.min_rtt_us().is_some_and(|rtt| rtt < 25_000));
    // The route changes: 60 ms from now on. 4 Mbit/s needs 30 kB in flight
    // at 60 ms; the window must keep up while the minimum still says 20.
    sim.rtt_us = 60_000;
    let mut worst_backlog = 0;
    for _ in 0..(11_000_000 / STEP_US) {
        sim.step();
        sim.now += STEP_US;
        worst_backlog = worst_backlog.max(sim.backlog);
    }
    // At most two frames wait at any time: the flow is not starved.
    assert!(worst_backlog < 20_000, "backlog up to {worst_backlog}");
    // After the minimum's window, the estimate is the new path's.
    let rtt = sim.model.min_rtt_us().expect("an estimate");
    assert!((60_000..70_000).contains(&rtt), "min RTT {rtt}");
}

#[test]
fn a_route_change_beyond_what_the_window_covers_is_taken_after_one_drain() {
    // 20 ms to 200 ms: the window of the old path cannot carry the video,
    // which then looks like a standing queue. One drain shows it is not.
    let mut sim = Sim::new(video(4_000_000), mbps(40), 20_000);
    sim.run(3_000_000);
    sim.rtt_us = 200_000;
    sim.run(3_000_000);
    let rtt = sim.model.min_rtt_us().expect("an estimate");
    assert!((200_000..220_000).contains(&rtt), "min RTT {rtt}");
    assert!(sim.model.queue_guard_cuts() >= 1);
    // The video flows again: 4 Mbit/s needs 100 kB in flight at 200 ms.
    sim.run(2_000_000);
    assert!(
        sim.model.window() >= 100_000,
        "window {}",
        sim.model.window()
    );
    assert!(sim.backlog < 30_000, "backlog {}", sim.backlog);
}

#[test]
fn a_flow_that_is_never_quiet_probes_gently_and_comes_back() {
    let mut sim = Sim::new(App::Bulk, mbps(10), 40_000);
    sim.run(4_000_000);
    assert!(!sim.was_in(Mode::ProbeRtt, 0));
    // Watch the window through the next ProbeRTT.
    let mut smallest = u64::MAX;
    let mut entered = None;
    let mut left = None;
    for _ in 0..(4_000_000 / STEP_US) {
        sim.step();
        sim.now += STEP_US;
        if sim.model.mode() == Mode::ProbeRtt {
            entered.get_or_insert(sim.now);
            smallest = smallest.min(sim.model.window());
        } else if entered.is_some() && left.is_none() {
            left = Some(sim.now);
        }
    }
    let entered = entered.expect("a bulk flow probes for the round-trip time");
    let left = left.expect("and leaves ProbeRTT");
    // About one BDP, not four packets.
    assert!(
        smallest >= sim.bdp() * 8 / 10,
        "window {smallest}, BDP {}",
        sim.bdp()
    );
    let lasted = left - entered;
    assert!(
        (PROBE_RTT_DURATION_US..PROBE_RTT_DURATION_US + 400_000).contains(&lasted),
        "ProbeRTT lasted {lasted} us"
    );
}

#[test]
fn the_window_recovers_after_an_outage() {
    let mut sim = Sim::new(video(4_000_000), mbps(40), 20_000);
    sim.run(3_000_000);
    let window_before = sim.model.window();
    let bw_before = sim.model.bandwidth().expect("an estimate");
    let start = sim.now;
    sim.outage = Some((start, start + 2_000_000));
    sim.run(2_000_000);
    // The path is back; the first acknowledgements report the outage's
    // packets lost, as persistent congestion.
    sim.run(500_000);
    let bw_after = sim.model.bandwidth().expect("an estimate");
    assert!(
        bw_after >= bw_before,
        "the model is kept: {bw_after} < {bw_before}"
    );
    assert!(
        sim.model.window() >= window_before * 9 / 10,
        "window {} after, {window_before} before",
        sim.model.window()
    );
    // What queued during the outage has gone out.
    assert!(
        sim.backlog < 20_000,
        "backlog {} left after 500 ms",
        sim.backlog
    );
}

#[test]
fn a_stalled_window_finds_the_path_again_without_waiting_for_the_backed_off_timeout() {
    let mut sim = Sim::new(video(4_000_000), mbps(40), 20_000);
    sim.run(3_000_000);
    let start = sim.now;
    let end = start + 2_000_000;
    sim.outage = Some((start, end));
    let sent_before = sim.next_number;
    sim.run(2_000_000);
    // During the outage: a trickle beyond the window, not a flood. The
    // window is about 2 BDPs (17 packets); 2 s of one packet per 50 ms is
    // 40 more, and the backed-off timeout adds a handful.
    let sent = sim.next_number - sent_before;
    assert!(sent < 80, "{sent} packets sent into the outage");
    // The path is back: the next acknowledgement comes within a probe
    // interval and a round trip, not after the timeout's next doubling.
    while sim.last_ack_us < end && sim.now < end + 1_000_000 {
        sim.step();
        sim.now += STEP_US;
    }
    let back = sim.last_ack_us.saturating_sub(end);
    assert!(
        sim.last_ack_us >= end && back <= STALL_PROBE_INTERVAL_US + 2 * sim.rtt_us,
        "first acknowledgement {back} us after the path came back"
    );
}

#[test]
fn a_path_whose_rate_collapses_is_followed_within_a_second() {
    // A 4 Mbit/s video on a 40 Mbit/s path that falls to 2 Mbit/s.
    let mut sim = Sim::new(video(4_000_000), mbps(40), 30_000);
    sim.run(3_000_000);
    sim.rate = mbps(2);
    sim.queue_limit = sim.rate / 5;
    sim.run(1_000_000);
    let bw = sim.model.bandwidth().expect("an estimate");
    assert!(
        bw <= mbps(2) * 3 / 2,
        "estimate {bw} a second after the collapse"
    );
    // From now on the queue stays short and nothing overflows it.
    sim.max_queue_us = 0;
    let drops = sim.queue_drops;
    sim.run(3_000_000);
    assert_eq!(sim.queue_drops, drops, "the queue overflowed");
    assert!(
        sim.max_queue_us < 120_000,
        "queueing delay {} us",
        sim.max_queue_us
    );
    assert!(sim.model.queue_guard_cuts() >= 1);
}

#[test]
fn a_lossy_long_path_never_holds_the_video_back() {
    // `rtt-300ms-3pct`: a 4 Mbit/s video over 300 ms with 3 % loss, on a
    // path with room to spare.
    let mut sim = Sim::new(video(4_000_000), mbps(40), 300_000);
    sim.drop_every = 33;
    sim.run(3_000_000);
    let mut worst_backlog = 0;
    for _ in 0..(20_000_000 / STEP_US) {
        sim.step();
        sim.now += STEP_US;
        worst_backlog = worst_backlog.max(sim.backlog);
    }
    // At most a keyframe (three frames) and its retransmissions wait.
    assert!(worst_backlog < 40_000, "backlog up to {worst_backlog}");
    assert!(!sim.was_in(Mode::ProbeRtt, 0), "{:?}", sim.modes);
}

#[test]
fn a_quiet_flow_keeps_at_least_the_initial_window() {
    // A connection that carried only a trickle before its video started.
    let mut sim = Sim::new(
        App::Frames {
            bytes: 1200,
            interval_us: 250_000,
        },
        mbps(40),
        300_000,
    );
    sim.run(3_000_000);
    assert!(sim.model.bandwidth().is_some_and(|bw| bw < 10_000));
    assert!(
        sim.model.window() >= INITIAL_WINDOW,
        "window {}",
        sim.model.window()
    );
    // When the video starts, the window grows from there: about one
    // doubling per round trip, as start-up does.
    sim.app = video(4_000_000);
    sim.run(2_500_000);
    assert!(sim.backlog < 40_000, "backlog {} after 2.5 s", sim.backlog);
}

#[test]
fn random_loss_does_not_shrink_the_window() {
    let mut sim = Sim::new(App::Bulk, mbps(10), 40_000);
    sim.drop_every = 10;
    sim.run(3_000_000);
    let bw = sim.model.bandwidth().expect("an estimate");
    // A tenth is lost, the rest is delivered at the path's rate.
    assert!(bw >= mbps(10) * 8 / 10, "estimate {bw}");
    assert!(
        sim.model.window() >= sim.bdp() * 3 / 2,
        "window {}",
        sim.model.window()
    );
}
