//! Video: frame streams forwarded per the routing snapshot
//! (`docs/rust-rewrite/06-server-design.md` section 6.2).
//!
//! [`ForwardingCore`] is the decision part of 1.x's
//! `Server::forward_video_frame`, `Server::handle_video_control` and its
//! keyframe-request coalescing, ported from `parties-testkit`'s `sfu`
//! (which the end-to-end measurements of the rewrite ran against), with
//! what the testkit did not need: tracks and subscriptions follow the
//! routing table ([`ForwardingCore::sync`]).
//!
//! - one outstanding-byte counter per viewer, compared with the loss-aware
//!   backlog threshold; over it, the frame is dropped for that viewer and
//!   the viewer is held until the next keyframe;
//! - when a viewer falls behind, every frame still queued toward it is
//!   aborted; a keyframe it is about to get aborts the older ones;
//! - keyframe requests of a viewer pass a token bucket per session and the
//!   viewer's own backoff, and are not passed on while it is over budget;
//! - one keyframe request to the publisher per track and cooldown; one
//!   inside the cooldown is sent when it ends, unless a keyframe passed.
//!
//! It takes time and events as arguments and returns [`Action`]s; the
//! connection tasks carry them out. [`ViewerLink`] is what a viewer's
//! connection counts: bytes outstanding, frames in flight with the means to
//! abort them.
//!
//! There is no reorder buffer on the server: a frame is forwarded when its
//! stream has arrived whole, and frames whose streams overtake each other
//! reach the viewer in that order; the viewer's reorder buffer puts them
//! back.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use parties_media::{
    Coalescer, RateEstimator, TokenBucket, VIDEO_BACKLOG_DEFAULT_RTT_US, VIDEO_BACKLOG_MAX_RTT_US,
    VIDEO_KEYFRAME_REQUEST_COOLDOWN_MS, ViewerVideoGate, video_backlog_threshold_bytes_loss_aware,
    video_seq_newer,
};
use parties_proto::ids::{SessionId, TrackId};
use parties_proto::limits::RATE_KEYFRAME_REQUEST;
use parties_transport::ConnectionStats;
use tokio::sync::oneshot;

use crate::routing::RoutingTable;

pub use super::police::{LIMIT_REASONS, LimitReason, VideoPolicer};

/// How long the largest keyframe of a track stays the headroom of its
/// viewers' budgets, in microseconds: 10 s (`KEYFRAME_HEADROOM_TTL_US`).
pub const KEYFRAME_HEADROOM_TTL_US: i64 = 10_000_000;

/// The frame rate assumed for a track's rate until a full window has been
/// observed.
pub const FALLBACK_FRAME_RATE: f64 = 30.0;

/// What the server knows about the path toward a viewer.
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
    /// The track.
    pub track: TrackId,
    /// Its sequence number.
    pub frame_seq: u32,
    /// Whether it is a keyframe.
    pub keyframe: bool,
    /// The length of the frame's stream, in bytes.
    pub len: usize,
}

/// Something for the connections to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    /// Send the frame being forwarded to this viewer.
    Forward {
        /// The viewer.
        viewer: SessionId,
    },
    /// Abort every frame of the track still queued toward the viewer.
    AbortAll {
        /// The viewer.
        viewer: SessionId,
        /// The track.
        track: TrackId,
    },
    /// Abort the frames of the track older than `before_seq` still queued
    /// toward the viewer.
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

#[derive(Debug)]
struct TrackState {
    publisher: SessionId,
    rate: RateEstimator,
    coalescer: Coalescer,
    deferred_at_us: Option<i64>,
    last_keyframe_us: Option<i64>,
    max_keyframe_bytes: i64,
    max_keyframe_at_us: Option<i64>,
    subscribers: BTreeSet<SessionId>,
}

impl TrackState {
    fn new(publisher: SessionId) -> Self {
        Self {
            publisher,
            rate: RateEstimator::new(1.0),
            coalescer: Coalescer::new(i64::from(VIDEO_KEYFRAME_REQUEST_COOLDOWN_MS) * 1000),
            deferred_at_us: None,
            last_keyframe_us: None,
            max_keyframe_bytes: 0,
            max_keyframe_at_us: None,
            subscribers: BTreeSet::new(),
        }
    }
}

