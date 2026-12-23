//! The task that owns the world (`docs/architecture/06-server-design.md`
//! section 2).
//!
//! It takes [`Command`]s from one bounded queue, calls the world, and
//! carries out each [`Outcome`]: every event is encoded once and its bytes
//! are shared by the outboxes of its recipients; closes close outboxes; a
//! new routing table and a new `HelloAck` are published for the other
//! tasks. Between commands it sleeps until the world's next
//! deadline.
//!
//! A session exists here from its admission (its outbox is made then, so
//! that events after the snapshot wait for the connection) until the world
//! closes it, its client leaves ([`Command::Leave`]), or its connection
//! reports the end through [`SessionGuard`].

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use parties_perm::Timestamp;
use parties_proto::bytes::{Bytes, BytesMut};
use parties_proto::codes::CloseCode;
use parties_proto::frame::FrameCodec;
use parties_proto::ids::{AttachmentId, SessionId, TrackId};
use parties_proto::request::RequestKind;
use parties_proto::snapshot::ReadyFrames;
use parties_proto::v2::{self, response::Payload, server_frame::Kind};
use parties_transport::Refusal;
use parties_transport::handshake::server::{AdmissionRequest, ServerInfo};
use tokio::sync::{OwnedSemaphorePermit, mpsc, oneshot};

use crate::World;
use crate::local::{self, LocalLogin};
use crate::model::{PictureHash, PictureType};
use crate::outcome::{Admitted, BulkHandled, Outcome};
use crate::world::{DownloadTicket, HostError, UploadTicket};

use super::admission::{CredentialKind, Lockout};
use super::limits::{MAX_WORLD_SLEEP, OUTBOX_FRAME_OVERHEAD};
use super::media::{MediaTable, Peer};
use super::outbox::{Outbox, Push};
use super::police::RefusalReport;
use super::search::{Search, SearchDesk, Searched};
use super::video::Action;
use super::{Shared, wall_clock};

/// A host action run on the world's thread.
pub(crate) type HostAction = Box<dyn FnOnce(&mut World, Timestamp) -> Outcome + Send>;

/// What a connection asks of the world.
pub(crate) enum Command {
    /// A verified login.
    Admit {
        request: Box<AdmissionRequest>,
        reply: oneshot::Sender<AdmitReply>,
    },
    /// The handshake of an admitted session finished: its media peer.
    Attach { session: SessionId, peer: Arc<Peer> },
    /// The client finished its side of the control stream: the session
    /// leaves (`docs/architecture/03-protocol-v2.md` section 10). The
    /// requests it sent before are ahead of this in the queue. Its
    /// datagrams and other streams are no longer served.
    Leave { session: SessionId },
    /// A request from the control stream.
    Request {
        session: SessionId,
        frame: Box<v2::ClientFrame>,
        kind: Option<RequestKind>,
        /// Held until the request is answered: bounds the requests of a
        /// session in the queue.
        permit: OwnedSemaphorePermit,
    },
    /// A bulk request.
    Bulk {
        session: SessionId,
        frame: Box<v2::ClientFrame>,
        reply: oneshot::Sender<Vec<v2::Response>>,
    },
    /// An upload stream named a token.
    UploadTicket {
        session: SessionId,
        token: [u8; parties_proto::limits::UPLOAD_TOKEN_LEN],
        reply: oneshot::Sender<Result<UploadTicket, v2::Status>>,
    },
    /// An upload arrived whole and checked.
    UploadCompleted {
        attachment: AttachmentId,
        media_type: &'static str,
        reply: oneshot::Sender<Result<v2::Attachment, v2::Status>>,
    },
    /// An upload stream ended early; the upload may be resumed.
    UploadInterrupted { attachment: AttachmentId },
    /// An upload was cancelled or failed the checks.
    UploadCancelled { attachment: AttachmentId },
    /// A download stream named an attachment.
    DownloadTicket {
        session: SessionId,
        attachment: AttachmentId,
        reply: oneshot::Sender<Result<DownloadTicket, v2::Status>>,
    },
    /// Whether the session was asked for the picture with this hash.
    PictureWanted {
        session: SessionId,
        hash: PictureHash,
        reply: oneshot::Sender<bool>,
    },
    /// A picture arrived and passed the checks of the network part.
    PictureStored {
        session: SessionId,
        hash: PictureHash,
        format: PictureType,
        data: Bytes,
        reply: oneshot::Sender<Result<(), HostError>>,
    },
    /// A picture upload stream announced the preview of a track: whether
    /// the server takes one of that track now.
    PreviewTicket {
        session: SessionId,
        track: TrackId,
        reply: oneshot::Sender<Result<(), v2::Status>>,
    },
    /// The preview of a track arrived whole. The answer is its version.
    PreviewStored {
        session: SessionId,
        track: TrackId,
        data: Bytes,
        reply: oneshot::Sender<Result<u32, v2::Status>>,
    },
    /// Frames of a video track were refused for a role limit: its
    /// publisher is told with a `FramesRefused` event.
    FramesRefused { report: RefusalReport },
    /// A host action.
    Host { act: HostAction },
    /// Close every session and stop.
    Shutdown { reply: oneshot::Sender<()> },
}

