//! A scripted server with two voice rooms that answers by itself, once it is
//! told to.

use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use core::time::Duration;
use std::sync::{Arc, Mutex};

use parties_core::{Change, ChangeStream, SessionId, Update};
use parties_proto::codes::CloseCode;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::response::Payload;
use parties_proto::v2::{self, ChannelKind, ClientFrame, Status, StatusCode, VoiceState, event};
use parties_transport::Refusal;
use tokio::sync::{Semaphore, mpsc, oneshot, watch};
use tokio::time::{Instant, timeout};

use crate::support::{Client, ME, Peer, STEP, TestServer, channel, snapshot};

/// The second voice room of the server.
pub const STAGE: u64 = 60;

/// How many clients connect at a time: a handshake has a time to end in, also
/// on a machine with two cores and many tests.
static ARRIVALS: Semaphore = Semaphore::const_new(4);

/// The track of the user's microphone.
const TRACK: u32 = 31;

/// How a server treats the requests of its session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Told {
    /// It carries them out, those that waited first.
    Everything,
    /// It answers nothing.
    Nothing,
    /// It refuses the ones about a room for their rate.
    ToWait,
    /// It carries them out, and its answers are lost.
    Unsaid,
    /// It forgets what it did not answer yet, and what comes.
    Forget,
    /// It refuses what it did not answer yet, and what comes.
    Refuse,
    /// It refuses the leaves for their rate and the joins for good.
    LeavesWait,
    /// It refuses the leaves for good, and carries the rest out.
    RefuseLeaves,
}

/// What the server knows of the user's voice.
#[derive(Default)]
struct Seen {
    seat: AtomicU64,
    /// The flags, as the server was last told them.
    flags: Mutex<(bool, bool)>,
    /// The flags of the last `JoinVoice`.
    joined_with: Mutex<(bool, bool)>,
    /// Every room a `JoinVoice` asked for, in order.
    joins: Mutex<Vec<u64>>,
    connections: AtomicUsize,
    /// How many `LeaveVoice` came.
    leaves: AtomicUsize,
    /// The user's microphone has its track in the room they are in.
    has_track: AtomicBool,
    /// When the last sound of the user came.
    sound_at: Mutex<Option<Instant>>,
}

/// What a test does to the connection of the session.
enum Break {
    /// It ends; the session comes back by itself. The test hears when.
    Close(oneshot::Sender<()>),
    /// The server lets nobody in, or does again.
    Away(bool),
}

pub struct Site {
    pub session: SessionId,
    told: watch::Sender<Told>,
    seen: Arc<Seen>,
    kept_out: Arc<AtomicBool>,
    breaks: mpsc::Sender<Break>,
}

impl Site {
    pub async fn start(seed: u8, client: &Client) -> Self {
        let mut ready = snapshot("Night Shift");
        let stage = channel(STAGE, ChannelKind::Voice, "stage");
        ready.channels.push(stage);
        let server = TestServer::start(seed, ready);
        let session = {
            let _place = ARRIVALS.acquire().await.expect("never closed");
            client.join(&server).await
        };
        let kept_out = Arc::new(AtomicBool::new(false));
        let changes = client.reader(session).changes();
        tokio::spawn(hear_of_rejoins(changes, Arc::clone(&kept_out)));
        let (told, tells) = watch::channel(Told::Everything);
        let (breaks, broken) = mpsc::channel(4);
        let seen = Arc::new(Seen::default());
        tokio::spawn(serve(server, tells, broken, Arc::clone(&seen)));
        Self {
            session,
            told,
            seen,
            kept_out,
            breaks,
        }
    }

    /// Whether the session came back and said that it could not join its room
    /// again.
    pub fn is_kept_out(&self) -> bool {
        self.kept_out.load(Ordering::Acquire)
    }

    /// Says so, or forgets it. Returns what it was before.
    pub fn set_kept_out(&self, kept_out: bool) -> bool {
        self.kept_out.swap(kept_out, Ordering::AcqRel)
    }

    pub fn tell(&self, told: Told) {
        self.told.send_replace(told);
    }

    /// The room the server has the user in, 0 for none.
    pub fn seat(&self) -> u64 {
        self.seen.seat.load(Ordering::Acquire)
    }

    /// The flags the last join carried.
    pub fn joined_with(&self) -> (bool, bool) {
        *self.seen.joined_with.lock().expect("the flags")
    }

