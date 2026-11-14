//! The scenarios of the transport spike.
//!
//! The network conditions and the pass thresholds are those of
//! `tests/video_network_test.cpp` and `tests/voice_congestion_test.cpp`,
//! copied value by value: [`video_scenarios`] is the table of the first,
//! [`run_voice`] the two directions of the second. A scenario builds its
//! own server, relays and peers, each on a runtime of its own, runs for
//! its time and returns what was measured together with every threshold it
//! missed. Nothing here adjusts a threshold.
//!
//! What differs from the C++ tests, on purpose:
//!
//! - The publisher of a video scenario also talks (50 voice datagrams a
//!   second of 80 bytes, 1 % of the video's bytes), so that every scenario
//!   also says what the listeners heard. [`KitConfig::voice_with_video`]
//!   turns it off.
//! - The two voice scenarios use connections of their own instead of
//!   sharing two clients.
//! - Ports are picked by the operating system.
//! - [`run_outage`] has no C++ counterpart and no threshold: it measures
//!   how long video and voice take to come back after the path returns.

use core::fmt::Write as _;
use core::net::SocketAddr;
use core::time::Duration;
use std::sync::Arc;

use parties_media::DatagramBacklogLimits;
use parties_proto::ids::TrackId;
use thiserror::Error;

use crate::clock::now_us;
use crate::dgram::DatagramPolicy;
use crate::metrics::{Distribution, VoiceReport, first_decoded_after};
use crate::peer::{
    DEFAULT_VOICE_PAYLOAD, Pinger, Publisher, PublisherOptions, PublisherReport, Viewer,
    ViewerOptions, ViewerVideoReport,
};
use crate::relay::{DirectionStats, ImpairedRelay, LinkImpairment, Outage};
use crate::runtime::{PeerRuntime, RuntimeError, Timers, timer_granularity};
use crate::server::{ForwardingServer, ServerOptions, SessionReport};
use crate::stack::{ServerPin, StackConfig, StackError};

/// How often a peer tries to connect before a scenario gives up. A
/// handshake through a path that loses a quarter of its packets can time
/// out; the C++ tests have one try.
pub const CONNECT_ATTEMPTS: u32 = 3;

/// Why a scenario could not run. A scenario that ran and missed a
/// threshold is not an error: see the `failures` of its outcome.
#[derive(Debug, Error)]
pub enum ScenarioError {
    /// A runtime or a thread could not be started.
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    /// A peer or the server failed to set up.
    #[error(transparent)]
    Stack(#[from] StackError),
    /// A relay could not be started.
    #[error("the relay could not be started: {0}")]
    Relay(#[from] std::io::Error),
}

/// How a run of the kit is set up: which stack, which timers, which
/// datagram policy. [`KitConfig::from_env`] reads it from the environment,
/// so that one test binary measures every variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KitConfig {
    /// The stack of the server and of every peer.
    pub stack: StackConfig,
    /// How finely the runtimes look at their timers.
    pub timers: Timers,
    /// How the server admits media datagrams toward a session.
    pub server_datagrams: DatagramPolicy,
    /// How a publisher admits its own media datagrams.
    pub client_datagrams: DatagramPolicy,
    /// Whether the publisher's send controller is given packet loss, where
    /// the stack knows it.
    pub feed_loss: bool,
    /// Whether the publisher of a video scenario also sends voice.
    pub voice_with_video: bool,
}

impl Default for KitConfig {
    /// `parties-transport` as it is, fine timers, the ported datagram gate
    /// on both ends.
    fn default() -> Self {
        Self {
            stack: StackConfig::WRAPPED,
            timers: Timers::Fine,
            server_datagrams: DatagramPolicy::AgeGate(DatagramBacklogLimits::SERVER),
            client_datagrams: DatagramPolicy::AgeGate(DatagramBacklogLimits::CLIENT),
            feed_loss: true,
            voice_with_video: true,
        }
    }
}

impl KitConfig {
    /// The configuration the environment asks for; the default where it
    /// asks for nothing.
    ///
    /// | Variable | Values |
    /// |---|---|
    /// | `PARTIES_TESTKIT_STACK` | `wrapped` (default), `wrapped-cubic`, `wrapped-newreno`, `wrapped-bbr`, `wrapped-media`, `raw-cubic`, `raw-newreno`, `raw-bbr` |
    /// | `PARTIES_TESTKIT_TIMERS` | `fine` (default), `coarse` |
    /// | `PARTIES_TESTKIT_DATAGRAMS` | `gate` (default): the ported 1.3 gate; `transport`: the send buffer alone |
    /// | `PARTIES_TESTKIT_DATAGRAM_BUFFER` | The datagram send buffer in bytes (default 32768) |
    /// | `PARTIES_TESTKIT_LOSS_STATS` | `1` (default) or `0`: whether the send controller is given packet loss |
    /// | `PARTIES_TESTKIT_VOICE` | `1` (default) or `0`: voice next to video |
    /// | `PARTIES_TESTKIT_INITIAL_WINDOW` | Raw stack: the initial congestion window in bytes |
    /// | `PARTIES_TESTKIT_ACK_THRESHOLD` | Raw stack: packets per acknowledgement asked of the peer |
    /// | `PARTIES_TESTKIT_MAX_ACK_DELAY_MS` | Raw stack: the acknowledgement delay asked of the peer |
    /// | `PARTIES_TESTKIT_GSO` | Raw stack: `1` or `0`, segmentation offload |
    /// | `PARTIES_TESTKIT_PACKET_THRESHOLD` | Both stacks: the reordering threshold of loss detection, in packets |
    /// | `PARTIES_TESTKIT_TIME_THRESHOLD` | Both stacks: the time threshold of loss detection, in thousandths of the round-trip time |
    /// | `PARTIES_TESTKIT_UNI_STREAMS` | Both stacks: how many frame streams may be open at once |
    ///
    /// A value that does not parse is ignored.
    #[must_use]
    pub fn from_env() -> Self {
        let var = |name: &str| std::env::var(name).ok();
        let number = |name: &str| var(name).and_then(|value| value.parse::<u64>().ok());
        let flag = |name: &str| number(name).map(|value| value != 0);

        let mut config = Self::default();
        if let Some(stack) = var("PARTIES_TESTKIT_STACK")
            .as_deref()
            .and_then(StackConfig::from_name)
        {
            config.stack = stack;
        }
        if var("PARTIES_TESTKIT_TIMERS").as_deref() == Some("coarse") {
            config.timers = Timers::Coarse;
        }
        if var("PARTIES_TESTKIT_DATAGRAMS").as_deref() == Some("transport") {
            config.server_datagrams = DatagramPolicy::TransportOnly;
            config.client_datagrams = DatagramPolicy::TransportOnly;
        }
        if let Some(bytes) = number("PARTIES_TESTKIT_DATAGRAM_BUFFER") {
            config.stack.datagram_send_buffer = usize::try_from(bytes).unwrap_or(usize::MAX);
        }
        if let Some(feed) = flag("PARTIES_TESTKIT_LOSS_STATS") {
            config.feed_loss = feed;
        }
        if let Some(voice) = flag("PARTIES_TESTKIT_VOICE") {
            config.voice_with_video = voice;
        }
        let tuning = &mut config.stack.tuning;
        tuning.initial_window = number("PARTIES_TESTKIT_INITIAL_WINDOW");
        tuning.ack_eliciting_threshold =
            number("PARTIES_TESTKIT_ACK_THRESHOLD").and_then(|value| u32::try_from(value).ok());
        tuning.max_ack_delay =
            number("PARTIES_TESTKIT_MAX_ACK_DELAY_MS").map(Duration::from_millis);
        tuning.segmentation_offload = flag("PARTIES_TESTKIT_GSO");
        tuning.packet_threshold =
            number("PARTIES_TESTKIT_PACKET_THRESHOLD").and_then(|value| u32::try_from(value).ok());
        tuning.time_threshold_permille =
            number("PARTIES_TESTKIT_TIME_THRESHOLD").and_then(|value| u16::try_from(value).ok());
        tuning.uni_streams = number("PARTIES_TESTKIT_UNI_STREAMS");
        config
    }