/// Reports the end of a session to the world when dropped: whether the
/// handshake failed after admission, the connection closed, or the answer
/// of the admission never reached the connection.
#[derive(Debug)]
pub(crate) struct SessionGuard {
    session: SessionId,
    ended: mpsc::UnboundedSender<SessionId>,
}

impl SessionGuard {
    pub const fn session(&self) -> SessionId {
        self.session
    }
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        // The channel is unbounded, but carries at most one message per
        // session, and sessions are bounded by `max_sessions`. It is closed
        // only when the world has stopped, and then nothing is left to tell.
        let _ = self.ended.send(self.session);
    }
}

/// The answer to an admission.
pub(crate) enum AdmitReply {
    Admitted {
        ok: v2::AuthOk,
        ready: ReadyFrames,
        outbox: Arc<Outbox>,
        guard: SessionGuard,
    },
    Refused(Refusal),
    /// The join policy would admit this newcomer, but it has made all the
    /// members it makes for one address and day.
    TooManyNewcomers,
}

struct WorldTask {
    world: World,
    shared: Arc<Shared>,
    outboxes: HashMap<SessionId, Arc<Outbox>>,
    peers: HashMap<SessionId, Arc<Peer>>,
    routing: Arc<crate::routing::RoutingTable>,
    searches: SearchDesk,
    codec: FrameCodec,
    /// Bytes in and out at the start of the current bandwidth window.
    bandwidth_mark: (std::time::Instant, u64, u64),
    bandwidth: (u64, u64),
}

/// Runs the world until [`Command::Shutdown`] or until every sender is
/// gone, and hands it back.
pub(crate) async fn run(
    world: World,
    mut commands: mpsc::Receiver<Command>,
    mut ended: mpsc::UnboundedReceiver<SessionId>,
    searches: SearchDesk,
    shared: Arc<Shared>,
) -> World {
    let mut task = WorldTask {
        routing: world.routing(),
        world,
        shared,
        outboxes: HashMap::new(),
        peers: HashMap::new(),
        searches,
        codec: FrameCodec::CONTROL,
        bandwidth_mark: (std::time::Instant::now(), 0, 0),
        bandwidth: (0, 0),
    };
    task.remove_spent_owner_code();
    loop {
        let sleep = task.sleep_duration();
        tokio::select! {
            biased;
            Some(session) = ended.recv() => task.ended(session),
            Some(searched) = task.searches.done() => task.searched(searched),
            command = commands.recv() => match command {
                None => break,
                Some(Command::Shutdown { reply }) => {
                    task.shutdown();
                    let _ = reply.send(());
                    break;
                }
                Some(command) => {
                    let started = std::time::Instant::now();
                    task.command(command);
                    task.shared.world_timing.record(started.elapsed());
                }
            },
            () = tokio::time::sleep(sleep) => {
                let outcome = task.world.tick(wall_clock());
                task.apply(outcome);
            }
        }
        task.publish_query_facts();
    }
    // The search thread ends before the world gives its database back.
    drop(task.searches);
    task.world
}