    /// The rooms the session asked for, in order.
    pub fn joins(&self) -> Vec<u64> {
        self.seen.joins.lock().expect("the joins").clone()
    }

    /// Waits until the session asked for `count` rooms in all.
    pub async fn asked_to_join(&self, count: usize) {
        eventually("the join", || self.joins().len() >= count).await;
    }

    /// How many times the session said that it leaves.
    pub fn leaves(&self) -> usize {
        self.seen.leaves.load(Ordering::Acquire)
    }

    /// Waits until the session said `count` times in all that it leaves.
    pub async fn asked_to_leave(&self, count: usize) {
        eventually("the leave", || self.leaves() >= count).await;
    }

    /// When the last sound of the user came.
    pub fn sound_at(&self) -> Option<Instant> {
        *self.seen.sound_at.lock().expect("the time")
    }

    /// Waits until the server was told that the user is muted, and deafened,
    /// or that they are not.
    pub async fn hears_that(&self, muted: bool, deafened: bool) {
        let told = || *self.seen.flags.lock().expect("the flags");
        eventually("the flags", || told() == (muted, deafened)).await;
    }

    /// Ends the connection, and returns once the server has closed it. The
    /// session comes back by itself, unless the server is [`Site::away`].
    pub async fn close(&self) {
        let (closed, closes) = oneshot::channel();
        let sent = self.breaks.send(Break::Close(closed)).await;
        sent.expect("the server runs");
        closes.await.expect("the server had a connection");
    }

    /// How many connections of the session the server has had.
    pub fn connections(&self) -> usize {
        self.seen.connections.load(Ordering::Acquire)
    }

    /// Waits until the session is on its connection number `count`.
    pub async fn is_connected_for(&self, count: usize) {
        eventually("the connection", || self.connections() >= count).await;
    }

    /// Whether the server refuses to let anybody in for now.
    pub async fn away(&self, away: bool) {
        let sent = self.breaks.send(Break::Away(away)).await;
        sent.expect("the server runs");
    }
}

