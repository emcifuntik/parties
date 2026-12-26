//! The audio session of iOS, and what it tells: `AVAudioSession`.
//!
//! The session is one for the whole program and may be asked from any
//! thread. The names of the devices are read here into the list of the user
//! and go nowhere else: an error says what was asked and the code, never the
//! text the system has for it.
//!
//! Asking for something may take the system a while (`setActive` waits for
//! it, says `AVAudioSession.h`), so this is never done on the main thread,
//! which draws.

#![allow(unsafe_code)]

use core::ptr::NonNull;
use std::sync::Arc;
use std::time::Instant;

use block2::RcBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_avf_audio::{
    AVAudioSession, AVAudioSessionCategoryOptions, AVAudioSessionCategoryPlayAndRecord,
    AVAudioSessionInterruptionNotification, AVAudioSessionInterruptionTypeKey,
    AVAudioSessionMediaServicesWereLostNotification,
    AVAudioSessionMediaServicesWereResetNotification, AVAudioSessionModeVoiceChat,
    AVAudioSessionPortAirPlay, AVAudioSessionPortBluetoothA2DP, AVAudioSessionPortBluetoothHFP,
    AVAudioSessionPortBluetoothLE, AVAudioSessionPortBuiltInMic, AVAudioSessionPortBuiltInReceiver,
    AVAudioSessionPortBuiltInSpeaker, AVAudioSessionPortCarAudio, AVAudioSessionPortDescription,
    AVAudioSessionPortHeadphones, AVAudioSessionPortHeadsetMic, AVAudioSessionPortOverride,
    AVAudioSessionPortUSBAudio, AVAudioSessionRouteChangeNotification,
    AVAudioSessionRouteChangeReasonKey, AVAudioSessionSetActiveOptions,
};
use objc2_foundation::{
    NSArray, NSError, NSNotification, NSNotificationCenter, NSNumber, NSString,
};

use super::OnAnswer;
use super::events::{Event, SharedLog};
use super::ports::{NamedPort, Port, Ports};
use super::refusal::refusal;
use super::session::SystemSession;
use crate::constants::{FRAME_SIZE, SAMPLE_RATE};
use crate::device::call::MicrophoneAccess;
use crate::device::{DeviceError, permission};

/// The session of the program.
fn session() -> Retained<AVAudioSession> {
    // SAFETY: it takes nothing, and may come from any thread.
    unsafe { AVAudioSession::sharedInstance() }
}

/// The rate of the hardware.
pub(super) fn sample_rate() -> f64 {
    // SAFETY: a number is read; the class may be asked from any thread.
    autoreleasepool(|_| unsafe { session().sampleRate() })
}

/// How long a period of the hardware is.
pub(super) fn io_buffer_seconds() -> f64 {
    // SAFETY: as above.
    autoreleasepool(|_| unsafe { session().IOBufferDuration() })
}

/// A refusal of the session: what was asked, and the code.
fn checked(what: &str, answer: Result<(), Retained<NSError>>) -> Result<(), DeviceError> {
    answer.map_err(|error| refusal(what, error.code() as i64))
}

/// The session as the backend asks it. Dropped, nothing listens to its
/// notifications any more.
pub(super) struct AvSession {
    _observers: Observers,
    microphone_answered: OnAnswer,
}

impl AvSession {
    /// Listens to the session from now on, and writes to `log`.
    pub(super) fn new(log: SharedLog, microphone_answered: OnAnswer) -> Self {
        Self {
            _observers: autoreleasepool(|_| Observers::new(log)),
            microphone_answered,
        }
    }
}

fn port_of(kind: &NSString) -> Port {
    // SAFETY: constants of the framework, which are there as long as the
    // program is.
    let known = unsafe {
        [
            (AVAudioSessionPortBuiltInMic, Port::BuiltInMic),
            (AVAudioSessionPortBuiltInSpeaker, Port::BuiltInSpeaker),
            (AVAudioSessionPortBuiltInReceiver, Port::BuiltInReceiver),
            (AVAudioSessionPortHeadphones, Port::Headphones),
            (AVAudioSessionPortHeadsetMic, Port::HeadsetMic),
            (AVAudioSessionPortBluetoothHFP, Port::BluetoothHfp),
            (AVAudioSessionPortBluetoothLE, Port::BluetoothLe),
            (AVAudioSessionPortBluetoothA2DP, Port::BluetoothA2dp),
            (AVAudioSessionPortAirPlay, Port::AirPlay),
            (AVAudioSessionPortUSBAudio, Port::UsbAudio),
            (AVAudioSessionPortCarAudio, Port::CarAudio),
        ]
    };
    known
        .into_iter()
        .find(|(name, _)| name.is_some_and(|name| name == kind))
        .map_or(Port::Other, |(_, port)| port)
}

