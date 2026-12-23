//! An in-memory link between a send pipeline and a receive pipeline, with
//! loss, delay, jitter, reordering and a bandwidth limit, decided by a
//! seeded generator.
//!
//! Every frame becomes one "stream": its header arrives one propagation
//! delay after its first byte left, the whole frame once the last byte is
//! serialized at the link's rate and has propagated, and the sender learns
//! its fate (the completion) one more propagation delay later, as an
//! acknowledgement would tell it. The bytes go through the wire format:
//! the prefix and payload are joined and split again with
//! `parties_video::transport::unpack_stream`.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use bytes::BytesMut;
use parties_media::ConnectionStatsSample;
use parties_proto::media::{KeyframeRequest, VideoFrameHeader};
use parties_video::clock::now_us;
use parties_video::transport::unpack_stream;
use parties_video::{
    FrameCompletion, FrameTransport, KeyframeRequestSink, OutgoingFrame, ReceiveInput, SendHandle,
};

/// A xorshift64* generator: the link's decisions repeat for one seed.
#[derive(Clone, Copy, Debug)]
pub struct Rng(u64);

impl Rng {
    pub const fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// Uniform in [0, 1).
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1_u64 << 53) as f64
    }

    pub fn chance(&mut self, p: f64) -> bool {
        p > 0.0 && self.unit() < p
    }
}

/// What a lost frame looks like at both ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LossMode {
    /// The frame vanishes: the receiver sees a gap, the sender believes it
    /// was delivered. The receiver has to ask for a keyframe.
    Silent,
    /// The stream is reset: the receiver is told the frame aborted, the
    /// sender that it failed.
    Reset,
}

#[derive(Clone, Copy, Debug)]
pub struct LinkConfig {
    pub seed: u64,
    /// One-way propagation delay, in microseconds.
    pub delay_us: i64,
    /// Extra delay, uniform in [0, jitter], per frame.
    pub jitter_us: i64,
    /// The share of frames that are lost.
    pub loss: f64,
    pub loss_mode: LossMode,
    /// The share of frames held back by `reorder_us` more.
    pub reorder: f64,
    pub reorder_us: i64,
    /// The link's rate in bits per second; `None`: unlimited.
    pub bandwidth_bps: Option<u64>,
}

impl LinkConfig {
    /// A clean link with `delay_us` of one-way delay.
    pub const fn clean(seed: u64, delay_us: i64) -> Self {
        Self {
            seed,
            delay_us,
            jitter_us: 0,
            loss: 0.0,
            loss_mode: LossMode::Silent,
            reorder: 0.0,
            reorder_us: 0,
            bandwidth_bps: None,
        }
    }
}

/// The far end as a server that holds the track to a limit, the way
/// `parties-server` does (`net/police.rs`): a frame it refuses is stopped
/// with `LIMIT_EXCEEDED` and reaches no viewer, and after a refusal every
/// delta frame is refused until a keyframe passes.
#[derive(Clone, Copy, Debug, Default)]
struct Refuser {
    /// Refuse the next frame, whatever it is.
    next: bool,
    /// Refuse every frame: a publisher that never gets under its limit.
    all: bool,
    /// A frame was refused: delta frames are refused until a keyframe
    /// passes.
    waiting: bool,
    /// How long after a refusal the budget stays spent, in microseconds:
    /// keyframes are refused as well until then.
    spent_us: i64,
    /// Until when the budget is spent.
    spent_until_us: i64,
    /// The sender does not see the stop: the frame was acknowledged whole
    /// before the far end looked at it, as on a fast path.
    unseen: bool,
    /// The far end reports each refused frame to the sender, as the
    /// server's `FramesRefused` event does.
    reports: bool,
}

impl Refuser {
    fn refuses(&mut self, keyframe: bool, now_us: i64) -> bool {
        if self.all || self.next {
            self.next = false;
            self.waiting = true;
            self.spent_until_us = now_us + self.spent_us;
            return true;
        }
        if self.waiting {
            if !keyframe || now_us < self.spent_until_us {
                return true;
            }
            self.waiting = false;
        }
        false
    }
}