impl WorldTask {
    /// Publishes what the server query says when it changed. Cheap next to
    /// any command: a few fields and the server name.
    fn publish_query_facts(&self) {
        let facts = self.world.query_facts();
        if *self.shared.query_facts() != facts {
            self.shared.set_query_facts(Arc::new(facts));
        }
    }

    fn sleep_duration(&mut self) -> core::time::Duration {
        let Some(deadline) = self.world.next_deadline() else {
            return MAX_WORLD_SLEEP;
        };
        let now = wall_clock();
        core::time::Duration::from_millis(deadline.0.saturating_sub(now.0)).min(MAX_WORLD_SLEEP)
    }

    fn command(&mut self, command: Command) {
        let now = wall_clock();
        match command {
            Command::Admit { request, reply } => self.admit(*request, reply, now),
            Command::Attach { session, peer } => {
                if self.outboxes.contains_key(&session) {
                    self.peers.insert(session, peer);
                    self.publish_media();
                }
            }
            Command::Leave { session } => self.left(session),
            Command::Request {
                session,
                frame,
                kind,
                permit,
            } => {
                let handled = self.world.handle(session, *frame, now);
                let mut response = handled.response;
                let mut outcome = handled.outcome;
                // A request that ends its own session (`LeaveServer`) is
                // answered before the session closes: the close goes out
                // after the response.
                let own_close = outcome
                    .closes
                    .iter()
                    .position(|close| close.session == session)
                    .map(|index| outcome.closes.remove(index));
                self.apply(outcome);
                if kind == Some(RequestKind::FetchServerStats) {
                    self.complete_stats(&mut response);
                }
                self.shared.requests.record(kind, response.status.as_ref());
                drop(permit);
                self.send(
                    session,
                    &v2::ServerFrame {
                        kind: Some(Kind::Response(response)),
                    },
                );
                if let Some(close) = own_close {
                    self.apply(Outcome {
                        closes: vec![close],
                        ..Outcome::default()
                    });
                }
            }
            Command::Bulk {
                session,
                frame,
                reply,
            } => {
                let kind = frame.body.as_ref().map(RequestKind::of);
                if kind == Some(RequestKind::SearchMessages) {
                    self.search(session, *frame, reply, now);
                    return;
                }
                let handled = self.world.handle_bulk(session, *frame, now);
                self.answer_bulk(kind, handled, reply);
            }
            Command::UploadTicket {
                session,
                token,
                reply,
            } => {
                let (result, outcome) = self.world.upload_ticket(session, &token, now);
                self.apply(outcome);
                let _ = reply.send(result);
            }
            Command::UploadCompleted {
                attachment,
                media_type,
                reply,
            } => {
                let (result, outcome) = self.world.upload_completed(attachment, media_type, now);
                self.apply(outcome);
                if result.is_err() {
                    self.shared.files.remove(attachment);
                }
                let _ = reply.send(result);
            }
            Command::UploadInterrupted { attachment } => {
                let outcome = self.world.upload_interrupted(attachment, now);
                self.apply(outcome);
            }
            Command::UploadCancelled { attachment } => {
                let outcome = self.world.upload_cancelled(attachment, now);
                self.shared.files.remove(attachment);
                self.apply(outcome);
            }
            Command::DownloadTicket {
                session,
                attachment,
                reply,
            } => {
                let (result, outcome) = self.world.download_ticket(session, attachment, now);
                self.apply(outcome);
                let _ = reply.send(result);
            }
            Command::PictureWanted {
                session,
                hash,
                reply,
            } => {
                let _ = reply.send(self.world.picture_asked(session, &hash));
            }
            Command::PictureStored {
                session,
                hash,
                format,
                data,
                reply,
            } => {
                let (result, outcome) =
                    self.world.picture_stored(session, hash, format, &data, now);
                self.apply(outcome);
                let _ = reply.send(result);
            }
            Command::PreviewTicket {
                session,
                track,
                reply,
            } => {
                let min_interval = self.shared.limits.min_track_preview_interval;
                let _ = reply.send(self.world.preview_ticket(session, track, min_interval, now));
            }
            Command::PreviewStored {
                session,
                track,
                data,
                reply,
            } => {
                let min_interval = self.shared.limits.min_track_preview_interval;
                let (result, outcome) =
                    self.world
                        .preview_stored(session, track, data, min_interval, now);
                self.apply(outcome);
                let _ = reply.send(result);
            }
            Command::FramesRefused { report } => {
                let outcome = self.world.frames_refused(
                    report.publisher,
                    report.track,
                    report.reason.wire(),
                    report.count,
                    report.last_frame_seq,
                    now,
                );
                self.apply(outcome);
            }
            Command::Host { act } => {
                let outcome = act(&mut self.world, now);
                self.apply(outcome);
                self.remove_spent_owner_code();
            }
            Command::Shutdown { reply } => {
                self.shutdown();
                let _ = reply.send(());
            }
        }
    }