fn named(port: &AVAudioSessionPortDescription) -> NamedPort {
    // SAFETY: both only read the description, which nobody changes.
    let (kind, name) = unsafe { (port.portType(), port.portName()) };
    NamedPort {
        port: port_of(&kind),
        name: name.to_string(),
    }
}

fn all_named(ports: &NSArray<AVAudioSessionPortDescription>) -> Vec<NamedPort> {
    ports.iter().map(|port| named(&port)).collect()
}

fn available_inputs() -> Option<Retained<NSArray<AVAudioSessionPortDescription>>> {
    // SAFETY: the session may be asked from any thread, and gives a list of
    // its own.
    unsafe { session().availableInputs() }
}

impl SystemSession for AvSession {
    fn microphone(&self) -> MicrophoneAccess {
        let answered = Arc::clone(&self.microphone_answered);
        autoreleasepool(|_| permission::access(move || answered()))
    }

    fn set_category(&self, default_to_speaker: bool) -> Result<(), DeviceError> {
        // A headset with the profile for calls. The profile for music has no
        // microphone, and `AVAudioSessionTypes.h` lets nothing mix with the
        // mode of a call.
        let mut options = AVAudioSessionCategoryOptions::AllowBluetoothHFP;
        if default_to_speaker {
            options |= AVAudioSessionCategoryOptions::DefaultToSpeaker;
        }
        // SAFETY: constants of the framework.
        let names = unsafe {
            (
                AVAudioSessionCategoryPlayAndRecord,
                AVAudioSessionModeVoiceChat,
            )
        };
        let (Some(category), Some(mode)) = names else {
            return Err(DeviceError::Backend("there is no category".to_owned()));
        };
        autoreleasepool(|_| {
            // SAFETY: the options are those of the category.
            let set = unsafe { session().setCategory_mode_options_error(category, mode, options) };
            checked("setting the audio category", set)
        })
    }

    fn wish(&self) {
        autoreleasepool(|_| {
            let session = session();
            let rate = f64::from(SAMPLE_RATE);
            // No header says that they have to come before the activation. The
            // last: a headset that goes away moves the sound, and does not end
            // the call.
            // SAFETY: numbers in the units the methods take.
            unsafe {
                let _ = session.setPreferredSampleRate_error(rate);
                let _ = session.setPreferredIOBufferDuration_error(FRAME_SIZE as f64 / rate);
                let _ = session.setPrefersInterruptionOnRouteDisconnect_error(false);
            }
        });
    }

    fn activate(&self) -> Result<(), DeviceError> {
        autoreleasepool(|_| {
            // SAFETY: the session may be activated from any thread.
            let set = unsafe { session().setActive_error(true) };
            checked("activating the audio session", set)
        })
    }

    fn deactivate(&self) {
        let tell_others = AVAudioSessionSetActiveOptions::NotifyOthersOnDeactivation;
        let given_back = autoreleasepool(|_| {
            // SAFETY: the option is one of the deactivation.
            let set = unsafe { session().setActive_withOptions_error(false, tell_others) };
            checked("giving the audio session back", set)
        });
        if let Err(error) = given_back {
            tracing::warn!(%error, "the call ended, and the audio session did not");
        }
    }

    fn prefer_input(&self, input: Option<&NamedPort>) -> Result<(), DeviceError> {
        autoreleasepool(|_| {
            let port = input.and_then(|wanted| {
                let inputs = available_inputs()?;
                inputs.iter().find(|port| named(port) == *wanted)
            });
            if input.is_some() && port.is_none() {
                return Err(DeviceError::Backend("the headset is gone".to_owned()));
            }
            // SAFETY: the port is one the session listed.
            let set = unsafe { session().setPreferredInput_error(port.as_deref()) };
            checked("choosing the microphone", set)
        })
    }

