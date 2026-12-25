//! The backend under the manager of the devices, on a phone that is only a
//! note of what was done to it: the way of a client through a call.

use std::time::Instant;

use super::events::Event;
use super::fake::Phone;
use super::ports::{NamedPort, Port};
use super::*;
use crate::device::call::MicrophoneAccess;
use crate::device::manager::{DeviceManager, DeviceNotice, Switch};
use crate::device::{AudioBackend, DeviceEvent, DeviceId};

mod activation;

impl AudioBackend for PhoneBackend<Phone, Phone> {
    fn devices(&self, direction: Direction) -> Result<DeviceList, DeviceError> {
        Self::devices(self, direction)
    }

    fn open_capture(&mut self, choice: &DeviceChoice) -> Result<CaptureStream, DeviceError> {
        Self::open_capture(self, choice)
    }

    fn open_playback(&mut self, choice: &DeviceChoice) -> Result<PlaybackStream, DeviceError> {
        Self::open_playback(self, choice)
    }

    fn has_news(&self) -> bool {
        Self::has_news(self)
    }
}

/// The devices of the client, and the phone under them.
struct Client {
    devices: DeviceManager<PhoneBackend<Phone, Phone>>,
    phone: Phone,
    /// Where the application says that it came to the front.
    front: Front,
}

impl Client {
    fn new() -> Self {
        let phone = Phone::new();
        let front = Front::default();
        phone.world().log = SharedLog::new(front.clone());
        phone.world().needs_session = true;
        let log = phone.world().log.clone();
        let backend = PhoneBackend::new(phone.clone(), log, phone.clone());
        let mut devices = DeviceManager::new(backend);
        devices.start().expect("nothing is open yet");
        Self {
            devices,
            phone,
            front,
        }
    }

    /// A client in a room: it listens and talks.
    fn in_a_room() -> Self {
        let mut client = Self::new();
        assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
        assert_eq!(client.talk(), Ok(()));
        assert_eq!(client.poll(), []);
        client.phone.done();
        client
    }

    fn talk(&mut self) -> Result<(), DeviceError> {
        self.devices.close(Direction::Capture);
        answer(self.devices.switch_capture(DeviceChoice::Default))
    }

    fn listen(&mut self, choice: &DeviceChoice) -> Result<(), DeviceError> {
        self.devices.close(Direction::Playback);
        answer(self.devices.switch_playback(choice.clone()))
    }

    fn notices(&mut self) -> Vec<DeviceNotice> {
        self.phone.period();
        let mut notices = Vec::new();
        self.devices.poll(&mut notices);
        notices
    }

    /// The streams that broke since the last poll.
    fn poll(&mut self) -> Vec<Direction> {
        let broken = self
            .notices()
            .into_iter()
            .filter_map(|notice| match notice {
                DeviceNotice::StreamBroken { direction, .. } => Some(direction),
                _ => None,
            });
        broken.collect()
    }

    /// A notification that comes at this moment.
    fn told(&self, event: Event) {
        self.told_at(event, Instant::now());
    }

    fn told_at(&self, event: Event, at: Instant) {
        self.phone.world().log.lock().note(event, at);
    }

    fn runs(&self) -> bool {
        self.phone.world().runs
    }
}

fn answer<E>(switch: Switch<E>) -> Result<(), DeviceError> {
    match switch {
        Switch::Switched(_) => Ok(()),
        Switch::Rejected(error) => Err(error),
        _ => panic!("the stream was closed before"),
    }
}

const BOTH: [Direction; 2] = [Direction::Capture, Direction::Playback];

fn specific(id: &str) -> DeviceChoice {
    DeviceChoice::Specific(DeviceId::new(id))
}

fn buds() -> NamedPort {
    NamedPort {
        port: Port::BluetoothHfp,
        name: "Buds".to_owned(),
    }
}

