//! What a forwarding server decides about video, without a transport.
//!
//! This is `Server::forward_video_frame`, `Server::handle_video_control`
//! and the keyframe-request coalescing of `server/src/server.cpp`, put
//! together from the pieces of `parties-media` as
//! `docs/rust-rewrite/06-server-design.md` section 6.2 describes:
//!
//! - one outstanding-byte counter per viewer, compared with the loss-aware
//!   backlog threshold; over it, the whole frame is dropped for that viewer
//!   and the viewer is held until the next keyframe;
//! - when a viewer falls behind, every frame still queued toward it is
//!   aborted; a keyframe it is about to get aborts the older ones;
//! - keyframe requests of a viewer pass a token bucket per session and the
//!   viewer's own backoff, and are not passed on while the viewer is over
//!   its budget;
//! - one keyframe request to the publisher per track and cooldown, whoever
//!   asks; a request inside the cooldown is sent when it ends, unless a
//!   keyframe passed through meanwhile.
//!
//! [`ForwardingCore`] takes time and events as arguments and returns
//! [`Action`]s; `crate::server` carries them out on connections.

use std::collections::{BTreeMap, BTreeSet};

use parties_media::{
    Coalescer, RateEstimator, TokenBucket, VIDEO_BACKLOG_DEFAULT_RTT_US,
    VIDEO_KEYFRAME_REQUEST_COOLDOWN_MS, ViewerVideoGate, video_backlog_threshold_bytes_loss_aware,
};
use parties_proto::ids::TrackId;
use parties_proto::limits::RATE_KEYFRAME_REQUEST;

/// A session of the test server.
pub type SessionId = u64;

/// How long the largest keyframe of a track stays the headroom of its
/// viewers' budgets, in microseconds: 10 s (`KEYFRAME_HEADROOM_TTL_US`,
/// `server/src/server.cpp`).
pub const KEYFRAME_HEADROOM_TTL_US: i64 = 10_000_000;

/// The frame rate assumed for a track's rate until a full window has been
/// observed (`len * 30.0` in `Server::forward_video_frame`).
pub const FALLBACK_FRAME_RATE: f64 = 30.0;

/// What the server knows about the path toward a viewer, sampled about
/// once a second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ViewerPath {
    /// The smallest round-trip time, in microseconds.
    pub min_rtt_us: u32,
    /// The smoothed round-trip time, in microseconds. 0: unknown.
    pub srtt_us: u32,
    /// The packet loss toward the viewer, in permille.
    pub loss_permille: u32,
}

impl Default for ViewerPath {
    /// What the C++ session starts with: the default round-trip time, no
    /// smoothed sample, no loss.
    fn default() -> Self {
        Self {
            min_rtt_us: VIDEO_BACKLOG_DEFAULT_RTT_US,
            srtt_us: 0,
            loss_permille: 0,
        }
    }
}

/// A frame as the forwarding decision sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ForwardedFrame {
    /// The track the frame belongs to.
    pub track: TrackId,
    /// Its sequence number.
    pub frame_seq: u32,
    /// Whether it is a keyframe.
    pub keyframe: bool,
    /// The length of the frame's stream, in bytes.
    pub len: usize,
}

/// Something for the server to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    /// Send the frame that is being forwarded to this viewer.
    Forward {
        /// The viewer.
        viewer: SessionId,
    },
    /// Abort every frame of the track that is still queued toward the
    /// viewer: it fell behind and resumes at a keyframe.
    AbortAll {
        /// The viewer.
        viewer: SessionId,
        /// The track.
        track: TrackId,
    },
    /// Abort the frames of the track older than `before_seq` that are still
    /// queued toward the viewer: it is about to get a keyframe.
    AbortOlder {
        /// The viewer.
        viewer: SessionId,
        /// The track.
        track: TrackId,
        /// The sequence number of the keyframe.
        before_seq: u32,
    },
    /// Ask the publisher of the track for a keyframe.
    RequestKeyframe {
        /// The session that publishes the track.
        publisher: SessionId,
        /// The track.
        track: TrackId,
    },
}

/// The forwarding state of one published track (`SharerVideoState`,
/// `server/include/server/server.h`).
#[derive(Debug)]
struct TrackState {
    publisher: SessionId,
    rate: RateEstimator,
    coalescer: Coalescer,
    /// When a keyframe request was put off; `None`: none is waiting.
    deferred_at_us: Option<i64>,
    last_keyframe_us: Option<i64>,
    max_keyframe_bytes: i64,
    max_keyframe_at_us: Option<i64>,
    subscribers: BTreeSet<SessionId>,
}

