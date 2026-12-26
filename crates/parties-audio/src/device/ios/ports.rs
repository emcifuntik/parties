//! The ports of the audio session, read as the devices of a call.
//!
//! The session lists what can hear, and of what can be heard it names only
//! what is in use (`availableInputs` and `currentRoute` in
//! `AVAudioSession.h`). So the devices of a call are the loudspeaker and the
//! earpiece, which every iPhone has, whatever comes with a microphone, and
//! what else the sound goes to now. Headphones without a microphone cannot be
//! seen while the loudspeaker is used in their place: whoever asks keeps them
//! in mind ([`Ports::headphones`]).
//!
//! The names of the ports go into the list and nowhere else.

use crate::device::DeviceId;
use crate::device::call::{CallDevice, CallDeviceKind, CallDevices};

/// What a port is: the constants `AVAudioSessionPort…` of
/// `AVAudioSessionTypes.h`, as far as the client tells them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Port {
    BuiltInMic,
    BuiltInSpeaker,
    BuiltInReceiver,
    Headphones,
    HeadsetMic,
    BluetoothHfp,
    BluetoothLe,
    BluetoothA2dp,
    AirPlay,
    UsbAudio,
    /// CarPlay, which hears and is heard.
    CarAudio,
    /// Everything else: HDMI, the line of a dock, and what no iPhone has
    /// yet.
    Other,
}

impl Port {
    /// What it is for a call. Nothing: the phone's own microphone, which
    /// belongs to the loudspeaker and the earpiece, and what plays only. A
    /// call cannot use the latter, because the category does not allow it
    /// ([`super::av_session`]).
    const fn kind(self) -> Option<CallDeviceKind> {
        match self {
            Self::BuiltInSpeaker => Some(CallDeviceKind::Speaker),
            Self::BuiltInReceiver => Some(CallDeviceKind::Earpiece),
            Self::Headphones | Self::HeadsetMic => Some(CallDeviceKind::Wired),
            // A car is a hands-free set with a microphone of its own. The
            // earpiece stays beside it, as beside a headset.
            Self::BluetoothHfp | Self::BluetoothLe | Self::CarAudio => {
                Some(CallDeviceKind::Bluetooth)
            }
            Self::UsbAudio => Some(CallDeviceKind::Usb),
            Self::Other => Some(CallDeviceKind::Other),
            Self::BuiltInMic | Self::BluetoothA2dp | Self::AirPlay => None,
        }
    }
}

/// A port with the name the system has for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct NamedPort {
    pub(super) port: Port,
    pub(super) name: String,
}

impl NamedPort {
    /// The device it is for a call. The handle is no part of it yet.
    fn device(&self) -> Option<CallDevice> {
        Some(CallDevice {
            handle: 0,
            kind: self.port.kind()?,
            name: self.name.clone(),
        })
    }

    fn id(&self) -> Option<DeviceId> {
        self.device().map(|device| device.info().id)
    }
}

/// The ports of the session at one moment.
#[derive(Clone, Debug, Default)]
pub(super) struct Ports {
    /// What can hear.
    pub(super) inputs: Vec<NamedPort>,
    /// What is heard now: the outputs of the route.
    pub(super) outputs: Vec<NamedPort>,
    /// Headphones that were in use and are plugged in still.
    pub(super) headphones: Option<NamedPort>,
}

/// How the session is told to use a device: it takes no order for an output,
/// but for the loudspeaker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RouteOrder {
    /// The loudspeaker in place of whatever is connected.
    pub(super) override_to_speaker: bool,
    /// The loudspeaker and not the earpiece while nothing is connected.
    pub(super) default_to_speaker: bool,
    /// The microphone to prefer. None: the system chooses.
    pub(super) input: Option<NamedPort>,
}

impl Ports {
    /// The devices a call can use. A handle is the place in the list, which
    /// holds as long as the list does: a device is found again by its kind
    /// and name ([`Ports::order`]).
    pub(super) fn devices(&self) -> CallDevices {
        let own = |port| NamedPort {
            port,
            name: String::new(),
        };
        let mut devices = own(Port::BuiltInSpeaker).device().into_iter().collect();
        let connected = self
            .inputs
            .iter()
            .chain(&self.headphones)
            .chain(&self.outputs)
            .filter(|named| !matches!(named.port, Port::BuiltInSpeaker | Port::BuiltInReceiver));
        for device in connected.filter_map(NamedPort::device) {
            add(&mut devices, device);
        }
        // What sits in the socket takes the place of the earpiece.
        let plugged_in = devices
            .iter()
            .any(|device| matches!(device.kind, CallDeviceKind::Wired | CallDeviceKind::Usb));
        if !plugged_in {
            devices.extend(own(Port::BuiltInReceiver).device());
        }
        for (handle, device) in (0..).zip(&mut devices) {
            device.handle = handle;
        }
        let used = self.used();
        let current = devices
            .iter()
            .find(|device| Some(device.info().id) == used)
            .map(|device| device.handle);
        CallDevices { devices, current }
    }

