//! What the user set for other members outlives the session and the run:
//! the volume and the mute of their voice, of the sound of their stream and
//! of their music, kept in the client database by the engine.
//!
//! Two things are looked at: that the values are there, and that they are
//! in force before the first sound. The second is read from the counts of
//! the session (a packet of a muted member never reaches the mixer) and
//! from the virtual speakers, which are recorded from the start of a run.

mod support;

use core::time::Duration;
use std::sync::Arc;

use parties_audio::device::virtual_device::VirtualBackend;
use parties_core::video::{Codec, Scale};
use parties_core::{
    AudioControl, AudioState, MusicSource, ServerRef, SessionId, ShareKind, ShareSettings,
    ShareSource, SyntheticPattern, UserAudio, VideoHost, VoiceDiagnostics, limits,
};
use parties_proto::codes::CloseCode;
use parties_proto::v2::{self, ChannelKind, TrackKind};
use parties_store::{Heard, MemberAudio};
use parties_video::stream_audio::SyntheticStreamAudio;
use support::kept::{Installation, Run, connected};
use support::real::{RealServer, secret};
use support::room::RoomServer;
use support::sound::{HEARD, SILENT, amplitude, peak, tone};
use support::voice::{Voice, eventually, join};
use support::{Client, LOBBY, ME, TestServer, snapshot, soon, wait_for};

/// A member of every scripted server.
const JONAS: u64 = 8;
/// The tone Mila says.
const VOICE_HZ: f64 = 600.0;
/// The tone of the left channel of what she shares.
const SHARED_HZ: f64 = 440.0;

fn close_to(volume: f32, wanted: f32) -> bool {
    (volume - wanted).abs() < 1e-4
}

/// How a member is heard: voice, stream, music.
fn heard(audio: &AudioState, session: SessionId, user_id: u64) -> [UserAudio; 3] {
    [
        audio.user(session, user_id),
        audio.stream(session, user_id),
        audio.music(session, user_id),
    ]
}

/// Sets the volumes of a member's voice, stream and music, and mutes all
/// three or none.
fn set(audio: &AudioControl, session: SessionId, user_id: u64, volumes: [f32; 3], muted: bool) {
    let [voice, stream, music] = volumes;
    audio.set_user_volume(session, user_id, voice).unwrap();
    audio.set_stream_volume(session, user_id, stream).unwrap();
    audio.set_music_volume(session, user_id, music).unwrap();
    if muted {
        audio.set_user_muted(session, user_id, true).unwrap();
        audio.set_stream_muted(session, user_id, true).unwrap();
        audio.set_music_muted(session, user_id, true).unwrap();
    }
}

#[track_caller]
fn assert_heard(run: &Run, session: SessionId, user_id: u64, volumes: [f32; 3], muted: bool) {
    let audio = run.client.engine.audio().state();
    let heard = heard(&audio, session, user_id);
    for (heard, volume) in heard.iter().zip(volumes) {
        assert!(
            close_to(heard.volume, volume) && heard.muted == muted,
            "{heard:?} is not {volume}, muted {muted}"
        );
    }
}

fn diagnostics(client: &Client, session: SessionId) -> VoiceDiagnostics {
    client.reader(session).voice_diagnostics()
}

/// A real server whose owner is in a voice room, talks, shares a screen
/// with its sound, and shares music.
struct Party {
    server: RealServer,
    room: u64,
    code: String,
    /// Mila, and what keeps her in the room.
    mila: Client,
    session: SessionId,
    user_id: u64,
    screen: u32,
}

