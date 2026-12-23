//! The sound of a phone during a call: what a backend for a phone asks of
//! the system beside its streams, and the rules it follows.
//!
//! A phone has one route at a time. The loudspeaker, the earpiece and each
//! headset come with the microphone that belongs to them, so the user
//! chooses where to listen, and the system chooses the microphone. While a
//! call runs the whole phone is in another mode, which has to end with the
//! call.
//!
//! The phone has something more important to do at times: a telephone call,
//! or a sound that must be heard alone for a moment ([`CallState`]). Then
//! the streams of the room close, and none opens until that has passed.
//!
//! [`CallAudio`] is what the system does, implemented by the application.
//! [`CallRouter`] is what a backend does with it: it begins the call with
//! the first stream, ends it soon after the last (`live`), lists the
//! devices, and closes what an interruption closes.
//! Nothing here opens a stream or knows a system, so it is tested without
//! a phone.

use std::sync::Arc;
use std::time::Duration;

use super::{
    DeviceChoice, DeviceError, DeviceInfo, DeviceList, Direction, StreamHealth, StreamStatus,
};

mod live;

pub use live::CallHold;
use live::{CALL_LINGER, Call};

/// The one microphone of a phone's list: the one of the route.
const MICROPHONE: &str = "microphone";

/// Whether the program may hear the microphone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicrophoneAccess {
    /// It may.
    Granted,
    /// The question is on the screen, or comes there next.
    BeingAsked,
    /// The user said no.
    Refused,
}

/// Whose the sound of the phone is, as the system tells the programs that
/// share it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SoundFocus {
    /// Nobody took it from the call.
    #[default]
    Kept,
    /// Something short is heard over the call, which may go on meanwhile.
    Shared,
    /// Something else is to be heard alone for a while, and the system says
    /// when that is over: a phone that rings, an assistant that listens.
    LostForATime,
    /// Another program has it for good, and nobody says when it ends. The
    /// room goes on: the user chose to hear both.
    LostForGood,
}

/// What the system says of a call beside its devices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CallState {
    /// Whose the sound is.
    pub focus: SoundFocus,
    /// Whether the user is in a telephone call.
    pub telephone_call: bool,
}

impl CallState {
    /// Whether the streams of the call have to be closed meanwhile. Only
    /// what ends by itself counts: the streams open again when it is over,
    /// and nobody would do that for the user after anything else.
    #[must_use]
    pub const fn interrupts(self) -> bool {
        self.telephone_call || matches!(self.focus, SoundFocus::LostForATime)
    }
}

/// What a device of a call is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallDeviceKind {
    /// The loudspeaker of the phone.
    Speaker,
    /// What the user holds to the ear.
    Earpiece,
    /// A headset or headphones on the socket of the phone.
    Wired,
    /// A headset over Bluetooth.
    Bluetooth,
    /// A headset on the USB socket.
    Usb,
    /// A hearing aid.
    HearingAid,
    /// Something else the system offers for a call.
    Other,
}

/// What counts as a headset. Where several are connected and none is in
/// use, the first of this order is taken.
const HEADSETS: [CallDeviceKind; 4] = [
    CallDeviceKind::Bluetooth,
    CallDeviceKind::Wired,
    CallDeviceKind::Usb,
    CallDeviceKind::HearingAid,
];

impl CallDeviceKind {
    /// The first part of the identifier of a device, and the whole of it
    /// for what a phone has once.
    const fn key(self) -> &'static str {
        match self {
            Self::Speaker => "speaker",
            Self::Earpiece => "earpiece",
            Self::Wired => "wired",
            Self::Bluetooth => "bluetooth",
            Self::Usb => "usb",
            Self::HearingAid => "hearing-aid",
            Self::Other => "other",
        }
    }

    /// The name of a device that has none of its own.
    const fn label(self) -> &'static str {
        match self {
            Self::Speaker => "Speaker",
            Self::Earpiece => "Earpiece",
            Self::Wired => "Wired headset",
            Self::Bluetooth => "Bluetooth headset",
            Self::Usb => "USB headset",
            Self::HearingAid => "Hearing aid",
            Self::Other => "Other device",
        }
    }

    /// Whether a phone has at most one of it. Such a device has no name:
    /// the system gives it the one of the phone.
    const fn is_single(self) -> bool {
        matches!(self, Self::Speaker | Self::Earpiece | Self::Wired)
    }
}