    /// The answer to a bulk request.
    fn answer_bulk(
        &mut self,
        kind: Option<RequestKind>,
        handled: BulkHandled,
        reply: oneshot::Sender<Vec<v2::Response>>,
    ) {
        self.apply(handled.outcome);
        let status = handled
            .frames
            .iter()
            .find_map(|frame| frame.status.as_ref());
        self.shared.requests.record(kind, status);
        let _ = reply.send(handled.frames);
    }

    /// `SearchMessages`: begun here and answered in
    /// [`WorldTask::searched`]; the search itself runs on the search
    /// thread. Its limit holds for the member: the one per connection was
    /// tested before.
    fn search(
        &mut self,
        session: SessionId,
        frame: v2::ClientFrame,
        reply: oneshot::Sender<Vec<v2::Response>>,
        now: Timestamp,
    ) {
        let kind = Some(RequestKind::SearchMessages);
        let request_id = frame.request_id;
        let Some(user) = self.world.session_user(session) else {
            // The session ended with this request in the queue.
            return;
        };
        if let Err(retry_after_ms) = self.searches.begin(user, self.shared.now_us()) {
            self.refuse_search(request_id, retry_after_ms, reply);
            return;
        }
        if !self.searches.has_thread() {
            let handled = self.world.handle_bulk(session, frame, now);
            self.searches.end(user);
            self.answer_bulk(kind, handled, reply);
            return;
        }
        let begun = self.world.begin_search(session, frame, now);
        match begun.ticket {
            Ok(ticket) => {
                self.apply(begun.outcome);
                let search = Search {
                    user,
                    ticket,
                    reply,
                };
                if let Err((search, retry_after_ms)) = self.searches.submit(search) {
                    self.searches.end(user);
                    self.refuse_search(request_id, retry_after_ms, search.reply);
                }
            }
            Err(frames) => {
                self.searches.end(user);
                let handled = BulkHandled {
                    frames,
                    outcome: begun.outcome,
                };
                self.answer_bulk(kind, handled, reply);
            }
        }
    }

    fn refuse_search(
        &self,
        request_id: u32,
        retry_after_ms: u32,
        reply: oneshot::Sender<Vec<v2::Response>>,
    ) {
        super::Counters::add(&self.shared.counters.rate_limited);
        let status = v2::Status {
            code: v2::StatusCode::RateLimited.into(),
            message: "rate limited".to_owned(),
            retry_after_ms,
            ..v2::Status::default()
        };
        self.shared
            .requests
            .record(Some(RequestKind::SearchMessages), Some(&status));
        let _ = reply.send(vec![parties_proto::bulk::failure(request_id, status)]);
    }

    /// A search ended: the world answers it with the permissions of now.
    fn searched(&mut self, searched: Searched) {
        let Search {
            user,
            ticket,
            reply,
        } = searched.search;
        self.searches.end(user);
        let handled = self
            .world
            .finish_search(ticket, searched.found, wall_clock());
        self.answer_bulk(Some(RequestKind::SearchMessages), handled, reply);
    }

