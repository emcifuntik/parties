//! The voice room as a call of iOS: what CallKit is asked, told and answered,
//! and what the sound is told of it.
//!
//! Everything comes in as a word, from the client or from iOS, and what is to
//! be done comes back as [`Step`]s, in their order. The object that speaks with
//! CallKit (`ios::call_kit`) does nothing else, so all of it is tested without
//! a phone.
//!
//! # One call
//!
//! Entering a room begins a call, and leaving it ends the call. Another room,
//! another name and a lost connection change nothing of that. iOS holds one
//! call of this client at a time, so a room that is entered while the call of
//! the last one still ends waits for that.
//!
//! # Who said it
//!
//! iOS carries out what the client asks for as it does what the user presses on
//! the locked screen: by having the client perform an action. What the client
//! asked for itself is only answered. The rest becomes an [`Order`], and what
//! follows from it in the room is not told to iOS again.
//!
//! An action is answered when it comes, so none is ever left without an answer.
//! After [`VoiceCall::stop`] every one fails.
//!
//! # Without a call
//!
//! When iOS refuses the call, the room goes on without one until it is left,
//! and the client activates the sound itself. The user is told nothing: nothing
//! they asked for failed.
//!
//! When the user ends the call in iOS, the room is there until the server heard
//! of it, without a call and without sound. The next room may be pressed before
//! that and take the place of the old one with no moment in none, so the press
//! ends it as well: it is a room to be heard. One that was pressed before the
//! end is over with it, for the end is the last thing the user said.

use parties_phone::call::CallNotice;
use parties_phone::orders::Order;

/// A call of this run of the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallId(u32);

/// The voice room as iOS shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Room {
    /// Its name with that of the party: a call has one place for both.
    pub name: String,
    /// Nobody hears the user, whoever muted them.
    pub muted: bool,
    /// The user can lift that.
    pub may_unmute: bool,
}

impl Room {
    /// The room of `notice`.
    #[must_use]
    pub fn of(notice: &CallNotice) -> Self {
        let microphone = notice.microphone.as_ref().map(|button| button.order);
        let names = [&notice.title, &notice.party];
        let names: Vec<&str> = names
            .into_iter()
            .map(String::as_str)
            .filter(|name| !name.trim().is_empty())
            .collect();
        Self {
            name: if names.is_empty() {
                notice.hidden.clone()
            } else {
                names.join(", ")
            },
            muted: microphone != Some(Order::Mute),
            may_unmute: microphone.is_some(),
        }
    }
}

/// What the sound of the phone is told: the words of
/// `parties_audio::device::ios::Activation`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Word {
    /// The system activates the session.
    OfTheSystem,
    /// It did.
    Active,
    /// It took the sound.
    NotActive,
    /// The user ended the call, and with it the sound.
    Over,
    /// The client activates the session.
    OfTheClient,
}

/// What is to be done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Ask iOS for a call.
    Start {
        /// The new call.
        call: CallId,
        /// Who is called, for iOS.
        name: String,
    },
    /// Ask iOS to end it.
    End(CallId),
    /// Ask iOS to show it muted, or not.
    Mute(CallId, bool),
    /// Ask iOS to take it back from hold.
    TakeBack(CallId),
    /// Tell iOS that the other side is there.
    Connected(CallId),
    /// Tell iOS what it is called and what can be done with it.
    Describe {
        /// The call.
        call: CallId,
        /// Its name.
        name: String,
    },
    /// Tell iOS that it is over.
    Over(CallId),
    /// Tell the sound.
    Say(Word),
}

/// What iOS has the client perform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Begin the call.
    Start,
    /// End it.
    End,
    /// Put it on hold, or take it back.
    Hold(bool),
    /// Mute the microphone, or not.
    Mute(bool),
}

/// An action iOS has the client perform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Performed {
    /// The call it is about; nothing for one the client does not know.
    pub call: Option<CallId>,
    /// What is to happen.
    pub action: Action,
    /// The client asked for it.
    pub ours: bool,
}