/// What the server keeps per viewer session.
#[derive(Debug)]
struct ViewerState {
    path: ViewerPath,
    gates: BTreeMap<TrackId, ViewerVideoGate>,
    requests: TokenBucket,
    /// Frames the gate dropped for this viewer.
    gate_dropped: u64,
}

impl Default for ViewerState {
    fn default() -> Self {
        Self {
            path: ViewerPath::default(),
            gates: BTreeMap::new(),
            requests: TokenBucket::from_rate_limit(RATE_KEYFRAME_REQUEST),
            gate_dropped: 0,
        }
    }
}

/// The video forwarding decisions of a server. See the
/// [module documentation](self).
#[derive(Debug, Default)]
pub struct ForwardingCore {
    tracks: BTreeMap<TrackId, TrackState>,
    viewers: BTreeMap<SessionId, ViewerState>,
}

impl ForwardingCore {
    /// A server without tracks or viewers.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `publisher` starts publishing `track`.
    pub fn publish(&mut self, track: TrackId, publisher: SessionId) {
        self.tracks.insert(
            track,
            TrackState {
                publisher,
                rate: RateEstimator::new(1.0),
                coalescer: Coalescer::new(i64::from(VIDEO_KEYFRAME_REQUEST_COOLDOWN_MS) * 1000),
                deferred_at_us: None,
                last_keyframe_us: None,
                max_keyframe_bytes: 0,
                max_keyframe_at_us: None,
                subscribers: BTreeSet::new(),
            },
        );
    }

    /// The session that publishes `track`.
    #[must_use]
    pub fn publisher_of(&self, track: TrackId) -> Option<SessionId> {
        self.tracks.get(&track).map(|state| state.publisher)
    }

    /// A session is gone: its tracks, its subscriptions and its gates go
    /// with it.
    pub fn remove_session(&mut self, session: SessionId) {
        self.tracks.retain(|_, state| state.publisher != session);
        for state in self.tracks.values_mut() {
            state.subscribers.remove(&session);
        }
        self.viewers.remove(&session);
    }

    /// `viewer` subscribes to `track`. A new viewer can use nothing before
    /// a keyframe: delivery is gated until one arrives, and the publisher
    /// is asked for one.
    pub fn subscribe(
        &mut self,
        viewer: SessionId,
        track: TrackId,
        now_us: i64,
        actions: &mut Vec<Action>,
    ) {
        let Some(state) = self.tracks.get_mut(&track) else {
            return;
        };
        if !state.subscribers.insert(viewer) {
            return;
        }
        self.viewers
            .entry(viewer)
            .or_default()
            .gates
            .entry(track)
            .or_default()
            .require_keyframe();
        self.request_keyframe(track, now_us, actions);
    }

    /// Takes a new sample of the path toward `viewer`.
    pub fn set_path(&mut self, viewer: SessionId, path: ViewerPath) {
        self.viewers.entry(viewer).or_default().path = path;
    }

    /// How many frames the gate dropped for `viewer` so far.
    #[must_use]
    pub fn gate_dropped(&self, viewer: SessionId) -> u64 {
        self.viewers
            .get(&viewer)
            .map_or(0, |state| state.gate_dropped)
    }

    /// The sum of the rates of every track `viewer` watches: they share its
    /// one outstanding-byte counter. A track without an estimate counts as
    /// `fallback` if it is `current`, and as 0 otherwise.
    fn viewer_rate(&self, viewer: SessionId, current: Option<(TrackId, f64)>) -> f64 {
        self.tracks
            .iter()
            .filter(|(_, state)| state.subscribers.contains(&viewer))
            .map(|(&track, state)| {
                let fallback = match current {
                    Some((current, fallback)) if current == track => fallback,
                    _ => 0.0,
                };
                state.rate.bytes_per_second(fallback)
            })
            .sum()
    }

    /// The byte budget toward `viewer` (`Server::viewer_backlog_threshold`).
    fn threshold(
        &self,
        viewer: SessionId,
        current: Option<(TrackId, f64)>,
        keyframe_headroom: i64,
    ) -> i64 {
        let path = self
            .viewers
            .get(&viewer)
            .map_or_else(ViewerPath::default, |state| state.path);
        video_backlog_threshold_bytes_loss_aware(
            self.viewer_rate(viewer, current),
            path.min_rtt_us,
            keyframe_headroom,
            path.srtt_us,
            path.loss_permille,
        )
    }