    /// One line that says which variant ran, for a report.
    #[must_use]
    pub fn describe(&self) -> String {
        let policy = |policy: DatagramPolicy| match policy {
            DatagramPolicy::TransportOnly => "transport".to_owned(),
            DatagramPolicy::AgeGate(limits) => format!("gate({})", limits.max_queued),
        };
        format!(
            "stack {} timers {:?} datagrams server {} client {} buffer {} B loss-stats {} tuning {}",
            self.stack.name(),
            self.timers,
            policy(self.server_datagrams),
            policy(self.client_datagrams),
            self.stack.datagram_send_buffer,
            self.feed_loss,
            if self.stack.tuning == crate::stack::RawTuning::default() {
                "none".to_owned()
            } else {
                format!("{:?}", self.stack.tuning)
            },
        )
    }
}

// ---------------------------------------------------------------------------
// The pieces every scenario is built from
// ---------------------------------------------------------------------------

/// A server on a runtime of its own.
struct ServerHost {
    // Before the runtime, so that it is dropped first.
    server: ForwardingServer,
    address: SocketAddr,
    pin: ServerPin,
    _runtime: PeerRuntime,
    /// How late the runtime's timer fires, measured before the scenario.
    granularity: Duration,
}

impl ServerHost {
    fn start(config: &KitConfig) -> Result<Self, ScenarioError> {
        let runtime = PeerRuntime::start("server", config.timers)?;
        let options = ServerOptions {
            stack: config.stack,
            datagrams: config.server_datagrams,
        };
        let (server, granularity) = runtime.run(async move {
            let granularity = timer_granularity(20).await;
            (ForwardingServer::start(options), granularity)
        })?;
        let server = server?;
        Ok(Self {
            address: server.local_addr(),
            pin: server.pin(),
            server,
            _runtime: runtime,
            granularity,
        })
    }

    fn session(&self, label: &str) -> Option<SessionReport> {
        self.server.session(label)
    }
}

/// A publisher on a runtime of its own.
struct PublisherHost {
    // Before the runtime, so that it is dropped first.
    publisher: Arc<Publisher>,
    runtime: PeerRuntime,
}

impl PublisherHost {
    fn connect(
        config: &KitConfig,
        label: &str,
        seed: u8,
        server: SocketAddr,
        pin: &ServerPin,
    ) -> Result<Self, ScenarioError> {
        let runtime = PeerRuntime::start(label, config.timers)?;
        let mut options = PublisherOptions::new(label, seed, config.stack);
        options.datagrams = config.client_datagrams;
        options.feed_loss = config.feed_loss;
        let pin = pin.clone();
        let publisher = runtime.run(async move {
            let mut last = None;
            for _ in 0..CONNECT_ATTEMPTS {
                match Publisher::connect(server, &pin, &options).await {
                    Ok(publisher) => return Ok(publisher),
                    Err(error) => last = Some(error),
                }
            }
            Err(last.unwrap_or(StackError::Connect("no attempt".to_owned())))
        })??;
        Ok(Self {
            publisher: Arc::new(publisher),
            runtime,
        })
    }

    fn get(&self) -> Arc<Publisher> {
        Arc::clone(&self.publisher)
    }

    fn start_video(&self, target_bps: u32) -> Result<TrackId, ScenarioError> {
        let publisher = self.get();
        Ok(self
            .runtime
            .run(async move { publisher.start_video(target_bps).await })??)
    }

    fn start_voice(&self, payload_bytes: usize) -> Result<(), ScenarioError> {
        let publisher = self.get();
        self.runtime
            .run(async move { publisher.start_voice(payload_bytes) })?;
        Ok(())
    }

    fn start_pinger(&self, interval: Duration) -> Result<Pinger, ScenarioError> {
        let control = self.get().control();
        Ok(self
            .runtime
            .run(async move { Pinger::start(control, interval) })?)
    }
}

/// A viewer on a runtime, its own unless it was given one to share.
struct ViewerHost {
    // Before the runtime, so that it is dropped first.
    viewer: Arc<Viewer>,
    runtime: Arc<PeerRuntime>,
}

impl ViewerHost {
    fn connect(
        config: &KitConfig,
        label: &str,
        seed: u8,
        server: SocketAddr,
        pin: &ServerPin,
    ) -> Result<Self, ScenarioError> {
        let runtime = Arc::new(PeerRuntime::start(label, config.timers)?);
        Self::connect_on(runtime, config, label, seed, server, pin)
    }

