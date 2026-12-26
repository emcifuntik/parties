//! The call is over in iOS, and the user presses a room before the server heard
//! of it.

use super::*;

/// The user ends the call in iOS, or iOS forgets it, while the server is slow.
const ENDS: [fn(&mut Client); 2] = [
    |client| assert!(client.is_told(Action::End).0),
    |client| assert_eq!(client.call.reset(|_| true), [OVER]),
];

#[test]
fn a_room_that_is_pressed_after_the_end_in_ios_is_heard_and_has_a_call() {
    for ends in ENDS {
        // The party of the next room takes the place of the last one with no
        // moment in none, because the server of that one is slow.
        let mut client = Client::in_a_call();
        ends(&mut client);
        assert_eq!(client.call.deactivated(), [NOT_ACTIVE]);
        let pressed = client.call.expect(true);
        assert_eq!(pressed, [OF_THE_SYSTEM], "and no call for the old room");
        assert_eq!(client.call.show(Some(muted("Lounge"))), NOTHING);
        let next = client.call.show(Some(room("Den")));
        assert_eq!(next, [start(SECOND, "Den")]);
        assert_eq!(client.call.expect(false), NOTHING);
        assert!(client.performs_ours(SECOND, Action::Start).0);
        assert_eq!(client.call.activated(), [Step::Say(Word::Active)]);
    }
}

#[test]
fn a_sound_ios_takes_after_the_next_press_is_waited_for_again() {
    for ends in ENDS {
        let mut client = Client::in_a_call();
        ends(&mut client);
        assert_eq!(client.call.expect(true), [OF_THE_SYSTEM]);
        assert_eq!(client.call.deactivated(), [NOT_ACTIVE, OF_THE_SYSTEM]);
    }
}

#[test]
fn the_same_room_pressed_again_after_the_end_in_ios_has_a_call_again() {
    for ends in ENDS {
        let mut client = Client::in_a_call();
        ends(&mut client);
        assert_eq!(client.call.expect(true), [OF_THE_SYSTEM]);
        // It is the same for the phone, and only the way there is over.
        let there = client.call.expect(false);
        assert_eq!(there, [start(SECOND, "Lounge")]);
    }
}

#[test]
fn a_room_that_was_pressed_before_the_end_in_ios_brings_nothing_back() {
    // The last thing the user said is that they want to be in none.
    let ways: [fn(&mut Client) -> Vec<Step>; 3] = [
        // The way there is over, and the server did not hear of the leave yet.
        |client| client.call.expect(false),
        // It answers the join before the leave, or the room has a new name.
        |client| client.call.show(Some(room("Den"))),
        |client| {
            client.call.expect(false);
            client.call.show(Some(room("Den")))
        },
    ];
    for ends in ENDS {
        for way in ways {
            let mut client = Client::in_a_call();
            client.call.expect(true);
            ends(&mut client);
            assert_eq!(client.call.deactivated(), [NOT_ACTIVE]);
            assert_eq!(way(&mut client), NOTHING);
            assert_eq!(client.call.expect(false), NOTHING);
            // A press after the end is another matter.
            assert_eq!(client.call.expect(true), [OF_THE_SYSTEM]);
            let next = client.call.show(Some(room("Attic")));
            assert_eq!(next, [start(SECOND, "Attic")]);
        }
    }
}

#[test]
fn a_room_that_gets_another_name_after_the_end_in_ios_stays_ended() {
    for ends in ENDS {
        let mut client = Client::in_a_call();
        ends(&mut client);
        assert_eq!(client.call.show(Some(room("Salon"))), NOTHING);
        assert_eq!(client.call.show(None), [Step::Say(Word::OfTheClient)]);
    }
}