    /// The byte budget toward `viewer` as a frame of `track` would see it
    /// now: for reports.
    #[must_use]
    pub fn budget(&self, viewer: SessionId, track: TrackId) -> i64 {
        let headroom = self
            .tracks
            .get(&track)
            .map_or(0, |state| state.max_keyframe_bytes);
        self.threshold(viewer, None, headroom)
    }

    /// A frame left the ingress reorder buffer: decides, for every
    /// subscribed viewer, whether it gets the frame
    /// (`Server::forward_video_frame`).
    ///
    /// `outstanding` gives the bytes queued and in flight toward a viewer.
    pub fn on_frame(
        &mut self,
        frame: &ForwardedFrame,
        now_us: i64,
        outstanding: impl Fn(SessionId) -> i64,
        actions: &mut Vec<Action>,
    ) {
        let ForwardedFrame {
            track,
            frame_seq,
            keyframe,
            len,
        } = *frame;
        let Some(state) = self.tracks.get_mut(&track) else {
            return;
        };
        let size = i64::try_from(len).unwrap_or(i64::MAX);
        state.rate.add(now_us, len);
        if keyframe {
            state.last_keyframe_us = Some(now_us);
            let stale = state
                .max_keyframe_at_us
                .is_none_or(|at_us| now_us.saturating_sub(at_us) > KEYFRAME_HEADROOM_TTL_US);
            if stale || size > state.max_keyframe_bytes {
                state.max_keyframe_bytes = size;
                state.max_keyframe_at_us = Some(now_us);
            }
        }
        let mut headroom = state.max_keyframe_bytes;
        if keyframe {
            headroom = headroom.max(size);
        }
        // Exact: a frame is far shorter than 2^53 bytes.
        let fallback = len as f64 * FALLBACK_FRAME_RATE;
        let subscribers: Vec<SessionId> = state.subscribers.iter().copied().collect();

        let mut want_keyframe = false;
        for viewer in subscribers {
            let threshold = self.threshold(viewer, Some((track, fallback)), headroom);
            let viewer_state = self.viewers.entry(viewer).or_default();
            let gate = viewer_state.gates.entry(track).or_default();
            let was_awaiting = gate.awaiting_keyframe();
            let decision = gate.admit(outstanding(viewer), threshold, keyframe);
            if decision.forward() {
                if keyframe {
                    actions.push(Action::AbortOlder {
                        viewer,
                        track,
                        before_seq: frame_seq,
                    });
                }
                actions.push(Action::Forward { viewer });
            } else {
                viewer_state.gate_dropped += 1;
                if !was_awaiting && gate.awaiting_keyframe() {
                    actions.push(Action::AbortAll { viewer, track });
                }
            }
            if decision.needs_keyframe() && gate.allow_keyframe_request(now_us) {
                want_keyframe = true;
            }
        }
        if want_keyframe {
            self.request_keyframe(track, now_us, actions);
        }
    }

    /// A frame that was admitted for `viewer` could not be handed to the
    /// transport: the viewer missed it and can only resume at a keyframe.
    pub fn on_send_failed(
        &mut self,
        viewer: SessionId,
        track: TrackId,
        now_us: i64,
        actions: &mut Vec<Action>,
    ) {
        if let Some(gate) = self
            .viewers
            .get_mut(&viewer)
            .and_then(|state| state.gates.get_mut(&track))
        {
            gate.require_keyframe();
        }
        self.request_keyframe(track, now_us, actions);
    }

    /// `viewer` asked for a keyframe of `track`
    /// (`Server::handle_video_control`). `outstanding` is the bytes queued
    /// and in flight toward it.
    pub fn on_viewer_request(
        &mut self,
        viewer: SessionId,
        track: TrackId,
        now_us: i64,
        outstanding: i64,
        actions: &mut Vec<Action>,
    ) {
        // The rate limit comes before any other work.
        if !self
            .viewers
            .entry(viewer)
            .or_default()
            .requests
            .try_take(now_us)
        {
            return;
        }
        let Some(state) = self.tracks.get(&track) else {
            return;
        };
        if !state.subscribers.contains(&viewer) {
            return;
        }
        // A viewer that is being throttled gets nothing from a keyframe
        // now: it would be dropped too. Forwarding asks for one as soon as
        // the viewer is back under its budget.
        let threshold = self.threshold(viewer, None, state.max_keyframe_bytes);
        let Some(viewer_state) = self.viewers.get_mut(&viewer) else {
            return;
        };
        let gate = viewer_state.gates.entry(track).or_default();
        if gate.awaiting_keyframe() && outstanding > threshold {
            return;
        }
        if !gate.allow_keyframe_request(now_us) {
            return;
        }
        self.request_keyframe(track, now_us, actions);
    }