    fn admit(
        &mut self,
        mut request: AdmissionRequest,
        reply: oneshot::Sender<AdmitReply>,
        now: Timestamp,
    ) {
        let mono = self.shared.now_us();
        let address = request.remote_address.ip();
        // A login that presents a local token asks for a local session: it
        // gets one, or it is refused. It is never admitted as the member
        // its key belongs to, without what it asked for.
        if let Some(presented) = local::presented(&request.authenticate) {
            let access = self.shared.local();
            let decision = local::local_login(
                access.as_deref(),
                &mut self.shared.table(),
                presented,
                address,
                mono,
            );
            match decision {
                LocalLogin::Accepted => match self.world.admit_local(&request, now) {
                    Ok(admitted) => {
                        super::Counters::add(&self.shared.counters.local_admitted);
                        self.admitted(admitted, true, reply);
                    }
                    Err(refused) => {
                        self.apply(refused.outcome);
                        let _ = reply.send(AdmitReply::Refused(refused.refusal));
                    }
                },
                LocalLogin::Refused { lockouts } => {
                    super::Counters::add(&self.shared.counters.local_refused);
                    // The address and nothing else: not what was presented,
                    // and not what was wrong with it.
                    tracing::warn!(%address, "a login that presented a local token was refused");
                    self.record_lockouts(lockouts, mono, now);
                    // What a wrong join code is told, whatever was wrong.
                    let _ = reply.send(AdmitReply::Refused(Refusal::JoinRequired));
                }
            }
            return;
        }
        let kind = match &request.authenticate.join_credential {
            Some(v2::authenticate::JoinCredential::PasswordProof(_)) => CredentialKind::Password,
            _ => CredentialKind::HighEntropy,
        };
        let had_credential = request.authenticate.join_credential.is_some();
        let locked = had_credential && self.shared.table().join_locked(address, kind, mono);
        if locked {
            // Locked out: the credential is not looked at. A member still
            // gets in; a newcomer is told JOIN_REQUIRED whatever it holds.
            request.authenticate.join_credential = None;
        }
        let enrols = self.world.enrols_by_policy(&request, now);
        if enrols && !self.shared.table().may_enrol(address, mono) {
            super::Counters::add(&self.shared.counters.newcomers_refused);
            let _ = reply.send(AdmitReply::TooManyNewcomers);
            return;
        }
        match self.world.admit(&request, now) {
            Ok(admitted) => {
                if enrols && self.shared.table().enrolled(address, mono) {
                    tracing::warn!(
                        %address,
                        "the join policy makes no further member for this address today; a join code still admits"
                    );
                }
                self.admitted(admitted, false, reply);
            }
            Err(refused) => {
                let new_identity = self.world.user_of_key(&request.user_key).is_none();
                if refused.refusal == Refusal::JoinRequired
                    && had_credential
                    && !locked
                    && new_identity
                {
                    let lockouts = self.shared.table().join_failed(address, kind, mono);
                    self.record_lockouts(lockouts, mono, now);
                }
                self.apply(refused.outcome);
                let _ = reply.send(AdmitReply::Refused(refused.refusal));
            }
        }
    }

    /// The world admitted a session: its outbox, its guard, and the answer
    /// for the connection.
    fn admitted(&mut self, admitted: Admitted, local: bool, reply: oneshot::Sender<AdmitReply>) {
        let outbox = Arc::new(Outbox::new(
            self.shared.limits.outbox_bytes,
            OUTBOX_FRAME_OVERHEAD,
        ));
        self.outboxes.insert(admitted.session, Arc::clone(&outbox));
        let guard = SessionGuard {
            session: admitted.session,
            ended: self.shared.ended.clone(),
        };
        tracing::info!(
            session = admitted.session.0,
            user = admitted.user.0,
            local,
            "session admitted"
        );
        self.apply(admitted.outcome);
        // When the connection gave up waiting, the answer is dropped with
        // its guard, which ends the session.
        let _ = reply.send(AdmitReply::Admitted {
            ok: admitted.ok,
            ready: admitted.ready,
            outbox,
            guard,
        });
        self.remove_spent_owner_code();
    }

