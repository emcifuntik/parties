//! Voice: audio datagrams forwarded without decoding
//! (`docs/rust-rewrite/06-server-design.md` section 6.1,
//! `docs/rust-rewrite/03-protocol-v2.md` section 6.2).
//!
//! A datagram is forwarded only when the routing snapshot says so: the
//! track exists, the sending session owns it, it carries audio, and
//! `may_send` holds (permissions, server mute and timeouts are in it). The
//! recipients are the snapshot's. Nothing is decoded but the header, and
//! nothing is allocated per datagram beyond what the transport does: the
//! received buffer is shared by every recipient.
//!
//! Every recipient's datagram queue passes the 1.3 backlog gate
//! ([`DatagramSendBacklog`] with [`DatagramBacklogLimits::SERVER`]): the
//! transport queues datagrams without a bound on their age and does not say
//! when one leaves, so [`QueueShadow`] keeps a shadow of its queue from the
//! free space it reports (ported from `parties-testkit`'s `dgram`).
//!
//! What this forces: a datagram that waited in the transport's queue is
//! noticed as gone only at the next send to that peer, so the waits the
//! gate sees are upper bounds (by one packet interval, 20 ms for voice).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

use parties_media::{DatagramBacklogLimits, DatagramSendBacklog, TokenBucket};
use parties_proto::bytes::Bytes;
use parties_proto::ids::{SessionId, TrackId};
use parties_transport::Connection;

use crate::routing::RoutingTable;

use super::limits::AUDIO_TRACK_RATE;
use super::video::ViewerLink;

/// What the transport's datagram queue spends on one datagram besides its
/// bytes: the queue entry of the QUIC library (`parties-testkit`'s
/// `DATAGRAM_QUEUE_OVERHEAD`).
pub const DATAGRAM_QUEUE_OVERHEAD: usize = 4 * size_of::<usize>();

/// Audio tracks of one session whose rate is tracked. A session publishes
/// a voice track, an auxiliary audio track and the audio of each screen
/// share; more than this many and the buckets of tracks that are no longer
/// its own are forgotten first.
pub const MAX_RATED_TRACKS: usize = 16;

/// Why an audio datagram was not forwarded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioDrop {
    /// The track is not published.
    UnknownTrack,
    /// Another session publishes the track.
    NotOwner,
    /// The track carries video.
    NotAudio,
    /// The publisher may not send now: permission, mute, timeout.
    NotAllowed,
    /// Over the rate cap of the track.
    RateLimited,
}

/// The forwarding decision for an audio datagram of `sender` on `track`:
/// the recipients, or why it is dropped.
///
/// # Errors
///
/// The [`AudioDrop`] reason.
pub fn audio_route(
    routing: &RoutingTable,
    sender: SessionId,
    track: TrackId,
) -> Result<&Arc<[SessionId]>, AudioDrop> {
    let route = routing.track(track).ok_or(AudioDrop::UnknownTrack)?;
    if route.owner != sender {
        return Err(AudioDrop::NotOwner);
    }
    if route.kind.is_video() {
        return Err(AudioDrop::NotAudio);
    }
    if !route.may_send {
        return Err(AudioDrop::NotAllowed);
    }
    Ok(&route.recipients)
}

/// The per-track rate caps of one session's audio. Pure; time in
/// microseconds.
#[derive(Debug, Default)]
pub struct AudioRates {
    buckets: HashMap<TrackId, TokenBucket>,
}

impl AudioRates {
    /// Charges one datagram of `track`. `owned` says whether a track is
    /// still the session's; it is asked only when the table is full.
    pub fn charge(&mut self, track: TrackId, now_us: i64, owned: impl Fn(TrackId) -> bool) -> bool {
        if !self.buckets.contains_key(&track) && self.buckets.len() >= MAX_RATED_TRACKS {
            self.buckets.retain(|&track, _| owned(track));
            if self.buckets.len() >= MAX_RATED_TRACKS {
                return false;
            }
        }
        let (rate, burst) = AUDIO_TRACK_RATE;
        self.buckets
            .entry(track)
            .or_insert_with(|| TokenBucket::new(rate, burst))
            .try_take(now_us)
    }

    /// How many tracks are tracked.
    #[must_use]
    pub fn len(&self) -> usize {
        self.buckets.len()
    }

    /// Whether no track is tracked.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.buckets.is_empty()
    }
}

/// A datagram in the shadow of the transport's send queue.
#[derive(Clone, Copy, Debug)]
struct Shadowed {
    queued_us: i64,
    cost: usize,
}

