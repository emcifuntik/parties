//! The devices of an iPhone: one voice-processing unit for both directions,
//! and the audio session around it.
//!
//! | Module | What it holds |
//! |---|---|
//! | this one | [`IosBackend`]: the unit and the session as one backend |
//! | `shared` | The life of the one unit under two streams, and what one feels of the other |
//! | `seam` | What a unit is to them |
//! | `patience` | When something that failed is tried again |
//! | `door` | Whether a callback may touch its samples |
//! | `format` | The formats asked for, and what is made of the answer |
//! | `session` | What is asked of the audio session, and in which order |
//! | `activation` | Who activates the session, by what the application says ([`Activation`]) |
//! | `events` | What the system tells: interruptions, routes, media services |
//! | `route` | Where the sound was sent and went, and what is plugged in unseen |
//! | `ports` | The ports of the session as the devices of a call |
//! | `refusal` | What the codes of a refusal mean |
//! | `unit` | The unit itself |
//! | `lanes` | Its callbacks, and what they work on |
//! | `av_session` | The session itself, and its notifications |
//!
//! Only the last three call the system and are built for iOS alone. The others
//! are rules; they are built with the tests on every system and tested there.
//!
//! # How the parts meet
//!
//! [`CallRouter`] does with the session what it does on Android: it asks for
//! the permission before a microphone, begins the call with the first stream
//! and ends it after the last, and breaks the streams of an interrupted call.
//! The owner of the backend polls the devices of playback; with that poll the
//! unit is looked at too, and what broke says so in the health of its stream.
//! [`DeviceManager`](super::manager::DeviceManager) then closes the stream
//! and opens it again.
//!
//! # Threads
//!
//! The unit is made, set up, started, stopped and disposed on the thread that
//! owns the backend. Its callbacks come on a thread of the system and only
//! move samples. The session is asked on the thread that owns the backend and
//! once, for the end of the call, on another; its notifications come on any.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use super::call::{CallHold, CallRouter};
use super::{
    AudioStream, CaptureStream, DeviceChoice, DeviceError, DeviceInfo, DeviceList, Direction,
    PlaybackStream, StreamHealth,
};
use events::SharedLog;
use patience::Surroundings;
use seam::UnitMaker;
use session::{PhoneSession, SystemSession};
use shared::SharedUnit;

mod activation;
mod door;
mod events;
mod format;
mod patience;
mod ports;
mod refusal;
mod route;
mod seam;
mod session;
mod shared;

pub use activation::Activation;
pub use events::Front;

#[cfg(target_os = "ios")]
mod av_session;
#[cfg(target_os = "ios")]
mod lanes;
#[cfg(target_os = "ios")]
mod unit;

/// The unit and the session of a phone, whatever they are made of.
struct PhoneBackend<S, M: UnitMaker> {
    router: CallRouter,
    session: Arc<PhoneSession<S>>,
    unit: Rc<RefCell<SharedUnit<M>>>,
    /// How much was said of the activation when the devices were last polled.
    words: Cell<u64>,
}

/// An open stream of the call. Dropped, it leaves the unit, and then it lets
/// go of the call, which so never ends under an open stream.
struct CallStream<S, M: UnitMaker> {
    direction: Direction,
    device: DeviceInfo,
    session: Arc<PhoneSession<S>>,
    unit: Rc<RefCell<SharedUnit<M>>>,
    call: CallHold,
}

impl<S, M: UnitMaker> Drop for CallStream<S, M> {
    fn drop(&mut self) {
        let mut unit = self.unit.borrow_mut();
        unit.close(self.direction, self.call.health());
    }
}

impl<S: SystemSession, M: UnitMaker> AudioStream for CallStream<S, M> {
    fn device(&self) -> &DeviceInfo {
        &self.device
    }

    fn start(&mut self) -> Result<(), DeviceError> {
        let mut unit = self.unit.borrow_mut();
        let mut started = unit.start(self.direction, self.call.health());
        if started.is_err() {
            // As in `PhoneBackend::open`.
            self.session.doubt();
            let awake = self.session.resume();
            started = awake.and_then(|()| unit.start(self.direction, self.call.health()));
        }
        // An interruption after the opening is one that broke the stream.
        let interrupted = self.session.is_interrupted();
        self.call.health().started(started, interrupted)
    }

    fn stop(&mut self) -> Result<(), DeviceError> {
        let mut unit = self.unit.borrow_mut();
        unit.stop(self.direction, self.call.health());
        Ok(())
    }

    fn health(&self) -> &Arc<StreamHealth> {
        self.call.health()
    }
}

impl<S: SystemSession + 'static, M: UnitMaker + 'static> PhoneBackend<S, M> {
    fn new(system: S, log: SharedLog, maker: M) -> Self {
        let session = Arc::new(PhoneSession::new(system, log));
        Self {
            router: CallRouter::new(Arc::clone(&session)),
            session,
            unit: Rc::new(RefCell::new(SharedUnit::new(maker))),
            words: Cell::new(0),
        }
    }

    /// Whether the system gave the sound, or took it, since the devices were
    /// last polled.
    fn has_news(&self) -> bool {
        self.session.words() != self.words.get()
    }