    fn override_to_speaker(&self, on: bool) -> Result<(), DeviceError> {
        let port = if on {
            AVAudioSessionPortOverride::Speaker
        } else {
            AVAudioSessionPortOverride::None
        };
        autoreleasepool(|_| {
            // SAFETY: a value of the enumeration.
            let set = unsafe { session().overrideOutputAudioPort_error(port) };
            checked("choosing the loudspeaker", set)
        })
    }

    fn ports(&self) -> Ports {
        autoreleasepool(|_| {
            // SAFETY: the session may be asked from any thread, and gives a
            // description that nobody changes.
            let outputs = unsafe { session().currentRoute().outputs() };
            Ports {
                inputs: available_inputs().map_or_else(Vec::new, |inputs| all_named(&inputs)),
                outputs: all_named(&outputs),
                headphones: None,
            }
        })
    }
}

/// The number a notification has under `key`.
fn number(notification: &NSNotification, key: Option<&NSString>) -> Option<usize> {
    let value = notification.userInfo()?.objectForKey(key?)?;
    Some(value.downcast::<NSNumber>().ok()?.unsignedIntegerValue())
}

fn interruption(notification: &NSNotification) -> Option<Event> {
    // SAFETY: a constant of the framework.
    let key = unsafe { AVAudioSessionInterruptionTypeKey };
    Event::of_interruption(number(notification, key)?)
}

fn route(notification: &NSNotification) -> Option<Event> {
    // SAFETY: a constant of the framework.
    let key = unsafe { AVAudioSessionRouteChangeReasonKey };
    // Without a reason it is one that is not known.
    Event::of_route(number(notification, key).unwrap_or(0))
}

/// What listens to the notifications of the session, as long as this lives.
struct Observers(Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>);

// SAFETY: the observers are only kept, and handed to the notification centre
// when they are taken away. `NSNotificationCenter` may be used from any
// thread, and what it gave out is used for nothing else.
unsafe impl Send for Observers {}
// SAFETY: as above. Nothing can be done with them through a reference.
unsafe impl Sync for Observers {}

impl Observers {
    fn new(log: SharedLog) -> Self {
        // SAFETY: constants of the framework.
        let (interruptions, routes, lost, reset) = unsafe {
            (
                AVAudioSessionInterruptionNotification,
                AVAudioSessionRouteChangeNotification,
                AVAudioSessionMediaServicesWereLostNotification,
                AVAudioSessionMediaServicesWereResetNotification,
            )
        };
        Self(vec![
            observe(interruptions, log.clone(), interruption),
            observe(routes, log.clone(), route),
            observe(lost, log.clone(), |_| Some(Event::ServicesLost)),
            observe(reset, log, |_| Some(Event::ServicesReset)),
        ])
    }
}

/// Writes what `read` makes of each notification of this name to `log`.
fn observe(
    name: Option<&NSString>,
    log: SharedLog,
    read: fn(&NSNotification) -> Option<Event>,
) -> Retained<ProtocolObject<dyn NSObjectProtocol>> {
    let block = RcBlock::new(move |notification: NonNull<NSNotification>| {
        // SAFETY: the centre passes a notification that lives through the
        // call.
        let notification = unsafe { notification.as_ref() };
        if let Some(event) = read(notification) {
            log.lock().note(event, Instant::now());
        }
    });
    let object = session();
    // SAFETY: the object is the one that posts these notifications. Without a
    // queue the block runs on the thread that posts, which may be any: it
    // holds the log alone, which is `Send` and `Sync`, and a function. The
    // centre keeps its own reference to it.
    unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            name,
            Some(&object),
            None,
            &block,
        )
    }
}

impl Drop for Observers {
    fn drop(&mut self) {
        autoreleasepool(|_| {
            let center = NSNotificationCenter::defaultCenter();
            for observer in &self.0 {
                // SAFETY: it is what the centre gave for the observer.
                unsafe { center.removeObserver(observer.as_ref()) };
            }
        });
    }
}