/// A device a call can use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallDevice {
    /// The number the system has for it now. Another one after a restart,
    /// or when the device was connected again.
    pub handle: i32,
    /// What it is.
    pub kind: CallDeviceKind,
    /// The name the system has for it.
    pub name: String,
}

impl CallDevice {
    /// The device as a list shows it. Its identifier is the kind and the
    /// name, which both survive a restart; the address of a Bluetooth
    /// device would too, and is left out because identifiers are logged.
    /// Two devices of one kind and one name are one entry.
    #[must_use]
    pub fn info(&self) -> DeviceInfo {
        let name = self.name.trim();
        if self.kind.is_single() || name.is_empty() {
            DeviceInfo::new(self.kind.key(), self.kind.label())
        } else {
            DeviceInfo::new(format!("{}:{name}", self.kind.key()), name)
        }
    }
}

/// The devices a call can use at one moment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallDevices {
    /// The devices, in the order of the system.
    pub devices: Vec<CallDevice>,
    /// The handle of the one a call uses, or would use if it began now and
    /// nobody chose.
    pub current: Option<i32>,
}

impl CallDevices {
    /// The device a call uses unless the user chose one: a headset, the one
    /// in use before any other; without one the loudspeaker. The earpiece
    /// is never taken by itself: a client that shows a room and a stream is
    /// looked at, not held to the ear.
    #[must_use]
    pub fn default_device(&self) -> Option<&CallDevice> {
        let of_kind = |kind| self.devices.iter().find(|device| device.kind == kind);
        self.devices
            .iter()
            .find(|device| Some(device.handle) == self.current && HEADSETS.contains(&device.kind))
            .or_else(|| HEADSETS.into_iter().find_map(of_kind))
            .or_else(|| of_kind(CallDeviceKind::Speaker))
            .or_else(|| of_kind(CallDeviceKind::Other))
    }

    /// The device of a choice.
    fn resolve(&self, choice: &DeviceChoice) -> Result<&CallDevice, DeviceError> {
        match choice {
            DeviceChoice::Default => self
                .default_device()
                .ok_or(DeviceError::NoDevice(Direction::Playback)),
            DeviceChoice::Specific(id) => self
                .devices
                .iter()
                .find(|device| device.info().id == *id)
                .ok_or_else(|| DeviceError::NotFound(id.clone())),
        }
    }

    fn list(&self) -> DeviceList {
        let mut list = DeviceList::default();
        for info in self.devices.iter().map(CallDevice::info) {
            if !list.contains(&info.id) {
                list.devices.push(info);
            }
        }
        list.default = self.default_device().map(|device| device.info().id);
        list
    }
}

/// What the sound system of a phone does for a call beside the streams.
/// It is asked from the thread that owns the devices, except for
/// [`CallAudio::end`], which may come from another one. A `begin`, a
/// `choose` and an `end` never overlap.
pub trait CallAudio: Send + Sync {
    /// Whether the program may hear the microphone. Asks the user when that
    /// was not done in this run of the program.
    fn microphone(&self) -> Result<MicrophoneAccess, DeviceError>;

    /// The devices a call can use now.
    fn devices(&self) -> Result<CallDevices, DeviceError>;

    /// What the system says of the call now. What it says of the sound is
    /// about the call that runs; without one the sound was not asked for.
    fn state(&self) -> Result<CallState, DeviceError>;

    /// Puts the phone into the mode of a call and asks for its sound.
    fn begin(&self) -> Result<(), DeviceError>;

    /// Sends the running call to a device of [`CallAudio::devices`].
    fn choose(&self, device: &CallDevice) -> Result<(), DeviceError>;

    /// Ends what [`CallAudio::begin`] and [`CallAudio::choose`] did. Only
    /// called after a `begin` that worked.
    fn end(&self);
}

/// The devices of a phone and its call, for a backend.
pub struct CallRouter {
    audio: Arc<dyn CallAudio>,
    call: Arc<Call>,
    /// Where playback was last sent: a microphone that opens first in a new
    /// call opens there.
    chosen: DeviceChoice,
}