/// Where a call stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// iOS was asked for it.
    Asked,
    Runs,
    /// iOS was asked to end it.
    Ending,
}

/// The call iOS knows of.
#[derive(Clone, Debug)]
struct Call {
    id: CallId,
    stage: Stage,
    /// What iOS was told of its name.
    name: Option<String>,
    /// What iOS takes the microphone for.
    muted: bool,
    held: bool,
    /// iOS refused to take it back from hold.
    is_left_on_hold: bool,
}

/// Why a room has no call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Without {
    /// iOS did not take it, or lost it.
    Refused,
    /// It was ended in iOS, and the user is about to be out of the room.
    Leaving,
    /// The same, and a room was pressed since, maybe this one. The sound is for
    /// that one, and the call begins when the user is there.
    Pressed,
}

/// See the module documentation.
#[derive(Debug)]
pub struct VoiceCall {
    /// iOS is told of calls.
    works: bool,
    /// The room the user is in.
    room: Option<Room>,
    /// The user is on the way into one.
    expects: bool,
    call: Option<Call>,
    without: Option<Without>,
    /// How many calls there were.
    calls: u32,
    /// The mute of the room changed, and iOS was not told since.
    mute_is_news: bool,
    /// The sound was told that the system activates the session.
    of_the_system: bool,
    /// The sound was told that the system took it, and nothing since.
    rests: bool,
    /// Another application has a call.
    others: bool,
}

impl VoiceCall {
    /// A client in no room. `works` says whether iOS is told of calls at all:
    /// if not, nothing is ever to be done.
    #[must_use]
    pub const fn new(works: bool) -> Self {
        Self {
            works,
            room: None,
            expects: false,
            call: None,
            without: None,
            calls: 0,
            mute_is_news: false,
            of_the_system: false,
            rests: false,
            others: false,
        }
    }

    /// The user is on the way into a room, or not any more.
    pub fn expect(&mut self, coming: bool) -> Vec<Step> {
        let expected = core::mem::replace(&mut self.expects, coming);
        if coming && !expected && self.without == Some(Without::Leaving) {
            self.without = Some(Without::Pressed);
        } else if expected && !coming {
            // Whatever room it is by now, the user came to it or stays in it.
            // The way of a press from before the end only stops here.
            self.arrive();
        }
        let steps = self.settle(Vec::new());
        if coming && !expected {
            self.ask_again(steps)
        } else {
            steps
        }
    }

    /// The user is where the press led that came after the end in iOS.
    fn arrive(&mut self) {
        if self.without == Some(Without::Pressed) {
            self.without = None;
        }
    }

    /// The user is in this room, or in none.
    pub fn show(&mut self, room: Option<Room>) -> Vec<Step> {
        let muted = |room: &Option<Room>| room.as_ref().map(|room| room.muted);
        self.mute_is_news |= muted(&self.room) != muted(&room);
        let name = |room: &Option<Room>| room.as_ref().map(|room| room.name.clone());
        let is_another = name(&self.room) != name(&room);
        if room.is_none() {
            self.without = None;
        } else if is_another {
            self.arrive();
        }
        self.room = room;
        let steps = self.settle(Vec::new());
        if is_another {
            self.ask_again(steps)
        } else {
            steps
        }
    }

    /// The user came to the window.
    pub fn came_to_the_front(&mut self) -> Vec<Step> {
        self.ask_again(Vec::new())
    }

    /// A call that iOS left on hold is asked for once more, after `steps`: the
    /// user did something, so iOS may see it another way. Not while another
    /// application has a call, which iOS would hold for ours.
    fn ask_again(&mut self, mut steps: Vec<Step>) -> Vec<Step> {
        if let Some(call) = &mut self.call
            && !self.others
            && call.stage == Stage::Runs
            && core::mem::take(&mut call.is_left_on_hold)
        {
            steps.push(Step::TakeBack(call.id));
        }
        steps
    }