    fn connect_on(
        runtime: Arc<PeerRuntime>,
        config: &KitConfig,
        label: &str,
        seed: u8,
        server: SocketAddr,
        pin: &ServerPin,
    ) -> Result<Self, ScenarioError> {
        let options = ViewerOptions::new(label, seed, config.stack);
        let pin = pin.clone();
        let viewer = runtime.run(async move {
            let mut last = None;
            for _ in 0..CONNECT_ATTEMPTS {
                match Viewer::connect(server, &pin, &options).await {
                    Ok(viewer) => return Ok(viewer),
                    Err(error) => last = Some(error),
                }
            }
            Err(last.unwrap_or(StackError::Connect("no attempt".to_owned())))
        })??;
        Ok(Self {
            viewer: Arc::new(viewer),
            runtime,
        })
    }

    fn get(&self) -> Arc<Viewer> {
        Arc::clone(&self.viewer)
    }

    fn watch(&self, track: TrackId) -> Result<(), ScenarioError> {
        let viewer = self.get();
        Ok(self
            .runtime
            .run(async move { viewer.watch(track).await })??)
    }

    fn start_pinger(&self, interval: Duration) -> Result<Pinger, ScenarioError> {
        let control = self.get().control();
        Ok(self
            .runtime
            .run(async move { Pinger::start(control, interval) })?)
    }
}

fn sleep_ms(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

// ---------------------------------------------------------------------------
// Video scenarios
// ---------------------------------------------------------------------------

/// What a viewer must see for a scenario to pass (`Expect`,
/// `tests/video_network_test.cpp`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Expect {
    /// The fewest decoded frames per second.
    pub min_fps: f64,
    /// The longest gap between two decoded frames, in milliseconds.
    pub max_freeze_ms: i64,
    /// The largest 95th percentile of the delay from send to decode, in
    /// milliseconds.
    pub max_p95_ms: i64,
    /// The most 100 ms windows with clumped frames.
    pub max_bursts: u32,
    /// The most keyframes forced by requests.
    pub max_forced_keyframes: u32,
}

impl Expect {
    const fn new(
        min_fps: f64,
        max_freeze_ms: i64,
        max_p95_ms: i64,
        max_bursts: u32,
        max_forced_keyframes: u32,
    ) -> Self {
        Self {
            min_fps,
            max_freeze_ms,
            max_p95_ms,
            max_bursts,
            max_forced_keyframes,
        }
    }
}

/// One scenario of `tests/video_network_test.cpp`:
///
/// ```text
/// sharer --[relay S: uplink]--> server --[relay V: downlink]--> viewer V
///                                      \----------------------> viewer D (direct)
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoScenario {
    /// The name of the scenario in the C++ test.
    pub name: &'static str,
    /// The bitrate the publisher aims at, in bits per second.
    pub target_bps: u32,
    /// The sharer's uplink. Its downlink gets the same loss, delay and
    /// jitter, and neither the cap nor the bursts, as in the C++ test.
    pub sharer_up: LinkImpairment,
    /// Viewer V's downlink.
    pub viewer_down: LinkImpairment,
    /// Viewer V's uplink: its keyframe requests.
    pub viewer_up: LinkImpairment,
    /// What viewer V must see.
    pub v: Expect,
    /// What viewer D, on a direct link, must see.
    pub d: Expect,
    /// How long the stream runs before the measurement, in milliseconds.
    pub warmup_ms: u64,
    /// How long the measurement lasts, in milliseconds.
    pub measure_ms: u64,
}

/// The scenarios of `tests/video_network_test.cpp`, in its order, with its
/// network conditions and its thresholds.
#[must_use]
pub fn video_scenarios() -> Vec<VideoScenario> {
    let impair = LinkImpairment::impair;
    let scenario = |name, target_bps, sharer_up, viewer_down, viewer_up, v, d| VideoScenario {
        name,
        target_bps,
        sharer_up,
        viewer_down,
        viewer_up,
        v,
        d,
        warmup_ms: 3000,
        measure_ms: 10_000,
    };
    //                         min fps  freeze ms  p95 ms  bursts  forced keyframes
    let healthy = Expect::new(55.0, 250, 300, 2, 1);
    let clean = impair(0.0, 10, 0, 0.0);
    let mut scenarios = vec![scenario(
        "clean", 4_000_000, clean, clean, clean, healthy, healthy,
    )];
    // A clean 50 ms path for longer than BBR's 10 s MinRtt expiry: every
    // connection enters ProbeRTT at least once.
    {
        let steady = Expect::new(55.0, 100, 120, 2, 1);
        let link = impair(0.0, 12, 0, 0.0);
        scenarios.push(VideoScenario {
            measure_ms: 22_000,
            ..scenario(
                "steady-rtt-50ms",
                4_000_000,
                link,
                link,
                link,
                steady,
                steady,
            )
        });
    }
    // Loss on the viewer's own link only.
    {
        let lossy = impair(0.10, 30, 3, 0.0);
        scenarios.push(scenario(
            "viewer-loss-10pct",
            4_000_000,
            clean,
            lossy,
            lossy,
            Expect::new(52.0, 400, 500, 4, 8),
            Expect::new(55.0, 250, 300, 2, 8),
        ));
    }
    // Loss on every link, the sharer's uplink included.
    {
        let e = Expect::new(55.0, 500, 500, 3, 2);
        let link = impair(0.02, 20, 2, 0.0);
        scenarios.push(scenario("loss-2pct", 4_000_000, link, link, link, e, e));
    }
    {
        let e = Expect::new(52.0, 400, 700, 4, 3);
        let link = impair(0.10, 30, 3, 0.0);
        scenarios.push(scenario("loss-10pct", 4_000_000, link, link, link, e, e));
    }
    {
        let e = Expect::new(30.0, 2500, 1200, 14, 10);
        let link = impair(0.25, 40, 4, 0.0);
        scenarios.push(scenario("loss-25pct", 3_000_000, link, link, link, e, e));
    }
    {
        let e = Expect::new(55.0, 500, 500, 3, 2);
        let link = LinkImpairment::bursty(20);
        scenarios.push(scenario("burst-loss", 4_000_000, link, link, link, e, e));
    }
    {
        // Jitter beyond the 300 ms playout cap still shows as some clumping.
        let e = Expect::new(42.0, 1200, 1500, 16, 5);
        let link = impair(0.03, 150, 5, 0.0);
        scenarios.push(scenario(
            "rtt-300ms-3pct",
            4_000_000,
            link,
            link,
            link,
            e,
            e,
        ));
    }
    // Viewer V's downlink carries half the stream: V gets what its link
    // carries, never delays D, and does not force a keyframe every second.
    scenarios.push(scenario(
        "viewer-collapse",
        4_000_000,
        clean,
        impair(0.0, 15, 0, 2_000_000.0),
        clean,
        Expect::new(1.5, 5000, 1500, 20, 4),
        Expect::new(55.0, 250, 300, 2, 4),
    ));
    // The sharer's uplink carries less than its target: it adapts down.
    {
        let adapted = Expect::new(50.0, 250, 400, 2, 1);
        scenarios.push(VideoScenario {
            warmup_ms: 6000,
            ..scenario(
                "sharer-collapse",
                6_000_000,
                impair(0.0, 15, 0, 2_500_000.0),
                clean,
                clean,
                adapted,
                adapted,
            )
        });
    }
    scenarios
}

/// The scenario of `tests/video_network_test.cpp` called `name`.
#[must_use]
pub fn video_scenario(name: &str) -> Option<VideoScenario> {
    video_scenarios()
        .into_iter()
        .find(|scenario| scenario.name == name)
}

/// What one viewer saw and heard in a video scenario.
#[derive(Clone, Debug, Default)]
pub struct ViewerOutcome {
    /// What it could decode.
    pub video: ViewerVideoReport,
    /// What it heard of the publisher's voice.
    pub voice: VoiceReport,
    /// The server's view of the session.
    pub session: Option<SessionReport>,
}

/// What a video scenario measured.
#[derive(Clone, Debug, Default)]
pub struct VideoOutcome {
    /// The name of the scenario.
    pub name: &'static str,
    /// Viewer V, behind the impaired link.
    pub v: ViewerOutcome,
    /// Viewer D, on a direct link.
    pub d: ViewerOutcome,
    /// The publisher.
    pub publisher: PublisherReport,
    /// Voice datagrams the publisher offered during the measurement.
    pub voice_sent: u64,
    /// What the relay did to the sharer's uplink.
    pub sharer_up: DirectionStats,
    /// What the relay did to viewer V's downlink.
    pub viewer_down: DirectionStats,
    /// How late the server runtime's timer fires.
    pub timer_granularity: Duration,
    /// Every threshold of the C++ test the run missed, in words.
    pub failures: Vec<String>,
}

impl VideoOutcome {
    /// Whether every threshold was met.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.failures.is_empty()
    }

