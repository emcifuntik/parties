//! From voice room to voice room: what a press of the user, or the session
//! itself, asks for, and where the user is on the way to.
//!
//! The mirror says where the user is, and goes on saying so while a join or
//! a leave is under way or waits for the server's rate. What the user asked
//! for last counts all the same: a press that leads to where the session is
//! takes back what waits, and asks the server for nothing; and from the
//! press on nothing of the user goes to a room they are leaving.
//!
//! What they want is held in one place ([`super::wish`]) and outlives the
//! request that says it: one that is given up, refused for the rate, replaced
//! or lost with its connection. Here the presses, the answers and the engine
//! change it, and [`SessionTask::follow_destination`] asks the server for
//! what is left of it.
//!
//! The user is on several servers and has one voice. Each press has a number
//! ([`Press`]), and the engine knows the last one: a session whose join was
//! overtaken by a press on another session takes it back, and leaves the room
//! when the server had let the user in.

use std::sync::Weak;

use parties_proto::request::RequestKind;
use parties_proto::v2::{self, Response, VideoCodec, client_frame::Body};
use tokio::time::Instant;

use super::task::SessionTask;
use super::wire::{Answer, Flags, Job, Live, Replaced, Wire};
use super::wish::Rest;
use super::{Command, Reply, SessionHandle};
use crate::engine::{SessionId, Shared};
use crate::error::RequestError;
use crate::state::{Change, ConnectionState};
use crate::voice::departure::LeaveCause;
use crate::voice::microphone::Press;

/// Where the user wants to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Destination {
    Room(u64),
    /// In no voice room.
    Out,
}

impl Destination {
    const fn room(self) -> Option<u64> {
        match self {
            Self::Room(channel_id) => Some(channel_id),
            Self::Out => None,
        }
    }

    const fn of(body: &Body) -> Option<Self> {
        match body {
            Body::JoinVoice(join) => Some(Self::Room(join.channel_id)),
            Body::LeaveVoice(_) => Some(Self::Out),
            _ => None,
        }
    }
}

/// A press about the voice room, on its way to the session. One the session
/// never takes, because it ended first or the caller stopped waiting for room
/// in its queue, leads nowhere.
pub(crate) struct Pressed {
    shared: Weak<Shared>,
    session: SessionId,
    press: Press,
}

impl Pressed {
    fn new(shared: &Weak<Shared>, id: SessionId, to: Destination) -> Result<Self, RequestError> {
        let engine = shared.upgrade().ok_or(RequestError::NoSuchSession)?;
        Ok(Self {
            shared: Weak::clone(shared),
            session: id,
            press: engine.voice_pressed(id, to != Destination::Out),
        })
    }

    /// The session took the press: what becomes of it is its to say.
    fn taken(mut self) -> Press {
        if let Some(engine) = core::mem::take(&mut self.shared).upgrade() {
            engine.voice_arrived(self.session, self.press);
        }
        self.press
    }
}

impl Drop for Pressed {
    fn drop(&mut self) {
        if let Some(engine) = self.shared.upgrade() {
            engine.voice_arrived(self.session, self.press);
            engine.voice_settled(self.session, self.press);
        }
    }
}

impl SessionHandle {
    /// Joins a voice channel, leaving the current one, with the user's
    /// mute and deafen flags as they are
    /// ([`SessionState::voice`](crate::SessionState::voice)).
    /// `decode_codecs` are the video codecs this client can decode; the
    /// session remembers them for the rejoin after a reconnect.
    ///
    /// Once the server has confirmed the join the session has the
    /// microphone
    /// ([`EngineState::microphone`](crate::EngineState::microphone)): it
    /// asks the server for the microphone's track by itself, sends the
    /// microphone and plays the room. A session on another server that was
    /// in a voice room leaves it.
    ///
    /// The last press counts, on whichever session it was made: a join that
    /// another press takes back before the server let the user in is no
    /// failure. While the session is reconnecting, or when its connection
    /// ends before the answer, the room is the one it joins once it is
    /// connected again.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::request`]. [`RequestError::NotConnected`] while
    /// the user is in a room of another server: they stay there.
    pub async fn join_voice(
        &self,
        channel_id: u64,
        decode_codecs: &[VideoCodec],
    ) -> Result<(), RequestError> {
        let codecs = decode_codecs.iter().map(|codec| *codec as i32).collect();
        let to = Destination::Room(channel_id);
        match self.change_room(to, codecs).await {
            // The session joins the room on its next connection, and says
            // how that went ([`Change::Rejoin`]).
            Err(RequestError::Disconnected)
                if self.state().voice.channel_id == Some(channel_id) =>
            {
                Ok(())
            }
            joined => joined,
        }
    }