    /// iOS has the client perform something: whether the action is fulfilled or
    /// failed, and what is to be done after that answer. `heeds` passes an
    /// order on, and says whether that worked.
    pub fn perform(
        &mut self,
        performed: Performed,
        heeds: impl FnOnce(Order) -> bool,
    ) -> (bool, Vec<Step>) {
        let Some(call) = self.known(performed.call) else {
            return (false, Vec::new());
        };
        let mut steps = Vec::new();
        let fulfils = match performed.action {
            Action::Start => {
                if call.stage == Stage::Asked {
                    call.stage = Stage::Runs;
                    steps.push(Step::Connected(call.id));
                    self.mute_is_news = true;
                }
                true
            }
            Action::End => {
                let asked = performed.ours || call.stage == Stage::Ending;
                let ends = asked || heeds(Order::Leave);
                if ends {
                    self.call = None;
                    if !asked {
                        self.is_ended_in_ios(&mut steps);
                    }
                }
                ends
            }
            Action::Hold(held) => {
                call.held = held;
                call.is_left_on_hold = false;
                if held && self.of_the_system && !self.rests {
                    self.rests = true;
                    steps.push(Step::Say(Word::NotActive));
                }
                true
            }
            Action::Mute(muted) => performed.ours || self.mute(muted, heeds),
        };
        (fulfils, self.settle(steps))
    }

    /// The user leaves the room, because the call is over in iOS.
    fn is_ended_in_ios(&mut self, steps: &mut Vec<Step>) {
        self.without = Some(Without::Leaving);
        self.rests = true;
        steps.push(Step::Say(Word::Over));
    }

    /// The user muted themselves in iOS, or lifts that: whether they may, and
    /// were heard.
    fn mute(&mut self, muted: bool, heeds: impl FnOnce(Order) -> bool) -> bool {
        let (Some(call), Some(room)) = (&mut self.call, &self.room) else {
            return false;
        };
        if call.muted == muted {
            return true;
        }
        let order = if muted { Order::Mute } else { Order::Unmute };
        let heard = (muted || room.may_unmute) && heeds(order);
        if heard {
            call.muted = muted;
        }
        heard
    }

    /// iOS refused what `asked` of `call`.
    pub fn refused(&mut self, call: CallId, asked: Action) -> Vec<Step> {
        let Some(known) = self.known(Some(call)) else {
            return Vec::new();
        };
        match asked {
            Action::Start => self.lose_the_call(Vec::new()),
            // It cannot be asked for its end, and is told of it.
            Action::End => self.lose_the_call(vec![Step::Over(call)]),
            // The room stays silent, until the user does something.
            Action::Hold(_) => {
                known.is_left_on_hold = known.held;
                Vec::new()
            }
            // iOS shows something else than there is, until the next change.
            Action::Mute(_) => Vec::new(),
        }
    }

    /// iOS did not wait for the answer to an action any longer.
    pub fn timed_out(&mut self, performed: Performed) -> Vec<Step> {
        let Some(id) = self.known(performed.call).map(|call| call.id) else {
            return Vec::new();
        };
        match performed.action {
            Action::Start | Action::End => self.lose_the_call(vec![Step::Over(id)]),
            Action::Hold(_) | Action::Mute(_) => Vec::new(),
        }
    }

    /// The call is not there any more, and a room that is goes on without.
    fn lose_the_call(&mut self, steps: Vec<Step>) -> Vec<Step> {
        let ended = self.call.take().map(|call| call.stage) == Some(Stage::Ending);
        if !ended {
            self.without = Some(Without::Refused);
        }
        self.settle(steps)
    }

    /// iOS started anew and forgot every call. The user leaves the room of
    /// theirs. A room without a call does not depend on iOS, and goes on.
    pub fn reset(&mut self, heeds: impl FnOnce(Order) -> bool) -> Vec<Step> {
        let Some(call) = self.call.take() else {
            return Vec::new();
        };
        let mut steps = Vec::new();
        if self.room.is_some() && call.stage != Stage::Ending {
            if heeds(Order::Leave) {
                self.is_ended_in_ios(&mut steps);
            } else {
                self.without = Some(Without::Refused);
            }
        }
        self.settle(steps)
    }