#[derive(Debug)]
struct ViewerState {
    path: ViewerPath,
    gates: BTreeMap<TrackId, ViewerVideoGate>,
    requests: TokenBucket,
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

/// The video forwarding decisions of the server. See the
/// [module documentation](self).
///
/// Bounded by the routing table: a track exists here only while it is a
/// video track of the table, a viewer only while it is a recipient of one
/// or has a path sample.
#[derive(Debug, Default)]
pub struct ForwardingCore {
    tracks: BTreeMap<TrackId, TrackState>,
    viewers: BTreeMap<SessionId, ViewerState>,
}

impl ForwardingCore {
    /// No tracks, no viewers.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes the tracks and subscriptions those of the video tracks of
    /// `routing`. A new subscriber is gated until a keyframe arrives, and
    /// the publisher is asked for one. What is still queued toward a viewer
    /// who left is aborted: it counts against the publisher's ingress
    /// budget, and viewers who take a stream and leave it in turns, reading
    /// nothing, would use that up for everybody.
    pub fn sync(&mut self, routing: &RoutingTable, now_us: i64, actions: &mut Vec<Action>) {
        let video: BTreeMap<TrackId, _> = routing
            .tracks()
            .filter(|(_, route)| route.kind.is_video())
            .collect();
        self.tracks.retain(|track, state| {
            video
                .get(track)
                .is_some_and(|route| route.owner == state.publisher)
        });
        for (&track, route) in &video {
            self.tracks
                .entry(track)
                .or_insert_with(|| TrackState::new(route.owner));
            let wanted: BTreeSet<SessionId> = route
                .recipients
                .iter()
                .copied()
                .filter(|&viewer| viewer != route.owner)
                .collect();
            let current = self
                .tracks
                .get(&track)
                .map(|state| state.subscribers.clone())
                .unwrap_or_default();
            for gone in current.difference(&wanted) {
                self.unsubscribe(*gone, track);
                actions.push(Action::AbortAll {
                    viewer: *gone,
                    track,
                });
            }
            for new in wanted.difference(&current) {
                self.subscribe(*new, track, now_us, actions);
            }
        }
        // Gates of tracks that are gone, and viewers with nothing left.
        for state in self.viewers.values_mut() {
            state.gates.retain(|track, _| video.contains_key(track));
        }
        let tracks = &self.tracks;
        self.viewers.retain(|viewer, _| {
            tracks
                .values()
                .any(|state| state.subscribers.contains(viewer))
        });
    }