    /// Leaves the voice channel. The user is in no voice room then, of
    /// whichever server, and on the way into none.
    ///
    /// # Errors
    ///
    /// As [`SessionHandle::request`]. A connection that is gone is none: the
    /// session does not come back to the room.
    pub async fn leave_voice(&self) -> Result<(), RequestError> {
        match self.change_room(Destination::Out, Vec::new()).await {
            Err(RequestError::Disconnected) => Ok(()),
            left => left,
        }
    }

    async fn change_room(&self, to: Destination, codecs: Vec<i32>) -> Result<(), RequestError> {
        // The press counts from here on, before the session hears of it.
        let pressed = Pressed::new(&self.shared, self.id, to)?;
        self.ask(|reply| Command::ChangeRoom {
            to,
            pressed,
            decode_codecs: codecs,
            reply,
        })
        .await
        .map(|_| ())
    }
}

impl Wire {
    /// The join or the leave that was sent and is not answered.
    fn room_change_sent(&self) -> Option<&Job> {
        self.pending
            .values()
            .map(|pending| &pending.entry.job)
            .find(|job| job.is_room_change())
    }

    /// Whether a join or a leave is not answered yet, or waits to be sent.
    pub(super) fn changes_room(&self) -> bool {
        let mut waiting = self.lanes.iter();
        self.room_change_sent().is_some() || waiting.any(|entry| entry.job.is_room_change())
    }

    /// The press of the join into `room` that was sent and is not answered.
    pub(super) fn join_sent(&self, room: u64) -> Option<Press> {
        self.room_change_sent()
            .filter(
                |job| matches!(job.body(), Some(Body::JoinVoice(join)) if join.channel_id == room),
            )
            .map(|job| job.press)
    }
}

/// Whether a request is a join the user asked for: one that a later press on
/// another session takes back.
fn is_pressed_join(job: &Job) -> bool {
    matches!(
        (job.body(), &job.answer),
        (Some(Body::JoinVoice(_)), Answer::Caller(_))
    )
}

impl SessionTask {
    /// The user goes to a room, or out of theirs, with their mute and
    /// deafen flags as they are now.
    pub(super) fn change_room(
        &mut self,
        live: &mut Live,
        to: Destination,
        pressed: Pressed,
        decode_codecs: Vec<i32>,
        reply: Reply<Response>,
    ) {
        self.press = pressed.taken();
        if to != Destination::Out && self.is_overtaken() {
            let _ = reply.send(Ok(Response::default()));
            return;
        }
        self.follow_flags(live);
        // The server is told of codecs it does not know of yet.
        let at_rest = match to {
            Destination::Room(_) => decode_codecs == self.decode_codecs,
            Destination::Out => true,
        };
        let flags = Flags::from(&self.state.voice);
        let body = match to {
            Destination::Room(channel_id) => Body::JoinVoice(v2::JoinVoice {
                channel_id,
                decode_codecs,
                self_muted: flags.muted,
                self_deafened: flags.deafened,
            }),
            Destination::Out => Body::LeaveVoice(v2::LeaveVoice {}),
        };
        let mut job = Job::new(body, String::new(), Answer::Caller(reply), flags);
        let is_there = at_rest && self.own_channel() == to.room() && !self.wish.is_unsure();
        if !is_there || live.wire.room_change_sent().is_some() {
            self.enqueue(live, job);
            return;
        }
        if let Some(before) = live.wire.lanes.take(|entry| entry.job.is_room_change()) {
            replace(before.job, &mut job);
        }
        self.wish.withdraw();
        self.wish.stay(self.press);
        if to != Destination::Out || self.state.voice.channel_id.is_some() {
            self.set_voice_channel(to.room());
        }
        // The state says so before the caller hears.
        self.publish();
        self.finish(job, Ok(Response::default()));
    }

    /// The same without a connection: the user is in the room asked for last
    /// once the session is connected again, or in none.
    pub(super) fn change_room_offline(
        &mut self,
        to: Destination,
        pressed: Pressed,
        decode_codecs: Vec<i32>,
        reply: Reply<Response>,
    ) {
        self.press = pressed.taken();
        let comes_back = matches!(self.state.connection, ConnectionState::Reconnecting { .. });
        let answer = match to {
            Destination::Out => {
                self.leave_offline();
                Ok(Response::default())
            }
            Destination::Room(_) if self.is_overtaken() => Ok(Response::default()),
            Destination::Room(channel_id) if comes_back && !self.is_elsewhere() => {
                self.comes_back_to(channel_id, decode_codecs);
                Ok(Response::default())
            }
            Destination::Room(_) => Err(RequestError::NotConnected),
        };
        self.shared.voice_settled(self.id, self.press);
        self.publish();
        let _ = reply.send(answer);
    }