#[test]
fn a_client_that_listens_is_never_asked_for_the_microphone() {
    let mut client = Client::new();
    client.phone.world().access = Some(MicrophoneAccess::Refused);
    assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
    assert_eq!(client.poll(), []);
    assert_eq!(
        client.phone.done(),
        ["category", "activate", "make", "deaf", "start"]
    );
    // It is asked when it wants to talk, and hears on when it may not.
    assert_eq!(client.talk(), Err(DeviceError::NotAllowed));
    assert_eq!(client.phone.done(), ["ask"]);
    assert!(client.runs());
}

#[test]
fn the_permission_comes_first_and_the_unit_last() {
    let mut client = Client::new();
    client.phone.world().access = Some(MicrophoneAccess::BeingAsked);
    assert_eq!(client.talk(), Err(DeviceError::NotAnswered));
    assert_eq!(client.phone.done(), ["ask"]);
    client.phone.world().access = None;
    assert_eq!(client.talk(), Ok(()));
    assert_eq!(
        client.phone.done(),
        ["ask", "category", "activate", "make", "hears", "start"]
    );
}

#[test]
fn the_session_is_given_back_after_the_unit() {
    let mut client = Client::in_a_room();
    client.devices.close(Direction::Capture);
    client.devices.close(Direction::Playback);
    let done = client.phone.done();
    assert_eq!(done, ["stop", "deaf", "start", "stop", "gone"]);
    drop(client.devices);
    assert_eq!(client.phone.done(), ["deactivate"]);
}

#[test]
fn an_interruption_closes_the_streams_until_its_end() {
    let mut client = Client::in_a_room();
    client.phone.world().active = false;
    client.told(Event::InterruptionBegan);
    assert_eq!(client.poll(), BOTH);
    assert_eq!(client.phone.done(), ["stop", "gone"]);
    for _ in 0..3 {
        assert_eq!(client.talk(), Err(DeviceError::Interrupted));
        let listens = client.listen(&DeviceChoice::Default);
        assert_eq!(listens, Err(DeviceError::Interrupted));
    }
    assert!(!client.phone.done().contains(&"activate"));

    client.told(Event::InterruptionEnded);
    assert_eq!(client.talk(), Ok(()));
    assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
    assert_eq!(client.poll(), []);
    assert!(client.runs());
    // The microphone was first, and activated the session.
    assert_eq!(
        client.phone.done(),
        ["ask", "activate", "make", "hears", "start"]
    );
}

#[test]
fn an_interruption_between_two_polls_is_not_missed() {
    let mut client = Client::in_a_room();
    // The unit does not say that the system stopped it.
    client.phone.world().active = false;
    client.told(Event::InterruptionBegan);
    client.told(Event::InterruptionEnded);
    assert_eq!(client.poll(), BOTH);
    assert_eq!(client.talk(), Ok(()));
    assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
    assert_eq!(client.poll(), []);
    assert!(client.phone.world().active);
}

#[test]
fn an_interruption_whose_end_is_never_told_does_not_last_for_ever() {
    let mut client = Client::in_a_room();
    let long_ago = Instant::now()
        .checked_sub(events::ASK_AGAIN)
        .expect("the clock is that old");
    client.phone.world().active = false;
    client.phone.world().held = Some(DeviceError::Interrupted);
    client.told_at(Event::InterruptionBegan, long_ago);
    // It asks, and is refused: that is no end.
    assert_eq!(client.poll(), BOTH);
    assert!(client.phone.done().contains(&"activate"));
    assert_eq!(client.talk(), Err(DeviceError::Interrupted));
    assert_eq!(client.phone.done(), ["ask"], "not again at once");
    // The next time nobody else has the sound.
    client.phone.world().held = None;
    client.told_at(Event::InterruptionBegan, long_ago);
    assert_eq!(client.talk(), Ok(()));
    assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
    assert_eq!(client.poll(), []);
}