/// Waits until `wanted` holds.
pub async fn eventually(what: &str, wanted: impl Fn() -> bool) {
    let holds = async {
        while !wanted() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let held = timeout(STEP, holds).await;
    held.unwrap_or_else(|_| panic!("{what} did not come"));
}

fn stay_away(server: &TestServer, away: bool) {
    server.script(|script| script.refusal = away.then_some(Refusal::ServerFull));
}

async fn hear_of_rejoins(mut changes: ChangeStream, kept_out: Arc<AtomicBool>) {
    while let Some(update) = changes.next().await {
        let Update::Batch(batch) = update else {
            continue;
        };
        let failed = |change: &Change| matches!(change, Change::Rejoin { result: Err(_), .. });
        if batch.changes.iter().any(failed) {
            kept_out.store(true, Ordering::Release);
        }
    }
}

/// Serves one connection after the other until the test drops the site.
async fn serve(
    mut server: TestServer,
    mut told: watch::Receiver<Told>,
    mut broken: mpsc::Receiver<Break>,
    seen: Arc<Seen>,
) {
    loop {
        let peer = tokio::select! {
            peer = server.peer() => peer,
            order = broken.recv() => {
                match order {
                    Some(Break::Away(away)) => stay_away(&server, away),
                    Some(Break::Close(closed)) => drop(closed),
                    None => return,
                }
                continue;
            }
        };
        seen.seat.store(0, Ordering::Release);
        seen.has_track.store(false, Ordering::Release);
        seen.connections.fetch_add(1, Ordering::AcqRel);
        if !connected(peer, &server, &mut told, &mut broken, &seen).await {
            return;
        }
    }
}

/// One connection, until it ends. Whether the test goes on.
async fn connected(
    mut peer: Peer,
    server: &TestServer,
    told: &mut watch::Receiver<Told>,
    broken: &mut mpsc::Receiver<Break>,
    seen: &Seen,
) -> bool {
    let connection = peer.connection.clone();
    let mut held = Vec::new();
    loop {
        tokio::select! {
            biased;
            _ = connection.closed() => return true,
            changed = told.changed() => {
                if changed.is_err() {
                    return false;
                }
                let now = *told.borrow_and_update();
                if now != Told::Nothing {
                    for request in core::mem::take(&mut held) {
                        treat(&mut peer, request, seen, now).await;
                    }
                }
            }
            order = broken.recv() => match order {
                Some(Break::Close(closed)) => {
                    peer.close(CloseCode::ServerShutdown);
                    let _ = closed.send(());
                    return true;
                }
                Some(Break::Away(away)) => stay_away(server, away),
                None => return false,
            },
            datagram = connection.read_datagram() => {
                if datagram.is_ok() {
                    *seen.sound_at.lock().expect("the time") = Some(Instant::now());
                }
            }
            request = timeout(Duration::from_millis(10), peer.request()) => {
                give_track(&mut peer, seen).await;
                let Ok(request) = request else { continue };
                note(&request, seen);
                let now = *told.borrow();
                if now == Told::Nothing {
                    held.push(request);
                } else {
                    treat(&mut peer, request, seen, now).await;
                }
            }
        }
    }
}

/// Gives the session the track of its microphone: that is on no test's
/// script, and a request that is not answered would hold a place of its
/// class.
async fn give_track(peer: &mut Peer, seen: &Seen) {
    for request in core::mem::take(&mut peer.microphone_requests) {
        let channel_id = seen.seat.load(Ordering::Acquire);
        if channel_id == 0 || seen.has_track.swap(true, Ordering::AcqRel) {
            peer.refuse(request, StatusCode::Conflict).await;
            continue;
        }
        let track = Some(v2::Track {
            id: TRACK,
            kind: v2::TrackKind::Voice as i32,
            session_id: peer.session_id,
            user_id: ME,
            channel_id,
            ..v2::Track::default()
        });
        let published = event::Body::TrackPublished(v2::TrackPublished { track });
        peer.event(published).await;
        let result = Payload::PublishTrack(v2::PublishTrackResult { track });
        peer.ok(request, Some(result)).await;
    }
}

fn note(request: &ClientFrame, seen: &Seen) {
    match &request.body {
        Some(Body::JoinVoice(join)) => {
            seen.joins.lock().expect("the joins").push(join.channel_id);
        }
        Some(Body::LeaveVoice(_)) => {
            seen.leaves.fetch_add(1, Ordering::AcqRel);
        }
        _ => {}
    }
}

async fn treat(peer: &mut Peer, request: ClientFrame, seen: &Seen, told: Told) {
    if told == Told::Forget {
        return;
    }
    let leaves = matches!(request.body, Some(Body::LeaveVoice(_)));
    let joins = matches!(request.body, Some(Body::JoinVoice(_)));
    let code = match told {
        Told::ToWait if leaves || joins => StatusCode::RateLimited,
        Told::LeavesWait if leaves => StatusCode::RateLimited,
        Told::LeavesWait if joins => StatusCode::PermissionDenied,
        Told::RefuseLeaves if leaves => StatusCode::PermissionDenied,
        Told::Refuse => StatusCode::PermissionDenied,
        _ => {
            carry_out(peer, &request, seen).await;
            if told != Told::Unsaid {
                peer.ok(request.request_id, None).await;
            }
            return;
        }
    };
    let waits = code == StatusCode::RateLimited;
    let status = Status {
        code: code as i32,
        retry_after_ms: u32::from(waits) * 40,
        ..Status::default()
    };
    peer.status(request.request_id, status).await;
}

async fn carry_out(peer: &mut Peer, request: &ClientFrame, seen: &Seen) {
    let flags = || seen.flags.lock().expect("the flags");
    let seat = match &request.body {
        Some(Body::JoinVoice(join)) => {
            let with = (join.self_muted, join.self_deafened);
            *flags() = with;
            *seen.joined_with.lock().expect("the flags") = with;
            Some(join.channel_id)
        }
        Some(Body::LeaveVoice(_)) => Some(0),
        Some(Body::SetVoiceState(change)) => {
            let mut flags = flags();
            flags.0 = change.self_muted.unwrap_or(flags.0);
            flags.1 = change.self_deafened.unwrap_or(flags.1);
            None
        }
        _ => None,
    };
    if let Some(channel_id) = seat {
        let before = seen.seat.swap(channel_id, Ordering::AcqRel);
        if before != channel_id && seen.has_track.swap(false, Ordering::AcqRel) {
            let ended = v2::TrackUnpublished { track_id: TRACK };
            peer.event(event::Body::TrackUnpublished(ended)).await;
        }
        let state = VoiceState {
            session_id: peer.session_id,
            user_id: ME,
            channel_id,
            ..VoiceState::default()
        };
        let moved = v2::VoiceStateUpdated { state: Some(state) };
        peer.event(event::Body::VoiceStateUpdated(moved)).await;
    }
}