    /// Lockouts of join credentials that have just begun: a warning in the
    /// log and an entry in the audit log for each.
    fn record_lockouts(&mut self, lockouts: Vec<Lockout>, mono: i64, now: Timestamp) {
        for lockout in lockouts {
            let left_ms = lockout.until_us.saturating_sub(mono) / 1000;
            let until = Timestamp(now.0.saturating_add(u64::try_from(left_ms).unwrap_or(0)));
            tracing::warn!(
                source = %lockout.source,
                failures = lockout.failures,
                "join credentials locked out"
            );
            let outcome =
                self.world
                    .record_join_lockout(&lockout.source, lockout.failures, until, now);
            self.apply(outcome);
        }
    }

    /// The owner's join code is spent once the server has an owner: its
    /// file goes (`docs/architecture/07-server-management.md` section 2).
    fn remove_spent_owner_code(&self) {
        if let Some(path) = &self.shared.owner_code_file
            && self.world.has_owner()
            && path.exists()
        {
            match std::fs::remove_file(path) {
                Ok(()) => {
                    tracing::info!(
                        "the server has an owner; the file of its first join code is removed"
                    );
                }
                Err(error) => {
                    tracing::warn!(%error, "the file of the spent first join code cannot be removed");
                }
            }
        }
    }

    fn complete_stats(&mut self, response: &mut v2::Response) {
        let Some(Payload::FetchServerStats(stats)) = response.payload.as_mut() else {
            return;
        };
        stats.unauthenticated_connections = self.shared.table().unauthenticated();
        let (ingress, egress) = self.bandwidth();
        stats.ingress_bps = ingress;
        stats.egress_bps = egress;
    }

    /// Bits per second in and out, over a window of about ten seconds: the
    /// rate since the window started, which starts again every ten seconds.
    fn bandwidth(&mut self) -> (u64, u64) {
        let traffic = &self.shared.traffic;
        let ingress = traffic.ingress.load(Ordering::Relaxed);
        let egress = traffic.egress.load(Ordering::Relaxed);
        let (start, start_in, start_out) = self.bandwidth_mark;
        let elapsed_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        if elapsed_ms >= 1000 {
            let rate = |bytes: u64| bytes.saturating_mul(8_000) / elapsed_ms;
            self.bandwidth = (
                rate(ingress.saturating_sub(start_in)),
                rate(egress.saturating_sub(start_out)),
            );
        }
        if elapsed_ms >= 10_000 {
            self.bandwidth_mark = (std::time::Instant::now(), ingress, egress);
        }
        self.bandwidth
    }

    fn encode(&self, frame: &v2::ServerFrame) -> Option<Bytes> {
        let mut bytes = BytesMut::new();
        match self.codec.encode(frame, &mut bytes) {
            Ok(()) => Some(bytes.freeze()),
            Err(error) => {
                // The world keeps every frame within the limit; one that is
                // not is a defect, and is left out rather than sent broken.
                tracing::error!(%error, "a frame for a session is too long");
                None
            }
        }
    }

    fn send(&mut self, session: SessionId, frame: &v2::ServerFrame) {
        if let Some(bytes) = self.encode(frame) {
            let mut overflowed = Vec::new();
            self.push(session, bytes, &mut overflowed);
            self.end_overflowed(overflowed);
        }
    }

    fn push(&self, session: SessionId, bytes: Bytes, overflowed: &mut Vec<SessionId>) {
        let Some(outbox) = self.outboxes.get(&session) else {
            return;
        };
        if outbox.push(bytes) == Push::Overflow {
            overflowed.push(session);
        }
    }