#[test]
fn a_unit_that_fails_during_an_interruption_is_worth_another_try() {
    for listens in [true, false] {
        let mut client = Client::new();
        if listens {
            assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
        }
        // It comes while the unit is started, and before the next poll.
        client.phone.world().interrupts_on_start = true;
        let talks = client.talk();
        if listens {
            // The unit started again for the speakers, as the microphone
            // opened.
            assert_eq!(talks, Err(DeviceError::Interrupted));
            assert_eq!(client.poll(), [Direction::Playback]);
        } else {
            assert_eq!(talks, Ok(()), "open, and broken");
            assert_eq!(client.poll(), [Direction::Capture]);
        }
        assert_eq!(client.talk(), Err(DeviceError::Interrupted));
        client.told(Event::InterruptionEnded);
        assert_eq!(client.talk(), Ok(()));
        assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
        assert_eq!(client.poll(), []);
    }
}

#[test]
fn a_call_that_cannot_begin_is_tried_again() {
    let mut client = Client::new();
    client.phone.world().held = Some(DeviceError::Interrupted);
    for _ in 0..2 {
        let error = client.listen(&DeviceChoice::Default).expect_err("held");
        assert!(error.may_pass());
        assert_eq!(client.talk(), Err(DeviceError::Interrupted));
        assert_eq!(client.phone.world().units, 0);
    }
    client.phone.world().held = None;
    assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
    assert!(client.runs());
}

#[test]
fn media_services_that_start_anew_get_everything_anew() {
    for lost_was_told in [true, false] {
        let mut client = Client::in_a_room();
        if lost_was_told {
            client.told(Event::ServicesLost);
            assert_eq!(client.poll(), BOTH);
            assert_eq!(client.talk(), Err(DeviceError::Interrupted));
        }
        client.phone.done();
        client.told(Event::ServicesReset);
        client.phone.world().active = false;
        if !lost_was_told {
            assert_eq!(client.poll(), BOTH);
        }
        assert_eq!(client.talk(), Ok(()));
        assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
        assert_eq!(client.poll(), []);
        let done = client.phone.done();
        let from_the_category = done.iter().skip_while(|&&step| step != "category");
        let steps: Vec<_> = from_the_category.copied().collect();
        let sets_up = ["activate", "make", "hears", "start"];
        assert!(steps.ends_with(&sets_up), "{done:?}");
    }
}

#[test]
fn a_session_that_lost_the_sound_without_a_word_is_activated_again() {
    let mut client = Client::in_a_room();
    // The unit stops, and no notification says why.
    client.phone.world().active = false;
    client.phone.world().stops_by_itself = true;
    client.poll();
    assert_eq!(client.poll(), []);
    client.phone.world().stops_by_itself = false;
    client.phone.done();
    // The unit is set up again and does not start, until the session is
    // active.
    assert_eq!(client.talk(), Ok(()));
    let done = client.phone.done();
    assert_eq!(done, ["ask", "make", "hears", "activate", "start"]);
}

#[test]
fn a_microphone_that_finds_the_session_asleep_wakes_it() {
    let mut client = Client::new();
    assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
    client.phone.world().active = false;
    client.phone.done();
    // The unit does not start again with its input on, and does once the
    // session is active.
    assert_eq!(client.talk(), Ok(()));
    let done = client.phone.done();
    assert!(done.ends_with(&["activate", "make", "hears", "start"]));
    assert_eq!(client.poll(), [Direction::Playback]);
    assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
    assert_eq!(client.poll(), []);
}

#[test]
fn a_headset_that_is_connected_takes_the_call_and_nothing_loops() {
    let mut client = Client::in_a_room();
    assert_eq!(client.listen(&specific("speaker")), Ok(()));
    // The system sends the sound to a headset that comes.
    {
        let mut world = client.phone.world();
        world.headset = Some(buds());
        world.on_speaker = false;
        world.preferred = None;
    }
    client.told(Event::RouteMoved);
    client.phone.done();
    // The user chose the loudspeaker, so only the speakers open again.
    assert_eq!(client.poll(), [Direction::Playback]);
    assert_eq!(client.listen(&specific("speaker")), Ok(()));
    assert!(client.phone.world().on_speaker);
    for _ in 0..3 {
        client.told(Event::RouteMoved);
        assert_eq!(client.poll(), []);
    }
    assert!(client.runs());
    // Asked for, the headset is used with its microphone.
    assert_eq!(client.listen(&specific("bluetooth:Buds")), Ok(()));
    assert!(!client.phone.world().on_speaker);
    assert_eq!(client.phone.world().preferred, Some(buds()));
    assert_eq!(client.poll(), []);
}