impl Party {
    async fn start(seed: u8, owner_seed: u8) -> Self {
        let server = RealServer::start(seed);
        let devices = VirtualBackend::null();
        let host =
            VideoHost::synthetic().with_stream_audio(Arc::new(SyntheticStreamAudio::default()));
        let mila = Client::with_audio_and_video(owner_seed, devices.clone(), host);
        // A sine is noise to the suppressor: it would be taken out.
        let audio = mila.engine.audio();
        audio.update_settings(|settings| settings.noise_suppression = false);
        let link = ServerRef::link(&server.link(None)).expect("a link");
        let owner = link
            .with_display_name("Mila")
            .with_join_code(server.owner_code());
        let session = connected(soon(mila.engine.connect(owner)).await);
        let handle = mila.engine.session(session).expect("the session");
        let room = soon(handle.request(v2::CreateChannel {
            kind: ChannelKind::Voice as i32,
            name: "stage".to_owned(),
            ..v2::CreateChannel::default()
        }))
        .await
        .expect("a voice room")
        .id;
        let code = soon(handle.request(v2::CreateJoinCode {
            max_uses: 8,
            ..v2::CreateJoinCode::default()
        }))
        .await
        .expect("a join code")
        .code;

        join(&mila, session, room).await;
        devices.feed_capture(&tone(VOICE_HZ, 120.0));
        let video = mila.engine.video();
        let pattern = ShareSource::Synthetic(SyntheticPattern {
            kind: ShareKind::Screen,
            width: 320,
            height: 180,
            fps: 15,
            detail: 0,
        });
        let settings = ShareSettings {
            scale: Scale::Full,
            max_height: None,
            fps: 15,
            bitrate_bps: 500_000,
            codec: Codec::Av1,
            audio: true,
        };
        soon(video.share(session, pattern, settings))
            .await
            .expect("the share goes live");
        soon(video.share_music(session, MusicSource::System))
            .await
            .expect("the music goes live");
        let state = handle.state();
        let share = state.shares.get(ShareKind::Screen).expect("the share");
        let screen = share.track_id.expect("a live share has its track");
        Self {
            server,
            room,
            code,
            user_id: state.user_id,
            mila,
            session,
            screen,
        }
    }

    /// The first run of a member's client: it signs in with the join code,
    /// sets how it hears Mila without ever having heard her, and ends.
    async fn first_run(&self, client: &Installation, name: &str, volumes: [f32; 3], muted: bool) {
        let run = client.start();
        let link = ServerRef::link(&self.server.link(None)).expect("a link");
        let session = run
            .connect(
                link.with_display_name(name)
                    .with_join_code(secret(&self.code)),
            )
            .await;
        let audio = run.client.engine.audio();
        set(&audio, session, self.user_id, volumes, muted);
        run.close().await;
    }

    /// Signs a run in, goes into the room and watches Mila's stream, whose
    /// tracks the run then receives.
    async fn come_in(&self, run: &Run) -> SessionId {
        let session = run
            .connect(ServerRef::link(&self.server.link(None)).expect("a link"))
            .await;
        let mut reader = run.client.reader(session);
        wait_for(&mut reader, |state| state.channels.contains(self.room)).await;
        let video = run.client.engine.video();
        let handle = run.client.engine.session(session).expect("the session");
        soon(handle.join_voice(self.room, &video.decode_codecs()))
            .await
            .expect("joined");
        wait_for(&mut reader, |state| {
            let sound = state.streams.get(self.screen);
            sound.is_some_and(|stream| stream.audio_track.is_some())
                && state
                    .tracks_in(self.room)
                    .any(|track| track.kind == TrackKind::AuxAudio as i32)
        })
        .await;
        soon(video.watch(session, self.screen))
            .await
            .expect("the server confirms the subscription");
        session
    }
}

/// Waits until the speakers of a run play a tone of `hz`.
#[track_caller]
fn hears(run: &Run, hz: f64) -> impl Future<Output = ()> {
    soon(async move {
        loop {
            let _ = run.devices.take_played();
            tokio::time::sleep(Duration::from_millis(300)).await;
            if amplitude(&run.devices.take_played(), hz) > HEARD {
                return;
            }
        }
    })
}