    /// The session is not connected, and joins this room when it is.
    fn comes_back_to(&mut self, channel_id: u64, decode_codecs: Vec<i32>) {
        self.decode_codecs = decode_codecs;
        self.wish.stay(self.press);
        self.set_voice_channel(Some(channel_id));
    }

    /// Out of the voice room of a server that is not there: there is nobody
    /// to tell, and the session does not come back to the room.
    fn leave_offline(&mut self) {
        self.set_voice_channel(None);
        self.state.drop_own_voice_state(&mut self.batch);
    }

    /// The connection ends. The wish says whether the session comes back to a
    /// room, if it comes back at all (`comes_back`), and to which.
    pub(super) fn keep_destination(&mut self, comes_back: bool) {
        let kept = comes_back && !self.is_overtaken() && !self.is_elsewhere();
        let to = self.wish.to().filter(|_| kept).cloned();
        let leaves = self.wish.leaves();
        self.wish.disconnected();
        if let Some(asked) = to {
            self.comes_back_to(asked.room, asked.codecs);
        } else if leaves {
            self.leave_offline();
        }
        self.shared.voice_settled(self.id, self.press);
        // The state says so before the callers hear.
        self.publish();
        self.wish.take_leavers();
    }

    /// Whether the user is on the way into a voice room or out of theirs.
    pub(super) fn is_moving(&self, live: &Live) -> bool {
        live.wire.changes_room() || self.wish.moves()
    }

    /// Whether the user pressed something on another session since the last
    /// press on this one.
    fn is_overtaken(&self) -> bool {
        self.shared.voice_overtaken(self.id, self.press)
    }

    /// Whether the user is in a voice room of another server.
    fn is_elsewhere(&self) -> bool {
        let owner = self.engine.borrow().microphone;
        owner.is_some_and(|owner| owner != self.id)
    }

    /// Whether the room of the session is over: the user is in one of another
    /// server since, or pressed "Leave" on any session.
    fn is_over(&self) -> bool {
        let over = self.engine.borrow().over;
        self.state.voice.channel_id.is_some() && over.holds_for(self.id, self.wish.seat())
    }

    /// Without a connection there is nobody to tell that the room is over.
    pub(super) fn follow_destination_offline(&mut self) {
        if self.is_over() {
            self.leave_offline();
        }
    }

    /// Why a leave of the session's own is made: the user pressed "Leave", or
    /// went to a room of another party.
    pub(super) fn cause_of_leave(&self, answer: &Answer) -> LeaveCause {
        let engine = self.engine.borrow();
        let there = engine.on_the_way.or(engine.microphone);
        let to_another = there.is_some_and(|session| session != self.id);
        if to_another && matches!(answer, Answer::Yield) {
            LeaveCause::OtherParty
        } else {
            LeaveCause::User
        }
    }

    /// Brings the session in line with the last press, whichever session it
    /// was made on. From the press on nothing of the user goes to a room they
    /// are leaving.
    pub(super) fn follow_destination(&mut self, live: &mut Live) {
        self.wish.seen();
        self.follow_flags(live);
        let over = self.engine.borrow().over;
        let is_over = self.is_over();
        if is_over && !over.is_awaited_by(self.id) {
            self.wish.leave_after(over.press());
        }
        if self.wish.to().is_some() && self.is_overtaken() {
            self.withdraw_join(live);
        }
        self.pursue(live);
        if !self.wish.leaves() {
            for leaver in self.wish.take_leavers() {
                let _ = leaver.send(Ok(Response::default()));
            }
        }
        let on_the_way = self.engine.borrow().on_the_way;
        if on_the_way == Some(self.id) && self.wish.to().is_none() {
            self.shared.voice_settled(self.id, self.press);
        }
        let elsewhere = on_the_way.is_some_and(|session| session != self.id) || self.is_elsewhere();
        let own = self.own_channel();
        let to_another = self.wish.to().is_some_and(|to| Some(to.room) != own);
        let leaving = elsewhere || is_over || self.wish.leaves() || to_another;
        self.media_stale |= self.media.set_leaving(leaving);
        self.video.set_leaving(leaving);
    }

    /// Takes back the join of a user who pressed something on another session
    /// since, unless it was sent already. When the server lets them in, the
    /// engine says whether they stay ([`SessionTask::set_voice_channel`]).
    fn withdraw_join(&mut self, live: &mut Live) {
        let waiting = live.wire.lanes.take(|entry| is_pressed_join(&entry.job));
        if let Some(mut join) = waiting {
            self.wish.withdraw();
            self.wish.keep_leavers(&mut join.job);
            self.finish(join.job, Ok(Response::default()));
        }
    }