    /// Asks the publisher of `track` for a keyframe, at most once per
    /// cooldown: a request inside the cooldown is put off until it ends
    /// (`Server::request_keyframe_from_sharer`).
    pub fn request_keyframe(&mut self, track: TrackId, now_us: i64, actions: &mut Vec<Action>) {
        let Some(state) = self.tracks.get_mut(&track) else {
            return;
        };
        if !state.coalescer.allow(now_us) {
            state.deferred_at_us.get_or_insert(now_us);
            return;
        }
        state.deferred_at_us = None;
        actions.push(Action::RequestKeyframe {
            publisher: state.publisher,
            track,
        });
    }

    /// Sends the keyframe requests that were put off and are due
    /// (`Server::send_deferred_keyframe_requests`). Call it periodically.
    pub fn tick(&mut self, now_us: i64, actions: &mut Vec<Action>) {
        for (&track, state) in &mut self.tracks {
            let Some(deferred_at_us) = state.deferred_at_us else {
                continue;
            };
            if state
                .last_keyframe_us
                .is_some_and(|last_us| last_us > deferred_at_us)
            {
                // A keyframe went out after the request.
                state.deferred_at_us = None;
                continue;
            }
            if !state.coalescer.allow(now_us) {
                continue;
            }
            state.deferred_at_us = None;
            actions.push(Action::RequestKeyframe {
                publisher: state.publisher,
                track,
            });
        }
    }
}

/// How few packets a sample may hold and still say something about loss:
/// 20 (`d_sent >= 20` in `sample_min_rtt`, `server/src/quic_server.cpp`).
pub const MIN_PACKETS_PER_LOSS_SAMPLE: u64 = 20;

/// The shortest round-trip time a sample is taken for, in microseconds:
/// 1 ms (`std::clamp(stats.MinRtt, 1'000, ...)`, `quic_server.cpp`).
pub const MIN_SAMPLED_RTT_US: u32 = 1000;

/// One reading of what a transport knows about the path toward a peer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PathReading {
    /// The smoothed round-trip time, in microseconds.
    pub srtt_us: u32,
    /// The smallest round-trip time the transport saw, if it tells.
    pub min_rtt_us: Option<u32>,
    /// Packets sent and packets lost so far, if the transport tells.
    pub packets: Option<(u64, u64)>,
}

/// Turns readings of a transport's statistics into what the backlog
/// threshold takes (`sample_min_rtt`, `server/src/quic_server.cpp`).
///
/// A transport that does not tell its smallest round-trip time gets the
/// smallest smoothed one this sampler saw instead, which is never below the
/// real minimum. A transport that does not count lost packets is taken to
/// lose none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PathSampler {
    min_smoothed_us: Option<u32>,
    last_packets: Option<(u64, u64)>,
    loss_permille: u32,
}

impl PathSampler {
    /// Takes a reading and returns the path as the threshold sees it.
    pub fn sample(&mut self, reading: &PathReading) -> ViewerPath {
        let clamp =
            |rtt_us: u32| rtt_us.clamp(MIN_SAMPLED_RTT_US, parties_media::VIDEO_BACKLOG_MAX_RTT_US);
        let srtt_us = clamp(reading.srtt_us);
        let min_smoothed_us = self
            .min_smoothed_us
            .map_or(srtt_us, |seen| seen.min(srtt_us));
        self.min_smoothed_us = Some(min_smoothed_us);

        if let Some((sent, lost)) = reading.packets {
            if let Some((last_sent, last_lost)) = self.last_packets {
                let sent_now = sent.saturating_sub(last_sent);
                let lost_now = lost.saturating_sub(last_lost);
                if sent_now >= MIN_PACKETS_PER_LOSS_SAMPLE {
                    let permille = (lost_now.saturating_mul(1000) / sent_now).min(1000);
                    self.loss_permille = u32::try_from(permille).unwrap_or(1000);
                }
            }
            self.last_packets = Some((sent, lost));
        }
        ViewerPath {
            min_rtt_us: reading.min_rtt_us.map_or(min_smoothed_us, clamp),
            srtt_us,
            loss_permille: self.loss_permille,
        }
    }
}