    /// The numbers, in the layout of the C++ test's log.
    #[must_use]
    pub fn report(&self) -> String {
        let mut text = String::new();
        let forced = self.publisher.forced_keyframes;
        for (who, viewer) in [("V", &self.v), ("D", &self.d)] {
            let video = &viewer.video.video;
            let _ = writeln!(
                text,
                "[{}] {who:<2} fps {:5.1}  freeze {:5} ms  jank {:3}  bursts {:3}  latency p50 {:4} p95 {:4} ms  forced keyframes {forced}  (requests {}, aborted {})",
                self.name,
                video.fps,
                video.freeze_ms,
                video.jank,
                video.bursts,
                video.p50_ms,
                video.p95_ms,
                viewer.video.keyframe_requests,
                viewer.video.aborted_streams,
            );
            let voice = &viewer.voice;
            let _ = writeln!(
                text,
                "[{}] {who:<2} voice: {} of {} received (loss {:.1} %), delay p50 {} p95 {} max {} ms, longest gap {} ms",
                self.name,
                voice.received,
                self.voice_sent,
                voice.loss_percent(self.voice_sent),
                voice.latency_us.p50 / 1000,
                voice.latency_us.p95 / 1000,
                voice.latency_us.max / 1000,
                voice.longest_gap_ms,
            );
            if let Some(session) = &viewer.session {
                let acks = session.frames.ack_wait();
                let _ = writeln!(
                    text,
                    "[{}] {who:<2} server: {} frames sent, {} gate drops, {} aborted, {} failed, peak {} in flight, {} waited for a stream (max {} ms), ack wait p50 {} p95 {} max {} ms, path {:?}, datagrams {:?}, connection {:?}",
                    self.name,
                    session.frames.started,
                    session.gate_dropped,
                    session.frames.aborted,
                    session.frames.failed,
                    session.frames.peak_in_flight,
                    session.frames.open_waits,
                    session.frames.open_wait_max_us / 1000,
                    acks.p50 / 1000,
                    acks.p95 / 1000,
                    acks.max / 1000,
                    session.path,
                    session.datagrams,
                    session.path_stats,
                );
            }
        }
        let publisher = &self.publisher;
        let acks = publisher.frames.ack_wait();
        let _ = writeln!(
            text,
            "[{}] sender: {} frames sent, {} skipped by admission, bitrate now {} kbps, {} decreases, peak {} in flight, {} waited for a stream (max {} ms), ack wait p50 {} p95 {} max {} ms, {} failed, path {:?}",
            self.name,
            publisher.frames_sent,
            publisher.admission_skips,
            publisher.bitrate_bps / 1000,
            publisher.controller.decreases,
            publisher.frames.peak_in_flight,
            publisher.frames.open_waits,
            publisher.frames.open_wait_max_us / 1000,
            acks.p50 / 1000,
            acks.p95 / 1000,
            acks.max / 1000,
            publisher.frames.failed,
            publisher.path,
        );
        let _ = writeln!(
            text,
            "[{}] relay drops: sharer up {} random / {} burst / {} queue of {}; viewer down {} / {} / {} of {}; timer granularity {} us",
            self.name,
            self.sharer_up.random_drops,
            self.sharer_up.burst_drops,
            self.sharer_up.queue_drops,
            self.sharer_up.offered,
            self.viewer_down.random_drops,
            self.viewer_down.burst_drops,
            self.viewer_down.queue_drops,
            self.viewer_down.offered,
            self.timer_granularity.as_micros(),
        );
        for failure in &self.failures {
            let _ = writeln!(text, "  FAIL: {failure}");
        }
        text
    }
}

