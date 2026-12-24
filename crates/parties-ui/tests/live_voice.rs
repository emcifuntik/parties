//! Voice behind the window, end to end, on synthetic audio devices: who
//! speaks, the devices of the engine, the input meter. No device of the
//! machine is opened: the microphone is fed by the test, and nobody hears
//! the speakers.

#![cfg(feature = "live")]

mod live_support;

use core::time::Duration;

use live_support::room::RoomServer;
use live_support::sound::{HEARD, SILENT, amplitude, peak, tone};
use live_support::{LOBBY, Live, POLL, Setup, soon};
use parties_audio::device::virtual_device::VirtualBackend;
use parties_audio::device::{DeviceId, DeviceInfo, DeviceList, Direction};
use parties_proto::v2::StatusCode;
use parties_ui::Command;
use parties_ui::model::{ListField, RoomActivity, RoomId, SettingsPage, ShellState, UserId, View};

/// The frequency of the test tone.
const HZ: f64 = 440.0;

/// A client with the identity of `seed`, the name `name` and synthetic
/// audio devices; the test keeps the devices to feed the microphone.
async fn with_audio(seed: u8, name: &'static str) -> (Live, VirtualBackend) {
    let devices = VirtualBackend::null();
    let live = Live::with(Setup {
        identity: Some(seed),
        name,
        audio: Some(devices.clone()),
        ..Setup::default()
    })
    .await;
    (live, devices)
}

/// What a member of the first voice room is doing, by name.
fn activity(state: &ShellState, name: &str) -> Option<RoomActivity> {
    state
        .voice_rooms
        .first()?
        .members
        .iter()
        .find(|member| member.name == name)
        .map(|member| member.activity)
}