/// The acceptance of the whole: two members set how they hear a third,
/// their clients end and start again, and nothing of what they turned off
/// is heard even once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_was_set_holds_from_the_first_packet_of_the_next_run() {
    let party = Party::start(200, 61).await;
    let (muting, quiet) = (Installation::new(62), Installation::new(63));
    let volumes = [0.4, 0.25, 1.5];
    party.first_run(&muting, "Jonas", volumes, true).await;
    party.first_run(&quiet, "Lena", [0.0; 3], false).await;

    let (muting, quiet) = (muting.start(), quiet.start());
    let jonas = party.come_in(&muting).await;
    let lena = party.come_in(&quiet).await;
    // The values are what the first run left.
    assert_heard(&muting, jonas, party.user_id, volumes, true);
    assert_heard(&quiet, lena, party.user_id, [0.0; 3], false);

    // Jonas muted Mila: no packet of hers was handed to the mixer, not of
    // what she says, not of her stream, not of her music.
    eventually("Mila's packets arrive", || {
        diagnostics(&muting.client, jonas).muted > 200
    })
    .await;
    assert_eq!(diagnostics(&muting.client, jonas).played, 0);
    assert!(peak(&muting.devices.take_played()) == 0.0);

    // Lena turned her down to nothing: her packets are mixed, and the
    // speakers are silent. That the volume is there with the very first
    // packet is what `first_volume.rs` of `parties-audio` and the unit test
    // of `session/media.rs` prove: here it would also pass a moment late.
    eventually("Mila's packets are played", || {
        diagnostics(&quiet.client, lena).played > 300
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let played = quiet.devices.take_played();
    assert!(!played.is_empty(), "the speakers run");
    assert!(peak(&played) == 0.0, "a peak of {}", peak(&played));

    // All three were there to be heard.
    let audio = quiet.client.engine.audio();
    audio.set_user_volume(lena, party.user_id, 1.0).unwrap();
    hears(&quiet, VOICE_HZ).await;
    audio.set_user_volume(lena, party.user_id, 0.0).unwrap();
    audio.set_stream_volume(lena, party.user_id, 1.0).unwrap();
    hears(&quiet, SHARED_HZ).await;
    audio.set_stream_volume(lena, party.user_id, 0.0).unwrap();
    audio.set_music_volume(lena, party.user_id, 1.0).unwrap();
    hears(&quiet, SHARED_HZ).await;
    let audio = muting.client.engine.audio();
    audio.set_music_muted(jonas, party.user_id, false).unwrap();
    hears(&muting, SHARED_HZ).await;

    muting.close().await;
    quiet.close().await;
    party.mila.engine.disconnect(party.session).await;
    party.server.shutdown().await;
}

/// Within one run: a connection that breaks and comes back, and a user who
/// leaves the party and comes back at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_muted_member_stays_muted_over_a_reconnect_and_a_new_session() {
    let server = RoomServer::start(201, "Night Shift");
    let mila = Voice::in_lobby(64, &server).await;
    let jonas = Voice::in_lobby(65, &server).await;
    mila.talk(VOICE_HZ);
    jonas.hears(VOICE_HZ).await;
    jonas
        .audio
        .set_user_muted(jonas.session, mila.user_id, true)
        .unwrap();
    jonas.hears_no(VOICE_HZ).await;
    let before = jonas.diagnostics();

    server.close_all(CloseCode::ServerShutdown);
    jonas
        .diagnosed(|sample| sample.muted > before.muted + 100)
        .await;
    assert_eq!(jonas.diagnostics().played, before.played);
    assert!(jonas.audio.state().user(jonas.session, mila.user_id).muted);

    // The volume is set right before the user leaves: it is not in the
    // database yet, and it is there when they come back.
    jonas
        .audio
        .set_user_volume(jonas.session, mila.user_id, 0.3)
        .unwrap();
    assert!(soon(jonas.client.engine.disconnect(jonas.session)).await);
    assert!(jonas.audio.state().users.is_empty());
    let _ = jonas.devices.take_played();
    let session = jonas.client.join_link(&server.link()).await;
    assert_ne!(session, jonas.session);
    let audio = jonas.audio.state().user(session, mila.user_id);
    assert!(audio.muted && close_to(audio.volume, 0.3), "{audio:?}");
    join(&jonas.client, session, LOBBY).await;
    eventually("Mila's packets arrive", || {
        diagnostics(&jonas.client, session).muted > 100
    })
    .await;
    assert_eq!(diagnostics(&jonas.client, session).played, 0);
    assert!(amplitude(&jonas.devices.take_played(), VOICE_HZ) < SILENT);
}

