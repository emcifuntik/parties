//! Sounds and notifications against a real server: the App page has a card
//! for each, and a switch of the one does nothing to the other. A new
//! client has its sounds and asks the system to show nothing. The sounds
//! play at the volume of their slider, and "Do not disturb" silences what
//! others do, is kept, and is told to the party again on the next connect.
//!
//! The owner of the server comes into the user's room, leaves it and shares
//! a screen on the wire. That nothing played is proved by a sound that must
//! play after it: the user's own mute, which the shell hears of in order. A
//! notification is shown in the same turn as the sound of the event.

mod support;

use parties_audio::sounds::Cue;
use parties_desktop::services::fake::Fakes;
use parties_desktop::shell::Shell;
use parties_proto::v2::{self, client_frame::Body, event::Body as Event};
use parties_store::settings::AppSettings;
use parties_ui::model::{AppSwitch, Presence, RoomId, ShellState, View};
use parties_ui::{Command, ShellModel};
use support::{
    POLL, STEP, TestServer, Wire, join_party, make_identity, setup, shows, soon, start, until,
};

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

/// Turns a switch of the App page.
async fn turn(model: &ShellModel, switch: AppSwitch, on: bool) {
    model.dispatch(Command::SetAppSwitch(switch, on));
    shows(model, "the switch", |state| state.app.is_on(switch) == on).await;
}

/// The user in a voice room of the owner's party, who looks at another
/// program.
struct Scene {
    server: TestServer,
    owner: Wire,
    room: u64,
    data: tempfile::TempDir,
    fakes: Fakes,
    shell: Shell,
    model: ShellModel,
    /// The user's party.
    party: parties_ui::model::PartyId,
    /// The folder of the server.
    _dir: tempfile::TempDir,
}

impl Scene {
    async fn new() -> Self {
        let dir = tempfile::tempdir().expect("a directory");
        let server = TestServer::start(dir.path());
        let mut owner = Wire::claim(&server, 1).await;
        let code = owner.create_code().await;
        let room = owner.voice_room();
        let data = tempfile::tempdir().expect("a directory");
        let fakes = Fakes::new();
        let shell = start(setup(data.path(), false), &fakes).await;
        let model = shell.model();
        make_identity(&shell).await;
        let party = join_party(&shell, code).await;
        model.dispatch(Command::JoinRoom(RoomId(room)));
        shows(&model, "the user in the room", in_room(room, 1)).await;
        fakes.window.set_in_front(false);
        Self {
            server,
            owner,
            room,
            data,
            fakes,
            shell,
            model,
            party,
            _dir: dir,
        }
    }

    /// The owner comes into the room.
    async fn owner_comes(&mut self) {
        let join = v2::JoinVoice {
            channel_id: self.room,
            ..v2::JoinVoice::default()
        };
        self.owner.ok(Body::JoinVoice(join)).await;
        shows(&self.model, "the owner here", in_room(self.room, 2)).await;
    }

    /// The owner leaves the room.
    async fn owner_goes(&mut self) {
        self.owner.ok(Body::LeaveVoice(v2::LeaveVoice {})).await;
        shows(&self.model, "the owner gone", in_room(self.room, 1)).await;
    }

    /// Mutes or unmutes, waits for the sound of it, and returns every sound
    /// since `played`: that one is the last of them.
    ///
    /// The shell and the window read the engine each at its own pace: two
    /// events are two for the shell only when it was asked in between.
    async fn sounds_since(&self, played: usize) -> Vec<(Cue, f32)> {
        let muted = self.model.snapshot().me.muted;
        let own = if muted { Cue::Unmute } else { Cue::Mute };
        self.model.dispatch(Command::ToggleMute);
        until("the sound of the user's own mute", || {
            self.fakes.cues.cues()[played..].contains(&own)
        })
        .await;
        let mut sounds = self.fakes.cues.played()[played..].to_vec();
        let last = sounds.pop().expect("the sound of the mute");
        assert_eq!(last.0, own);
        sounds
    }

    fn played(&self) -> usize {
        self.fakes.cues.played().len()
    }