/// A shadow of the transport's datagram send queue, kept from the free
/// space it reports. It holds at most `capacity / overhead` entries: what
/// the transport's queue itself can hold.
#[derive(Clone, Debug)]
pub struct QueueShadow {
    capacity: usize,
    overhead: usize,
    entries: VecDeque<Shadowed>,
    used: usize,
}

impl QueueShadow {
    /// A shadow of an empty queue of `capacity` bytes in which every
    /// datagram costs its length plus `overhead` bytes.
    #[must_use]
    pub const fn new(capacity: usize, overhead: usize) -> Self {
        Self {
            capacity,
            overhead,
            entries: VecDeque::new(),
            used: 0,
        }
    }

    /// How many datagrams the shadow believes are queued.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the shadow believes the queue is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The transport reports `free` bytes at `now_us`. Calls `departed`
    /// with the wait of every datagram that left since, oldest first.
    pub fn observe(&mut self, free: usize, now_us: i64, mut departed: impl FnMut(i64)) {
        if free == 0 {
            return;
        }
        let used = self
            .capacity
            .saturating_sub(self.overhead)
            .saturating_sub(free);
        while self.used > used {
            let Some(head) = self.entries.pop_front() else {
                self.used = 0;
                break;
            };
            self.used = self.used.saturating_sub(head.cost);
            departed(now_us.saturating_sub(head.queued_us));
        }
    }

    /// A datagram of `len` bytes is queued at `now_us`. Calls `evicted`
    /// for every older one the transport drops to make room.
    pub fn push(&mut self, len: usize, now_us: i64, mut evicted: impl FnMut()) {
        let cost = len.saturating_add(self.overhead);
        while self.used.saturating_add(cost) > self.capacity {
            let Some(head) = self.entries.pop_front() else {
                break;
            };
            self.used = self.used.saturating_sub(head.cost);
            evicted();
        }
        self.entries.push_back(Shadowed {
            queued_us: now_us,
            cost,
        });
        self.used = self.used.saturating_add(cost);
    }
}

/// What a [`DatagramPort`] did with its datagrams.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DatagramStats {
    /// Handed to the transport.
    pub queued: u64,
    /// Media the gate refused.
    pub refused: u64,
    /// Dropped by the transport from the old end of its queue.
    pub evicted: u64,
    /// Not taken by the transport.
    pub failed: u64,
}

#[derive(Debug)]
struct PortState {
    shadow: QueueShadow,
    gate: DatagramSendBacklog,
    stats: DatagramStats,
}

/// The datagram send path toward one session: its queue's shadow and the
/// backlog gate.
#[derive(Debug)]
pub struct DatagramPort {
    state: Mutex<PortState>,
}

impl DatagramPort {
    /// The send path of a connection whose datagram send buffer holds
    /// `send_buffer` bytes.
    #[must_use]
    pub fn new(send_buffer: usize) -> Self {
        Self {
            state: Mutex::new(PortState {
                shadow: QueueShadow::new(send_buffer, DATAGRAM_QUEUE_OVERHEAD),
                gate: DatagramSendBacklog::new(DatagramBacklogLimits::SERVER),
                stats: DatagramStats::default(),
            }),
        }
    }

    /// Sends a datagram on `connection`. Media (`media`) passes the gate;
    /// a keyframe request is counted by it and never refused. Returns
    /// whether the transport took it.
    pub fn send(&self, connection: &Connection, datagram: Bytes, media: bool, now_us: i64) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let PortState {
            shadow,
            gate,
            stats,
        } = &mut *state;
        shadow.observe(connection.datagram_send_buffer_space(), now_us, |waited| {
            gate.on_dequeued(now_us, Some(waited));
        });
        if media && !gate.admit(now_us) {
            stats.refused += 1;
            return false;
        }
        let len = datagram.len();
        gate.on_queued(now_us);
        if connection.send_datagram(datagram).is_err() {
            gate.on_send_failed();
            stats.failed += 1;
            return false;
        }
        shadow.push(len, now_us, || {
            stats.evicted += 1;
            gate.on_dequeued(now_us, None);
        });
        stats.queued += 1;
        true
    }

    /// What happened so far.
    #[must_use]
    pub fn stats(&self) -> DatagramStats {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .stats
    }
}

/// What the media paths know about one authenticated session.
#[derive(Debug)]
pub struct Peer {
    /// The session.
    pub session: SessionId,
    /// Its connection.
    pub connection: Connection,
    /// Its datagram send path.
    pub datagrams: DatagramPort,
    /// Its video frames in flight.
    pub video: ViewerLink,
}

