//! A call the system knows of: it activates the session in place of the
//! client. The other tests are of a client that does it by itself.

use super::super::events::ASK_AGAIN;
use super::*;

/// A client whose application speaks through this, and has said that the
/// system activates the session.
fn known_to_the_system() -> (Client, Activation) {
    let activation = Activation::default();
    let mut client = Client::new();
    let phone = Phone::new();
    phone.world().log = SharedLog::new(client.front.clone()).following(activation.clone());
    phone.world().needs_session = true;
    let log = phone.world().log.clone();
    let backend = PhoneBackend::new(phone.clone(), log, phone.clone());
    client.devices = DeviceManager::new(backend);
    client.devices.start().expect("nothing is open yet");
    client.phone = phone;
    activation.is_of_the_system();
    (client, activation)
}

/// The system activates the session, and says so.
fn activates(client: &Client, activation: &Activation) {
    client.phone.world().active = true;
    activation.is_active();
}

/// The system takes the sound, and says so.
fn deactivates(client: &Client, activation: &Activation) {
    client.phone.world().active = false;
    activation.is_not_active();
}

/// A client in a room, with the sound the system gave.
fn in_a_room() -> (Client, Activation) {
    let (mut client, activation) = known_to_the_system();
    activates(&client, &activation);
    assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
    assert_eq!(client.talk(), Ok(()));
    assert_eq!(client.poll(), []);
    client.phone.done();
    (client, activation)
}

fn both_wait_for(client: &mut Client, error: &DeviceError) {
    assert_eq!(client.talk().as_ref(), Err(error));
    assert_eq!(client.listen(&DeviceChoice::Default).as_ref(), Err(error));
}

fn both_open(client: &mut Client) {
    assert_eq!(client.talk(), Ok(()));
    assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
    assert!(client.runs());
}

#[test]
fn a_session_the_system_activated_first_is_used_as_it_is() {
    let (mut client, activation) = known_to_the_system();
    activates(&client, &activation);
    assert_eq!(client.listen(&DeviceChoice::Default), Ok(()));
    assert_eq!(client.phone.done(), ["category", "make", "deaf", "start"]);
}

#[test]
fn a_client_that_is_first_waits_and_is_told_at_once() {
    let (mut client, activation) = known_to_the_system();
    both_wait_for(&mut client, &DeviceError::Awaited);
    // All but the activation is done, for whoever does that.
    assert_eq!(client.phone.done(), ["ask", "category"]);
    assert!(client.phone.world().wishes > 0);
    assert_eq!(client.poll(), []);
    assert!(!client.devices.has_news());

    activates(&client, &activation);
    assert!(client.devices.has_news());
    both_open(&mut client);
    assert!(!client.phone.done().contains(&"activate"));
    assert_eq!(client.poll(), []);
    assert!(!client.devices.has_news(), "a poll takes it in");
}

#[test]
fn a_system_that_never_activates_the_session_does_not_keep_the_client_silent() {
    let (mut client, _activation) = known_to_the_system();
    both_wait_for(&mut client, &DeviceError::Awaited);
    client.phone.world().log.lock().has_waited();
    both_open(&mut client);
    let done = client.phone.done();
    assert_eq!(done.iter().filter(|&&it| it == "activate").count(), 1);
    // What the client took it gives back.
    client.devices.close(Direction::Capture);
    client.devices.close(Direction::Playback);
    drop(client.devices);
    assert_eq!(client.phone.done().last(), Some(&"deactivate"));
}

#[test]
fn a_client_whose_call_the_system_refuses_activates_the_session_at_once() {
    let (mut client, activation) = known_to_the_system();
    both_wait_for(&mut client, &DeviceError::Awaited);
    client.poll();
    activation.is_of_the_client();
    assert!(client.devices.has_news());
    both_open(&mut client);
    assert!(client.phone.done().contains(&"activate"));
}

#[test]
fn a_session_the_system_takes_stops_the_sound_until_it_is_given_again() {
    let (mut client, activation) = in_a_room();
    deactivates(&client, &activation);
    assert!(client.devices.has_news());
    assert_eq!(client.poll(), BOTH);
    both_wait_for(&mut client, &DeviceError::Interrupted);
    assert!(!client.runs());
    // However long it takes, nobody asks for the sound.
    let long_ago = Instant::now().checked_sub(ASK_AGAIN * 2);
    client.told_at(
        Event::InterruptionBegan,
        long_ago.expect("the machine runs longer"),
    );
    client.poll();
    both_wait_for(&mut client, &DeviceError::Interrupted);
    assert!(!client.phone.done().contains(&"activate"));

    // The call is taken back, and then the system gives the sound.
    activation.is_of_the_system();
    client.poll();
    both_wait_for(&mut client, &DeviceError::Awaited);
    activates(&client, &activation);
    both_open(&mut client);
    let done = client.phone.done();
    assert!(!done.contains(&"activate") && !done.contains(&"deactivate"));
}