/// Holds a viewer's report against its thresholds (`judge`,
/// `tests/video_network_test.cpp`).
fn judge(who: &str, report: &ViewerVideoReport, expect: &Expect, forced: u32) -> Vec<String> {
    let video = &report.video;
    let mut failures = Vec::new();
    if video.fps < expect.min_fps {
        failures.push(format!(
            "{who} fps {:.1} < {:.1}",
            video.fps, expect.min_fps
        ));
    }
    if video.freeze_ms > expect.max_freeze_ms {
        failures.push(format!(
            "{who} freeze {} ms > {}",
            video.freeze_ms, expect.max_freeze_ms
        ));
    }
    if video.p95_ms > expect.max_p95_ms {
        failures.push(format!(
            "{who} latency p95 {} ms > {}",
            video.p95_ms, expect.max_p95_ms
        ));
    }
    if video.bursts > expect.max_bursts {
        failures.push(format!(
            "{who} {} bursts > {}",
            video.bursts, expect.max_bursts
        ));
    }
    if forced > expect.max_forced_keyframes {
        failures.push(format!(
            "{who}: {forced} forced keyframes > {}",
            expect.max_forced_keyframes
        ));
    }
    failures
}

/// The three peers of a video scenario with their server and relays.
struct VideoRig {
    // Dropped in this order: peers first, then the relays, then the server.
    sharer: PublisherHost,
    viewer: ViewerHost,
    direct: ViewerHost,
    sharer_relay: ImpairedRelay,
    viewer_relay: ImpairedRelay,
    server: ServerHost,
}

impl VideoRig {
    fn build(scenario: &VideoScenario, config: &KitConfig) -> Result<Self, ScenarioError> {
        let server = ServerHost::start(config)?;
        // The seeds of the C++ test.
        let sharer_relay = ImpairedRelay::start(server.address, 11)?;
        let viewer_relay = ImpairedRelay::start(server.address, 22)?;
        // The path is what it is from the first packet on: the transport
        // learns its round-trip time during the handshake.
        sharer_relay.set_uplink(scenario.sharer_up);
        sharer_relay.set_downlink(LinkImpairment::impair(
            scenario.sharer_up.loss,
            scenario.sharer_up.delay_ms,
            scenario.sharer_up.jitter_ms,
            0.0,
        ));
        viewer_relay.set_downlink(scenario.viewer_down);
        viewer_relay.set_uplink(scenario.viewer_up);

        let sharer =
            PublisherHost::connect(config, "sharer", 1, sharer_relay.front_addr(), &server.pin)?;
        let viewer = ViewerHost::connect(config, "V", 2, viewer_relay.front_addr(), &server.pin)?;
        let direct = ViewerHost::connect(config, "D", 3, server.address, &server.pin)?;
        Ok(Self {
            sharer,
            viewer,
            direct,
            sharer_relay,
            viewer_relay,
            server,
        })
    }

    fn start(&self, scenario: &VideoScenario, config: &KitConfig) -> Result<(), ScenarioError> {
        let track = self.sharer.start_video(scenario.target_bps)?;
        if config.voice_with_video {
            self.sharer.start_voice(DEFAULT_VOICE_PAYLOAD)?;
        }
        self.viewer.watch(track)?;
        self.direct.watch(track)?;
        Ok(())
    }
}

/// Runs one scenario of `tests/video_network_test.cpp` and returns what
/// the viewers saw, with every threshold of the C++ test it missed.
///
/// # Errors
///
/// A [`ScenarioError`] when the scenario could not be set up.
pub fn run_video(
    scenario: &VideoScenario,
    config: &KitConfig,
) -> Result<VideoOutcome, ScenarioError> {
    let rig = VideoRig::build(scenario, config)?;
    rig.start(scenario, config)?;

    sleep_ms(scenario.warmup_ms);
    let sharer = rig.sharer.get();
    sharer.reset_counters();
    let voice_before = sharer.report().voice_offered;
    let from = now_us();
    sleep_ms(scenario.measure_ms);
    let to = now_us();

    let publisher = sharer.report();
    let forced = publisher.forced_keyframes;
    let outcome_of = |host: &ViewerHost, label: &str| {
        let viewer = host.get();
        ViewerOutcome {
            video: viewer.video_report(from, to),
            voice: viewer.voice_report(from, to),
            session: rig.server.session(label),
        }
    };
    let v = outcome_of(&rig.viewer, "V");
    let d = outcome_of(&rig.direct, "D");
    let mut failures = judge("V", &v.video, &scenario.v, forced);
    failures.extend(judge("D", &d.video, &scenario.d, forced));
    Ok(VideoOutcome {
        name: scenario.name,
        v,
        d,
        voice_sent: publisher.voice_offered - voice_before,
        publisher,
        sharer_up: rig.sharer_relay.uplink_stats(),
        viewer_down: rig.viewer_relay.downlink_stats(),
        timer_granularity: rig.server.granularity,
        failures,
    })
}

// ---------------------------------------------------------------------------
// Voice under congestion
// ---------------------------------------------------------------------------

/// The congested last mile of `tests/voice_congestion_test.cpp`: 8 KB/s
/// behind half a second of drop-tail queue.
#[must_use]
pub const fn congested_last_mile() -> LinkImpairment {
    LinkImpairment {
        rate_bps: 64_000.0,
        queue_bytes: 4000,
        burst_bytes: Some(1500.0),
        ..LinkImpairment::NONE
    }
}

/// The voice of `tests/voice_congestion_test.cpp`: 300 bytes every 20 ms,
/// about twice what the link carries.
pub const CONGESTION_VOICE_PAYLOAD: usize = 300;

/// How long the congestion lasts, in milliseconds.
pub const CONGESTION_MS: u64 = 10_000;

/// The end of the congestion over which voice latency is measured, in
/// milliseconds.
pub const MEASURE_TAIL_MS: i64 = 2000;

/// How often the relayed client probes its control stream.
pub const PING_INTERVAL: Duration = Duration::from_millis(250);

/// The largest 95th percentile of the voice latency over the tail, in
/// microseconds (`MAX_P95_VOICE_LATENCY_US`).
pub const MAX_P95_VOICE_LATENCY_US: i64 = 1_500_000;

/// The longest a control round trip may be unanswered at the end, in
/// microseconds (`MAX_PING_OVERDUE_US`).
pub const MAX_PING_OVERDUE_US: i64 = 5_000_000;

/// The fewest round trips answered in the second half (`MIN_LATE_PONGS`).
pub const MIN_LATE_PONGS: usize = 1;

/// Which direction of the relayed client's path is congested.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shaped {
    /// Server to client: the direct client talks, the relayed one listens.
    /// Exercises the server's send path toward a peer.
    Downlink,
    /// Client to server: the relayed client talks. Exercises the client's
    /// own send path.
    Uplink,
}