impl core::fmt::Debug for CallRouter {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CallRouter")
            .field("in_call", &self.call.runs())
            .field("chosen", &self.chosen)
            .finish_non_exhaustive()
    }
}

impl CallRouter {
    /// A router with no call.
    #[must_use]
    pub fn new(audio: impl CallAudio + 'static) -> Self {
        Self::lingering(audio, CALL_LINGER)
    }

    fn lingering(audio: impl CallAudio + 'static, linger: Duration) -> Self {
        let audio: Arc<dyn CallAudio> = Arc::new(audio);
        Self {
            call: Call::new(Arc::clone(&audio), linger),
            audio,
            chosen: DeviceChoice::Default,
        }
    }

    /// The devices of a direction: for playback those the call can use, for
    /// capture the microphone that goes with them.
    ///
    /// The owner of the devices asks for this every
    /// [`DEVICE_POLL_INTERVAL_MS`](super::DEVICE_POLL_INTERVAL_MS) and looks
    /// at its streams next, so an interruption is found here: it breaks the
    /// streams that are open, and the owner closes them.
    pub fn devices(&self, direction: Direction) -> Result<DeviceList, DeviceError> {
        match direction {
            Direction::Playback => {
                if self.call.is_held() && self.interrupted() {
                    self.call.break_streams();
                }
                Ok(self.audio.devices()?.list())
            }
            Direction::Capture => {
                let microphone = microphone();
                Ok(DeviceList {
                    default: Some(microphone.id.clone()),
                    devices: vec![microphone],
                })
            }
        }
    }

    /// Whether something more important has the phone. A phone that does
    /// not say so does not stop the call.
    fn interrupted(&self) -> bool {
        self.audio.state().is_ok_and(CallState::interrupts)
    }

    /// Fails while something more important has the phone. The call that ran
    /// before goes on without a stream as long as somebody asks: the system
    /// tells the end of the interruption only to the call it interrupted.
    fn check_for_an_interruption(&self) -> Result<(), DeviceError> {
        if self.interrupted() {
            self.call.outlast_an_interruption();
            return Err(DeviceError::Interrupted);
        }
        Ok(())
    }

    /// Prepares the opening of a capture stream: fails while the user has
    /// not allowed it or the call is interrupted, and begins the call if
    /// none runs.
    pub fn enter_capture(
        &mut self,
        choice: &DeviceChoice,
    ) -> Result<(DeviceInfo, CallHold), DeviceError> {
        let microphone = microphone();
        if let DeviceChoice::Specific(id) = choice
            && *id != microphone.id
        {
            return Err(DeviceError::NotFound(id.clone()));
        }
        match self.audio.microphone()? {
            MicrophoneAccess::Granted => {}
            MicrophoneAccess::BeingAsked => return Err(DeviceError::NotAnswered),
            MicrophoneAccess::Refused => return Err(DeviceError::NotAllowed),
        }
        self.check_for_an_interruption()?;
        let (hold, begins) = self.call.hold()?;
        if begins && let Ok(device) = self.find(&self.chosen) {
            // A route that is refused is told when playback opens. The
            // microphone is of use on any route.
            let _ = self.audio.choose(&device);
        }
        Ok((microphone, hold))
    }

    /// Prepares the opening of a playback stream: fails while the call is
    /// interrupted, begins it if none runs, and sends it to the device.
    pub fn enter_playback(
        &mut self,
        choice: &DeviceChoice,
    ) -> Result<(DeviceInfo, CallHold), DeviceError> {
        self.check_for_an_interruption()?;
        let device = self.find(choice)?;
        let (hold, _) = self.call.hold()?;
        self.audio.choose(&device)?;
        self.chosen = choice.clone();
        Ok((device.info(), hold))
    }

    /// The device of a choice, as things are now.
    fn find(&self, choice: &DeviceChoice) -> Result<CallDevice, DeviceError> {
        self.audio.devices()?.resolve(choice).cloned()
    }
}

impl Drop for CallRouter {
    fn drop(&mut self) {
        self.call.abandon();
    }
}

fn microphone() -> DeviceInfo {
    DeviceInfo::new(MICROPHONE, "Microphone")
}

#[cfg(test)]
mod interruption_tests;
#[cfg(test)]
mod tests;