    /// iOS activated the session.
    pub fn activated(&mut self) -> Vec<Step> {
        // Without a call the client activates the session when it needs it.
        if self.call.is_none() || !self.of_the_system {
            return Vec::new();
        }
        self.rests = false;
        vec![Step::Say(Word::Active)]
    }

    /// iOS took the sound away: for a call on hold, after the end, or without a
    /// reason. In the last case it is waited for again.
    pub fn deactivated(&mut self) -> Vec<Step> {
        self.rests = self.of_the_system;
        self.settle(vec![Step::Say(Word::NotActive)])
    }

    /// The last call of another application is over. iOS takes a call back from
    /// hold by itself when the user ended the other one, and leaves it there
    /// when the other side did.
    pub fn others_ended(&mut self) -> Vec<Step> {
        self.others = false;
        if let Some(call) = &mut self.call {
            call.is_left_on_hold = call.held;
        }
        self.ask_again(Vec::new())
    }

    /// Another application has a call.
    pub const fn others_go_on(&mut self) {
        self.others = true;
    }

    /// The client ends. Whatever iOS says from now on fails.
    pub fn stop(&mut self) -> Vec<Step> {
        self.works = false;
        self.call
            .take()
            .map(|call| Step::Over(call.id))
            .into_iter()
            .collect()
    }

    fn known(&mut self, id: Option<CallId>) -> Option<&mut Call> {
        self.call.as_mut().filter(|call| Some(call.id) == id)
    }

    /// Brings the sound and the call in line with where the user is, after
    /// `steps`.
    fn settle(&mut self, mut steps: Vec<Step>) -> Vec<Step> {
        // The sound first: it must not begin by itself before the call.
        self.settle_the_sound(&mut steps);
        self.settle_the_call(&mut steps);
        steps
    }

    fn settle_the_sound(&mut self, steps: &mut Vec<Step>) {
        let is_somewhere = self.room.is_some() || self.expects;
        let of_the_system = self.works && is_somewhere && self.without != Some(Without::Refused);
        // A call that ends says nothing of the room that comes after it.
        let call = self.call.as_ref();
        let held = call.is_some_and(|call| call.held && call.stage != Stage::Ending);
        let waits = !held && self.without != Some(Without::Leaving);
        if of_the_system {
            if !self.of_the_system || (self.rests && waits) {
                self.rests = false;
                steps.push(Step::Say(Word::OfTheSystem));
            }
        } else if self.of_the_system {
            self.rests = false;
            steps.push(Step::Say(Word::OfTheClient));
        }
        self.of_the_system = of_the_system;
    }

    fn settle_the_call(&mut self, steps: &mut Vec<Step>) {
        let Some(room) = &self.room else {
            if let Some(call) = &mut self.call
                && call.stage != Stage::Ending
            {
                call.stage = Stage::Ending;
                steps.push(Step::End(call.id));
            }
            return;
        };
        let Some(call) = &mut self.call else {
            if self.works && self.without.is_none() {
                self.calls = self.calls.wrapping_add(1);
                let id = CallId(self.calls);
                self.call = Some(Call {
                    id,
                    stage: Stage::Asked,
                    name: None,
                    muted: false,
                    held: false,
                    is_left_on_hold: false,
                });
                steps.push(Step::Start {
                    call: id,
                    name: room.name.clone(),
                });
            }
            return;
        };
        if call.stage != Stage::Runs {
            return;
        }
        if call.name.as_ref() != Some(&room.name) {
            call.name = Some(room.name.clone());
            steps.push(Step::Describe {
                call: call.id,
                name: room.name.clone(),
            });
        }
        // Only a change of the room is told: what iOS ordered is on its way
        // there, and the room does not say it yet.
        if core::mem::take(&mut self.mute_is_news) && call.muted != room.muted {
            call.muted = room.muted;
            steps.push(Step::Mute(call.id, room.muted));
        }
    }
}

#[cfg(test)]
mod tests;