    /// `viewer` subscribes to `track`.
    fn subscribe(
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

    fn unsubscribe(&mut self, viewer: SessionId, track: TrackId) {
        if let Some(state) = self.tracks.get_mut(&track) {
            state.subscribers.remove(&viewer);
        }
        if let Some(state) = self.viewers.get_mut(&viewer) {
            state.gates.remove(&track);
        }
    }

    /// The session that publishes `track`.
    #[must_use]
    pub fn publisher_of(&self, track: TrackId) -> Option<SessionId> {
        self.tracks.get(&track).map(|state| state.publisher)
    }

    /// Whether `viewer` is subscribed to `track`.
    #[cfg(test)]
    #[must_use]
    pub fn is_subscribed(&self, viewer: SessionId, track: TrackId) -> bool {
        self.tracks
            .get(&track)
            .is_some_and(|state| state.subscribers.contains(&viewer))
    }

    /// Takes a new sample of the path toward `viewer`. Only a viewer that
    /// watches something is kept.
    pub fn set_path(&mut self, viewer: SessionId, path: ViewerPath) {
        if let Some(state) = self.viewers.get_mut(&viewer) {
            state.path = path;
        }
    }

    /// How many frames the gate dropped for `viewer`.
    #[must_use]
    pub fn gate_dropped(&self, viewer: SessionId) -> u64 {
        self.viewers
            .get(&viewer)
            .map_or(0, |state| state.gate_dropped)
    }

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

    /// The byte budget toward `viewer` now, with the largest keyframe
    /// headroom of the tracks it watches: for `LinkReport`.
    #[must_use]
    pub fn budget(&self, viewer: SessionId) -> i64 {
        let headroom = self
            .tracks
            .values()
            .filter(|state| state.subscribers.contains(&viewer))
            .map(|state| state.max_keyframe_bytes)
            .max()
            .unwrap_or(0);
        self.threshold(viewer, None, headroom)
    }

    /// A frame arrived whole: decides, for every subscribed viewer, whether
    /// it gets the frame. `outstanding` gives the bytes queued and in
    /// flight toward a viewer.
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
        #[expect(clippy::cast_precision_loss, reason = "a frame is at most 4 MiB")]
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

    /// A frame admitted for `viewer` could not be handed to the transport:
    /// the viewer can only resume at a keyframe.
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

    /// `viewer` asked for a keyframe of `track`.
    pub fn on_viewer_request(
        &mut self,
        viewer: SessionId,
        track: TrackId,
        now_us: i64,
        outstanding: i64,
        actions: &mut Vec<Action>,
    ) {
        // Only a subscriber has a rate bucket here: a stranger's requests
        // cost a lookup and nothing else.
        let Some(state) = self.tracks.get(&track) else {
            return;
        };
        if !state.subscribers.contains(&viewer) {
            return;
        }
        let headroom = state.max_keyframe_bytes;
        let Some(viewer_state) = self.viewers.get_mut(&viewer) else {
            return;
        };
        if !viewer_state.requests.try_take(now_us) {
            return;
        }
        let threshold = self.threshold(viewer, None, headroom);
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
    /// cooldown.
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

    /// Sends the keyframe requests that were put off and are due.
    pub fn tick(&mut self, now_us: i64, actions: &mut Vec<Action>) {
        for (&track, state) in &mut self.tracks {
            let Some(deferred_at_us) = state.deferred_at_us else {
                continue;
            };
            if state
                .last_keyframe_us
                .is_some_and(|last_us| last_us > deferred_at_us)
            {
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

/// The shortest round-trip time a sample is taken for: 1 ms.
pub const MIN_SAMPLED_RTT_US: u32 = 1000;

/// Turns the statistics the transport keeps for a connection into what the
/// backlog threshold takes: the round-trip times as they are, and the loss
/// over the interval since the last sample (packets declared lost per
/// packet sent). It also hands back the bytes sent in that interval, for
/// the server's egress rate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PathSampler {
    sent_packets: u64,
    lost_packets: u64,
    sent_bytes: u64,
    loss_permille: u32,
}

/// One sample of a connection's path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathSample {
    /// What the backlog threshold takes.
    pub path: ViewerPath,
    /// Bytes the connection sent since the last sample, in UDP payloads.
    pub sent_bytes: u64,
}

fn micros(duration: core::time::Duration) -> u32 {
    u32::try_from(duration.as_micros())
        .unwrap_or(u32::MAX)
        .clamp(MIN_SAMPLED_RTT_US, VIDEO_BACKLOG_MAX_RTT_US)
}

impl PathSampler {
    /// The loss of the last sample, in permille.
    #[must_use]
    pub const fn loss_permille(&self) -> u32 {
        self.loss_permille
    }

    /// Takes a reading of the connection's statistics.
    pub fn sample(&mut self, stats: &ConnectionStats) -> PathSample {
        let sent = stats.sent_packets.saturating_sub(self.sent_packets);
        let lost = stats.lost_packets.saturating_sub(self.lost_packets);
        let sent_bytes = stats.sent_bytes.saturating_sub(self.sent_bytes);
        self.sent_packets = stats.sent_packets;
        self.lost_packets = stats.lost_packets;
        self.sent_bytes = stats.sent_bytes;
        let loss_permille = lost
            .saturating_mul(1000)
            .checked_div(sent)
            .map_or(0, |permille| {
                u32::try_from(permille.min(1000)).unwrap_or(1000)
            });
        self.loss_permille = loss_permille;
        let srtt_us = micros(stats.rtt);
        PathSample {
            path: ViewerPath {
                min_rtt_us: micros(stats.min_rtt).min(srtt_us),
                srtt_us,
                loss_permille,
            },
            sent_bytes,
        }
    }
}

/// A frame written toward a viewer and not acknowledged yet.
#[derive(Debug)]
struct InFlight {
    id: u64,
    track: TrackId,
    frame_seq: u32,
    abort: Option<oneshot::Sender<()>>,
}

/// What one viewer's connection counts about the video toward it.
#[derive(Debug, Default)]
pub struct ViewerLink {
    outstanding: AtomicI64,
    next_id: AtomicU64,
    in_flight: Mutex<Vec<InFlight>>,
    /// Frame streams reset because the viewer fell behind.
    pub streams_reset: AtomicU64,
    /// Frames not sent because too many were in flight or the transport
    /// refused the stream.
    pub send_failed: AtomicU64,
}

/// A frame registered as in flight; drop it (or call
/// [`ViewerLink::finish`]) when the frame is acknowledged or gone.
#[derive(Debug)]
pub struct FlightTicket {
    /// Fires when the frame is to be aborted.
    pub abort: oneshot::Receiver<()>,
    id: u64,
    len: i64,
}

impl ViewerLink {
    /// The bytes queued and in flight toward the viewer.
    #[must_use]
    pub fn outstanding(&self) -> i64 {
        self.outstanding.load(Ordering::Relaxed)
    }

    /// How many frames are in flight.
    #[must_use]
    pub fn in_flight(&self) -> usize {
        self.in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// Registers a frame, unless `max` are in flight already.
    pub fn start(
        &self,
        track: TrackId,
        frame_seq: u32,
        len: usize,
        max: usize,
    ) -> Option<FlightTicket> {
        let mut in_flight = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if in_flight.len() >= max {
            return None;
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        in_flight.push(InFlight {
            id,
            track,
            frame_seq,
            abort: Some(tx),
        });
        let len = i64::try_from(len).unwrap_or(i64::MAX);
        self.outstanding.fetch_add(len, Ordering::Relaxed);
        Some(FlightTicket { abort: rx, id, len })
    }

    /// The frame of `ticket` is acknowledged or gone.
    pub fn finish(&self, ticket: &FlightTicket) {
        let mut in_flight = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = in_flight.iter().position(|entry| entry.id == ticket.id) {
            in_flight.swap_remove(index);
            self.outstanding.fetch_sub(ticket.len, Ordering::Relaxed);
        }
    }

    /// Aborts the frames of `track`; with `before_seq`, only those older
    /// than it.
    pub fn abort(&self, track: TrackId, before_seq: Option<u32>) {
        let mut in_flight = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for entry in in_flight.iter_mut().filter(|entry| {
            entry.track == track
                && before_seq.is_none_or(|before| video_seq_newer(before, entry.frame_seq))
        }) {
            if let Some(abort) = entry.abort.take() {
                // The frame's task may have finished meanwhile.
                let _ = abort.send(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use super::*;
    use crate::routing::{TrackKind, TrackRoute};
    use parties_perm::{ChannelId, UserId};

    fn routing(routes: &[(u32, u64, TrackKind, &[u64])]) -> RoutingTable {
        let tracks: HashMap<_, _> = routes
            .iter()
            .map(|&(track, owner, kind, recipients)| {
                (
                    TrackId(track),
                    TrackRoute {
                        owner: SessionId(owner),
                        owner_user: UserId(owner),
                        channel: ChannelId(1),
                        kind,
                        may_send: true,
                        recipients: recipients
                            .iter()
                            .map(|&s| SessionId(s))
                            .collect::<Arc<[_]>>(),
                        video: None,
                    },
                )
            })
            .collect();
        RoutingTable::new(1, 8, tracks)
    }

    #[test]
    fn a_new_viewer_asks_the_publisher_for_a_keyframe_and_waits_for_it() {
        let mut core = ForwardingCore::new();
        let mut actions = Vec::new();
        core.sync(
            &routing(&[
                (5, 1, TrackKind::Screen, &[2]),
                (6, 1, TrackKind::Voice, &[2]),
            ]),
            0,
            &mut actions,
        );
        assert_eq!(
            actions,
            vec![Action::RequestKeyframe {
                publisher: SessionId(1),
                track: TrackId(5)
            }]
        );
        assert!(core.publisher_of(TrackId(6)).is_none());
        actions.clear();
        let delta = ForwardedFrame {
            track: TrackId(5),
            frame_seq: 1,
            keyframe: false,
            len: 1000,
        };
        core.on_frame(&delta, 10, |_| 0, &mut actions);
        assert!(!actions.contains(&Action::Forward {
            viewer: SessionId(2)
        }));
        actions.clear();
        let key = ForwardedFrame {
            frame_seq: 2,
            keyframe: true,
            ..delta
        };
        core.on_frame(&key, 20, |_| 0, &mut actions);
        assert!(actions.contains(&Action::Forward {
            viewer: SessionId(2)
        }));
    }

    #[test]
    fn what_is_queued_toward_a_viewer_who_leaves_is_aborted() {
        let mut core = ForwardingCore::new();
        let mut actions = Vec::new();
        let watched = routing(&[(5, 1, TrackKind::Screen, &[2, 3])]);
        core.sync(&watched, 0, &mut actions);
        actions.clear();
        core.sync(
            &routing(&[(5, 1, TrackKind::Screen, &[3])]),
            1,
            &mut actions,
        );
        assert_eq!(
            actions,
            [Action::AbortAll {
                viewer: SessionId(2),
                track: TrackId(5)
            }]
        );
    }

    #[test]
    fn a_viewer_over_its_budget_is_dropped_and_its_queue_aborted() {
        let mut core = ForwardingCore::new();
        let mut actions = Vec::new();
        core.sync(
            &routing(&[(5, 1, TrackKind::Camera, &[2])]),
            0,
            &mut actions,
        );
        let key = ForwardedFrame {
            track: TrackId(5),
            frame_seq: 1,
            keyframe: true,
            len: 10_000,
        };
        core.on_frame(&key, 0, |_| 0, &mut actions);
        actions.clear();
        let delta = ForwardedFrame {
            frame_seq: 2,
            keyframe: false,
            ..key
        };
        core.on_frame(&delta, 1, |_| i64::MAX / 2, &mut actions);
        assert!(actions.contains(&Action::AbortAll {
            viewer: SessionId(2),
            track: TrackId(5)
        }));
        assert_eq!(core.gate_dropped(SessionId(2)), 1);
    }

    #[test]
    fn keyframe_requests_are_coalesced_per_track() {
        let mut core = ForwardingCore::new();
        let mut actions = Vec::new();
        core.sync(
            &routing(&[(5, 1, TrackKind::Screen, &[2, 3])]),
            0,
            &mut actions,
        );
        // Two viewers subscribed at once: one request.
        assert_eq!(actions.len(), 1);
        actions.clear();
        core.on_viewer_request(SessionId(2), TrackId(5), 100_000, 0, &mut actions);
        assert!(actions.is_empty(), "inside the cooldown");
        core.tick(1_100_000, &mut actions);
        assert_eq!(actions.len(), 1);
        // A stranger asks: nothing.
        actions.clear();
        core.on_viewer_request(SessionId(9), TrackId(5), 5_000_000, 0, &mut actions);
        assert!(actions.is_empty());
    }

    #[test]
    fn tracks_and_subscriptions_follow_the_routing_table() {
        let mut core = ForwardingCore::new();
        let mut actions = Vec::new();
        core.sync(
            &routing(&[(5, 1, TrackKind::Screen, &[2, 3])]),
            0,
            &mut actions,
        );
        core.sync(
            &routing(&[(5, 1, TrackKind::Screen, &[3])]),
            0,
            &mut actions,
        );
        assert!(!core.is_subscribed(SessionId(2), TrackId(5)));
        assert!(core.is_subscribed(SessionId(3), TrackId(5)));
        core.sync(&routing(&[]), 0, &mut actions);
        assert!(core.publisher_of(TrackId(5)).is_none());
        assert!(core.viewers.is_empty());
    }

    #[test]
    fn a_viewer_link_counts_bytes_and_bounds_frames_in_flight() {
        let link = ViewerLink::default();
        let first = link.start(TrackId(1), 1, 100, 2);
        let second = link.start(TrackId(1), 2, 50, 2);
        assert!(link.start(TrackId(1), 3, 1, 2).is_none());
        assert_eq!(link.outstanding(), 150);
        let (Some(mut first), Some(second)) = (first, second) else {
            panic!("two frames fit");
        };
        link.abort(TrackId(1), Some(2));
        assert!(first.abort.try_recv().is_ok());
        link.finish(&first);
        link.finish(&first);
        assert_eq!(link.outstanding(), 50);
        link.finish(&second);
        assert_eq!(link.outstanding(), 0);
        assert_eq!(link.in_flight(), 0);
    }

    #[test]
    fn the_path_sampler_reports_loss_and_bytes_per_interval() {
        use core::time::Duration;
        let mut sampler = PathSampler::default();
        let mut stats = ConnectionStats {
            rtt: Duration::from_millis(40),
            min_rtt: Duration::from_millis(30),
            sent_packets: 1000,
            lost_packets: 10,
            sent_bytes: 1_000_000,
            ..ConnectionStats::default()
        };
        let first = sampler.sample(&stats);
        assert_eq!(first.path.srtt_us, 40_000);
        assert_eq!(first.path.min_rtt_us, 30_000);
        assert_eq!(first.path.loss_permille, 10);
        assert_eq!(first.sent_bytes, 1_000_000);
        // The next interval: 100 packets, 20 of them lost.
        stats.sent_packets = 1100;
        stats.lost_packets = 30;
        stats.sent_bytes = 1_100_000;
        let second = sampler.sample(&stats);
        assert_eq!(second.path.loss_permille, 200);
        assert_eq!(sampler.loss_permille(), 200);
        assert_eq!(second.sent_bytes, 100_000);
        // Nothing sent: no loss, and times stay in range.
        stats.rtt = Duration::ZERO;
        stats.min_rtt = Duration::ZERO;
        let idle = sampler.sample(&stats);
        assert_eq!(idle.path.loss_permille, 0);
        assert_eq!(idle.path.srtt_us, MIN_SAMPLED_RTT_US);
        assert_eq!(idle.sent_bytes, 0);
    }
}