/// Two parties give two people the same user id. What is set for one is
/// not for the other, and it follows the party, not its address.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parties_do_not_mix_and_one_that_moved_is_the_same() {
    let night = TestServer::start(1, snapshot("Night Shift"));
    let day = TestServer::start(2, snapshot("Day Shift"));
    let link = |server: &TestServer| ServerRef::link(&server.link(None)).expect("a link");
    let client = Installation::new(66);

    let run = client.start();
    let at_night = run.connect(link(&night)).await;
    let by_day = run.connect(link(&day)).await;
    let audio = run.client.engine.audio();
    set(&audio, at_night, JONAS, [0.2, 0.4, 0.6], true);
    assert_heard(&run, by_day, JONAS, [1.0; 3], false);
    set(&audio, by_day, JONAS, [1.2, 1.4, 1.6], false);
    run.close().await;

    let run = client.start();
    let by_day = run.connect(link(&day)).await;
    assert_heard(&run, by_day, JONAS, [1.2, 1.4, 1.6], false);
    // The first party moved: its key is the pinned one, its address new.
    night.shutdown().await;
    let night = TestServer::start(1, snapshot("Night Shift"));
    let moved = ServerRef::address(night.party_address());
    let at_night = run.connect(moved).await;
    assert_heard(&run, at_night, JONAS, [0.2, 0.4, 0.6], true);
    assert_heard(&run, by_day, JONAS, [1.2, 1.4, 1.6], false);

    // Leaving a party and taking it off the list takes its rows along: the
    // same server is a new party afterwards.
    assert!(soon(run.client.engine.disconnect(at_night)).await);
    let gone = run
        .client
        .store(|store| {
            let parties = store.parties().expect("the list");
            let night = parties.iter().find(|party| party.name == "Night Shift");
            let night = night.expect("the party").id;
            assert_eq!(store.member_audio(night).expect("the rows").len(), 1);
            store.remove_party(night).expect("removed")
        })
        .await;
    assert!(gone);
    let at_night = run.connect(link(&night)).await;
    assert_heard(&run, at_night, JONAS, [1.0; 3], false);
    run.close().await;
}

/// How the client database has the voice of [`JONAS`] heard.
fn kept(client: &Installation) -> Option<Heard> {
    let store = client.store();
    let party = store.parties().expect("the list")[0].id;
    let members = store.member_audio(party).expect("the rows");
    members.get(&JONAS).map(|audio| audio.voice)
}