/// What a voice congestion scenario measured.
#[derive(Clone, Debug)]
pub struct VoiceOutcome {
    /// The congested direction.
    pub shaped: Shaped,
    /// Voice datagrams the talker offered during the congestion.
    pub offered: u64,
    /// Voice datagrams that arrived during the congestion.
    pub delivered: usize,
    /// The latency of those that arrived in the last two seconds, in
    /// microseconds.
    pub tail_latency_us: Distribution,
    /// Control round trips answered during the congestion.
    pub pongs: usize,
    /// Those answered in its second half.
    pub late_pongs: usize,
    /// The slowest answered round trip, in microseconds.
    pub slowest_pong_us: i64,
    /// How long the round trip that was unanswered at the end had waited,
    /// in microseconds; 0 when none was.
    pub overdue_ping_us: i64,
    /// Packets the relay's drop-tail queue refused.
    pub relay_queue_drops: u64,
    /// The talker's datagram send path.
    pub talker_datagrams: crate::dgram::DatagramOutStats,
    /// The server's datagram send path toward the listener.
    pub server_datagrams: Option<crate::dgram::DatagramOutStats>,
    /// Every threshold of the C++ test the run missed, in words.
    pub failures: Vec<String>,
}

impl VoiceOutcome {
    /// Whether every threshold was met.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.failures.is_empty()
    }

    /// The numbers, in the layout of the C++ test's log.
    #[must_use]
    pub fn report(&self) -> String {
        let name = match self.shaped {
            Shaped::Downlink => "downlink",
            Shaped::Uplink => "uplink",
        };
        let mut text = String::new();
        let _ = writeln!(
            text,
            "[{name}] voice frames offered {}, delivered {}; last {MEASURE_TAIL_MS} ms: {} frames, latency p50 {} ms, p95 {} ms, max {} ms",
            self.offered,
            self.delivered,
            self.tail_latency_us.count,
            self.tail_latency_us.p50 / 1000,
            self.tail_latency_us.p95 / 1000,
            self.tail_latency_us.max / 1000,
        );
        let _ = writeln!(
            text,
            "[{name}] pongs answered {} ({} in the second half), slowest {} ms, unanswered ping overdue {} ms; relay drop-tail drops {}",
            self.pongs,
            self.late_pongs,
            self.slowest_pong_us / 1000,
            self.overdue_ping_us / 1000,
            self.relay_queue_drops,
        );
        let _ = writeln!(
            text,
            "[{name}] talker datagrams {:?}; server toward listener {:?}",
            self.talker_datagrams, self.server_datagrams,
        );
        for failure in &self.failures {
            let _ = writeln!(text, "  FAIL: {failure}");
        }
        text
    }
}

/// Runs one direction of `tests/voice_congestion_test.cpp`: congests the
/// relayed client's path for ten seconds while voice of twice the link's
/// rate crosses it and the relayed client probes its control stream.
///
/// # Errors
///
/// A [`ScenarioError`] when the scenario could not be set up.
pub fn run_voice(shaped: Shaped, config: &KitConfig) -> Result<VoiceOutcome, ScenarioError> {
    let server = ServerHost::start(config)?;
    let relay = ImpairedRelay::start(server.address, 1)?;
    let (talker_address, listener_address) = match shaped {
        Shaped::Downlink => (server.address, relay.front_addr()),
        Shaped::Uplink => (relay.front_addr(), server.address),
    };
    let talker = PublisherHost::connect(config, "talker", 1, talker_address, &server.pin)?;
    let listener = ViewerHost::connect(config, "listener", 2, listener_address, &server.pin)?;

    match shaped {
        Shaped::Downlink => relay.set_downlink(congested_last_mile()),
        Shaped::Uplink => relay.set_uplink(congested_last_mile()),
    }
    let drops_before = match shaped {
        Shaped::Downlink => relay.downlink_stats(),
        Shaped::Uplink => relay.uplink_stats(),
    }
    .queue_drops;
    let start = now_us();
    talker.start_voice(CONGESTION_VOICE_PAYLOAD)?;
    // The relayed client probes: the shaped direction carries the answer
    // (downlink) or the request (uplink).
    let pinger = match shaped {
        Shaped::Downlink => listener.start_pinger(PING_INTERVAL)?,
        Shaped::Uplink => talker.start_pinger(PING_INTERVAL)?,
    };
    sleep_ms(CONGESTION_MS);
    let end = now_us();

    let pings = pinger.log();
    let voice = listener.get().voice();
    let talker_report = talker.get().report();
    let relay_stats = match shaped {
        Shaped::Downlink => relay.downlink_stats(),
        Shaped::Uplink => relay.uplink_stats(),
    };
    relay.clear();

    let delivered = voice
        .iter()
        .filter(|packet| packet.at_us >= start && packet.at_us <= end)
        .count();
    let tail: Vec<i64> = voice
        .iter()
        .filter(|packet| packet.at_us >= end - MEASURE_TAIL_MS * 1000 && packet.at_us <= end)
        .map(|packet| packet.latency_us)
        .collect();
    let second_half = start + (end - start) / 2;
    let answered = pings.answered.kept();
    let late_pongs = answered
        .iter()
        .filter(|ping| ping.answered_us >= second_half && ping.answered_us <= end)
        .count();
    let overdue_ping_us = pings
        .outstanding_since_us
        .map_or(0, |since_us| (end - since_us).max(0));
    let tail_latency_us = Distribution::of(&tail);

    let mut failures = Vec::new();
    if tail.is_empty() {
        failures.push("no voice got through at the end of the congestion".to_owned());
    }
    if tail_latency_us.p95 >= MAX_P95_VOICE_LATENCY_US {
        failures.push(format!(
            "voice latency p95 {} ms >= {} ms",
            tail_latency_us.p95 / 1000,
            MAX_P95_VOICE_LATENCY_US / 1000
        ));
    }
    if late_pongs < MIN_LATE_PONGS {
        failures.push(format!(
            "{late_pongs} control round trips in the second half < {MIN_LATE_PONGS}"
        ));
    }
    if overdue_ping_us >= MAX_PING_OVERDUE_US {
        failures.push(format!(
            "a control request has been unanswered for {} ms >= {} ms",
            overdue_ping_us / 1000,
            MAX_PING_OVERDUE_US / 1000
        ));
    }
    Ok(VoiceOutcome {
        shaped,
        offered: talker_report.voice_offered,
        delivered,
        tail_latency_us,
        pongs: answered.len(),
        late_pongs,
        slowest_pong_us: answered.iter().map(|ping| ping.rtt_us).max().unwrap_or(0),
        overdue_ping_us,
        relay_queue_drops: relay_stats.queue_drops - drops_before,
        talker_datagrams: talker_report.datagrams,
        server_datagrams: server.session("listener").map(|session| session.datagrams),
        failures,
    })
}

