//! What belongs to one connection of a session: the requests on their way,
//! the ones that wait in their lanes ([`super::lanes`]), and who waits for
//! each answer. What the session does with them is in [`super::requests`].

use core::pin::pin;
use core::task::{Context, Poll, Waker};
use core::time::Duration;
use std::collections::{BTreeMap, VecDeque};

use parties_proto::bulk::BulkCollector;
use parties_proto::frame::FrameCodec;
use parties_proto::limits::RateClass;
use parties_proto::request::{RequestKind, rate_class};
use parties_proto::stream::StreamType;
use parties_proto::v2::{self, ClientFrame, Response, StatusCode, client_frame::Body};
use parties_transport::{
    Connection, FrameReadError, FrameReader, FrameWriteError, FrameWriter, OpenStreamError,
    StreamError,
};
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::Reply;
use super::chat::ChatEffect;
use super::lanes::{Entry, Lanes};
use super::pictures::{OwnPicture, PictureReply};
use crate::chat::MessageKey;
use crate::engine::EngineState;
use crate::error::RequestError;
use crate::limits::{MAX_BULK_STREAMS, MAX_UNANSWERED_PER_CLASS};
use crate::state::VoiceIntent;
use crate::transfer::TransferId;
use crate::video::ShareKind;
use crate::voice::microphone::Press;

/// The longest a timer of the session runs. A configured duration beyond
/// it (a timeout of `Duration::MAX`) is cut to it, so that no addition to
/// an instant can overflow.
const LONGEST_TIMER: Duration = Duration::from_secs(365 * 24 * 60 * 60);

/// The instant `duration` after `instant`.
pub(super) fn after(instant: Instant, duration: Duration) -> Instant {
    instant + duration.min(LONGEST_TIMER)
}

/// What an OK response changes in the user's voice intent.
pub(super) enum Effect {
    None,
    Joined {
        channel_id: u64,
        muted: bool,
        deafened: bool,
        codecs: Vec<i32>,
        /// The flags of the user when the request was made. They may have
        /// changed while it was under way.
        users: Flags,
    },
    Left,
    /// The room was told again which video codecs this client decodes: a
    /// `JoinVoice` of the room the session is in, which keeps its seat,
    /// tracks and subscriptions.
    Announced {
        codecs: Vec<i32>,
    },
    Flags {
        muted: Option<bool>,
        deafened: Option<bool>,
    },
    /// A message of an open chat changed.
    Chat(ChatEffect),
}

impl Effect {
    pub(super) fn of(job: &Job) -> Self {
        let Some(body) = job.body() else {
            return Self::None;
        };
        match body {
            Body::JoinVoice(join) if matches!(job.answer, Answer::Announce) => Self::Announced {
                codecs: join.decode_codecs.clone(),
            },
            Body::JoinVoice(join) => Self::Joined {
                channel_id: join.channel_id,
                muted: join.self_muted,
                deafened: join.self_deafened,
                codecs: join.decode_codecs.clone(),
                users: job.flags,
            },
            Body::LeaveVoice(_) => Self::Left,
            // The flags the session tells are the user's already.
            Body::SetVoiceState(flags) if matches!(job.answer, Answer::Caller(_)) => Self::Flags {
                muted: flags.self_muted,
                deafened: flags.self_deafened,
            },
            body => ChatEffect::of(body).map_or(Self::None, Self::Chat),
        }
    }
}

/// What a change of the mute and deafen flags replaced, to put it back
/// when the server refuses: for each flag that was set, the value before
/// and the value asked for.
#[derive(Clone, Copy, Default)]
pub(super) struct FlagsUndo {
    pub(super) muted: Option<(bool, bool)>,
    pub(super) deafened: Option<(bool, bool)>,
}