const fn at(volume: u16) -> Option<Heard> {
    Some(Heard {
        volume,
        muted: false,
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_drag_is_a_few_writes_and_its_end_is_what_is_kept() {
    let server = TestServer::start(3, snapshot("Night Shift"));
    let client = Installation::new(67);
    let run = client.start();
    let session = run
        .connect(ServerRef::link(&server.link(None)).expect("a link"))
        .await;
    // Counts every row of a member, and of the settings, that is written.
    let outside = client.second_connection();
    outside
        .execute_batch(
            "CREATE TABLE seen (what TEXT);
             CREATE TRIGGER member_seen AFTER INSERT ON member_audio
                 BEGIN INSERT INTO seen VALUES ('member'); END;
             CREATE TRIGGER setting_seen AFTER INSERT ON settings
                 WHEN new.key = 'voice.input_volume'
                 BEGIN INSERT INTO seen VALUES ('setting'); END;",
        )
        .expect("the triggers");
    let writes = |what: &str| -> i64 {
        outside
            .query_row("SELECT count(*) FROM seen WHERE what = ?1", [what], |row| {
                row.get(0)
            })
            .expect("a count")
    };

    let audio = run.client.engine.audio();
    for step in 1..=100_u8 {
        let position = f32::from(step) / 200.0;
        audio.set_user_volume(session, JONAS, position).unwrap();
        audio.update_settings(|settings| settings.input_volume = position);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // The last value of a hundred, a moment after the slider rested.
    soon(async {
        while kept(&client) != at(50) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    for what in ["member", "setting"] {
        let writes = writes(what);
        assert!((1..=5).contains(&writes), "{writes} writes for {what}");
    }

    // The client ends in the middle of the next drag.
    for step in 1..=100_u8 {
        let position = 1.0 + f32::from(step) / 200.0;
        audio.set_user_volume(session, JONAS, position).unwrap();
        audio.update_settings(|settings| settings.input_volume = position);
    }
    run.close().await;
    assert_eq!(kept(&client), at(150));
    let voice = client.store().voice_settings().expect("the settings");
    assert_eq!(voice.input_volume, 150);

    // The next run starts from both, and a member who is back at the
    // default has no row any more.
    let run = client.start();
    let audio = run.client.engine.audio();
    assert!(close_to(audio.state().settings.input_volume, 1.5));
    let session = run
        .connect(ServerRef::link(&server.link(None)).expect("a link"))
        .await;
    assert_heard(&run, session, JONAS, [1.5, 1.0, 1.0], false);
    audio.set_user_volume(session, JONAS, 1.0).unwrap();
    run.close().await;
    assert_eq!(kept(&client), None);
}

/// A write that fails costs the row and nothing else: what one hears stays,
/// and the next change is written.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_that_fails_leaves_what_one_hears() {
    let server = TestServer::start(4, snapshot("Night Shift"));
    let client = Installation::new(68);
    let run = client.start();
    let session = run
        .connect(ServerRef::link(&server.link(None)).expect("a link"))
        .await;
    let outside = client.second_connection();
    outside
        .execute_batch(
            "CREATE TRIGGER full BEFORE INSERT ON member_audio
                 BEGIN SELECT RAISE(ABORT, 'the disk is full'); END;",
        )
        .expect("the trigger");
    let audio = run.client.engine.audio();
    audio.set_user_volume(session, JONAS, 0.5).unwrap();
    tokio::time::sleep(limits::SETTINGS_PERSIST_DELAY * 3).await;
    assert_eq!(kept(&client), None);
    assert_heard(&run, session, JONAS, [0.5, 1.0, 1.0], false);

    outside.execute_batch("DROP TRIGGER full").expect("dropped");
    audio.set_user_muted(session, JONAS, true).unwrap();
    run.close().await;
    assert_eq!(
        kept(&client),
        Some(Heard {
            volume: 50,
            muted: true
        })
    );
}

/// More rows than a party may have, and values nobody could set: the
/// session begins, with what can be right.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_damaged_database_does_not_keep_anybody_out() {
    let server = TestServer::start(5, snapshot("Night Shift"));
    let link = || ServerRef::link(&server.link(None)).expect("a link");
    let client = Installation::new(69);
    let run = client.start();
    run.connect(link()).await;
    run.close().await;
    let muted = MemberAudio {
        voice: Heard {
            volume: 100,
            muted: true,
        },
        ..MemberAudio::default()
    };
    let mut store = client.store();
    let party = store.parties().expect("the list")[0].id;
    store.set_member_audio(party, &[(ME, muted)]).unwrap();
    drop(store);
    client
        .second_connection()
        .execute_batch(
            "WITH RECURSIVE ids(id) AS (SELECT 1000 UNION ALL SELECT id + 1 FROM ids WHERE id < 9000)
             INSERT INTO member_audio SELECT party_id, id, 50, 0, 100, 0, 100, 0, 0
                 FROM member_audio, ids;
             INSERT INTO member_audio SELECT party_id, 8, 70000, 9, -3, 0, 60, 0, 5
                 FROM member_audio WHERE user_id = 7;",
        )
        .expect("the rows");

    let run = client.start();
    let session = run.connect(link()).await;
    let audio = run.client.engine.audio().state();
    assert!(audio.user(session, ME).muted);
    assert_heard(&run, session, JONAS, [1.0, 1.0, 0.6], false);
    assert!(audio.users.len() < parties_store::limits::MAX_MEMBER_AUDIO_ROWS);
    run.close().await;
}