/// How the sender learns of a frame's fate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Delivered,
    Failed,
    Refused,
}

/// A frame the far end refused, as the link saw it go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefusedFrame {
    /// When the sender handed it to the link ([`now_us`]).
    pub sent_us: i64,
    pub frame_seq: u32,
    pub keyframe: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LinkStats {
    pub frames: u64,
    pub bytes: u64,
    pub lost: u64,
    /// Frames the far end refused for a limit.
    pub refused: u64,
    /// Keyframes among them.
    pub refused_keyframes: u64,
    pub reordered: u64,
    /// The longest a frame waited for the link (serialization queue), in
    /// microseconds.
    pub max_queue_us: i64,
}

enum Event {
    Started(VideoFrameHeader),
    Frame(bytes::Bytes),
    Aborted(u32),
    Completion(FrameCompletion, Outcome),
    /// The far end reports that it refused the frame with this number.
    Reported(u32),
}

struct Scheduled {
    at_us: i64,
    order: u64,
    event: Event,
}

impl PartialEq for Scheduled {
    fn eq(&self, other: &Self) -> bool {
        (self.at_us, self.order) == (other.at_us, other.order)
    }
}
impl Eq for Scheduled {}
impl PartialOrd for Scheduled {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Scheduled {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        (self.at_us, self.order).cmp(&(other.at_us, other.order))
    }
}

struct State {
    config: LinkConfig,
    rng: Rng,
    queue: BinaryHeap<Reverse<Scheduled>>,
    order: u64,
    /// When the link finishes serializing what it was given.
    busy_until_us: i64,
    refuser: Refuser,
    stats: LinkStats,
    /// Every frame the far end refused, in the order they were sent.
    refused: Vec<RefusedFrame>,
}

impl State {
    fn schedule(&mut self, at_us: i64, event: Event) {
        self.order += 1;
        let order = self.order;
        self.queue.push(Reverse(Scheduled {
            at_us,
            order,
            event,
        }));
    }
}

struct Shared {
    state: Mutex<State>,
    ready: Condvar,
    stop: AtomicBool,
    sender: Mutex<Option<SendHandle>>,
    sent_packets: AtomicU64,
    lost_packets: AtomicU64,
}

/// The link. Dropping it stops it; what it still holds is dropped, which
/// resolves pending completions as failed.
pub struct Link {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

/// The sender's end: a [`FrameTransport`].
pub struct LinkTransport {
    shared: Arc<Shared>,
}

/// One packet of the statistics given to the sender.
const PACKET: u64 = 1200;

impl Link {
    pub fn new(config: LinkConfig, input: ReceiveInput) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                config,
                rng: Rng::new(config.seed),
                queue: BinaryHeap::new(),
                order: 0,
                busy_until_us: 0,
                refuser: Refuser::default(),
                stats: LinkStats::default(),
                refused: Vec::new(),
            }),
            ready: Condvar::new(),
            stop: AtomicBool::new(false),
            sender: Mutex::new(None),
            sent_packets: AtomicU64::new(0),
            lost_packets: AtomicU64::new(0),
        });
        input.set_rtt(u32::try_from(2 * config.delay_us).unwrap_or(u32::MAX));
        let thread_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("test-link".into())
            .spawn(move || run(&thread_shared, &input))
            .expect("the link thread starts");
        Self {
            shared,
            thread: Some(thread),
        }
    }

    pub fn transport(&self) -> LinkTransport {
        LinkTransport {
            shared: Arc::clone(&self.shared),
        }
    }

    /// Gives the sender the connection's statistics every 50 ms.
    pub fn connect(&self, sender: SendHandle) {
        *self.shared.sender.lock().unwrap() = Some(sender);
    }

    pub fn set_bandwidth(&self, bps: Option<u64>) {
        self.shared.state.lock().unwrap().config.bandwidth_bps = bps;
    }

    pub fn set_loss(&self, loss: f64) {
        self.shared.state.lock().unwrap().config.loss = loss;
    }

    /// The far end refuses the next frame for a limit, and then every
    /// delta frame until a keyframe passes. For `spent_us` after a refusal
    /// its budget is spent: it refuses keyframes too.
    pub fn refuse_next(&self, spent_us: i64) {
        let mut state = self.shared.state.lock().unwrap();
        state.refuser.next = true;
        state.refuser.spent_us = spent_us;
    }

    /// How the sender hears of refused frames: whether it sees the stop
    /// of the stream (`seen`), and whether the far end reports the frame
    /// (`reported`). By default it sees the stop and gets no report.
    pub fn set_refusal_signals(&self, seen: bool, reported: bool) {
        let mut state = self.shared.state.lock().unwrap();
        state.refuser.unseen = !seen;
        state.refuser.reports = reported;
    }

    /// The far end refuses every frame, or stops doing so (the track then
    /// still waits for a keyframe).
    pub fn set_refuse_all(&self, all: bool) {
        self.shared.state.lock().unwrap().refuser.all = all;
    }

    pub fn stats(&self) -> LinkStats {
        self.shared.state.lock().unwrap().stats
    }

    /// The frames the far end refused so far, in the order they were sent.
    pub fn refused(&self) -> Vec<RefusedFrame> {
        self.shared.state.lock().unwrap().refused.clone()
    }

    pub fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.ready.notify_all();
        if let Some(thread) = self.thread.take() {
            thread.join().expect("the link thread does not panic");
        }
        *self.shared.sender.lock().unwrap() = None;
        self.shared.state.lock().unwrap().queue.clear();
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.stop();
    }
}