#[test]
fn the_earpiece_needs_another_category() {
    let mut client = Client::in_a_room();
    assert_eq!(client.listen(&specific("earpiece")), Ok(()));
    assert!(client.phone.done().contains(&"category"));
    let session = Arc::clone(&client.devices.backend().session);
    let current = |session: &Arc<PhoneSession<Phone>>| {
        let devices = super::super::call::CallAudio::devices(session).expect("listed");
        let used = devices.current;
        let mut all = devices.devices.into_iter();
        all.find(|device| Some(device.handle) == used)
            .map(|device| device.info().id.0)
    };
    assert_eq!(current(&session).as_deref(), Some("earpiece"));
    assert_eq!(client.listen(&specific("speaker")), Ok(()));
    assert_eq!(current(&session).as_deref(), Some("speaker"));
}

#[test]
fn a_device_that_is_not_there_changes_nothing() {
    let mut client = Client::new();
    let gone = specific("bluetooth:Buds");
    let error = DeviceError::NotFound(DeviceId::new("bluetooth:Buds"));
    assert_eq!(client.listen(&gone), Err(error));
    assert_eq!(client.phone.done(), ["category"], "it was only listed");
}

#[test]
fn hardware_without_a_rate_for_a_moment_costs_no_more_than_the_next_try() {
    let mut client = Client::new();
    client.phone.world().rate = 0;
    for _ in 0..2 {
        for error in [client.listen(&DeviceChoice::Default), client.talk()] {
            assert!(error.is_err_and(|error| error.may_pass()));
        }
        assert_eq!(client.phone.world().units, 0);
    }
    client.phone.world().rate = 48_000;
    assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
    assert_eq!(client.talk(), Ok(()));
    assert_eq!(client.poll(), []);
}

#[test]
fn a_refusal_of_the_background_is_over_in_the_front() {
    // CannotStartPlaying and CannotStartRecording.
    for code in [561_015_905, 561_145_187] {
        let mut client = Client::new();
        client.phone.world().held = Some(refusal::refusal("activating", code));
        for error in [client.listen(&DeviceChoice::Default), client.talk()] {
            assert!(error.is_err_and(|error| error.may_pass()));
        }
        client.phone.world().held = None;
        assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
        assert_eq!(client.talk(), Ok(()));
    }
}

#[test]
fn a_callback_that_hangs_costs_the_client_one_unit_and_no_call() {
    let mut client = Client::in_a_room();
    client.phone.world().hangs = Some(Direction::Capture);
    client.phone.world().active = false;
    client.told(Event::ServicesReset);
    assert_eq!(client.poll(), BOTH);
    assert_eq!(client.phone.world().left_behind, 1);
    assert_eq!(client.talk(), Ok(()));
    assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
    assert_eq!(client.poll(), []);
    assert!(client.runs());
}

#[test]
fn a_system_that_undoes_the_route_each_time_does_not_reopen_the_speakers_for_ever() {
    for talks in [true, false] {
        let mut client = Client::new();
        client.phone.world().headset = Some(buds());
        if talks {
            assert_eq!(client.talk(), Ok(()));
        }
        assert_eq!(client.listen(&specific("speaker")), Ok(()));
        let undone = |client: &mut Client, rounds: u32| {
            let mut opened = 0;
            for _ in 0..rounds {
                // It followed.
                assert_eq!(client.poll(), []);
                {
                    let mut world = client.phone.world();
                    world.on_speaker = false;
                    world.preferred = None;
                }
                client.told(Event::RouteMoved);
                if client.poll() == [Direction::Playback] {
                    opened += 1;
                    assert_eq!(client.listen(&specific("speaker")), Ok(()));
                }
            }
            opened
        };
        assert_eq!(undone(&mut client, 10), route::MOST_RETURNS);
        assert!(client.runs());
        // The user chooses, and it is tried anew.
        assert_eq!(client.listen(&specific("bluetooth:Buds")), Ok(()));
        assert_eq!(client.listen(&specific("speaker")), Ok(()));
        assert_eq!(undone(&mut client, 10), route::MOST_RETURNS);
    }
}