    fn notices(&self) -> usize {
        self.fakes.notifier.shown().len()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_client_is_heard_and_asks_the_system_to_show_nothing() {
    let mut scene = Scene::new().await;
    let played = scene.played();
    scene.owner_comes().await;
    assert_eq!(scene.sounds_since(played).await, [(Cue::UserJoined, 1.0)]);
    let share = Body::PublishTrack(v2::PublishTrack {
        kind: v2::TrackKind::Screen as i32,
        codec: v2::VideoCodec::H264 as i32,
        width: 1280,
        height: 720,
        ..v2::PublishTrack::default()
    });
    let played = scene.played();
    scene.owner.ok(share).await;
    shows(&scene.model, "the owner's stream", |state| {
        state
            .voice_rooms
            .iter()
            .any(|room| !room.streams.is_empty())
    })
    .await;
    assert_eq!(
        scene.sounds_since(played).await,
        [(Cue::StreamStarted, 1.0)]
    );
    let played = scene.played();
    scene.owner_goes().await;
    assert_eq!(scene.sounds_since(played).await, [(Cue::UserLeft, 1.0)]);
    assert_eq!(scene.notices(), 0, "{:?}", scene.fakes.notifier.shown());

    soon(scene.shell.stop()).await;
    drop(scene.owner);
    scene.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sound_and_its_notification_have_a_switch_each() {
    let mut scene = Scene::new().await;
    let model = scene.model.clone();

    // 1. Both on: a sound and a notice.
    turn(&model, AppSwitch::NoticeRoom, true).await;
    let played = scene.played();
    scene.owner_comes().await;
    assert_eq!(scene.sounds_since(played).await, [(Cue::UserJoined, 1.0)]);
    let shown = scene.fakes.notifier.shown();
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(shown[0].body.contains("joined"), "{shown:?}");

    // 2. The sound off, the notification on: a notice, and nothing is
    // heard of coming or going.
    turn(&model, AppSwitch::SoundRoom, false).await;
    let played = scene.played();
    scene.owner_goes().await;
    assert_eq!(scene.sounds_since(played).await, []);
    let played = scene.played();
    scene.owner_comes().await;
    assert_eq!(scene.sounds_since(played).await, []);
    assert_eq!(scene.notices(), 2);

    // 3. The other way round. The slider of the volume counts at once, and
    // is kept.
    turn(&model, AppSwitch::SoundRoom, true).await;
    turn(&model, AppSwitch::NoticeRoom, false).await;
    model.sound_volume_signal().set(50);
    let played = scene.played();
    scene.owner_goes().await;
    assert_eq!(scene.sounds_since(played).await, [(Cue::UserLeft, 0.5)]);
    let played = scene.played();
    scene.owner_comes().await;
    assert_eq!(scene.sounds_since(played).await, [(Cue::UserJoined, 0.5)]);
    assert_eq!(scene.notices(), 2);
    stored(&scene.shell, "the volume", |app| {
        app.notification_volume == 50
    })
    .await;

    soon(scene.shell.stop()).await;
    drop(scene.owner);
    scene.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn do_not_disturb_silences_others_and_is_kept() {
    let mut scene = Scene::new().await;
    let model = scene.model.clone();
    let owner_id = scene.owner.session.ready.owner_id;
    turn(&model, AppSwitch::NoticeRoom, true).await;
    turn(&model, AppSwitch::SoundStreams, false).await;

    // With both switches of the room on nothing of others is told, and the
    // user's own mute still sounds. It is kept, and the party hears of it.
    model.dispatch(Command::SetPresence(Presence::DoNotDisturb));
    scene
        .owner
        .event(
            "do not disturb",
            others_presence(owner_id, v2::Presence::DoNotDisturb),
        )
        .await;
    shows(&model, "do not disturb on the page", |state| {
        state.app.do_not_disturb
            && state.app.is_on(AppSwitch::NoticeRoom)
            && state.app.is_on(AppSwitch::SoundRoom)
    })
    .await;
    stored(&scene.shell, "do not disturb", |app| app.do_not_disturb).await;
    let played = scene.played();
    scene.owner_comes().await;
    assert_eq!(scene.sounds_since(played).await, []);
    let played = scene.played();
    scene.owner_goes().await;
    assert_eq!(scene.sounds_since(played).await, []);
    assert_eq!(scene.notices(), 0);
    soon(scene.shell.stop()).await;

    // The next run: the user is "Do not disturb" before any party is
    // connected, and the party is told so when it is. The switches are as
    // they were left, each of them.
    let again = Fakes::new();
    let shell = start(setup(scene.data.path(), false), &again).await;
    let model = shell.model();
    assert_eq!(model.snapshot().me.presence, Presence::DoNotDisturb);
    let app = model.app();
    let on = |switch| app.is_on(switch);
    assert!(on(AppSwitch::NoticeRoom) && !on(AppSwitch::NoticeStreams));
    assert!(on(AppSwitch::SoundRoom) && !on(AppSwitch::SoundStreams));
    model.dispatch(Command::ShowView(View::Party(scene.party)));
    scene
        .owner
        .event(
            "do not disturb again",
            others_presence(owner_id, v2::Presence::DoNotDisturb),
        )
        .await;
    soon(shell.stop()).await;

    drop(scene.owner);
    scene.server.shutdown().await;
}