    /// Asks the server for what the user wants, when it is not under way.
    fn pursue(&mut self, live: &mut Live) {
        if live.broken.is_some() || self.wish.to().is_some() || live.wire.changes_room() {
            return;
        }
        match self.wish.rest() {
            Rest::Stays => {}
            Rest::Returns(_) => self.rejoin(live),
            Rest::Leaves { .. } if self.own_channel().is_none() && !self.wish.is_unsure() => {
                self.wish.stay(self.wish.seat());
                if self.state.voice.channel_id.is_some() {
                    self.set_voice_channel(None);
                    self.publish();
                }
            }
            Rest::Leaves { .. } if self.wish.may_leave_now(Instant::now()) => self.tell_leave(live),
            Rest::Leaves { .. } => {}
        }
    }

    /// Tells the server that the user left: for those who asked for it, or
    /// for the session itself.
    fn tell_leave(&mut self, live: &mut Live) {
        let mut leavers = self.wish.take_leavers().into_iter();
        let answer = leavers.next().map_or(Answer::Yield, Answer::Caller);
        let flags = Flags::from(&self.state.voice);
        let leave = Body::LeaveVoice(v2::LeaveVoice {});
        let mut job = Job::new(leave, String::new(), answer, flags);
        let replaced = |reply| Replaced {
            leaves: true,
            reply,
        };
        job.replaced.extend(leavers.map(replaced));
        self.enqueue(live, job);
    }

    /// A join or a leave came to nothing. What the user wants stands, unless
    /// it was that the server refused.
    pub(super) fn room_change_failed(&mut self, job: &mut Job, error: &RequestError) {
        if matches!(error, RequestError::Disconnected) {
            return;
        }
        self.wish.came_to_nothing();
        let in_time = *error != RequestError::TimedOut;
        if job.kind == RequestKind::JoinVoice {
            self.wish.not_let_in(job, in_time);
            self.wish.keep_leavers(job);
            return;
        }
        // Its time was over before it could be sent.
        if matches!(error, RequestError::RateLimited { .. }) {
            return;
        }
        if in_time && self.wish.is_kept_by(job) {
            self.wish.stay(self.press);
            self.set_voice_channel(self.own_channel());
        } else if !self.wish.not_let_go(job, in_time, Instant::now()) {
            tracing::warn!(
                session = self.id.get(),
                %error,
                "the server does not let the user out of a voice room; nothing is sent there"
            );
        }
    }

    /// A caller may ask for a join or a leave as for any request: a press all
    /// the same.
    pub(super) fn note_press(&mut self, body: &Body, answer: &Answer) {
        if let (Some(to), Answer::Caller(_)) = (Destination::of(body), answer) {
            self.press = self.shared.voice_pressed(self.id, to != Destination::Out);
            self.shared.voice_arrived(self.id, self.press);
        }
    }

    /// After a reconnect: joins the voice channel the user was in, with
    /// the mute and deafen flags as the user left them.
    pub(super) fn rejoin(&mut self, live: &mut Live) {
        let room = self.state.voice.channel_id;
        let there = room.filter(|channel_id| self.state.is_voice_channel(*channel_id));
        self.wish.come_back(there);
        let Some(channel_id) = there else {
            if let Some(channel_id) = room {
                // The channel is gone, or the member may no longer view it.
                self.set_voice_channel(None);
                self.batch.push(Change::Rejoin {
                    channel_id,
                    result: Err(RequestError::NotFound {
                        message: String::new(),
                    }),
                });
            }
            return;
        };
        // The user may have pressed them on another session meanwhile.
        let flags = Flags::from(&**self.engine.borrow());
        self.set_flags(Some(flags.muted), Some(flags.deafened));
        let join = Body::JoinVoice(v2::JoinVoice {
            channel_id,
            decode_codecs: self.video_decode_codecs(),
            self_muted: self.state.voice.muted,
            self_deafened: self.state.voice.deafened,
        });
        self.send(live, join, String::new(), Answer::Rejoin(channel_id));
    }
}

/// `newer` takes the place of a join or a leave the server has not carried
/// out: whoever waits for that one hears what becomes of this one.
pub(super) fn replace(before: Job, newer: &mut Job) {
    let leaves = before.kind == RequestKind::LeaveVoice;
    newer.replaced.extend(before.replaced);
    if let Answer::Caller(reply) = before.answer {
        newer.replaced.push(Replaced { leaves, reply });
    }
}