impl FrameTransport for LinkTransport {
    fn send_frame(&mut self, frame: OutgoingFrame) {
        let now = now_us();
        let len = frame.len() as u64;
        let mut state = self.shared.state.lock().unwrap();
        let config = state.config;
        let start = state.busy_until_us.max(now);
        state.stats.max_queue_us = state.stats.max_queue_us.max(start - now);
        let serialize_us = config.bandwidth_bps.map_or(0, |bps| {
            i64::try_from(len * 8 * 1_000_000 / bps.max(1)).unwrap_or(i64::MAX)
        });
        state.busy_until_us = start + serialize_us;
        let jitter = if config.jitter_us > 0 {
            i64::try_from(state.rng.next_u64() % config.jitter_us.unsigned_abs()).unwrap_or(0)
        } else {
            0
        };
        let reordered = state.rng.chance(config.reorder);
        let extra = jitter + if reordered { config.reorder_us } else { 0 };
        let lost = state.rng.chance(config.loss);
        let first_byte = start + config.delay_us + extra;
        let last_byte = state.busy_until_us + config.delay_us + extra;
        let ack = last_byte + config.delay_us;

        state.stats.frames += 1;
        state.stats.bytes += len;
        if reordered {
            state.stats.reordered += 1;
        }
        let packets = len.div_ceil(PACKET);
        self.shared
            .sent_packets
            .fetch_add(packets, Ordering::AcqRel);

        let header = frame.header;
        if state.refuser.refuses(header.is_keyframe(), now) {
            // Stopped when its header arrived: no viewer hears of it, and
            // the sender is told one propagation delay later.
            state.stats.refused += 1;
            if header.is_keyframe() {
                state.stats.refused_keyframes += 1;
            }
            state.refused.push(RefusedFrame {
                sent_us: now,
                frame_seq: header.frame_seq,
                keyframe: header.is_keyframe(),
            });
            let told = first_byte + config.delay_us;
            if state.refuser.unseen {
                state.schedule(ack, Event::Completion(frame.completion, Outcome::Delivered));
            } else {
                state.schedule(told, Event::Completion(frame.completion, Outcome::Refused));
            }
            if state.refuser.reports {
                state.schedule(told, Event::Reported(header.frame_seq));
            }
        } else if lost {
            state.stats.lost += 1;
            self.shared
                .lost_packets
                .fetch_add(packets, Ordering::AcqRel);
            match config.loss_mode {
                LossMode::Silent => {
                    state.schedule(ack, Event::Completion(frame.completion, Outcome::Delivered));
                }
                LossMode::Reset => {
                    state.schedule(first_byte, Event::Started(header));
                    state.schedule(last_byte, Event::Aborted(header.frame_seq));
                    state.schedule(ack, Event::Completion(frame.completion, Outcome::Failed));
                }
            }
        } else {
            let mut stream = BytesMut::with_capacity(frame.prefix.len() + frame.payload.len());
            stream.extend_from_slice(&frame.prefix);
            stream.extend_from_slice(&frame.payload);
            state.schedule(first_byte, Event::Started(header));
            state.schedule(last_byte, Event::Frame(stream.freeze()));
            state.schedule(ack, Event::Completion(frame.completion, Outcome::Delivered));
        }
        drop(state);
        self.shared.ready.notify_one();
    }
}