    /// The device the sound goes to, or would go to in a call.
    pub(super) fn used(&self) -> Option<DeviceId> {
        let first = self.outputs.first()?;
        if first.port != Port::BluetoothA2dp {
            return first.id();
        }
        // A headset plays music through another port than calls. The one for
        // calls has its name.
        let twin = |input: &&NamedPort| {
            input.port.kind() == Some(CallDeviceKind::Bluetooth) && input.name == first.name
        };
        self.inputs.iter().find(twin)?.id()
    }

    /// How the session is told to use `device`; nothing when it is not there
    /// any more.
    pub(super) fn order(&self, device: &CallDevice) -> Option<RouteOrder> {
        let wanted = device.info().id;
        let here = self.devices();
        let device = here
            .devices
            .iter()
            .find(|device| device.info().id == wanted)?;
        let built_in = |input: &&NamedPort| input.port == Port::BuiltInMic;
        let its_own = |input: &&NamedPort| input.id().as_ref() == Some(&wanted);
        Some(match device.kind {
            CallDeviceKind::Speaker => RouteOrder {
                override_to_speaker: true,
                default_to_speaker: true,
                input: self.inputs.iter().find(built_in).cloned(),
            },
            CallDeviceKind::Earpiece => RouteOrder {
                override_to_speaker: false,
                default_to_speaker: false,
                input: self.inputs.iter().find(built_in).cloned(),
            },
            _ => RouteOrder {
                override_to_speaker: false,
                default_to_speaker: true,
                input: self.inputs.iter().find(its_own).cloned(),
            },
        })
    }
}

