//! The audio session of a call: what is asked of it, in which order, and
//! what is asked again after something went wrong.
//!
//! What the calls of the system are is behind [`SystemSession`], so the
//! order is tested without a phone. It is: the permission for the microphone
//! (only for a microphone, [`CallRouter`](crate::device::call::CallRouter)
//! sees to that), the category, the activation, the route, and then the
//! unit. The category allows a microphone also for a client that only
//! listens: with another one the sound would have to stop when the user
//! begins to talk, and it is the input of the unit that makes the system
//! ask, not the category.
//!
//! The devices are listed before a call begins, and the session lists what
//! its category can use, so the category is set by the first who needs it.
//! Without the activation it changes nothing for other programs.
//!
//! For a call the system knows of, the system activates the session
//! ([`super::activation`]). Everything else stays where it is in the order,
//! and the call waits in the place of the activation.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use super::activation::Right;
use super::events::SharedLog;
use super::patience::Surroundings;
use super::ports::{NamedPort, Ports, RouteOrder};
use crate::device::call::{CallAudio, CallDevice, CallDevices, CallState, MicrophoneAccess};
use crate::device::{DeviceError, DeviceId};

/// How often the ports are read for one answer.
const MOST_READINGS: usize = 3;

/// The audio session of the system. Each function is one thing it is told.
pub(super) trait SystemSession: Send + Sync {
    /// Whether the program may hear the microphone. Asks the user when that
    /// was not done in this run of the program.
    fn microphone(&self) -> MicrophoneAccess;

    /// Sets the category for a call. `default_to_speaker`: the loudspeaker
    /// is used and not the earpiece while nothing is connected.
    fn set_category(&self, default_to_speaker: bool) -> Result<(), DeviceError>;

    /// Tells the session what is wished of its hardware, which the next
    /// activation can heed, whoever does it. What comes of it is read back
    /// from the unit.
    fn wish(&self);

    /// Asks for the sound of the phone.
    fn activate(&self) -> Result<(), DeviceError>;

    /// Gives it back, and lets the system tell the other programs. Nobody
    /// can do anything about a refusal, so it is a line in the log.
    fn deactivate(&self);

    /// The microphone to prefer, and with it the headset it belongs to.
    /// None leaves it to the system.
    fn prefer_input(&self, input: Option<&NamedPort>) -> Result<(), DeviceError>;

    /// Uses the loudspeaker in place of whatever is connected, until the
    /// route changes or this is taken back.
    fn override_to_speaker(&self, on: bool) -> Result<(), DeviceError>;

    /// What can hear, and what is heard now.
    fn ports(&self) -> Ports;
}

/// The session of the client's calls. See the module documentation.
pub(super) struct PhoneSession<S> {
    system: S,
    log: SharedLog,
    /// Held while the session is asked for something, so that a call that
    /// ends on another thread does not come between.
    turn: Mutex<Turn>,
}

/// The right to ask the session for something.
#[derive(Debug)]
struct Turn {
    /// The variable part of the category, as the last choice needs it.
    default_to_speaker: bool,
}

impl<S: SystemSession> PhoneSession<S> {
    /// A session without a call. `log` is where the notifications are
    /// written.
    pub(super) fn new(system: S, log: SharedLog) -> Self {
        Self {
            system,
            log,
            // Before anything was chosen a call is one that is looked at.
            turn: Mutex::new(Turn {
                default_to_speaker: true,
            }),
        }
    }

    fn turn(&self) -> MutexGuard<'_, Turn> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sets the category unless it is set.
    fn categorize(&self, turn: &Turn) -> Result<(), DeviceError> {
        let wanted = turn.default_to_speaker;
        let asked = {
            let log = self.log.lock();
            if log.category() == Some(wanted) {
                return Ok(());
            }
            log.ask()
        };
        self.system.set_category(wanted)?;
        self.log.lock().category_set(asked, wanted);
        Ok(())
    }

    /// Asks for the sound of the call, whether or not it has it, or waits for
    /// the system to give it.
    fn activate(&self, turn: &Turn) -> Result<(), DeviceError> {
        self.categorize(turn)?;
        self.system.wish();
        let (right, asked) = {
            let mut log = self.log.lock();
            (log.right(Instant::now()), log.ask())
        };
        match right {
            Right::Activate => {
                self.system.activate()?;
                self.log.lock().is_own();
            }
            Right::Use => {}
            Right::Wait => return Err(DeviceError::Awaited),
            Right::Rest => return Err(DeviceError::Interrupted),
        }
        if self.log.lock().activated(asked) {
            Ok(())
        } else {
            Err(DeviceError::Interrupted)
        }
    }

    /// Makes sure that the running call has its sound: after an interruption
    /// the session has to be activated again, and nobody else does it.
    pub(super) fn resume(&self) -> Result<(), DeviceError> {
        self.wake(&self.turn())
    }