// ---------------------------------------------------------------------------
// Recovery after an outage
// ---------------------------------------------------------------------------

/// What [`run_outage`] measured.
#[derive(Clone, Debug, Default)]
pub struct OutageOutcome {
    /// How long the outage lasted, in milliseconds.
    pub outage_ms: u64,
    /// From the path's return to the first decoded frame, in milliseconds;
    /// `None` when video did not come back within the scenario.
    pub video_recovery_ms: Option<i64>,
    /// From the path's return to the first voice datagram, in
    /// milliseconds; `None` when voice did not come back.
    pub voice_recovery_ms: Option<i64>,
    /// What the viewer saw in the five seconds that followed the first
    /// second after the return.
    pub after: ViewerVideoReport,
    /// Keyframes forced by requests from the start of the outage on.
    pub forced_keyframes: u32,
}

impl OutageOutcome {
    /// The numbers, in one paragraph.
    #[must_use]
    pub fn report(&self) -> String {
        let video = &self.after.video;
        format!(
            "[outage-{}ms] video back after {:?} ms, voice after {:?} ms; then fps {:.1} freeze {} ms p95 {} ms; forced keyframes {}\n",
            self.outage_ms,
            self.video_recovery_ms,
            self.voice_recovery_ms,
            video.fps,
            video.freeze_ms,
            video.p95_ms,
            self.forced_keyframes,
        )
    }
}

/// Cuts viewer V's path in both directions for `outage_ms` in the middle
/// of a clean 4 Mbit/s stream, and measures how long video and voice take
/// to come back.
///
/// # Errors
///
/// A [`ScenarioError`] when the scenario could not be set up.
pub fn run_outage(outage_ms: u64, config: &KitConfig) -> Result<OutageOutcome, ScenarioError> {
    let clean = LinkImpairment::impair(0.0, 10, 0, 0.0);
    let scenario = VideoScenario {
        name: "outage",
        target_bps: 4_000_000,
        sharer_up: clean,
        viewer_down: clean,
        viewer_up: clean,
        v: Expect::new(0.0, i64::MAX, i64::MAX, u32::MAX, u32::MAX),
        d: Expect::new(0.0, i64::MAX, i64::MAX, u32::MAX, u32::MAX),
        warmup_ms: 3000,
        measure_ms: 0,
    };
    let rig = VideoRig::build(&scenario, config)?;
    rig.start(&scenario, config)?;
    sleep_ms(scenario.warmup_ms);

    let sharer = rig.sharer.get();
    sharer.reset_counters();
    let cut = clean.with_outage(Outage {
        starts_after: Duration::ZERO,
        lasts: Duration::from_millis(outage_ms),
    });
    rig.viewer_relay.set_both(cut);
    let cut_at = now_us();
    sleep_ms(outage_ms);
    let back_at = cut_at + i64::try_from(outage_ms).unwrap_or(i64::MAX) * 1000;
    sleep_ms(6000);

    let viewer = rig.viewer.get();
    let decoded = viewer.decoded();
    let voice = viewer.voice();
    let since = |at_us: i64| (at_us - back_at) / 1000;
    Ok(OutageOutcome {
        outage_ms,
        video_recovery_ms: first_decoded_after(&decoded, back_at).map(since),
        voice_recovery_ms: voice
            .iter()
            .map(|packet| packet.at_us)
            .find(|&at_us| at_us >= back_at)
            .map(since),
        after: viewer.video_report(back_at + 1_000_000, back_at + 6_000_000),
        forced_keyframes: sharer.report().forced_keyframes,
    })
}

// ---------------------------------------------------------------------------
// The questions of 06-server-design.md section 6.3
// ---------------------------------------------------------------------------

/// What [`run_saturation`] measured.
#[derive(Clone, Debug, Default)]
pub struct SaturationOutcome {
    /// The send priority of the bulk stream; `None` when there was none.
    pub bulk_priority: Option<i32>,
    /// What the bulk stream carried during the measurement, in bits per
    /// second.
    pub bulk_bps: u64,
    /// Voice datagrams offered during the measurement.
    pub voice_sent: u64,
    /// What the listener heard.
    pub voice: VoiceReport,
    /// The round trips of the talker's control stream during the
    /// measurement, in microseconds.
    pub control_rtt_us: Distribution,
    /// The talker's datagram send path, since it connected.
    pub datagrams: crate::dgram::DatagramOutStats,
    /// What the relay did to the talker's uplink.
    pub uplink: DirectionStats,
}

impl SaturationOutcome {
    /// The numbers, in one line.
    #[must_use]
    pub fn report(&self) -> String {
        format!(
            "[saturation bulk {:?}] bulk {} kbit/s; voice {} of {} (loss {:.1} %), delay p50 {} p95 {} max {} ms, longest gap {} ms; control round trip p50 {} p95 {} max {} ms ({} answered); datagrams {:?}; relay queue drops {} of {}\n",
            self.bulk_priority,
            self.bulk_bps / 1000,
            self.voice.received,
            self.voice_sent,
            self.voice.loss_percent(self.voice_sent),
            self.voice.latency_us.p50 / 1000,
            self.voice.latency_us.p95 / 1000,
            self.voice.latency_us.max / 1000,
            self.voice.longest_gap_ms,
            self.control_rtt_us.p50 / 1000,
            self.control_rtt_us.p95 / 1000,
            self.control_rtt_us.max / 1000,
            self.control_rtt_us.count,
            self.datagrams,
            self.uplink.queue_drops,
            self.uplink.offered,
        )
    }
}

/// The uplink of [`run_saturation`]: 2 Mbit/s behind 200 ms of drop-tail
/// queue, 15 ms each way.
#[must_use]
pub fn saturated_uplink() -> LinkImpairment {
    LinkImpairment::impair(0.0, 15, 0, 2_000_000.0)
}

