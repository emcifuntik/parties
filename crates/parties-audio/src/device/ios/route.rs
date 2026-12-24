//! Where the sound of a call goes, and what is plugged in, as far as one
//! reading of the ports does not tell it alone.
//!
//! # Headphones
//!
//! Headphones without a microphone are seen only while they are heard. They
//! are kept in mind from then on, until a device went away and nothing else
//! can be the one: what comes with a microphone is missing among the inputs
//! afterwards. A device may also go while the ports are read. What was read
//! then is of a phone that is no more, and teaches nothing
//! ([`Route::complete`]).
//!
//! # A route that was taken
//!
//! The system may take the sound from the device the call was sent to. The
//! speakers are then opened again, which sends it there once more. The system
//! wins when it does not follow, and also when it follows and undoes that
//! each time: after [`MOST_RETURNS`] the client stays where the system put the
//! sound, until another device is chosen or the devices are others.

use super::ports::{NamedPort, Port, Ports};
use crate::device::DeviceId;
use crate::device::call::CallDevice;

/// How often the sound is brought back to the same device in one call, with
/// the same devices connected. Each time is a gap in what is heard. Chosen,
/// not measured.
pub(super) const MOST_RETURNS: u32 = 3;

/// How many devices had gone when the ports were asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Reading(u64);

/// What is plugged in, from one reading to the next.
#[derive(Debug, Default)]
struct PluggedIn {
    inputs: Vec<NamedPort>,
    /// Headphones without a microphone, seen in use and not seen to go.
    headphones: Option<NamedPort>,
    /// The devices that went, by the notifications.
    gone: u64,
    /// Those of them the last reading knew of.
    accounted: u64,
    /// The devices with a microphone that the last reading missed first,
    /// before a notification named them.
    missed: u64,
}

/// The device the call was sent to, and whether the sound is still there.
#[derive(Debug, Default)]
struct Target {
    device: Option<DeviceId>,
    /// The route moved since the device was chosen.
    moved: bool,
    /// The device was already told to be taken, and the sound was not seen
    /// on it since. The system insists, and wins.
    told: bool,
    /// How often it was told. See [`MOST_RETURNS`].
    returns: u32,
}

/// See the module documentation.
#[derive(Debug, Default)]
pub(super) struct Route {
    target: Target,
    plugged_in: PluggedIn,
}

impl Route {
    /// The sound goes somewhere else, or may.
    pub(super) const fn moved(&mut self) {
        self.target.moved = true;
    }

    /// The same, because a device went away.
    pub(super) const fn device_gone(&mut self) {
        self.target.moved = true;
        self.plugged_in.gone += 1;
    }

    /// The ports are read now.
    pub(super) const fn read(&self) -> Reading {
        Reading(self.plugged_in.gone)
    }

    /// Learns from the ports that were read, and adds the headphones that
    /// cannot be seen while the loudspeaker is used in their place. Whether
    /// the reading counts: not when a device went away meanwhile.
    pub(super) fn complete(&mut self, reading: Reading, ports: &mut Ports) -> bool {
        let known = &mut self.plugged_in;
        if reading.0 != known.gone {
            return false;
        }
        let same = |a: &[NamedPort], b: &[NamedPort]| a.iter().all(|port| b.contains(port));
        let others = !same(&known.inputs, &ports.inputs) || !same(&ports.inputs, &known.inputs);
        let before = known.headphones.clone();

        let missing = known.missing(&ports.inputs);
        let gone = known.gone - known.accounted;
        if gone > missing + known.missed {
            known.headphones = None;
        }
        known.missed = missing.saturating_sub(gone);
        known.accounted = known.gone;
        known.inputs.clone_from(&ports.inputs);

        // With the earpiece in use none are plugged in.
        let used = |port| ports.outputs.iter().find(|output| output.port == port);
        let headphones = used(Port::Headphones);
        if headphones.is_some() || used(Port::BuiltInReceiver).is_some() {
            known.headphones = headphones.cloned();
        }
        if others || known.headphones != before {
            self.target.returns = 0;
        }
        ports.headphones.clone_from(&known.headphones);
        true
    }

    /// The call is sent to a device.
    pub(super) fn chose(&mut self, device: &CallDevice) {
        let id = Some(device.info().id);
        if self.target.device == id {
            self.target.moved = false;
        } else {
            self.target = Target {
                device: id,
                ..Target::default()
            };
        }
    }

    /// The call is over. What is plugged in stays.
    pub(super) fn end(&mut self) {
        self.target = Target::default();
    }