    /// Carries out what a call of the world caused.
    fn apply(&mut self, outcome: Outcome) {
        let mut overflowed = Vec::new();
        for delivery in outcome.events {
            let frame = v2::ServerFrame {
                kind: Some(Kind::Event(delivery.event)),
            };
            if let Some(bytes) = self.encode(&frame) {
                for recipient in delivery.recipients {
                    self.push(recipient, bytes.clone(), &mut overflowed);
                }
            }
        }
        let mut media_changed = false;
        for close in outcome.closes {
            if let Some(outbox) = self.outboxes.remove(&close.session) {
                tracing::info!(
                    session = close.session.0,
                    code = close.code.name(),
                    "session closed by the server"
                );
                outbox.close(close.code);
            }
            media_changed |= self.peers.remove(&close.session).is_some();
        }
        if let Some(routing) = outcome.routing {
            self.routing = routing;
            media_changed = true;
        }
        if let Some(hello) = outcome.hello {
            match ServerInfo::new(hello.server_name, hello.join) {
                Ok(info) => self.shared.set_info(Arc::new(info)),
                Err(error) => tracing::error!(%error, "the new server name does not fit HelloAck"),
            }
        }
        for attachment in outcome.removed_attachments {
            self.shared.cancel_upload(attachment);
            self.shared.files.remove(attachment);
        }
        if let Some(error) = outcome.storage_error {
            super::Counters::add(&self.shared.counters.storage_errors);
            tracing::error!(%error, "the database failed");
        }
        if media_changed {
            self.publish_media();
        }
        self.end_overflowed(overflowed);
    }

    /// Sessions whose outbox overflowed are closed already; the world
    /// learns that they ended.
    fn end_overflowed(&mut self, mut overflowed: Vec<SessionId>) {
        while let Some(session) = overflowed.pop() {
            if self.outboxes.remove(&session).is_none() {
                continue;
            }
            self.shared
                .counters
                .outbox_overflows
                .fetch_add(1, Ordering::Relaxed);
            tracing::info!(session = session.0, "session closed: its outbox overflowed");
            self.peers.remove(&session);
            let outcome = self.world.session_ended(session, wall_clock());
            self.apply(outcome);
            self.publish_media();
        }
    }

    /// A session left: it ends in the world now, as when its connection
    /// closes, and only then is its control stream finished, after what
    /// was queued for it (the responses to its last requests). That end
    /// answers the leave: a client that sees it knows the session is over
    /// here, and a login that follows is not refused for it. A session the
    /// world closed already has its own close under way.
    fn left(&mut self, session: SessionId) {
        let Some(outbox) = self.outboxes.remove(&session) else {
            return;
        };
        tracing::info!(session = session.0, "session left");
        self.peers.remove(&session);
        let outcome = self.world.session_ended(session, wall_clock());
        self.apply(outcome);
        self.publish_media();
        outbox.close(CloseCode::Normal);
    }

    fn ended(&mut self, session: SessionId) {
        if let Some(outbox) = self.outboxes.remove(&session) {
            // The connection is gone; nothing more is written.
            outbox.abort(CloseCode::Normal);
        }
        self.peers.remove(&session);
        let outcome = self.world.session_ended(session, wall_clock());
        self.apply(outcome);
        self.publish_media();
    }

    fn publish_media(&self) {
        let table = Arc::new(MediaTable {
            routing: Arc::clone(&self.routing),
            peers: self.peers.clone(),
        });
        let mut actions = Vec::new();
        {
            let mut hub = self.shared.video();
            hub.core
                .sync(&self.routing, self.shared.now_us(), &mut actions);
        }
        self.shared.set_media(Arc::clone(&table));
        for action in &actions {
            if let Action::AbortAll { viewer, track } = *action
                && let Some(peer) = table.peers.get(&viewer)
            {
                peer.video.abort(track, None);
            }
        }
        self.shared.request_keyframes(&table, &actions);
    }

    fn shutdown(&mut self) {
        for (_, outbox) in self.outboxes.drain() {
            outbox.close(CloseCode::ServerShutdown);
        }
        self.peers.clear();
        self.publish_media();
    }
}
