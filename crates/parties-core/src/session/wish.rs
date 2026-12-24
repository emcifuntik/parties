//! Which voice room of a session the user wants to be in, until the server
//! has them there or has refused it.
//!
//! The wish is kept here and nowhere else. A request for it may wait, go
//! unanswered, be refused for the rate, give its place to a newer one or go
//! down with the connection; none of that changes what the user wants. What
//! does is a press, the user being let into the room, an answer that says no,
//! and a room of another session ([`super::rooms`] reports them).
//!
//! It has two parts, since a room that was asked for may refuse the user:
//! the room, and where they are if nothing comes of it.

use core::time::Duration;

use parties_proto::v2::{Response, client_frame::Body};
use tokio::time::Instant;

use super::Reply;
use super::wire::{Answer, Job, after};
use crate::limits::{LEAVE_RETRY_MIN, MAX_LEAVE_ATTEMPTS};
use crate::voice::microphone::Press;

/// A room the user asked for, not answered yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Asked {
    pub(super) room: u64,
    /// The video codecs the caller said this client decodes.
    pub(super) codecs: Vec<i32>,
    order: u64,
}

/// Where the user is when no room lets them in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Rest {
    /// Where the server has them.
    Stays,
    /// In the room from before the connection, which the session is to join
    /// again.
    Returns(u64),
    /// In none: the user left, and the server is to be told until it says
    /// so too.
    Leaves {
        /// A join asked for after this one lets them in all the same.
        since: u64,
        /// The press that ended the room.
        by: Press,
        /// That was "Leave", pressed on this session by a user who was in
        /// its room. A server that refuses keeps them there; a room that was
        /// over before, for one of another session, is left all the same.
        from_here: bool,
    },
}

/// See the head of this file.
pub(super) struct Wish {
    to: Option<Asked>,
    rest: Rest,
    /// The place of the last join or leave among those of the session.
    order: u64,
    /// The press that led to the room the session is in.
    seat: Press,
    /// A join or a leave made by this press was not answered in time: the
    /// server may have carried it out or may still do so, and where it has
    /// the user is not known until it answers a later one.
    unsure: Option<Press>,
    /// How often in a row the server did not let the user go.
    failed: u32,
    /// When it is asked again.
    again_at: Option<Instant>,
    /// Who waits for a "Leave" whose place a join took.
    leavers: Vec<Reply<Response>>,
    /// A join or a leave came to nothing, and the session has not looked at
    /// what follows from it.
    unseen: bool,
}

impl Wish {
    pub(super) fn new() -> Self {
        Self {
            to: None,
            rest: Rest::Stays,
            order: 0,
            seat: Press::default(),
            unsure: None,
            failed: 0,
            again_at: None,
            leavers: Vec::new(),
            unseen: false,
        }
    }

    pub(super) const fn to(&self) -> Option<&Asked> {
        self.to.as_ref()
    }

    pub(super) const fn rest(&self) -> Rest {
        self.rest
    }

    pub(super) const fn seat(&self) -> Press {
        self.seat
    }

    /// Whether the server may have the user elsewhere than it said last.
    pub(super) const fn is_unsure(&self) -> bool {
        self.unsure.is_some()
    }

    pub(super) const fn leaves(&self) -> bool {
        matches!(self.rest, Rest::Leaves { .. })
    }

    /// Whether the user is on the way to another room, or out of theirs.
    pub(super) const fn moves(&self) -> bool {
        self.to.is_some() || !matches!(self.rest, Rest::Stays)
    }