/// Who waits for a response.
pub(super) enum Answer {
    /// A caller of `request` or of `fetch`.
    Caller(Reply<Response>),
    /// A caller of `set_muted` or `set_deafened`.
    Flags { reply: Reply<()>, undo: FlagsUndo },
    /// The session itself: the rejoin of a voice channel after a
    /// reconnect.
    Rejoin(u64),
    /// The session itself: the track of the microphone, asked for once
    /// the session is in a voice room.
    Publish { attempt: u64 },
    /// The session itself: the room told again which video codecs this
    /// client decodes, after a codec only hardware decodes was found or
    /// withdrawn (`video::capability`).
    Announce,
    /// The session itself: leaving the voice channel because the user is
    /// elsewhere, or because the server did not answer them in time.
    Yield,
    /// The session itself: a message of the user.
    ChatSend { channel_id: u64, key: MessageKey },
    /// The session itself: a read marker that went through the queue.
    ChatAck { channel_id: u64 },
    /// The session itself: the announcement of an upload.
    UploadBegin { id: TransferId, attempt: u64 },
    /// A caller who changed the user's picture.
    Profile {
        picture: Option<OwnPicture>,
        reply: PictureReply,
    },
    /// A caller who named a picture for the server.
    ServerPicture {
        picture: Option<OwnPicture>,
        reply: PictureReply,
    },
    /// The session itself: the track of a share.
    VideoPublish { kind: ShareKind, generation: u64 },
    /// The session itself: the codec and the size of a share's frames.
    VideoAnnounce {
        kind: ShareKind,
        generation: u64,
        format: u64,
    },
    /// The session itself: the track of a share's sound.
    VideoSound { kind: ShareKind, attempt: u64 },
    /// The session itself: the track of the music it shares.
    Music { attempt: u64 },
    /// The session itself: the subscription to a stream.
    VideoSubscribe { track_id: u32 },
    /// The session itself: a track or a subscription that is given back.
    /// `again` is the request, to send it once more when the server says
    /// to wait.
    VideoGiveBack { again: Box<Body>, attempt: u8 },
    /// The session itself: a page of the history of an open chat.
    History { channel_id: u64 },
    /// The session itself: profile pictures.
    Pictures { request: v2::FetchPicture },
    /// The session itself: the preview picture of a stream.
    StreamPreview { track_id: u32 },
    /// Nobody: a typing notice, a read marker that did not go through the
    /// queue.
    Quiet,
}

impl Answer {
    /// Whether somebody outside the session waits for it, for a bounded
    /// time. The session itself waits for as long as it wants the thing.
    pub(super) const fn has_caller(&self) -> bool {
        matches!(
            self,
            Self::Caller(_)
                | Self::Flags { .. }
                | Self::Profile { .. }
                | Self::ServerPicture { .. }
        )
    }
}

/// The user's mute and deafen flags at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Flags {
    pub(super) muted: bool,
    pub(super) deafened: bool,
}

impl From<&VoiceIntent> for Flags {
    fn from(voice: &VoiceIntent) -> Self {
        Self {
            muted: voice.muted,
            deafened: voice.deafened,
        }
    }
}

impl From<&EngineState> for Flags {
    fn from(engine: &EngineState) -> Self {
        Self {
            muted: engine.muted,
            deafened: engine.deafened,
        }
    }
}

/// A request of the session: what is sent, and who waits for the answer.
pub(super) struct Job {
    /// The request. Its id is set when it is sent.
    pub(super) frame: ClientFrame,
    pub(super) kind: RequestKind,
    pub(super) answer: Answer,
    /// The callers of the joins and leaves this one replaced before the
    /// server saw them: they hear what became of this one. They count
    /// against [`MAX_IN_FLIGHT_REQUESTS`](crate::limits::MAX_IN_FLIGHT_REQUESTS).
    pub(super) replaced: Vec<Replaced>,
    /// The flags of the user the request was made with.
    pub(super) flags: Flags,
    /// Of a join and a leave: the place among those of the session, and the
    /// press it is for ([`super::wish`]).
    pub(super) order: u64,
    pub(super) press: Press,
}

/// The caller of a join or a leave whose place another one took.
pub(super) struct Replaced {
    /// It was a leave.
    pub(super) leaves: bool,
    pub(super) reply: Reply<Response>,
}

impl Job {
    pub(super) fn new(body: Body, reason: String, answer: Answer, flags: Flags) -> Self {
        Self {
            kind: RequestKind::of(&body),
            frame: ClientFrame {
                request_id: 0,
                reason,
                body: Some(body),
            },
            answer,
            replaced: Vec::new(),
            flags,
            order: 0,
            press: Press::default(),
        }
    }

    pub(super) const fn body(&self) -> Option<&Body> {
        self.frame.body.as_ref()
    }

    pub(super) fn class(&self) -> RateClass {
        self.body()
            .map_or_else(|| self.kind.rate_class(), rate_class)
    }

    /// Whether it runs on a stream of its own.
    pub(super) fn is_bulk(&self) -> bool {
        self.kind.stream_type() == StreamType::Bulk
    }

    /// Whether it takes the user into a voice room or out of theirs.
    pub(super) fn is_room_change(&self) -> bool {
        matches!(self.kind, RequestKind::JoinVoice | RequestKind::LeaveVoice)
            && !matches!(self.answer, Answer::Announce)
    }

    /// Whether it is a word of the user about their own voice: there is
    /// always room for it, and a change of the room goes before what waits.
    pub(super) fn is_of_the_voice(&self) -> bool {
        self.is_room_change() || self.kind == RequestKind::SetVoiceState
    }
}

