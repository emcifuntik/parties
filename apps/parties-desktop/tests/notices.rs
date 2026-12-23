//! Sounds and notifications against a real server: the switches of the App
//! page gate the sound as well as the notification, the sounds play at the
//! volume of their slider, and "Do not disturb" silences what others do,
//! is kept, and is told to the party again on the next connect.
//!
//! The owner of the server comes into the user's room and leaves it on the
//! wire. That nothing played is proved by a sound that must play after it:
//! the user's own mute, which the shell hears of in order.

mod support;

use parties_audio::sounds::Cue;
use parties_desktop::services::fake::Fakes;
use parties_desktop::shell::Shell;
use parties_proto::v2::{self, client_frame::Body, event::Body as Event};
use parties_store::settings::AppSettings;
use parties_ui::Command;
use parties_ui::model::{AppSwitch, Onboarding, Presence, RoomId, ShellState, View};
use support::{POLL, STEP, TestServer, Wire, setup, shows, soon, start, until};

/// What the database holds of the App page, once `wanted` holds.
async fn stored(shell: &Shell, what: &str, wanted: impl Fn(&AppSettings) -> bool) {
    let core = shell.core().expect("running");
    let deadline = tokio::time::Instant::now() + STEP;
    loop {
        let app = soon(core.with_store(|store| store.app_settings().expect("readable")))
            .await
            .expect("the core is running");
        if wanted(&app) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the database never held it: {what}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// The owner's presence change for somebody else.
fn others_presence(owner: u64, wanted: v2::Presence) -> impl Fn(&Event) -> Option<()> {
    move |event| match event {
        Event::PresenceUpdated(update)
            if update.user_id != owner && update.presence == wanted as i32 =>
        {
            Some(())
        }
        _ => None,
    }
}

/// The user's room holds `people`.
fn in_room(room: u64, people: usize) -> impl Fn(&ShellState) -> bool {
    move |state| {
        state
            .voice_rooms
            .iter()
            .any(|voice| voice.id == RoomId(room) && voice.members.len() == people)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_switches_the_volume_and_do_not_disturb_gate_sounds_and_notices() {
    let dir = tempfile::tempdir().expect("a directory");
    let server = TestServer::start(dir.path());
    let mut owner = Wire::claim(&server, 1).await;
    let owner_id = owner.session.ready.owner_id;
    let code = owner.create_code().await;
    let room = owner.voice_room();
    let join_voice = || {
        Body::JoinVoice(v2::JoinVoice {
            channel_id: room,
            ..v2::JoinVoice::default()
        })
    };

    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(setup(data.path(), false), &fakes).await;
    let model = shell.model();
    model.onboarding_name_signal().set("Mila".to_owned());
    model.dispatch(Command::CreateIdentity);
    shows(&model, "the recovery phrase", |state| {
        matches!(state.onboarding, Some(Onboarding::Backup(_)))
    })
    .await;
    model.dispatch(Command::SetPhraseWritten(true));
    model.dispatch(Command::FinishBackup);
    shows(&model, "Home", |state| state.onboarding.is_none()).await;
    model.dispatch(Command::JoinWithCode);
    model.join_code_dialog_signal().set(code);
    model.dispatch(Command::ContinueJoin);
    let state = shows(&model, "the party", |state| {
        matches!(state.switcher.view, View::Party(_)) && !state.voice_rooms.is_empty()
    })
    .await;
    let View::Party(party) = state.switcher.view else {
        unreachable!();
    };
    model.dispatch(Command::JoinRoom(RoomId(room)));
    shows(&model, "the user in the room", in_room(room, 1)).await;
    // The user looks at another program: what happens is notified.
    fakes.window.set_in_front(false);

    // 1. Somebody comes: a sound and a notice, as the switch is on.
    owner.ok(join_voice()).await;
    until("the sound of somebody coming", || {
        fakes.cues.cues().contains(&Cue::UserJoined)
    })
    .await;
    until("the notice of somebody coming", || {
        fakes
            .notifier
            .shown()
            .iter()
            .any(|notice| notice.body.contains("joined"))
    })
    .await;

    // 2. The switch off: no sound and no notice for coming or going. The
    // slider of the volume counts at once, and is kept.
    model.dispatch(Command::SetAppSwitch(AppSwitch::NotifyRoomJoins, false));
    shows(&model, "the switch off", |state| {
        !state.app.is_on(AppSwitch::NotifyRoomJoins)
    })
    .await;
    model.sound_volume_signal().set(50);
    let (played, notices) = (fakes.cues.played().len(), fakes.notifier.shown().len());
    owner.ok(Body::LeaveVoice(v2::LeaveVoice {})).await;
    shows(&model, "the owner gone", in_room(room, 1)).await;
    owner.ok(join_voice()).await;
    shows(&model, "the owner back", in_room(room, 2)).await;
    model.dispatch(Command::ToggleMute);
    until("the sound of the mute", || {
        fakes.cues.cues()[played..].contains(&Cue::Mute)
    })
    .await;
    assert_eq!(fakes.cues.played()[played..], [(Cue::Mute, 0.5)]);
    assert_eq!(fakes.notifier.shown().len(), notices);
    stored(&shell, "the volume", |app| app.notification_volume == 50).await;

    // 3. "Do not disturb", with the switch on again: nothing of others,
    // and the user's own unmute still sounds. It is kept, and the party
    // hears of it.
    model.dispatch(Command::SetAppSwitch(AppSwitch::NotifyRoomJoins, true));
    model.dispatch(Command::SetPresence(Presence::DoNotDisturb));
    owner
        .event(
            "do not disturb",
            others_presence(owner_id, v2::Presence::DoNotDisturb),
        )
        .await;
    shows(&model, "do not disturb on the page", |state| {
        state.app.do_not_disturb && state.app.is_on(AppSwitch::NotifyRoomJoins)
    })
    .await;
    stored(&shell, "do not disturb", |app| app.do_not_disturb).await;
    let (played, notices) = (fakes.cues.played().len(), fakes.notifier.shown().len());
    owner.ok(Body::LeaveVoice(v2::LeaveVoice {})).await;
    shows(&model, "the owner gone", in_room(room, 1)).await;
    owner.ok(join_voice()).await;
    shows(&model, "the owner back", in_room(room, 2)).await;
    model.dispatch(Command::ToggleMute);
    until("the sound of the unmute", || {
        fakes.cues.cues()[played..].contains(&Cue::Unmute)
    })
    .await;
    assert_eq!(fakes.cues.played()[played..], [(Cue::Unmute, 0.5)]);
    assert_eq!(fakes.notifier.shown().len(), notices);
    soon(shell.stop()).await;

    // 4. The next run: the user is "Do not disturb" before any party is
    // connected, and the party is told so when it is.
    let again = Fakes::new();
    let shell = start(setup(data.path(), false), &again).await;
    let model = shell.model();
    assert_eq!(model.snapshot().me.presence, Presence::DoNotDisturb);
    model.dispatch(Command::ShowView(View::Party(party)));
    owner
        .event(
            "do not disturb again",
            others_presence(owner_id, v2::Presence::DoNotDisturb),
        )
        .await;
    soon(shell.stop()).await;

    drop(owner);
    server.shutdown().await;
}