    /// A join or a leave is on its way to the server; `press` is the last
    /// one of the user.
    pub(super) fn asked(&mut self, job: &mut Job, press: Press) {
        self.order += 1;
        job.order = self.order;
        let pressed = matches!(job.answer, Answer::Caller(_));
        job.press = if pressed { press } else { self.seat };
        match job.body() {
            Some(Body::JoinVoice(join)) if pressed => {
                self.to = Some(Asked {
                    room: join.channel_id,
                    codecs: join.decode_codecs.clone(),
                    order: self.order,
                });
            }
            Some(Body::LeaveVoice(_)) => {
                self.to = None;
                if pressed {
                    let was_over = matches!(
                        self.rest,
                        Rest::Leaves { by, from_here: false, .. } if by < press
                    );
                    self.leave(press, press.is_there() && !was_over);
                }
            }
            _ => {}
        }
    }

    fn leave(&mut self, by: Press, from_here: bool) {
        self.rest = Rest::Leaves {
            since: self.order,
            by,
            from_here,
        };
        self.failed = 0;
        self.again_at = None;
    }

    /// The room is over by the press `by`: the user is elsewhere, or in none.
    pub(super) fn leave_after(&mut self, by: Press) {
        match &mut self.rest {
            Rest::Leaves {
                by: before,
                from_here,
                ..
            } => {
                // What ended it first says whether it was over before.
                if *from_here && *before < by {
                    (*before, *from_here) = (by, false);
                }
            }
            _ => self.leave(by, false),
        }
    }

    /// The user is to be in the room `press` led to: they are in it, or the
    /// server did not let them go.
    pub(super) fn stay(&mut self, press: Press) {
        self.rest = Rest::Stays;
        self.seat = press;
        self.failed = 0;
        self.again_at = None;
    }

    /// The session is on a new connection, and was in `room`.
    pub(super) const fn come_back(&mut self, room: Option<u64>) {
        self.rest = match room {
            Some(room) => Rest::Returns(room),
            None => Rest::Stays,
        };
    }

    /// Another press took the place of the room that was asked for.
    pub(super) fn withdraw(&mut self) {
        self.to = None;
    }

    /// The server has the user in a room, as its event says before any
    /// answer: `join` is the press of the join that is under way to it.
    pub(super) fn moved_in(&mut self, join: Option<Press>) {
        self.seat = join.or(self.unsure).unwrap_or(self.seat);
    }

    /// The server carried a join out.
    pub(super) fn let_in(&mut self, order: u64, press: Press) {
        self.answered(order);
        self.unsure = None;
        match self.rest {
            // "Leave" was pressed after it.
            Rest::Leaves { since, .. } if since > order => self.seat = press,
            _ => self.stay(press),
        }
    }

    /// The server carried a leave out.
    pub(super) fn let_go(&mut self, order: u64) {
        self.unsure = None;
        if !matches!(self.rest, Rest::Leaves { since, .. } if since > order) {
            self.stay(self.seat);
        }
    }

    /// Nothing came of a join.
    pub(super) fn not_let_in(&mut self, job: &Job, in_time: bool) {
        self.answered(job.order);
        if !in_time {
            self.unsure = Some(job.press);
        }
        if matches!(job.answer, Answer::Rejoin(_)) && matches!(self.rest, Rest::Returns(_)) {
            self.rest = Rest::Stays;
        }
    }

    fn answered(&mut self, order: u64) {
        self.to.take_if(|asked| asked.order <= order);
    }

    /// The server refused a leave: whether the user stays for it. After a
    /// "Leave" they pressed in the room they do, for they hear so. One the
    /// session asks for by itself nobody hears of, and it is asked for again.
    pub(super) fn is_kept_by(&self, job: &Job) -> bool {
        matches!(job.answer, Answer::Caller(_))
            && matches!(self.rest, Rest::Leaves { since, from_here: true, .. } if job.order >= since)
    }

    /// A leave came to nothing, and is asked for again a little later.
    /// Returns `false` when it was the last attempt.
    pub(super) fn not_let_go(&mut self, job: &Job, in_time: bool, now: Instant) -> bool {
        if !in_time {
            self.unsure = Some(job.press);
        }
        self.failed += 1;
        let asks_again = self.failed < MAX_LEAVE_ATTEMPTS;
        self.again_at = asks_again.then(|| {
            let wait: Duration = LEAVE_RETRY_MIN.saturating_mul(1 << (self.failed - 1));
            after(now, wait)
        });
        asks_again
    }