/// What a request acts on, where the order of two of them matters: the
/// second waits for the answer to the first, which may have to be sent
/// again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Subject {
    Room,
    Flags,
    Presence,
    Track(u32),
    Chat(u64),
    Message(u64),
}

impl Subject {
    const fn of(body: &Body) -> Option<Self> {
        Some(match body {
            Body::JoinVoice(_) | Body::LeaveVoice(_) => Self::Room,
            Body::SetVoiceState(_) => Self::Flags,
            Body::SetPresence(_) => Self::Presence,
            Body::UpdateTrack(update) => Self::Track(update.track_id),
            Body::Subscribe(subscribe) => Self::Track(subscribe.track_id),
            Body::Unsubscribe(unsubscribe) => Self::Track(unsubscribe.track_id),
            Body::SendMessage(message) => Self::Chat(message.channel_id),
            Body::EditMessage(edit) => Self::Message(edit.message_id),
            Body::DeleteMessage(delete) => Self::Message(delete.message_id),
            Body::AddReaction(reaction) => Self::Message(reaction.message_id),
            Body::RemoveReaction(reaction) => Self::Message(reaction.message_id),
            Body::PinMessage(pin) => Self::Message(pin.message_id),
            Body::UnpinMessage(unpin) => Self::Message(unpin.message_id),
            _ => return None,
        })
    }
}

/// A request that waits for its response.
pub(super) struct Pending {
    pub(super) entry: Entry<Job>,
    pub(super) effect: Effect,
}

/// A bulk request that ended.
pub(super) struct BulkDone {
    pub(super) entry: Entry<Job>,
    pub(super) result: Result<Response, RequestError>,
}

/// What belongs to one connection: the requests under way on it.
pub(super) struct Wire {
    /// The requests on the control stream that were sent: at most
    /// [`MAX_UNANSWERED_PER_CLASS`] of a class.
    pub(super) pending: BTreeMap<u32, Pending>,
    /// When each pending request gives up, oldest first. An entry whose
    /// request was answered is skipped.
    pub(super) deadlines: VecDeque<(Instant, u32)>,
    last_id: u32,
    /// At most [`MAX_BULK_STREAMS`] at once.
    pub(super) bulk: JoinSet<BulkDone>,
    /// The requests that wait to be sent. With the pending ones, at most
    /// [`MAX_IN_FLIGHT_REQUESTS`](crate::limits::MAX_IN_FLIGHT_REQUESTS),
    /// and of the bulk requests at most
    /// [`MAX_QUEUED_BULK_REQUESTS`](crate::limits::MAX_QUEUED_BULK_REQUESTS).
    pub(super) lanes: Lanes<Job>,
    /// When the lanes were last looked through: what could go then went.
    pub(super) looked_at: Instant,
}

impl Wire {
    pub(super) fn new() -> Self {
        Self {
            pending: BTreeMap::new(),
            deadlines: VecDeque::new(),
            last_id: 0,
            bulk: JoinSet::new(),
            lanes: Lanes::new(),
            looked_at: Instant::now(),
        }
    }

    /// A request id no request under way has. Ids are not reused until the
    /// counter wraps, so an answer that comes after its request gave up
    /// meets no other request.
    pub(super) fn allocate(&mut self) -> u32 {
        loop {
            self.last_id = self.last_id.wrapping_add(1);
            if !self.pending.contains_key(&self.last_id) {
                return self.last_id;
            }
        }
    }

    /// How many requests on the control stream are not answered, the ones
    /// that were replaced included.
    pub(super) fn unanswered(&self) -> usize {
        let sent = self.pending.values().map(|pending| &pending.entry.job);
        let waiting = self.lanes.iter().map(|entry| &entry.job);
        sent.chain(waiting.filter(|job| !job.is_bulk()))
            .map(|job| 1 + job.replaced.len())
            .sum()
    }

    /// How many bulk requests wait.
    pub(super) fn bulk_waiting(&self) -> usize {
        self.lanes
            .iter()
            .filter(|entry| entry.job.is_bulk())
            .count()
    }

    /// The next request of a class that may be sent: within the rate, with
    /// a stream or a place among the unanswered ones, and none before it
    /// that acts on the same thing.
    pub(super) fn next(&mut self, class: RateClass, now: Instant) -> Option<Entry<Job>> {
        let sent = || self.pending.values().map(|pending| &pending.entry.job);
        let place = sent().filter(|job| job.class() == class).count() < MAX_UNANSWERED_PER_CLASS;
        let stream = self.bulk.len() < MAX_BULK_STREAMS;
        let subject = |job: &Job| job.body().and_then(Subject::of);
        let mut taken: Vec<Subject> = sent().filter_map(subject).collect();
        self.lanes.next(class, now, |job| {
            let subject = subject(job);
            let free = subject.is_none_or(|subject| !taken.contains(&subject));
            taken.extend(subject);
            free && if job.is_bulk() { stream } else { place }
        })
    }