/// What happens to datagrams and to the control stream when stream data
/// saturates the path: a talker behind a 2 Mbit/s uplink sends voice (80
/// bytes every 20 ms), probes its control stream, and, with
/// `bulk_priority`, writes a bulk stream of that send priority as fast as
/// the transport takes. Three seconds of warm-up, six of measurement.
///
/// # Errors
///
/// A [`ScenarioError`] when the scenario could not be set up.
pub fn run_saturation(
    bulk_priority: Option<i32>,
    config: &KitConfig,
) -> Result<SaturationOutcome, ScenarioError> {
    let server = ServerHost::start(config)?;
    let relay = ImpairedRelay::start(server.address, 5)?;
    relay.set_uplink(saturated_uplink());
    relay.set_downlink(LinkImpairment::impair(0.0, 15, 0, 0.0));
    let talker = PublisherHost::connect(config, "talker", 1, relay.front_addr(), &server.pin)?;
    let listener = ViewerHost::connect(config, "listener", 2, server.address, &server.pin)?;

    talker.start_voice(DEFAULT_VOICE_PAYLOAD)?;
    let pinger = talker.start_pinger(PING_INTERVAL)?;
    if let Some(send_priority) = bulk_priority {
        let publisher = talker.get();
        talker
            .runtime
            .run(async move { publisher.start_bulk(send_priority).await })??;
    }
    sleep_ms(3000);
    let before = talker.get().report();
    let from = now_us();
    sleep_ms(6000);
    let to = now_us();
    let after = talker.get().report();

    let rtts: Vec<i64> = pinger
        .log()
        .answered
        .kept()
        .iter()
        .filter(|ping| ping.answered_us >= from && ping.answered_us < to)
        .map(|ping| ping.rtt_us)
        .collect();
    let seconds = u64::try_from(to - from).unwrap_or(1).max(1);
    Ok(SaturationOutcome {
        bulk_priority,
        bulk_bps: (after.bulk_bytes - before.bulk_bytes) * 8 * 1_000_000 / seconds,
        voice_sent: after.voice_offered - before.voice_offered,
        voice: listener.get().voice_report(from, to),
        control_rtt_us: Distribution::of(&rtts),
        datagrams: after.datagrams,
        uplink: relay.uplink_stats(),
    })
}

/// What [`run_fanout`] measured.
#[derive(Clone, Debug, Default)]
pub struct FanoutOutcome {
    /// How many viewers watched.
    pub viewers: usize,
    /// Frame streams the server started per second during the measurement:
    /// one task each.
    pub streams_per_second: f64,
    /// The fewest decoded frames per second among the viewers.
    pub min_fps: f64,
    /// The largest 95th percentile of the delay from send to decode among
    /// the viewers, in milliseconds.
    pub worst_p95_ms: i64,
    /// The most frames that were outstanding toward one viewer at once.
    pub peak_in_flight: usize,
    /// What starting a task and waiting for it costs on the server's
    /// runtime, in nanoseconds: the mean of 100,000 empty tasks.
    pub empty_task_ns: u64,
}

impl FanoutOutcome {
    /// The numbers, in one line.
    #[must_use]
    pub fn report(&self) -> String {
        format!(
            "[fanout {} viewers] {:.0} frame streams a second on one server thread; viewers: min fps {:.1}, worst latency p95 {} ms, peak {} frames in flight toward one viewer; an empty task costs {} ns\n",
            self.viewers,
            self.streams_per_second,
            self.min_fps,
            self.worst_p95_ms,
            self.peak_in_flight,
            self.empty_task_ns,
        )
    }
}

/// How many viewers of [`run_fanout`] share one runtime.
const VIEWERS_PER_RUNTIME: usize = 8;

/// What one task per frame and viewer costs: one publisher at
/// `target_bps`, `viewers` viewers, everyone on a direct link, five
/// seconds of measurement. The server forwards every frame to every viewer
/// in a task of its own, on its single thread.
///
/// # Errors
///
/// A [`ScenarioError`] when the scenario could not be set up.
pub fn run_fanout(
    viewers: usize,
    target_bps: u32,
    config: &KitConfig,
) -> Result<FanoutOutcome, ScenarioError> {
    const EMPTY_TASKS: u32 = 100_000;
    let server = ServerHost::start(config)?;
    let empty_task_ns = server._runtime.run(async {
        let start = std::time::Instant::now();
        for _ in 0..EMPTY_TASKS {
            let _ = tokio::spawn(async {}).await;
        }
        u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX) / u64::from(EMPTY_TASKS)
    })?;
    let sharer = PublisherHost::connect(config, "sharer", 1, server.address, &server.pin)?;
    let mut runtimes = Vec::new();
    let mut hosts = Vec::new();
    for index in 0..viewers {
        if index % VIEWERS_PER_RUNTIME == 0 {
            runtimes.push(Arc::new(PeerRuntime::start("viewers", config.timers)?));
        }
        let Some(runtime) = runtimes.last() else {
            continue;
        };
        let seed = u8::try_from(index % 200).unwrap_or(0) + 2;
        hosts.push(ViewerHost::connect_on(
            Arc::clone(runtime),
            config,
            &format!("viewer-{index}"),
            seed,
            server.address,
            &server.pin,
        )?);
    }
    let track = sharer.start_video(target_bps)?;
    for host in &hosts {
        host.watch(track)?;
    }
    sleep_ms(3000);
    let started = |server: &ServerHost| -> u64 {
        (0..viewers)
            .filter_map(|index| server.session(&format!("viewer-{index}")))
            .map(|session| session.frames.started)
            .sum()
    };
    let before = started(&server);
    let from = now_us();
    sleep_ms(5000);
    let to = now_us();
    let after = started(&server);

    let reports: Vec<ViewerVideoReport> = hosts
        .iter()
        .map(|host| host.get().video_report(from, to))
        .collect();
    Ok(FanoutOutcome {
        viewers,
        streams_per_second: (after - before) as f64 / ((to - from) as f64 / 1e6),
        min_fps: reports
            .iter()
            .map(|report| report.video.fps)
            .fold(f64::INFINITY, f64::min),
        worst_p95_ms: reports
            .iter()
            .map(|report| report.video.p95_ms)
            .max()
            .unwrap_or(0),
        peak_in_flight: (0..viewers)
            .filter_map(|index| server.session(&format!("viewer-{index}")))
            .map(|session| session.frames.peak_in_flight)
            .max()
            .unwrap_or(0),
        empty_task_ns,
    })
}