fn run(shared: &Shared, input: &ReceiveInput) {
    let mut next_stats_us = 0_i64;
    while !shared.stop.load(Ordering::Acquire) {
        let now = now_us();
        let mut due = Vec::new();
        let next = {
            let mut state = shared.state.lock().unwrap();
            while state
                .queue
                .peek()
                .is_some_and(|Reverse(item)| item.at_us <= now)
            {
                let Reverse(item) = state.queue.pop().expect("peeked");
                due.push(item.event);
            }
            state.queue.peek().map(|Reverse(item)| item.at_us)
        };
        for event in due {
            match event {
                Event::Started(header) => input.on_frame_started(&header),
                Event::Frame(stream) => {
                    let (header, payload) = unpack_stream(stream).expect("a whole frame stream");
                    input.on_frame(&header.frame, payload);
                }
                Event::Aborted(seq) => input.on_frame_aborted(Some(seq)),
                Event::Completion(completion, outcome) => match outcome {
                    Outcome::Delivered => completion.delivered(),
                    Outcome::Failed => completion.failed(),
                    Outcome::Refused => completion.refused(),
                },
                Event::Reported(seq) => {
                    if let Some(sender) = shared.sender.lock().unwrap().as_ref() {
                        sender.on_refusal_reported(seq);
                    }
                }
            }
        }
        if now >= next_stats_us {
            next_stats_us = now + 50_000;
            // The propagation delay only: a QUIC sender's congestion control
            // keeps the queue in its own stream buffers, where the send
            // controller sees it as outstanding bytes, not in the network.
            let delay = shared.state.lock().unwrap().config.delay_us;
            if let Some(sender) = shared.sender.lock().unwrap().as_ref() {
                sender.on_connection_stats(ConnectionStatsSample {
                    rtt_us: u32::try_from(2 * delay).unwrap_or(u32::MAX),
                    suspected_lost_packets: shared.lost_packets.load(Ordering::Acquire),
                    spurious_lost_packets: 0,
                    sent_packets: shared.sent_packets.load(Ordering::Acquire),
                });
            }
        }
        // Condition variable timeouts are coarse on Windows: sleep in short
        // steps while something is due soon.
        match next {
            Some(_) => std::thread::sleep(Duration::from_millis(1)),
            None => {
                let state = shared.state.lock().unwrap();
                if state.queue.is_empty() && !shared.stop.load(Ordering::Acquire) {
                    let _ = shared
                        .ready
                        .wait_timeout(state, Duration::from_millis(50))
                        .unwrap();
                }
            }
        }
    }
}

/// The receiver's keyframe requests, carried to the sender at once, and
/// counted.
#[derive(Clone, Default)]
pub struct RequestRelay {
    sender: Arc<Mutex<Option<SendHandle>>>,
    count: Arc<AtomicU64>,
}

impl RequestRelay {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn connect(&self, sender: SendHandle) {
        *self.sender.lock().unwrap() = Some(sender);
    }

    pub fn count(&self) -> u64 {
        self.count.load(Ordering::Acquire)
    }
}

impl KeyframeRequestSink for RequestRelay {
    fn send_keyframe_request(&mut self, _request: KeyframeRequest) {
        self.count.fetch_add(1, Ordering::AcqRel);
        if let Some(sender) = self.sender.lock().unwrap().as_ref() {
            let _ = sender.request_keyframe();
        }
    }
}
