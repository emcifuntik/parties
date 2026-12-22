//! Two parties at once: the voice controls follow the party that has the
//! microphone, not the one in front.
//!
//! The user joins two real servers in this process, sits in a voice room
//! of the first and opens the second. Mute by command, by shortcut and
//! from the tray, the camera and "Leave" all reach the first server, whose
//! owner watches them on the wire; the second party stays in front.

mod support;

use parties_desktop::services::TrayEvent;
use parties_desktop::services::fake::Fakes;
use parties_proto::v2::{self, TrackKind, event::Body as Event};
use parties_store::settings::{Key, Modifiers};
use parties_ui::Command;
use parties_ui::model::{self, Onboarding, PartyId, RoomId, View};
use support::{STEP, TestServer, Wire, setup, shows, start};

/// The voice state the owner sees of somebody else.
fn others_voice(event: &Event, owner: u64) -> Option<v2::VoiceState> {
    match event {
        Event::VoiceStateUpdated(update) => {
            update.state.clone().filter(|state| state.user_id != owner)
        }
        _ => None,
    }
}

/// Lets go of every key, and gives the thread that reads the keys the
/// time to see them up.
async fn let_go(fakes: &Fakes) {
    fakes.keys.release();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
}

/// Joins the party of `code` through the join dialog, and returns its id
/// once it is in front.
async fn join(model: &parties_ui::ShellModel, code: &str, parties: usize) -> PartyId {
    let before = model.snapshot().switcher.view;
    model.dispatch(Command::JoinWithCode);
    model.join_code_dialog_signal().set(code.to_owned());
    model.dispatch(Command::ContinueJoin);
    let state = shows(model, "the party in front", |state| {
        // A party is in the list a moment before it comes to the front.
        state.home.parties.len() == parties
            && matches!(state.switcher.view, View::Party(_))
            && state.switcher.view != before
            && !state.voice_rooms.is_empty()
    })
    .await;
    let View::Party(id) = state.switcher.view else {
        unreachable!();
    };
    id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_voice_controls_follow_the_room_when_another_party_is_in_front() {
    let dir_a = tempfile::tempdir().expect("a directory");
    let dir_b = tempfile::tempdir().expect("a directory");
    let server_a = TestServer::start_with_key(dir_a.path(), 200);
    let server_b = TestServer::start_with_key(dir_b.path(), 201);
    let mut owner_a = Wire::claim(&server_a, 1).await;
    let mut owner_b = Wire::claim(&server_b, 2).await;
    let owner_a_id = owner_a.session.ready.owner_id;
    let code_a = owner_a.create_code().await;
    let code_b = owner_b.create_code().await;

    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(setup(data.path(), false), &fakes).await;
    let model = shell.model();

    // An identity first.
    model.onboarding_name_signal().set("Mila".to_owned());
    model.dispatch(Command::CreateIdentity);
    shows(&model, "the recovery phrase", |state| {
        matches!(state.onboarding, Some(Onboarding::Backup(_)))
    })
    .await;
    model.dispatch(Command::SetPhraseWritten(true));
    model.dispatch(Command::FinishBackup);
    shows(&model, "Home", |state| state.onboarding.is_none()).await;

    // A room of the first party; then the second party in front.
    let party_a = join(&model, &code_a, 1).await;
    let room = owner_a.voice_room();
    model.dispatch(Command::JoinRoom(RoomId(room)));
    shows(&model, "the user in the room", |state| {
        state.me.room.is_some()
    })
    .await;
    owner_a
        .event("the user in the room", |event| {
            others_voice(event, owner_a_id).filter(|state| state.channel_id == room)
        })
        .await;
    let party_b = join(&model, &code_b, 2).await;
    assert_ne!(party_a, party_b);
    let state = model.snapshot();
    assert_eq!(state.switcher.view, View::Party(party_b));
    let place = state.me.room.clone().expect("the room is still the user's");
    assert_eq!(place.id, RoomId(room));
    assert!(place.party.is_some(), "the voice block names the party");
    assert!(
        state.me.place().contains(" \u{b7} "),
        "{}",
        state.me.place()
    );

    // Mute by command, unmute by the shortcut, mute from the tray: each
    // reaches the first server.
    let muted = |wanted: bool| {
        move |event: &Event| {
            others_voice(event, owner_a_id).filter(|state| state.self_muted == wanted)
        }
    };
    model.dispatch(Command::ToggleMute);
    owner_a.event("muted by command", muted(true)).await;
    shows(&model, "muted", |state| state.me.muted).await;
    fakes
        .keys
        .hold(Modifiers::CTRL.with(Modifiers::SHIFT), &[Key::Code(0x4D)]);
    owner_a.event("unmuted by the shortcut", muted(false)).await;
    let_go(&fakes).await;
    shows(&model, "unmuted", |state| !state.me.muted).await;
    shell.tray_event(TrayEvent::ToggleMute);
    owner_a.event("muted from the tray", muted(true)).await;
    shows(&model, "muted again", |state| state.me.muted).await;

    // The camera goes into that room, and its command stops it again. A
    // share right after a join may be refused for a moment: the user
    // tries again, as a person would.
    let deadline = tokio::time::Instant::now() + STEP;
    loop {
        model.dispatch(Command::ChooseShare(model::StreamSource::Camera));
        let state = shows(&model, "the camera menu", |state| {
            state
                .camera_menu
                .as_ref()
                .is_some_and(|menu| menu.chosen().is_some())
        })
        .await;
        assert_eq!(
            state.camera_menu.expect("the menu").room,
            place.name,
            "the menu is for the room of the first party"
        );
        let failures = state.toasts.len();
        model.dispatch(Command::StartCamera);
        let state = shows(&model, "the camera, or why not", |state| {
            state.me.streams.camera || state.toasts.len() > failures
        })
        .await;
        if state.me.streams.camera {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the camera never started"
        );
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    owner_a
        .event("the camera in the room", |event| match event {
            Event::TrackPublished(published) => published
                .track
                .filter(|track| track.kind == TrackKind::Camera as i32),
            _ => None,
        })
        .await;
    model.dispatch(Command::ChooseShare(model::StreamSource::Camera));
    owner_a
        .event("the camera stopped", |event| match event {
            Event::TrackUnpublished(_) => Some(()),
            _ => None,
        })
        .await;
    shows(&model, "no camera", |state| !state.me.streams.camera).await;

    // "Leave" leaves that room, and the second party stays in front.
    model.dispatch(Command::LeaveRoom);
    owner_a
        .event("the user left the room", |event| {
            others_voice(event, owner_a_id).filter(|state| state.channel_id != room)
        })
        .await;
    let state = shows(&model, "out of the room", |state| state.me.room.is_none()).await;
    assert_eq!(state.switcher.view, View::Party(party_b));

    support::soon(shell.stop()).await;
    drop((owner_a, owner_b));
    server_a.shutdown().await;
    server_b.shutdown().await;
}