    /// Whether the system took the sound from the device the call was sent
    /// to, although that is still there: a headset was connected, or the
    /// loudspeaker in its place ended with a change of the route. Told once,
    /// until the sound was seen on the device again, and no more than
    /// [`MOST_RETURNS`] times.
    pub(super) fn was_taken(&mut self, ports: &Ports) -> bool {
        let target = &mut self.target;
        let Some(device) = &target.device else {
            return false;
        };
        let used = ports.used();
        if used.as_ref() == Some(device) {
            target.moved = false;
            target.told = false;
            return false;
        }
        // Without a route, or with a device that went away, the lists say
        // what happens.
        let there = ports.devices().devices;
        let still_there = there.iter().any(|listed| listed.info().id == *device);
        let insists = target.told || target.returns >= MOST_RETURNS;
        let taken = target.moved && !insists && used.is_some() && still_there;
        if taken {
            target.moved = false;
            target.told = true;
            target.returns += 1;
        }
        taken
    }
}

impl PluggedIn {
    /// How many devices with a microphone are no longer among `inputs`. The
    /// microphone of a headset in the socket goes with its headphones, and
    /// is no other device.
    fn missing(&self, inputs: &[NamedPort]) -> u64 {
        let another = |input: &&NamedPort| {
            !matches!(input.port, Port::BuiltInMic | Port::HeadsetMic) && !inputs.contains(input)
        };
        self.inputs.iter().filter(another).count() as u64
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

    fn speaker() -> NamedPort {
        named(Port::BuiltInSpeaker, "Speaker")
    }

    fn headphones() -> NamedPort {
        named(Port::Headphones, "Headphones")
    }

    fn buds() -> NamedPort {
        named(Port::BluetoothHfp, "Buds")
    }

    /// The ports of a phone with these microphones besides its own, whose
    /// sound goes to `output`.
    fn heard_from(output: NamedPort, inputs: &[NamedPort]) -> Ports {
        let mut all = vec![named(Port::BuiltInMic, "Mic")];
        all.extend_from_slice(inputs);
        Ports {
            inputs: all,
            outputs: vec![output],
            headphones: None,
        }
    }

    /// Reads the ports, undisturbed: whether headphones are plugged in.
    fn read(route: &mut Route, mut ports: Ports) -> bool {
        let reading = route.read();
        assert!(route.complete(reading, &mut ports));
        ports.headphones.is_some()
    }

    /// Sends the call to a device of `ports`.
    fn choose(route: &mut Route, ports: &Ports, id: &str) {
        let devices = ports.devices().devices;
        let device = devices.iter().find(|device| device.info().id.0 == id);
        route.chose(device.expect("the device is listed"));
    }

    #[test]
    fn a_headset_that_takes_the_sound_from_the_chosen_loudspeaker_is_told_once() {
        let mut route = Route::default();
        let on_speaker = heard_from(speaker(), &[buds()]);
        let on_buds = heard_from(buds(), &[buds()]);
        choose(&mut route, &on_speaker, "speaker");
        assert!(!route.was_taken(&on_speaker));
        route.moved();
        assert!(route.was_taken(&on_buds));
        assert!(!route.was_taken(&on_buds));
        // The owner opens the stream again and sends it there once more. The
        // system does not follow: no loop.
        for _ in 0..3 {
            choose(&mut route, &on_buds, "speaker");
            route.moved();
            assert!(!route.was_taken(&on_buds));
        }
        // It did follow, and the next headset is another matter.
        assert!(!route.was_taken(&on_speaker));
        route.moved();
        assert!(route.was_taken(&on_buds));
    }

    /// How often the sound is brought back to the loudspeaker by a system
    /// that follows, and takes it away again each time.
    fn returns(route: &mut Route) -> u32 {
        let on_speaker = heard_from(speaker(), &[buds()]);
        let on_buds = heard_from(buds(), &[buds()]);
        let mut returns = 0;
        for _ in 0..10 {
            choose(route, &on_buds, "speaker");
            assert!(!read(route, on_speaker.clone()));
            assert!(!route.was_taken(&on_speaker));
            route.moved();
            assert!(!read(route, on_buds.clone()));
            returns += u32::from(route.was_taken(&on_buds));
        }
        returns
    }

    #[test]
    fn a_system_that_follows_and_undoes_it_each_time_wins_in_the_end() {
        let mut route = Route::default();
        assert_eq!(returns(&mut route), MOST_RETURNS);
        assert_eq!(returns(&mut route), 0);
        // Another device was chosen since.
        let here = heard_from(buds(), &[buds()]);
        choose(&mut route, &here, "bluetooth:Buds");
        assert_eq!(returns(&mut route), MOST_RETURNS);
        // Another one was connected, and went.
        let more = heard_from(buds(), &[buds(), named(Port::UsbAudio, "Dongle")]);
        read(&mut route, more);
        assert_eq!(returns(&mut route), MOST_RETURNS);
        // Headphones too, although they are no input.
        read(&mut route, heard_from(headphones(), &[buds()]));
        route.device_gone();
        assert_eq!(returns(&mut route), MOST_RETURNS);
        // Another call.
        route.end();
        assert_eq!(returns(&mut route), MOST_RETURNS);
        assert_eq!(returns(&mut route), 0);
    }

    #[test]
    fn a_route_that_did_not_arrive_yet_was_not_taken() {
        let mut route = Route::default();
        let on_speaker = heard_from(speaker(), &[buds()]);
        // A headset takes a second to connect. Nothing was told meanwhile.
        choose(&mut route, &on_speaker, "bluetooth:Buds");
        assert!(!route.was_taken(&on_speaker));
    }

    #[test]
    fn a_device_that_went_away_is_left_to_the_lists() {
        let mut route = Route::default();
        choose(&mut route, &heard_from(buds(), &[buds()]), "bluetooth:Buds");
        route.device_gone();
        assert!(!route.was_taken(&heard_from(speaker(), &[])));
        // Neither is a moment without any route.
        let mut nowhere = heard_from(speaker(), &[buds()]);
        nowhere.outputs.clear();
        assert!(!route.was_taken(&nowhere));
    }

    #[test]
    fn headphones_are_known_until_they_are_unplugged() {
        let mut route = Route::default();
        assert!(!read(&mut route, heard_from(speaker(), &[])));
        assert!(read(&mut route, heard_from(headphones(), &[])));
        assert!(read(&mut route, heard_from(speaker(), &[])));
        route.device_gone();
        assert!(!read(&mut route, heard_from(speaker(), &[])));
        // The earpiece is only heard with the socket empty.
        assert!(read(&mut route, heard_from(headphones(), &[])));
        let receiver = named(Port::BuiltInReceiver, "Receiver");
        assert!(!read(&mut route, heard_from(receiver, &[])));
        assert!(!read(&mut route, heard_from(speaker(), &[])));
    }

    #[test]
    fn headphones_that_go_while_the_ports_are_read_are_not_remembered() {
        let mut route = Route::default();
        let reading = route.read();
        let mut ports = heard_from(headphones(), &[]);
        route.device_gone();
        assert!(!route.complete(reading, &mut ports), "it is an old one");
        assert!(!read(&mut route, heard_from(speaker(), &[])));
        // Neither are those that were known before.
        assert!(read(&mut route, heard_from(headphones(), &[])));
        let reading = route.read();
        route.device_gone();
        assert!(!route.complete(reading, &mut heard_from(headphones(), &[])));
        assert!(!read(&mut route, heard_from(speaker(), &[])));
    }

    #[test]
    fn another_device_that_goes_does_not_take_the_headphones_with_it() {
        let mut route = Route::default();
        let dongle = || named(Port::UsbAudio, "Dongle");
        assert!(read(
            &mut route,
            heard_from(headphones(), &[buds(), dongle()])
        ));
        route.device_gone();
        assert!(read(&mut route, heard_from(speaker(), &[dongle()])));
        // One that is missed before the notification comes.
        assert!(read(&mut route, heard_from(speaker(), &[])));
        route.device_gone();
        assert!(read(&mut route, heard_from(speaker(), &[])));
        // Now it can only be the headphones.
        route.device_gone();
        assert!(!read(&mut route, heard_from(speaker(), &[])));
    }

    #[test]
    fn headphones_that_go_with_something_else_are_gone() {
        let mut route = Route::default();
        let microphone = named(Port::HeadsetMic, "Headset Microphone");
        // Their own microphone.
        assert!(read(&mut route, heard_from(headphones(), &[microphone])));
        route.device_gone();
        assert!(!read(&mut route, heard_from(speaker(), &[])));
        // Another device at the same moment.
        assert!(read(&mut route, heard_from(headphones(), &[buds()])));
        route.device_gone();
        route.device_gone();
        assert!(!read(&mut route, heard_from(speaker(), &[])));
        // One that was missed long ago.
        assert!(read(&mut route, heard_from(headphones(), &[buds()])));
        assert!(read(&mut route, heard_from(speaker(), &[])));
        assert!(read(&mut route, heard_from(speaker(), &[])));
        route.device_gone();
        assert!(!read(&mut route, heard_from(speaker(), &[])));
    }
}