#[test]
fn headphones_unplugged_while_the_ports_are_read_are_not_listed() {
    let client = Client::new();
    client.phone.world().headset = Some(NamedPort {
        port: Port::Headphones,
        name: "Headphones".to_owned(),
    });
    let default = || {
        let list = client.devices.backend().devices(Direction::Playback);
        list.expect("listed").default.map(|id| id.0)
    };
    assert_eq!(default().as_deref(), Some("wired"));
    client.phone.world().unplugs_while_read = true;
    assert_eq!(default().as_deref(), Some("speaker"));
    assert_eq!(default().as_deref(), Some("speaker"));
}

/// What was done to the unit and the session, but for asking whether the
/// microphone is allowed.
fn touched(client: &Client) -> Vec<&'static str> {
    let done = client.phone.done().into_iter();
    done.filter(|&step| step != "ask").collect()
}

#[test]
fn a_microphone_that_alone_is_refused_leaves_the_speakers_alone() {
    let mut client = Client::new();
    assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
    client.phone.done();
    client.phone.world().refuses_input = Some(DeviceError::Interrupted);
    for _ in 0..20 {
        assert_eq!(client.talk(), Err(DeviceError::Interrupted));
        assert_eq!(client.poll(), []);
    }
    assert_eq!(touched(&client), ["stop", "hears", "deaf", "start"]);
    // Something ended that nobody told the begin of, and it works again.
    client.phone.world().refuses_input = None;
    assert_eq!(client.talk(), Err(DeviceError::Interrupted));
    client.told(Event::InterruptionEnded);
    assert_eq!(client.talk(), Ok(()));
    assert_eq!(client.poll(), []);
}

#[test]
fn a_microphone_that_was_allowed_again_does_not_wait() {
    let mut client = Client::new();
    assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
    client.phone.world().refuses_input = Some(DeviceError::Interrupted);
    assert!(client.talk().is_err());
    client.phone.world().refuses_input = None;
    client.phone.world().access = Some(MicrophoneAccess::Refused);
    assert_eq!(client.talk(), Err(DeviceError::NotAllowed));
    client.phone.world().access = None;
    assert_eq!(client.talk(), Ok(()));
}

#[test]
fn a_microphone_refused_behind_a_locked_screen_is_tried_as_the_application_comes_to_the_front() {
    let mut client = Client::new();
    assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
    client.phone.world().refuses_input = Some(DeviceError::Interrupted);
    assert!(client.talk().is_err());
    client.phone.world().refuses_input = None;
    assert!(client.talk().is_err(), "the refusal stands for its time");
    client.front.came();
    assert_eq!(client.talk(), Ok(()));
    assert_eq!(client.poll(), []);
}

#[test]
fn a_backend_whose_units_all_hang_says_so_until_the_media_services_start_anew() {
    let mut client = Client::new();
    for _ in 0..patience::MOST_LEFT_BEHIND {
        assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
        client.phone.world().hangs = Some(Direction::Playback);
        client.devices.close(Direction::Playback);
    }
    client.notices();
    client.phone.done();
    for error in [client.listen(&DeviceChoice::Default), client.talk()] {
        // Final, so it is shown and not tried again.
        assert!(error.is_err_and(|error| !error.may_pass()));
    }
    assert_eq!(
        client.phone.done(),
        [""; 0],
        "not even the session is asked"
    );
    assert_eq!(client.notices(), []);
    // The devices come back, which is what makes the owner open them.
    client.told(Event::ServicesReset);
    let back = client.notices();
    for direction in BOTH {
        let came = |notice: &DeviceNotice| matches!(notice, DeviceNotice::Devices(DeviceEvent::Added { direction: of, .. }) if *of == direction);
        assert!(back.iter().any(came), "{direction:?}: {back:?}");
    }
    assert_eq!(client.talk(), Ok(()));
    assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
}