/// The session dies and nobody says so.
fn loses_the_session_without_a_word(client: &mut Client) {
    let mut world = client.phone.world();
    world.active = false;
    world.stops_by_itself = true;
    drop(world);
    assert_eq!(client.poll(), BOTH);
    client.phone.world().stops_by_itself = false;
}

#[test]
fn a_session_that_is_lost_without_a_word_is_activated_by_the_client_at_once() {
    let (mut client, _activation) = in_a_room();
    loses_the_session_without_a_word(&mut client);
    both_open(&mut client);
    let done = client.phone.done();
    assert_eq!(done.iter().filter(|&&it| it == "activate").count(), 1);
    assert_eq!(client.poll(), []);
    // What the client took it gives back.
    client.devices.close(Direction::Capture);
    client.devices.close(Direction::Playback);
    drop(client.devices);
    assert_eq!(client.phone.done().last(), Some(&"deactivate"));
}

#[test]
fn what_the_system_says_after_the_client_activated_the_session_holds() {
    let (mut client, activation) = in_a_room();
    loses_the_session_without_a_word(&mut client);
    both_open(&mut client);
    client.phone.done();
    // It gives the sound after all: nothing stops, and it is the system's.
    activates(&client, &activation);
    assert_eq!(client.poll(), []);
    both_open(&mut client);
    // It takes it, and nobody asks for it.
    deactivates(&client, &activation);
    assert_eq!(client.poll(), BOTH);
    both_wait_for(&mut client, &DeviceError::Interrupted);
    activation.is_of_the_system();
    activates(&client, &activation);
    both_open(&mut client);
    client.devices.close(Direction::Capture);
    client.devices.close(Direction::Playback);
    drop(client.devices);
    let done = client.phone.done();
    assert!(!done.contains(&"activate") && !done.contains(&"deactivate"));
}

#[test]
fn a_call_the_user_ended_in_the_system_stops_the_sound_and_interrupts_nothing() {
    for is_own in [false, true] {
        let (mut client, activation) = in_a_room();
        if is_own {
            loses_the_session_without_a_word(&mut client);
            both_open(&mut client);
            client.phone.done();
        }
        activation.is_over();
        assert!(client.devices.has_news());
        assert_eq!(client.poll(), BOTH);
        assert!(!client.runs());
        both_wait_for(&mut client, &DeviceError::Awaited);
        // The system takes the sound after that, and it is no interruption.
        deactivates(&client, &activation);
        assert_eq!(client.poll(), []);
        both_wait_for(&mut client, &DeviceError::Awaited);
        // The next room is pressed before the server heard of the end.
        activation.is_of_the_system();
        client.poll();
        both_wait_for(&mut client, &DeviceError::Awaited);
        activates(&client, &activation);
        both_open(&mut client);
        assert!(!client.phone.done().contains(&"activate"));
    }
}

#[test]
fn an_end_and_a_left_room_that_are_heard_at_once_give_the_session_back() {
    let (mut client, activation) = in_a_room();
    loses_the_session_without_a_word(&mut client);
    both_open(&mut client);
    client.phone.done();
    activation.is_over();
    activation.is_of_the_client();
    assert_eq!(client.poll(), BOTH);
    client.devices.close(Direction::Capture);
    client.devices.close(Direction::Playback);
    drop(client.devices);
    assert_eq!(client.phone.done().last(), Some(&"deactivate"));
}

#[test]
fn an_interruption_of_a_call_the_system_knows_ends_with_the_system_or_without_it() {
    let (mut client, activation) = in_a_room();
    for system_comes_back in [true, false] {
        client.phone.world().active = false;
        client.told(Event::InterruptionBegan);
        assert_eq!(client.poll(), BOTH);
        both_wait_for(&mut client, &DeviceError::Interrupted);
        client.told(Event::InterruptionEnded);
        both_wait_for(&mut client, &DeviceError::Awaited);
        if system_comes_back {
            activates(&client, &activation);
        } else {
            client.phone.world().log.lock().has_waited();
        }
        both_open(&mut client);
        client.poll();
        let activated = client.phone.done().contains(&"activate");
        assert_eq!(activated, !system_comes_back);
    }
}

#[test]
fn an_interruption_while_the_client_waits_begins_the_wait_anew() {
    let (mut client, activation) = known_to_the_system();
    both_wait_for(&mut client, &DeviceError::Awaited);
    client.phone.world().log.lock().has_waited();
    client.told(Event::InterruptionBegan);
    client.told(Event::InterruptionEnded);
    both_wait_for(&mut client, &DeviceError::Awaited);
    activates(&client, &activation);
    both_open(&mut client);
}

#[test]
fn the_end_of_the_call_is_left_to_the_system() {
    let (mut client, activation) = in_a_room();
    activation.is_of_the_client();
    client.devices.close(Direction::Capture);
    client.devices.close(Direction::Playback);
    deactivates(&client, &activation);
    drop(client.devices);
    assert_eq!(
        client.phone.done(),
        ["stop", "deaf", "start", "stop", "gone"]
    );
}