impl Peer {
    /// A peer for an authenticated connection.
    #[must_use]
    pub fn new(session: SessionId, connection: Connection, send_buffer: usize) -> Self {
        Self {
            session,
            connection,
            datagrams: DatagramPort::new(send_buffer),
            video: ViewerLink::default(),
        }
    }
}

/// The routing snapshot with the peers it names, as of one instant. The
/// world's task publishes a new one when either changes; the media paths
/// read it without waiting for the world.
#[derive(Debug, Clone)]
pub struct MediaTable {
    /// The routes.
    pub routing: Arc<RoutingTable>,
    /// The peers, by session.
    pub peers: HashMap<SessionId, Arc<Peer>>,
}

impl MediaTable {
    /// A table without peers.
    #[must_use]
    pub fn new(routing: Arc<RoutingTable>) -> Self {
        Self {
            routing,
            peers: HashMap::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routing::{TrackKind, TrackRoute};
    use parties_perm::{ChannelId, UserId};

    fn table(routes: &[(u32, u64, TrackKind, bool, &[u64])]) -> RoutingTable {
        let tracks = routes
            .iter()
            .map(|&(track, owner, kind, may_send, recipients)| {
                (
                    TrackId(track),
                    TrackRoute {
                        owner: SessionId(owner),
                        owner_user: UserId(owner),
                        channel: ChannelId(1),
                        kind,
                        may_send,
                        recipients: recipients.iter().map(|&s| SessionId(s)).collect(),
                        video: None,
                    },
                )
            })
            .collect();
        RoutingTable::new(1, 8, tracks)
    }

    #[test]
    fn audio_goes_to_the_recipients_of_the_snapshot_only() {
        let routing = table(&[
            (1, 10, TrackKind::Voice, true, &[11, 12]),
            (2, 10, TrackKind::Voice, false, &[11]),
            (3, 10, TrackKind::Screen, true, &[11]),
            (4, 20, TrackKind::AuxAudio, true, &[10]),
        ]);
        let sender = SessionId(10);
        assert_eq!(
            audio_route(&routing, sender, TrackId(1)).map(|r| r.to_vec()),
            Ok(vec![SessionId(11), SessionId(12)])
        );
        // Server-muted: may_send is false.
        assert_eq!(
            audio_route(&routing, sender, TrackId(2)).err(),
            Some(AudioDrop::NotAllowed)
        );
        assert_eq!(
            audio_route(&routing, sender, TrackId(3)).err(),
            Some(AudioDrop::NotAudio)
        );
        assert_eq!(
            audio_route(&routing, sender, TrackId(4)).err(),
            Some(AudioDrop::NotOwner)
        );
        assert_eq!(
            audio_route(&routing, sender, TrackId(9)).err(),
            Some(AudioDrop::UnknownTrack)
        );
    }

    #[test]
    fn a_track_is_capped_at_its_rate() {
        let mut rates = AudioRates::default();
        let mut passed = 0;
        // One second of 1000 datagrams, one per millisecond.
        for n in 0..1000 {
            if rates.charge(TrackId(1), n * 1000, |_| true) {
                passed += 1;
            }
        }
        // 120 a second plus the burst of 24.
        assert!((120..=145).contains(&passed), "{passed}");
    }

    #[test]
    fn the_rate_table_is_bounded_and_forgets_tracks_no_longer_owned() {
        let mut rates = AudioRates::default();
        for track in 0..u32::try_from(MAX_RATED_TRACKS).unwrap_or(0) {
            assert!(rates.charge(TrackId(track), 0, |_| true));
        }
        // Full of owned tracks: a new one is refused.
        assert!(!rates.charge(TrackId(999), 0, |_| true));
        assert_eq!(rates.len(), MAX_RATED_TRACKS);
        // None is owned any more: they go, the new one is tracked.
        assert!(rates.charge(TrackId(999), 0, |_| false));
        assert_eq!(rates.len(), 1);
    }

    #[test]
    fn the_shadow_reports_departures_and_evictions() {
        let mut shadow = QueueShadow::new(1000, 0);
        let mut evicted = 0;
        shadow.push(400, 0, || evicted += 1);
        shadow.push(400, 10, || evicted += 1);
        // A third does not fit: the oldest goes.
        shadow.push(400, 20, || evicted += 1);
        assert_eq!(evicted, 1);
        assert_eq!(shadow.len(), 2);
        let mut waits = Vec::new();
        shadow.observe(600, 50, |wait| waits.push(wait));
        assert_eq!(waits, vec![40]);
        shadow.observe(1000, 60, |wait| waits.push(wait));
        assert_eq!(waits, vec![40, 40]);
        assert!(shadow.is_empty());
    }
}