    /// A join or a leave came to nothing: the session has something to do,
    /// whatever else happens.
    pub(super) const fn came_to_nothing(&mut self) {
        self.unseen = true;
    }

    pub(super) const fn seen(&mut self) {
        self.unseen = false;
    }

    /// When the session is to look at the wish again. `under_way` says that a
    /// join or a leave is: its answer is waited for.
    pub(super) fn due(&self, under_way: bool) -> Option<Instant> {
        if self.unseen {
            return Some(Instant::now());
        }
        self.again_at.filter(|_| self.leaves() && !under_way)
    }

    /// Whether the server is to be told now that the user left.
    pub(super) fn may_leave_now(&self, now: Instant) -> bool {
        match self.again_at {
            Some(at) => at <= now,
            None => self.failed == 0,
        }
    }

    /// Keeps the callers of the leaves whose place `join` took: they hear
    /// what becomes of the leave.
    pub(super) fn keep_leavers(&mut self, join: &mut Job) {
        if self.leaves() {
            let leavers = join.replaced.extract_if(.., |replaced| replaced.leaves);
            self.leavers.extend(leavers.map(|replaced| replaced.reply));
        }
    }

    /// Who waits for a leave that is over: the server let the user go, or
    /// into the next room.
    pub(super) fn take_leavers(&mut self) -> Vec<Reply<Response>> {
        core::mem::take(&mut self.leavers)
    }

    /// The connection is over, and what was asked for on it.
    pub(super) fn disconnected(&mut self) {
        self.to = None;
        self.unsure = None;
        self.stay(self.seat);
    }
}

#[cfg(test)]
mod tests {
    use super::super::wire::Flags;
    use super::*;
    use crate::error::RequestError;
    use parties_proto::v2;
    use tokio::sync::oneshot;

    fn leave(answer: Answer) -> Job {
        let body = Body::LeaveVoice(v2::LeaveVoice {});
        let flags = Flags {
            muted: false,
            deafened: false,
        };
        Job::new(body, String::new(), answer, flags)
    }

    /// A server that does not let the user go is asked a bounded number of
    /// times, further and further apart, and the user has left all the same.
    #[test]
    fn a_leave_is_asked_for_again_and_not_for_ever() {
        let mut wish = Wish::new();
        wish.leave_after(Press::default());
        let mut now = Instant::now();
        let mut waits = Vec::new();
        loop {
            assert!(wish.may_leave_now(now));
            let mut job = leave(Answer::Yield);
            wish.asked(&mut job, Press::default());
            assert!(!wish.is_kept_by(&job), "nobody would hear of it");
            if !wish.not_let_go(&job, true, now) {
                break;
            }
            let due = wish.due(false).expect("it is asked for again");
            assert!(!wish.may_leave_now(now));
            waits.push(due - now);
            now = due;
        }
        assert_eq!(waits.len() + 1, MAX_LEAVE_ATTEMPTS as usize);
        assert_eq!(waits[0], LEAVE_RETRY_MIN);
        assert!(waits.is_sorted_by(|one, next| one.saturating_mul(2) == *next));
        assert_eq!(wish.due(false), None);
        assert!(!wish.may_leave_now(now + Duration::from_secs(3_600)));
        assert!(wish.leaves());

        // The next "Leave" is asked for at once, and counts anew. The room
        // was over before, so a server that refuses it keeps nobody.
        let (reply, _answer) = oneshot::channel::<Result<Response, RequestError>>();
        let mut pressed = leave(Answer::Caller(reply));
        wish.asked(&mut pressed, Press::default());
        assert!(wish.may_leave_now(now));
        assert!(!wish.is_kept_by(&pressed));
    }
}