    /// When the oldest pending request gives up.
    fn oldest_deadline(&mut self) -> Option<Instant> {
        while let Some((deadline, id)) = self.deadlines.front() {
            if self.pending.contains_key(id) {
                return Some(*deadline);
            }
            self.deadlines.pop_front();
        }
        None
    }

    /// When the requests are to be looked at again: one gives up, or may be
    /// sent. `patience` says how long the caller of a request waits.
    pub(super) fn next_timer(&mut self, patience: impl Fn(&Job) -> Duration) -> Option<Instant> {
        let callers = self
            .lanes
            .iter()
            .filter(|entry| entry.job.answer.has_caller())
            .map(|entry| after(entry.asked, patience(&entry.job)))
            .min();
        let due = self.lanes.due(self.looked_at);
        [self.oldest_deadline(), callers, due]
            .into_iter()
            .flatten()
            .min()
    }
}

/// One connection as the session task holds it: the connection, the
/// writing end of its control stream, and the requests under way.
pub(super) struct Live {
    pub(super) connection: Connection,
    pub(super) control: FrameWriter<ClientFrame>,
    pub(super) wire: Wire,
    /// The control stream failed while a request was queued: the
    /// connection is of no further use, and the session loop ends it.
    pub(super) broken: Option<StreamError>,
}

/// Queues one frame without waiting for the network: the frame is encoded
/// whole and the transport takes what it can right now. The session loop
/// flushes the rest.
pub(super) fn push(
    control: &mut FrameWriter<ClientFrame>,
    frame: &ClientFrame,
) -> Result<(), FrameWriteError> {
    let mut context = Context::from_waker(Waker::noop());
    match pin!(control.send(frame)).poll(&mut context) {
        Poll::Ready(result) => result,
        // `send` is cancel-safe: the frame stays queued in the writer.
        Poll::Pending => Ok(()),
    }
}

/// Runs one bulk request on a stream of its own
/// (`docs/architecture/03-protocol-v2.md` section 7): one framed request,
/// the frames of the result, the end of the stream.
pub(super) async fn bulk_exchange(
    connection: &Connection,
    request: &ClientFrame,
) -> Result<Response, RequestError> {
    // The collector holds the server to the number of entries the request
    // allows.
    let mut collector = BulkCollector::new(request).map_err(|_| RequestError::BadRequest)?;
    let class = request
        .body
        .as_ref()
        .map(rate_class)
        .ok_or(RequestError::BadRequest)?;

    let (send, recv) =
        connection
            .open_stream(StreamType::Bulk)
            .await
            .map_err(|error| match error {
                OpenStreamError::Stream(error) => stream_failed(&error),
                OpenStreamError::NotAllowed(_) => RequestError::BadRequest,
            })?;
    let mut writer = FrameWriter::<ClientFrame>::new(send, FrameCodec::BULK);
    writer.send(request).await.map_err(|error| match error {
        FrameWriteError::Frame(_) => RequestError::TooLarge,
        FrameWriteError::Stream(error) => stream_failed(&error),
    })?;
    writer
        .stream_mut()
        .finish()
        .map_err(|error| stream_failed(&error))?;

    let mut reader = FrameReader::<Response>::new(recv, FrameCodec::BULK);
    loop {
        match reader.next().await {
            // A frame that does not belong to the result: dropping the
            // reader stops the stream with `CANCELLED`.
            Ok(Some(frame)) => collector
                .push(frame)
                .map_err(|_| RequestError::MalformedResponse)?,
            Ok(None) => break,
            Err(FrameReadError::Stream(error)) => return Err(stream_failed(&error)),
            // The transport has closed the connection for the violation.
            Err(FrameReadError::Frame(_) | FrameReadError::Truncated) => {
                return Err(RequestError::MalformedResponse);
            }
        }
    }
    let response = collector
        .finish()
        .map_err(|_| RequestError::MalformedResponse)?;
    match &response.status {
        Some(status) if status.code != StatusCode::Ok as i32 => {
            Err(RequestError::from_status(status, class))
        }
        _ => Ok(response),
    }
}

/// What a failed bulk stream means for its request.
fn stream_failed(error: &StreamError) -> RequestError {
    match error {
        StreamError::Reset(code) | StreamError::Stopped(code) => {
            RequestError::Aborted { code: Some(*code) }
        }
        StreamError::ResetUnknown(_) | StreamError::StoppedUnknown(_) => {
            RequestError::Aborted { code: None }
        }
        StreamError::TooLarge { .. } => RequestError::MalformedResponse,
        StreamError::Closed | StreamError::Connection(_) => RequestError::Disconnected,
    }
}