    fn devices(&self, direction: Direction) -> Result<DeviceList, DeviceError> {
        if direction == Direction::Playback {
            self.words.set(self.session.words());
        }
        // First the router: a stream an interruption broke leaves the unit
        // below.
        let list = self.router.devices(direction);
        if direction == Direction::Playback {
            let mut unit = self.unit.borrow_mut();
            if self.session.route_was_taken() {
                unit.break_playback();
            }
            unit.look(Instant::now(), self.session.changes());
        }
        // Nothing opens, so there is nothing to choose. The owner opens the
        // devices again when they come back, and no error does that.
        if self.unit.borrow_mut().is_worn_out() {
            return Ok(DeviceList::default());
        }
        list
    }

    /// Fails when it is too soon for another unit, before a call begins for
    /// it: each begin takes the sound from other programs. An interruption
    /// is left to the router, which keeps the interrupted call.
    fn check_the_patience(&self) -> Result<(), DeviceError> {
        if self.session.is_interrupted() {
            return Ok(());
        }
        let mut unit = self.unit.borrow_mut();
        unit.ready(Instant::now(), self.session.changes())
    }

    /// Opens a stream of the unit, once the call has its sound.
    fn open<T>(
        &self,
        mut open: impl FnMut(&mut SharedUnit<M>, &Surroundings) -> Result<T, DeviceError>,
    ) -> Result<T, DeviceError> {
        self.session.resume()?;
        let around = self.session.surroundings();
        let first = open(&mut self.unit.borrow_mut(), &around);
        match &first {
            // Speakers that run have the sound, and each try stops them.
            Err(error) if error.may_pass() && self.unit.borrow().speakers_run() => return first,
            Err(_) => {}
            Ok(_) => return first,
        }
        // The session may have lost the sound without a word. The second
        // answer is the one that counts.
        self.session.doubt();
        self.session.resume()?;
        let second = open(&mut self.unit.borrow_mut(), &around);
        second.map_err(|error| self.session.reason(error))
    }

    fn stream(&self, direction: Direction, device: DeviceInfo, call: CallHold) -> CallStream<S, M> {
        CallStream {
            direction,
            device,
            session: Arc::clone(&self.session),
            unit: Rc::clone(&self.unit),
            call,
        }
    }

    fn open_capture(&mut self, choice: &DeviceChoice) -> Result<CaptureStream, DeviceError> {
        self.check_the_patience()?;
        let entered = self.router.enter_capture(choice);
        if let Err(DeviceError::NotAllowed | DeviceError::NotAnswered) = entered {
            // Once it is allowed, that is news.
            self.unit.borrow_mut().forget_the_refusal();
        }
        let (device, call) = entered?;
        let (samples, format) = self.open(|unit, around| {
            unit.open_capture(Arc::clone(call.health()), Instant::now(), around)
        })?;
        Ok(CaptureStream {
            stream: Box::new(self.stream(Direction::Capture, device, call)),
            samples,
            sample_rate: format.rate,
        })
    }

    fn open_playback(&mut self, choice: &DeviceChoice) -> Result<PlaybackStream, DeviceError> {
        self.check_the_patience()?;
        let (device, call) = self.router.enter_playback(choice)?;
        let (samples, format) = self.open(|unit, around| {
            unit.open_playback(Arc::clone(call.health()), Instant::now(), around)
        })?;
        Ok(PlaybackStream {
            stream: Box::new(self.stream(Direction::Playback, device, call)),
            samples,
            sample_rate: format.playback.rate,
            period_frames: format.period_frames,
        })
    }
}

/// Told that the user answered the question for the microphone and that it is
/// gone from the screen, on a thread of the system. May not wait.
#[cfg(target_os = "ios")]
pub type OnAnswer = Arc<dyn Fn() + Send + Sync>;

/// Whether the user has answered that question, now or in an earlier run. Asks
/// nothing, on any thread.
#[cfg(target_os = "ios")]
#[must_use]
pub fn microphone_is_answered() -> bool {
    objc2::rc::autoreleasepool(|_| super::permission::is_answered())
}

/// The sound of the phone.
#[cfg(target_os = "ios")]
pub struct IosBackend(PhoneBackend<av_session::AvSession, unit::UnitFactory>);

#[cfg(target_os = "ios")]
impl core::fmt::Debug for IosBackend {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        // The router knows the name of a headset.
        f.debug_struct("IosBackend").finish_non_exhaustive()
    }
}

#[cfg(target_os = "ios")]
impl IosBackend {
    /// The sound of the phone. One is enough for a program, which has one
    /// audio session. Nothing is asked of the system yet, except to tell
    /// what happens to the session. The application says at `front` when it
    /// comes there, and at `activation` when the system activates the session.
    /// It hears of the answer for the microphone if this run asks for it.
    #[must_use]
    pub fn new(front: Front, activation: Activation, microphone_answered: OnAnswer) -> Self {
        let log = SharedLog::new(front).following(activation);
        let system = av_session::AvSession::new(log.clone(), microphone_answered);
        let maker = unit::UnitFactory::new(log.clone());
        Self(PhoneBackend::new(system, log, maker))
    }
}

#[cfg(target_os = "ios")]
impl super::AudioBackend for IosBackend {
    fn devices(&self, direction: Direction) -> Result<DeviceList, DeviceError> {
        self.0.devices(direction)
    }

    fn open_capture(&mut self, choice: &DeviceChoice) -> Result<CaptureStream, DeviceError> {
        self.0.open_capture(choice)
    }

    fn open_playback(&mut self, choice: &DeviceChoice) -> Result<PlaybackStream, DeviceError> {
        self.0.open_playback(choice)
    }

    fn has_news(&self) -> bool {
        self.0.has_news()
    }
}

#[cfg(test)]
mod fake;
#[cfg(test)]
mod tests;