/// Adds a device unless the list has it: a headset is an input and an
/// output, and one device.
fn add(devices: &mut Vec<CallDevice>, device: CallDevice) {
    let id = device.info().id;
    if devices.iter().all(|known| known.info().id != id) {
        devices.push(device);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(port: Port, name: &str) -> NamedPort {
        NamedPort {
            port,
            name: name.to_owned(),
        }
    }

    fn ports(inputs: &[(Port, &str)], outputs: &[(Port, &str)]) -> Ports {
        let list = |ports: &[(Port, &str)]| {
            ports
                .iter()
                .map(|&(port, name)| named(port, name))
                .collect()
        };
        Ports {
            inputs: list(inputs),
            outputs: list(outputs),
            headphones: None,
        }
    }

    const MIC: (Port, &str) = (Port::BuiltInMic, "iPhone Microphone");
    const SPEAKER: (Port, &str) = (Port::BuiltInSpeaker, "Speaker");
    const RECEIVER: (Port, &str) = (Port::BuiltInReceiver, "Receiver");
    const BUDS: (Port, &str) = (Port::BluetoothHfp, "Buds");

    fn ids(ports: &Ports) -> Vec<String> {
        let ids = ports.devices().devices.into_iter();
        ids.map(|device| device.info().id.0).collect()
    }

    /// The identifier of the device in use, and of the one a call takes
    /// when nobody chose.
    fn used(ports: &Ports) -> (Option<String>, Option<String>) {
        let devices = ports.devices();
        let current = devices
            .devices
            .iter()
            .find(|device| Some(device.handle) == devices.current);
        let id = |device: &CallDevice| device.info().id.0;
        (current.map(id), devices.default_device().map(id))
    }

    fn said(id: &str) -> Option<String> {
        Some(id.to_owned())
    }

    #[test]
    fn the_ports_of_the_session_are_the_kinds_of_the_client() {
        for (port, kind) in [
            (Port::BuiltInSpeaker, CallDeviceKind::Speaker),
            (Port::BuiltInReceiver, CallDeviceKind::Earpiece),
            (Port::Headphones, CallDeviceKind::Wired),
            (Port::HeadsetMic, CallDeviceKind::Wired),
            (Port::BluetoothHfp, CallDeviceKind::Bluetooth),
            (Port::BluetoothLe, CallDeviceKind::Bluetooth),
            (Port::CarAudio, CallDeviceKind::Bluetooth),
            (Port::UsbAudio, CallDeviceKind::Usb),
            (Port::Other, CallDeviceKind::Other),
        ] {
            assert_eq!(port.kind(), Some(kind), "{port:?}");
        }
        for port in [Port::BuiltInMic, Port::BluetoothA2dp, Port::AirPlay] {
            assert_eq!(port.kind(), None, "{port:?}");
        }
    }

    #[test]
    fn a_phone_with_nothing_connected_has_a_loudspeaker_and_an_earpiece() {
        for (route, current) in [(SPEAKER, "speaker"), (RECEIVER, "earpiece")] {
            let phone = ports(&[MIC], &[route]);
            assert_eq!(ids(&phone), ["speaker", "earpiece"]);
            assert_eq!(used(&phone), (said(current), said("speaker")));
        }
        // Before the session was ever set up it lists nothing.
        let nothing = Ports::default();
        assert_eq!(ids(&nothing), ["speaker", "earpiece"]);
        assert_eq!(used(&nothing), (None, said("speaker")));
    }

    #[test]
    fn a_headset_is_one_device_with_its_microphone() {
        let wired = ports(
            &[MIC, (Port::HeadsetMic, "Headset Microphone")],
            &[(Port::Headphones, "Headphones")],
        );
        assert_eq!(ids(&wired), ["speaker", "wired"], "no earpiece beside it");
        assert_eq!(used(&wired), (said("wired"), said("wired")));

        let buds = ports(&[MIC, BUDS], &[BUDS]);
        assert_eq!(ids(&buds), ["speaker", "bluetooth:Buds", "earpiece"]);
        assert_eq!(
            used(&buds),
            (said("bluetooth:Buds"), said("bluetooth:Buds"))
        );

        let dongle = (Port::UsbAudio, "Dongle");
        let usb = ports(&[MIC, dongle], &[dongle]);
        assert_eq!(ids(&usb), ["speaker", "usb:Dongle"]);
    }

    #[test]
    fn a_headset_that_is_not_in_use_is_offered() {
        let phone = ports(&[MIC, BUDS], &[SPEAKER]);
        assert_eq!(used(&phone), (said("speaker"), said("bluetooth:Buds")));
    }

    #[test]
    fn a_headset_that_plays_music_is_the_one_a_call_would_use() {
        let music = (Port::BluetoothA2dp, "Buds");
        let phone = ports(&[MIC, (Port::BluetoothHfp, "Car"), BUDS], &[music]);
        assert_eq!(phone.used(), Some(DeviceId::new("bluetooth:Buds")));
        assert_eq!(used(&phone).1, said("bluetooth:Buds"));
        // A box that only plays is of no use for a call.
        let phone = ports(&[MIC], &[(Port::BluetoothA2dp, "Box")]);
        assert_eq!(ids(&phone), ["speaker", "earpiece"]);
        assert_eq!(used(&phone), (None, said("speaker")));
    }

    #[test]
    fn headphones_without_a_microphone_stay_while_the_loudspeaker_is_used() {
        let mut phone = ports(&[MIC], &[SPEAKER]);
        phone.headphones = Some(named(Port::Headphones, "Headphones"));
        assert_eq!(ids(&phone), ["speaker", "wired"]);
        assert_eq!(used(&phone), (said("speaker"), said("wired")));
    }

    #[test]
    fn handles_are_places_in_the_list() {
        let devices = ports(&[MIC, BUDS], &[RECEIVER]).devices();
        let handles: Vec<i32> = devices.devices.iter().map(|d| d.handle).collect();
        assert_eq!(handles, [0, 1, 2]);
        assert_eq!(devices.current, Some(2));
    }

    fn order(ports: &Ports, id: &str) -> Option<RouteOrder> {
        let devices = ports.devices().devices;
        let device = devices.iter().find(|device| device.info().id.0 == id)?;
        ports.order(device)
    }

    #[test]
    fn each_device_has_an_order_of_its_own() {
        let phone = ports(&[MIC, BUDS], &[SPEAKER]);
        let of = |override_to_speaker, default_to_speaker, input: Option<(Port, &str)>| {
            Some(RouteOrder {
                override_to_speaker,
                default_to_speaker,
                input: input.map(|(port, name)| named(port, name)),
            })
        };
        assert_eq!(order(&phone, "speaker"), of(true, true, Some(MIC)));
        // With the loudspeaker as the default the earpiece is out of reach.
        assert_eq!(order(&phone, "earpiece"), of(false, false, Some(MIC)));
        assert_eq!(order(&phone, "bluetooth:Buds"), of(false, true, Some(BUDS)));
        // Headphones have no microphone to ask for.
        let phone = ports(&[MIC], &[(Port::Headphones, "Headphones")]);
        assert_eq!(order(&phone, "wired"), of(false, true, None));
    }

    #[test]
    fn a_call_stays_in_the_car() {
        const CAR: (Port, &str) = (Port::CarAudio, "CarPlay");
        let phone = ports(&[MIC, CAR], &[CAR]);
        assert_eq!(ids(&phone), ["speaker", "bluetooth:CarPlay", "earpiece"]);
        assert_eq!(
            used(&phone),
            (said("bluetooth:CarPlay"), said("bluetooth:CarPlay"))
        );
        // Neither the loudspeaker nor the phone's own microphone.
        let order = order(&phone, "bluetooth:CarPlay").expect("the car is there");
        assert!(!order.override_to_speaker);
        assert_eq!(order.input, Some(named(CAR.0, CAR.1)));
    }

    #[test]
    fn a_device_that_went_away_has_no_order() {
        let before = ports(&[MIC, BUDS], &[BUDS]).devices();
        let now = ports(&[MIC], &[SPEAKER]);
        let buds = &before.devices[1];
        assert_eq!(now.order(buds), None);
        // One that has another place now is still found.
        let now = ports(&[(Port::BluetoothHfp, "Car"), BUDS], &[SPEAKER]);
        assert_eq!(
            now.order(buds).and_then(|order| order.input),
            Some(named(BUDS.0, BUDS.1))
        );
    }
}