/// Whether the members panel marks a member as speaking.
fn marked_speaking(state: &ShellState, name: &str) -> bool {
    state
        .members
        .groups
        .iter()
        .flat_map(|group| &group.members)
        .any(|member| member.name == name && member.speaking)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_who_speaks_is_shown_speaking_and_then_not() {
    let server = RoomServer::start(1, "Night Shift");
    let (alice, microphone) = with_audio(21, "Alice").await;
    let (bob, _bobs_devices) = with_audio(22, "Bob").await;
    alice.join_link(&server.link()).await;
    bob.join_link(&server.link()).await;
    // A sine is noise to the suppressor: it would be taken out. The page
    // of the window turns it off.
    alice.dispatch(Command::SetNoiseSuppression(false));

    alice.dispatch(Command::JoinRoom(RoomId(LOBBY)));
    bob.dispatch(Command::JoinRoom(RoomId(LOBBY)));
    alice
        .until("Alice in the room", |state| state.me.room.is_some())
        .await;
    let state = bob
        .until("both in the room", |state| {
            state.me.room.is_some()
                && state
                    .voice_rooms
                    .first()
                    .is_some_and(|room| room.members.len() == 2)
        })
        .await;
    assert_eq!(activity(&state, "Alice"), Some(RoomActivity::Listening));
    assert!(!marked_speaking(&state, "Alice"));

    // Alice says something for a second and a half.
    microphone.feed_capture(&tone(HZ, 1.5));
    let state = bob
        .until("Alice speaking, for Bob", |state| {
            activity(state, "Alice") == Some(RoomActivity::Speaking)
        })
        .await;
    assert!(
        marked_speaking(&state, "Alice"),
        "the members panel says so too"
    );
    // Bob's microphone hears nothing: he does not speak.
    assert_eq!(activity(&state, "Bob"), Some(RoomActivity::Listening));
    assert!(!marked_speaking(&state, "Bob"));

    // And then she does not.
    let state = bob
        .until("Alice silent again, for Bob", |state| {
            activity(state, "Alice") == Some(RoomActivity::Listening)
        })
        .await;
    assert!(!marked_speaking(&state, "Alice"));

    // She sees herself the same way.
    microphone.feed_capture(&tone(HZ, 1.5));
    alice
        .until("Alice speaking, for herself", |state| {
            activity(state, "Alice") == Some(RoomActivity::Speaking)
                && marked_speaking(state, "Alice")
        })
        .await;
    alice
        .until("Alice silent again, for herself", |state| {
            activity(state, "Alice") == Some(RoomActivity::Listening)
        })
        .await;

    // The voice block has the round-trip time of the connection once the
    // session has measured it.
    let state = bob
        .until("the latency", |state| state.me.latency_ms.is_some())
        .await;
    assert!(state.me.latency_ms.is_some_and(|latency| latency < 1000));

    // Muted for Bob only: the card of Alice says so, through the engine.
    let alice_id = state.voice_rooms[0]
        .members
        .iter()
        .find(|member| member.name == "Alice")
        .map(|member| member.user)
        .expect("Alice is in the room");
    bob.dispatch(Command::ToggleProfileCard(alice_id));
    assert_eq!(bob.state().profile_card.map(|card| card.volume), Some(100));
    bob.dispatch(Command::SetMutedForMe(true));
    bob.model.card_volume_signal().set(140);
    bob.dispatch(Command::CloseMenus);
    bob.settled().await;
    bob.dispatch(Command::ToggleProfileCard(alice_id));
    let card = bob
        .until("the card as the engine has it", |state| {
            state
                .profile_card
                .as_ref()
                .is_some_and(|card| card.muted_for_me && card.volume == 140)
        })
        .await
        .profile_card
        .expect("the card is open");
    assert_eq!(card.user, UserId(alice_id.0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_chosen_from_the_list_is_the_engines_device() {
    let devices = VirtualBackend::null();
    devices.set_devices(
        Direction::Capture,
        DeviceList {
            devices: vec![
                DeviceInfo::new("mic-desk", "Desk microphone"),
                DeviceInfo::new("mic-headset", "Headset"),
            ],
            default: Some(DeviceId::new("mic-desk")),
        },
    );
    let live = Live::with(Setup {
        audio: Some(devices.clone()),
        ..Setup::default()
    })
    .await;
    live.dispatch(Command::ShowView(View::Settings));
    assert_eq!(live.state().settings_page, SettingsPage::VoiceAndAudio);
    assert_eq!(live.state().voice.input_device, "System default");

    // The engine lists the devices a moment after its audio is first
    // used: the list opens once it has.
    let list = soon(async {
        loop {
            live.dispatch(Command::OpenList(ListField::InputDevice));
            if let Some(list) = live.state().open_list {
                break list;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    let shown: Vec<_> = list
        .options
        .iter()
        .map(|option| (option.label.as_str(), option.selected))
        .collect();
    assert_eq!(
        shown,
        [
            ("System default", true),
            ("Desk microphone", false),
            ("Headset", false)
        ]
    );

    live.dispatch(Command::ChooseListOption(2));
    let state = live.state();
    assert_eq!(state.open_list, None);
    assert_eq!(state.voice.input_device, "Headset", "shown at once");
    // The engine took it: it keeps the device by name for the next run,
    // and the page still names it once the engine has said so.
    let kept = soon(async {
        loop {
            let voice = live
                .store(|store| store.voice_settings().expect("the settings"))
                .await;
            if voice.input_device.is_some() {
                break voice.input_device;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    assert_eq!(kept.as_deref(), Some("Headset"));
    live.settled().await;
    assert_eq!(live.state().voice.input_device, "Headset");
    // The list marks it now.
    live.dispatch(Command::OpenList(ListField::InputDevice));
    let marked: Vec<_> = live
        .state()
        .open_list
        .expect("the list is open")
        .options
        .into_iter()
        .filter(|option| option.selected)
        .map(|option| option.label)
        .collect();
    assert_eq!(marked, ["Headset"]);

    // A device that is unplugged: the engine falls back, and the window
    // says so.
    devices.set_devices(
        Direction::Capture,
        DeviceList {
            devices: vec![DeviceInfo::new("mic-desk", "Desk microphone")],
            default: Some(DeviceId::new("mic-desk")),
        },
    );
    live.dispatch(Command::CloseMenus);
    let state = live
        .until("that the headset is gone", |state| !state.toasts.is_empty())
        .await;
    assert_eq!(
        state.toasts[0].text,
        "Headset is not there. The default microphone is used instead."
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_level_reaches_the_page_only_while_it_is_in_view() {
    let (live, devices) = with_audio(9, "Mila").await;
    live.dispatch(Command::SetNoiseSuppression(false));
    live.settled().await;

    // Home: no device is open, and the meter shows nothing.
    assert_eq!(devices.opened(Direction::Capture), 0);
    assert_eq!(live.state().voice.input_level, 0.0);

    // The Voice and audio page comes into view: the microphone is opened
    // for the meter, and what it hears moves it.
    live.dispatch(Command::ShowView(View::Settings));
    assert_eq!(live.state().settings_page, SettingsPage::VoiceAndAudio);
    soon(async {
        while devices.opened(Direction::Capture) == 0 {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    devices.feed_capture(&tone(HZ, 60.0));
    let state = live
        .until("the level of the tone", |state| {
            state.voice.input_level > 0.3
        })
        .await;
    assert!(state.voice.voice_detected(), "louder than the sensitivity");

    // Another page: the meter is empty at once and stays empty, though
    // the tone goes on.
    live.dispatch(Command::ShowSettingsPage(SettingsPage::Keys));
    assert_eq!(live.state().voice.input_level, 0.0);
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert_eq!(live.state().voice.input_level, 0.0);
    }

    // Back on the page it moves again.
    live.dispatch(Command::ShowSettingsPage(SettingsPage::VoiceAndAudio));
    live.until("the level again", |state| state.voice.input_level > 0.3)
        .await;
    // Home again: empty.
    live.dispatch(Command::ShowView(View::Home));
    assert_eq!(live.state().voice.input_level, 0.0);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(live.state().voice.input_level, 0.0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_microphone_test_is_heard_on_the_speakers_and_ends_with_its_page() {
    let (live, devices) = with_audio(9, "Mila").await;
    live.dispatch(Command::SetNoiseSuppression(false));
    live.settled().await;
    devices.record_playback(true);
    live.dispatch(Command::ShowView(View::Settings));
    assert_eq!(live.state().settings_page, SettingsPage::VoiceAndAudio);
    soon(async {
        while devices.opened(Direction::Capture) == 0 {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;

    // The page alone plays nothing of the microphone: the meter moves,
    // and the speakers are silent.
    assert!(!live.state().voice.microphone_test);
    devices.feed_capture(&tone(HZ, 0.4));
    live.until("the level of the tone", |state| {
        state.voice.input_level > 0.3
    })
    .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(amplitude(&devices.take_played(), HZ) < SILENT);

    // "Test microphone": shown as on at once, and the tone of the
    // microphone comes out of the speakers.
    live.dispatch(Command::TestMicrophone);
    assert!(live.state().voice.microphone_test);
    soon(async {
        loop {
            // Whole periods of the tone: one block follows the other
            // without a step.
            devices.feed_capture(&tone(HZ, 0.2));
            tokio::time::sleep(Duration::from_millis(200)).await;
            if amplitude(&devices.take_played(), HZ) > HEARD {
                break;
            }
        }
    })
    .await;
    // The engine has said so by now, and the page still shows it.
    live.settled().await;
    assert!(live.state().voice.microphone_test);

    // Another page: the test is off at once, and the speakers fall
    // silent though the microphone still hears the tone.
    live.dispatch(Command::ShowSettingsPage(SettingsPage::Keys));
    assert!(!live.state().voice.microphone_test);
    live.settled().await;
    // What was on its way to the speakers is played out first.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let _ = devices.take_played();
    devices.feed_capture(&tone(HZ, 0.4));
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(amplitude(&devices.take_played(), HZ) < SILENT);

    // Back on the page the test is not on again by itself.
    live.dispatch(Command::ShowSettingsPage(SettingsPage::VoiceAndAudio));
    live.settled().await;
    assert!(!live.state().voice.microphone_test);
    devices.feed_capture(&tone(HZ, 0.4));
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(amplitude(&devices.take_played(), HZ) < SILENT);

    // On, and off again with the same button.
    live.dispatch(Command::TestMicrophone);
    assert!(live.state().voice.microphone_test);
    live.dispatch(Command::TestMicrophone);
    assert!(!live.state().voice.microphone_test);
    live.settled().await;
    assert!(!live.state().voice.microphone_test);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_test_sound_is_played_on_the_speakers() {
    let (live, devices) = with_audio(9, "Mila").await;
    devices.record_playback(true);
    live.dispatch(Command::ShowView(View::Settings));
    live.settled().await;
    assert!(!live.state().voice.output_test);
    assert_eq!(peak(&devices.take_played()), 0.0);

    // "Test output": the button says that the sound plays, for as long
    // as it does, and the speakers played it.
    live.dispatch(Command::TestOutput);
    live.until("that the sound plays", |state| state.voice.output_test)
        .await;
    live.until("that the sound is over", |state| !state.voice.output_test)
        .await;
    let played = devices.take_played();
    assert!(peak(&played) > 0.05, "the sound was played");

    // Quieter speakers play it quieter: the output volume is the
    // slider's.
    let loud = peak(&played);
    live.model.output_volume_signal().set(25);
    live.dispatch(Command::TestOutput);
    live.until("that the sound plays again", |state| {
        state.voice.output_test
    })
    .await;
    live.until("that the sound is over again", |state| {
        !state.voice.output_test
    })
    .await;
    let quiet = peak(&devices.take_played());
    assert!(quiet > 0.0 && quiet < loud * 0.6, "{quiet} against {loud}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn echo_cancellation_and_automatic_gain_are_the_engines_and_kept() {
    let (live, _devices) = with_audio(9, "Mila").await;
    live.dispatch(Command::ShowView(View::Settings));
    let voice = live.state().voice;
    assert!(!voice.echo_cancellation && !voice.automatic_gain);

    live.dispatch(Command::SetEchoCancellation(true));
    live.dispatch(Command::SetAutomaticGain(true));
    let voice = live.state().voice;
    assert!(
        voice.echo_cancellation && voice.automatic_gain,
        "shown at once"
    );
    // The engine took both: it keeps them for the next run, and the page
    // still shows them once the engine has said so.
    let kept = soon(async {
        loop {
            let voice = live
                .store(|store| store.voice_settings().expect("the settings"))
                .await;
            if voice.echo_cancellation && voice.automatic_gain {
                break voice;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    // What else the row holds is as it was.
    assert!(kept.noise_suppression);
    live.settled().await;
    let voice = live.state().voice;
    assert!(voice.echo_cancellation && voice.automatic_gain);

    live.dispatch(Command::SetAutomaticGain(false));
    live.settled().await;
    let voice = live.state().voice;
    assert!(voice.echo_cancellation && !voice.automatic_gain);
}

/// A room whose server gives the microphone no track, for a reason that is
/// not the user's: they look unmuted and nobody hears them. The voice block
/// says so, and stops saying it once the server gives the track.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_user_nobody_hears_is_told_until_somebody_does() {
    let server = RoomServer::start(1, "Night Shift");
    server.refuse_tracks(Some(StatusCode::Internal));
    let (alice, _microphone) = with_audio(23, "Alice").await;
    alice.join_link(&server.link()).await;
    alice.dispatch(Command::JoinRoom(RoomId(LOBBY)));
    let state = alice
        .until("Alice in the room", |state| state.me.room.is_some())
        .await;
    let in_room = state.me.place();
    assert_ne!(in_room, "Nobody hears you yet", "not at once");
    alice
        .until("the word that nobody hears her", |state| {
            state.me.place() == "Nobody hears you yet"
        })
        .await;

    server.refuse_tracks(None);
    let state = alice
        .until("the room again", |state| state.me.place() == in_room)
        .await;
    assert!(!state.me.muted, "she did nothing for it");

    alice.core.stop().await;
    server.shutdown().await;
}
