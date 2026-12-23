//! What a telephone call, and a sound that must be heard alone, do to the
//! call of a room.

use super::tests::{Handle, NEVER, SOON, lingering, phone_with, router};
use super::*;

const TELEPHONE: CallState = CallState {
    focus: SoundFocus::Kept,
    telephone_call: true,
};
const RINGS: CallState = CallState {
    focus: SoundFocus::LostForATime,
    telephone_call: false,
};
const BOTH: CallState = CallState {
    focus: SoundFocus::LostForATime,
    telephone_call: true,
};
const QUIET: CallState = CallState {
    focus: SoundFocus::Kept,
    telephone_call: false,
};

/// What the owner of the devices does every second: it lists the devices
/// and looks at the stream.
fn status_after_a_poll(router: &CallRouter, hold: &CallHold) -> StreamStatus {
    for direction in [Direction::Capture, Direction::Playback] {
        router.devices(direction).expect("the devices");
    }
    hold.health().status()
}

fn enter(router: &mut CallRouter) -> [Result<CallHold, DeviceError>; 2] {
    let choice = DeviceChoice::Default;
    [
        router.enter_capture(&choice).map(|(_, hold)| hold),
        router.enter_playback(&choice).map(|(_, hold)| hold),
    ]
}

fn open(router: &mut CallRouter) -> [CallHold; 2] {
    enter(router).map(|entered| entered.expect("the stream opens"))
}

fn assert_interrupted(router: &mut CallRouter) {
    for entered in enter(router) {
        assert_eq!(entered.err(), Some(DeviceError::Interrupted));
    }
}

fn in_a_room(linger: Duration) -> (CallRouter, Handle, [CallHold; 2]) {
    let (mut router, phone) = lingering(phone_with(&[], None), linger);
    let streams = open(&mut router);
    assert_eq!(phone.done(), ["begin", "speaker", "speaker"]);
    (router, phone, streams)
}

#[test]
fn a_telephone_call_and_a_loss_for_a_time_interrupt_and_nothing_else_does() {
    for state in [TELEPHONE, RINGS, BOTH] {
        assert!(state.interrupts(), "{state:?}");
    }
    for focus in [
        SoundFocus::Kept,
        SoundFocus::Shared,
        SoundFocus::LostForGood,
    ] {
        let state = CallState {
            focus,
            telephone_call: false,
        };
        assert!(!state.interrupts(), "{state:?}");
    }
}

#[test]
fn an_interruption_closes_both_streams_and_they_come_back_after_it() {
    for interruption in [TELEPHONE, RINGS, BOTH] {
        let (mut router, phone, streams) = in_a_room(NEVER);
        for hold in &streams {
            assert_eq!(status_after_a_poll(&router, hold), StreamStatus::Ok);
        }

        phone.interrupt(interruption);
        for hold in &streams {
            let status = status_after_a_poll(&router, hold);
            assert_eq!(status, StreamStatus::Invalidated, "{interruption:?}");
        }
        drop(streams);
        assert_interrupted(&mut router);
        // The call is the one the system will tell of the end.
        assert!(phone.done().is_empty());

        phone.interrupt(QUIET);
        let streams = open(&mut router);
        assert_eq!(phone.done(), ["speaker"], "the call is still the same one");
        for hold in &streams {
            assert_eq!(status_after_a_poll(&router, hold), StreamStatus::Ok);
        }
    }
}

#[test]
fn both_reasons_have_to_end() {
    let (mut router, phone, streams) = in_a_room(NEVER);
    phone.interrupt(BOTH);
    drop(streams);
    for left in [TELEPHONE, RINGS] {
        phone.interrupt(left);
        assert_interrupted(&mut router);
    }
    phone.interrupt(QUIET);
    open(&mut router);
}

#[test]
fn a_stream_that_was_opening_when_the_interruption_began_is_closed_too() {
    let (mut router, phone) = router(phone_with(&[], None));
    let (_, hold) = router
        .enter_playback(&DeviceChoice::Default)
        .expect("the stream begins to open");
    phone.interrupt(TELEPHONE);
    assert_eq!(
        status_after_a_poll(&router, &hold),
        StreamStatus::Invalidated
    );
    // The start that comes after it does not make the stream a good one.
    hold.health().started(Ok(()), false).expect("it starts");
    assert_eq!(hold.health().status(), StreamStatus::Invalidated);
}

#[test]
fn a_room_entered_during_a_telephone_call_begins_when_that_is_over() {
    let (mut router, phone) = router(phone_with(&[], None));
    phone.interrupt(TELEPHONE);
    assert_interrupted(&mut router);
    assert!(phone.done().is_empty(), "the phone is left alone");
    phone.interrupt(QUIET);
    open(&mut router);
    assert_eq!(phone.done(), ["begin", "speaker", "speaker"]);
}

#[test]
fn an_interrupted_call_outlives_the_wait_for_the_next_try_and_not_the_room() {
    // Longer than a machine under load stalls between two tries.
    let linger = Duration::from_millis(250);
    let (mut router, phone, streams) = in_a_room(linger);
    phone.interrupt(RINGS);
    drop(streams);
    for _ in 0..3 {
        assert_interrupted(&mut router);
        // As late as the owner of the devices is, and later than a call
        // without an interruption would last.
        std::thread::sleep(linger * 3 / 2);
        assert!(phone.done().is_empty(), "the call runs on");
    }
    // The user leaves the room: nobody tries again.
    assert_eq!(phone.done_with_the_end(), ["end"]);
    // And what somebody tries later does not bring the call back.
    assert_interrupted(&mut router);
    assert!(!router.call.runs());
}

#[test]
fn an_interrupted_microphone_that_is_not_allowed_says_the_latter() {
    let (mut router, phone) = router(phone_with(&[], None));
    phone.interrupt(TELEPHONE);
    phone.phone().access = MicrophoneAccess::Refused;
    let [capture, playback] = enter(&mut router);
    assert_eq!(capture.err(), Some(DeviceError::NotAllowed));
    assert_eq!(playback.err(), Some(DeviceError::Interrupted));
}

#[test]
fn a_phone_that_does_not_tell_its_state_does_not_stop_the_call() {
    let (mut router, phone) = lingering(phone_with(&[], None), SOON);
    phone.phone().says_no_state = true;
    let streams = open(&mut router);
    for hold in &streams {
        assert_eq!(status_after_a_poll(&router, hold), StreamStatus::Ok);
    }
}