    fn wake(&self, turn: &Turn) -> Result<(), DeviceError> {
        let (interrupted, active) = {
            let log = self.log.lock();
            (log.state().interrupts(), log.is_active())
        };
        if interrupted {
            Err(DeviceError::Interrupted)
        } else if active {
            self.categorize(turn)
        } else {
            self.activate(turn)
        }
    }

    /// The unit did not work: the session is activated before the next try.
    pub(super) fn doubt(&self) {
        self.log.lock().doubt();
    }

    /// Whether something more important has the sound.
    pub(super) fn is_interrupted(&self) -> bool {
        self.log.lock().state().interrupts()
    }

    /// Why something failed. What fails during an interruption fails because
    /// of it, whatever the system says, and is worth another try.
    pub(super) fn reason(&self, error: DeviceError) -> DeviceError {
        if self.is_interrupted() {
            DeviceError::Interrupted
        } else {
            error
        }
    }

    /// Sends the sound where `order` says. The loudspeaker comes last: it is
    /// in place of the others only until the route changes.
    fn send(&self, order: &RouteOrder) -> Result<(), DeviceError> {
        if !order.override_to_speaker {
            self.system.override_to_speaker(false)?;
        }
        self.system.prefer_input(order.input.as_ref())?;
        if order.override_to_speaker {
            self.system.override_to_speaker(true)?;
        }
        Ok(())
    }

    /// The ports now. They are read again when a device went away meanwhile,
    /// and the last reading is as good as it gets: the next poll reads anew.
    fn ports(&self) -> Ports {
        let mut ports = Ports::default();
        for _ in 0..MOST_READINGS {
            let reading = self.log.lock().route.read();
            ports = self.system.ports();
            if self.log.lock().route.complete(reading, &mut ports) {
                break;
            }
        }
        ports
    }

    /// See [`SessionLog::changes`](super::events::SessionLog::changes).
    pub(super) fn changes(&self) -> u64 {
        self.log.lock().changes()
    }

    /// How often the application said something of the activation.
    pub(super) fn words(&self) -> u64 {
        self.log.lock().words()
    }

    /// What a try to open something depends on.
    pub(super) fn surroundings(&self) -> Surroundings {
        let ports = self.ports();
        let listed = ports.devices().devices.into_iter();
        let mut devices: Vec<DeviceId> = listed.map(|device| device.info().id).collect();
        devices.sort();
        Surroundings {
            changes: self.changes(),
            devices,
            used: ports.used(),
        }
    }

    /// Whether the system took the sound from the device the call was sent
    /// to ([`Route::was_taken`](super::route::Route::was_taken)).
    pub(super) fn route_was_taken(&self) -> bool {
        let ports = self.ports();
        self.log.lock().route.was_taken(&ports)
    }
}

/// The router has the session, and so has the backend.
impl<S: SystemSession> CallAudio for Arc<PhoneSession<S>> {
    fn microphone(&self) -> Result<MicrophoneAccess, DeviceError> {
        Ok(self.system.microphone())
    }

    fn devices(&self) -> Result<CallDevices, DeviceError> {
        // Without its category the session lists less. There is a
        // loudspeaker all the same, and the call says what is wrong.
        let _ = self.categorize(&self.turn());
        Ok(self.ports().devices())
    }

    fn state(&self) -> Result<CallState, DeviceError> {
        if self.log.lock().asks_now(Instant::now()) {
            let turn = self.turn();
            if self.log.lock().runs() {
                // A refusal is the answer: it is not over.
                let _ = self.activate(&turn);
            }
        }
        Ok(self.log.lock().state())
    }

    fn begin(&self) -> Result<(), DeviceError> {
        let turn = self.turn();
        self.log.lock().begin();
        let begun = self.activate(&turn);
        if begun.is_err() {
            self.log.lock().end();
        }
        begun
    }

    fn choose(&self, device: &CallDevice) -> Result<(), DeviceError> {
        let mut turn = self.turn();
        let order = self
            .ports()
            .order(device)
            // Without its identifier, which has its name.
            .ok_or_else(|| DeviceError::Backend("the device is gone".to_owned()))?;
        turn.default_to_speaker = order.default_to_speaker;
        self.wake(&turn)?;
        self.log.lock().route.chose(device);
        self.send(&order).map_err(|error| self.reason(error))
    }

    fn end(&self) {
        let _turn = self.turn();
        let gives_back = self.log.lock().end();
        // The next call begins without what this one chose. A refusal changes
        // nothing: the session is given back.
        let _ = self.system.override_to_speaker(false);
        let _ = self.system.prefer_input(None);
        if gives_back {
            self.system.deactivate();
        }
    }
}
