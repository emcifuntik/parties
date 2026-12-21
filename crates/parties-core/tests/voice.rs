//! Voice, end to end on the loopback interface: engines in a voice room of
//! a forwarding test server, with synthetic audio devices
//! (`docs/rust-rewrite/08-client-design.md` sections 2 and 4;
//! `docs/rust-rewrite/03-protocol-v2.md` section 6).
//!
//! No test here opens a device of the machine, plays a sound or records
//! one. Every engine runs on a virtual microphone that captures the tone
//! the test feeds it and on virtual speakers that keep what they are
//! given (`parties_audio::device::virtual_device`). The audio worker, the
//! codec, the jitter buffers and the mixer are the real ones, and so is
//! the transport.
//!
//! What a test asserts is energy at the frequency a member sent, never
//! samples (`support::sound`), and counters. Time is real: a test waits
//! for a tone to arrive, with a bound, and listens for a while to say
//! that none does.

mod support;

use core::time::Duration;
use std::sync::Arc;

use parties_audio::device::virtual_device::VirtualBackend;
use parties_audio::device::{DeviceList, Direction};
use parties_core::{
    AudioControl, Change, ChangeStream, ConnectionState, DeviceChoice, DeviceId, DeviceInfo,
    DeviceProblem, InputMode, LeaveCause, RequestError, SessionId, SessionState, Update,
    VoiceDiagnostics,
};
use parties_proto::bytes::{BufMut, Bytes, BytesMut};
use parties_proto::codes::CloseCode;
use parties_proto::ids::TrackId;
use parties_proto::media::{AudioFlags, AudioHeader};
use parties_proto::v2::{self, StatusCode};
use parties_testkit::relay::{ImpairedRelay, LinkImpairment};
use support::room::{RoomServer, STAGE};
use support::sound::{HEARD, SILENT, amplitude, peak, tone};
use support::{Client, LOBBY, config, soon, wait_for};

/// What the three members of the tests send, so that a listener can tell
/// them apart. None is a harmonic of another.
const A_HZ: f64 = 440.0;
const B_HZ: f64 = 620.0;

/// How long a test waits for a tone to arrive. A tone needs a join, a
/// track, the devices and the jitter buffer's 80 ms: well under a second
/// on an idle machine. The bound is for a busy one.
const ARRIVES_WITHIN: Duration = Duration::from_secs(15);

/// How long after a path was closed sound may still come out: what the
/// jitter buffers and the device still hold, and the way of the request.
const SETTLE: Duration = Duration::from_millis(800);

/// How long a test listens to say that nothing arrives.
const LISTEN: Duration = Duration::from_millis(600);

/// An engine with synthetic audio devices, signed in to a server.
struct Voice {
    client: Client,
    /// The virtual devices: the microphone is fed, the speakers are read.
    devices: VirtualBackend,
    audio: AudioControl,
    session: SessionId,
    user_id: u64,
}

impl Voice {
    /// An engine with the identity of `seed`, with virtual devices and no
    /// session yet.
    fn engine(seed: u8) -> (Client, VirtualBackend, AudioControl) {
        let devices = VirtualBackend::null();
        devices.record_playback(true);
        let client = Client::with_audio(seed, config(), devices.clone());
        let audio = client.engine.audio();
        // A sine is noise to the suppressor: it would be taken out.
        audio.update_settings(|settings| settings.noise_suppression = false);
        (client, devices, audio)
    }

    /// Signs an engine with the identity of `seed` in to `server`.
    async fn connect(seed: u8, server: &RoomServer) -> Self {
        let (client, devices, audio) = Self::engine(seed);
        let session = client.join_link(&server.link()).await;
        let user_id = client.state(session).user_id;
        Self {
            client,
            devices,
            audio,
            session,
            user_id,
        }
    }

    /// Signs in and joins the lobby.
    async fn in_lobby(seed: u8, server: &RoomServer) -> Self {
        let voice = Self::connect(seed, server).await;
        voice.join(LOBBY).await;
        voice
    }

    fn state(&self) -> Arc<SessionState> {
        self.client.state(self.session)
    }

    fn diagnostics(&self) -> VoiceDiagnostics {
        self.client.reader(self.session).voice_diagnostics()
    }

    /// Joins a voice room and waits until the server has given the
    /// microphone its track there.
    async fn join(&self, room: u64) {
        join(&self.client, self.session, room).await;
    }

    /// Lets the virtual microphone hear a tone for the next minute.
    fn talk(&self, hz: f64) {
        self.devices.feed_capture(&tone(hz, 60.0));
    }

    /// What the virtual speakers play during `time`, from now.
    async fn listen(&self, time: Duration) -> Vec<f32> {
        let _ = self.devices.take_played();
        tokio::time::sleep(time).await;
        self.devices.take_played()
    }

    /// Waits until the speakers play a tone of `hz`.
    async fn hears(&self, hz: f64) {
        let deadline = tokio::time::Instant::now() + ARRIVES_WITHIN;
        loop {
            let played = self.listen(Duration::from_millis(300)).await;
            let level = amplitude(&played, hz);
            if level > HEARD {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "a tone of {hz} Hz did not arrive (last level {level:.4})"
            );
        }
    }

    /// Lets what is on its way run out, however long that takes on this
    /// machine, and asserts that the speakers then play no tone of `hz`
    /// for [`LISTEN`]. A tone that goes on never runs out, and fails.
    async fn hears_no(&self, hz: f64) {
        let deadline = tokio::time::Instant::now() + ARRIVES_WITHIN;
        tokio::time::sleep(SETTLE).await;
        loop {
            let played = self.listen(LISTEN).await;
            let level = amplitude(&played, hz);
            if level < SILENT {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "a tone of {hz} Hz is played: {level:.4}"
            );
        }
    }

    /// Waits until the speakers have played nothing at all for a while:
    /// a talkspurt that was fed to someone's microphone has run out.
    async fn quiet(&self) {
        let deadline = tokio::time::Instant::now() + ARRIVES_WITHIN;
        loop {
            let played = self.listen(Duration::from_millis(400)).await;
            if peak(&played) < 0.001 {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the speakers do not fall silent"
            );
        }
    }

    /// Waits for a sample of the diagnostics that satisfies `wanted`.
    async fn diagnosed(&self, wanted: impl Fn(&VoiceDiagnostics) -> bool) -> VoiceDiagnostics {
        let mut reader = self.client.reader(self.session);
        soon(async {
            loop {
                let sample = reader.voice_diagnostics();
                if wanted(&sample) {
                    return sample;
                }
                reader
                    .voice_diagnostics_changed()
                    .await
                    .expect("the session is alive");
            }
        })
        .await
    }
}

impl Voice {
    /// A member on loudspeakers, signed in and in the lobby: its virtual
    /// microphone hears what its virtual speakers play, and nothing else.
    async fn on_loudspeakers(seed: u8, server: &RoomServer) -> Self {
        let devices = VirtualBackend::loopback();
        devices.record_playback(true);
        let client = Client::with_audio(seed, config(), devices.clone());
        let audio = client.engine.audio();
        audio.update_settings(|settings| settings.noise_suppression = false);
        let session = client.join_link(&server.link()).await;
        let user_id = client.state(session).user_id;
        let voice = Self {
            client,
            devices,
            audio,
            session,
            user_id,
        };
        voice.join(LOBBY).await;
        voice
    }

    /// Waits until the speakers have not played a tone of `hz` for a
    /// while.
    async fn stops_hearing(&self, hz: f64) {
        let deadline = tokio::time::Instant::now() + ARRIVES_WITHIN;
        loop {
            let played = self.listen(LISTEN).await;
            let level = amplitude(&played, hz);
            if level < SILENT {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "a tone of {hz} Hz is still played: {level:.4}"
            );
        }
    }
}

/// Joins a voice room with a session and waits until the server has given
/// the microphone its track there.
async fn join(client: &Client, session: SessionId, room: u64) {
    let handle = client.engine.session(session).expect("the session");
    assert_eq!(soon(handle.join_voice(room, &[])).await, Ok(()));
    let mut reader = client.reader(session);
    wait_for(&mut reader, |state| {
        state.own_voice_state().map(|own| own.channel_id) == Some(room)
            && state
                .tracks_in(room)
                .any(|track| track.session_id == state.server_session_id)
    })
    .await;
}

/// Waits until `wanted` holds for what the server counted, and fails when
/// it does not within a step.
async fn eventually(what: &str, wanted: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + support::STEP;
    while !wanted() {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Asserts that a member sends nothing: after what was on its way has
/// arrived, the server's count of its datagrams stands still.
async fn sends_nothing(server: &RoomServer, user_id: u64) {
    tokio::time::sleep(SETTLE).await;
    let before = server.traffic(user_id).received;
    tokio::time::sleep(LISTEN).await;
    let after = server.traffic(user_id).received;
    assert_eq!(after, before, "the member still sends");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tone_reaches_everyone_else_in_the_room() {
    let server = RoomServer::start(1, "Night Shift");
    let alice = Voice::in_lobby(21, &server).await;
    let bob = Voice::in_lobby(22, &server).await;
    let carol = Voice::in_lobby(23, &server).await;
    alice.talk(A_HZ);

    // Both of the others hear her, and she does not hear herself.
    bob.hears(A_HZ).await;
    carol.hears(A_HZ).await;
    let own = alice.listen(LISTEN).await;
    assert!(amplitude(&own, A_HZ) < SILENT);

    // Each engine has one session, and it has the microphone.
    for voice in [&alice, &bob, &carol] {
        assert_eq!(voice.client.engine.microphone_owner(), Some(voice.session));
        let audio = voice.audio.state();
        assert!(audio.running);
        assert_eq!(
            audio
                .input
                .active
                .as_ref()
                .map(|device| device.name.as_str()),
            Some("Virtual microphone")
        );
        assert_eq!(audio.output.problem, None);
    }

    // Who speaks: Alice, as Bob sees her and as she sees herself. Bob,
    // whose microphone hears nothing, does not.
    let alice_session = alice.state().server_session_id;
    let mut reader = bob.client.reader(bob.session);
    let state = wait_for(&mut reader, |state| state.speaking.contains(&alice_session)).await;
    assert!(!state.speaking.contains(&state.server_session_id));
    let mut reader = alice.client.reader(alice.session);
    wait_for(&mut reader, |state| state.speaking.contains(&alice_session)).await;

    // The input meter moves and the gate is open.
    let mut meter = alice.audio.clone();
    soon(async {
        loop {
            let levels = meter.levels_changed().await;
            if levels.input > 0.5 && levels.gate_open {
                break;
            }
        }
    })
    .await;
    assert!(!bob.audio.levels().gate_open);

    // The diagnostics: datagrams left Alice and arrived at Bob, on the
    // tracks the server assigned.
    let sent = alice.diagnosed(|sample| sample.sent > 50).await;
    assert_eq!(sent.track, server.track(alice.user_id));
    assert!(sent.rtt.is_some());
    assert_eq!(
        (sent.gate_dropped, sent.send_failed, sent.received),
        (0, 0, 0)
    );
    let received = bob.diagnosed(|sample| sample.played > 50).await;
    assert!(received.received >= received.played);
    assert_eq!(
        (received.malformed, received.unknown_sender, received.sent),
        (0, 0, 0)
    );
    assert!(server.traffic(alice.user_id).forwarded > 50);
    assert_eq!(server.traffic(bob.user_id).received, 0);

    // Alice leaves: she stops speaking for Bob, her devices close, and
    // nobody has the microphone on her engine.
    let handle = alice
        .client
        .engine
        .session(alice.session)
        .expect("the session");
    let mut changes = bob.client.reader(bob.session).changes();
    assert_eq!(soon(handle.leave_voice()).await, Ok(()));
    soon(async {
        loop {
            match changes.next().await {
                Some(Update::Batch(batch)) => {
                    if batch.changes.contains(&Change::Speaking {
                        session_id: alice_session,
                        speaking: false,
                    }) {
                        break;
                    }
                }
                other => panic!("a batch of changes was expected, not {other:?}"),
            }
        }
    })
    .await;
    assert!(bob.state().speaking.is_empty());
    let mut audio = alice.audio.clone();
    let stopped = soon(audio.wait_for(|state| !state.running)).await;
    assert_eq!(stopped.input.active, None);
    assert_eq!(alice.client.engine.microphone_owner(), None);
    bob.hears_no(A_HZ).await;
}

/// Echo, end to end: Bob listens on loudspeakers, so his microphone picks
/// up what Alice says and sends it back to her. With echo cancellation
/// on, it does not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn echo_cancellation_keeps_loudspeakers_from_sending_a_voice_back() {
    let server = RoomServer::start(1, "Night Shift");
    let alice = Voice::in_lobby(21, &server).await;
    let bob = Voice::on_loudspeakers(22, &server).await;
    assert!(!bob.audio.state().settings.echo_cancellation);
    alice.talk(A_HZ);

    // Without: Bob hears her, and she hears herself coming back from him.
    bob.hears(A_HZ).await;
    alice.hears(A_HZ).await;
    let echoed = server.traffic(bob.user_id).received;
    assert!(echoed > 0, "Bob sent her voice back");

    // Bob turns echo cancellation on: he still hears her, and she no
    // longer hears herself.
    bob.audio
        .update_settings(|settings| settings.echo_cancellation = true);
    alice.stops_hearing(A_HZ).await;
    bob.hears(A_HZ).await;
    alice.hears_no(A_HZ).await;

    // Off again: the echo is back.
    bob.audio
        .update_settings(|settings| settings.echo_cancellation = false);
    alice.hears(A_HZ).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mute_stops_the_microphone_and_a_refusal_is_rolled_back() {
    let server = RoomServer::start(1, "Night Shift");
    let alice = Voice::in_lobby(21, &server).await;
    let bob = Voice::in_lobby(22, &server).await;
    alice.talk(A_HZ);
    bob.hears(A_HZ).await;
    let handle = alice
        .client
        .engine
        .session(alice.session)
        .expect("the session");
    let alice_session = alice.state().server_session_id;

    // Muted. The microphone stops at once: what the server still gets
    // after the call returned is what was on its way, a fifth of a second
    // of voice at most, and then nothing.
    assert_eq!(soon(handle.set_muted(true)).await, Ok(()));
    assert!(alice.state().voice.muted);
    let at_mute = server.traffic(alice.user_id).received;
    sends_nothing(&server, alice.user_id).await;
    let after_mute = server.traffic(alice.user_id).received - at_mute;
    assert!(after_mute <= 10, "{after_mute} datagrams after the mute");
    bob.hears_no(A_HZ).await;
    // Everyone is told, and nobody sees her speak.
    let mut reader = bob.client.reader(bob.session);
    wait_for(&mut reader, |state| {
        state
            .voice_states
            .get(alice_session)
            .is_some_and(|voice| voice.self_muted)
            && state.speaking.is_empty()
    })
    .await;
    assert!(alice.state().speaking.is_empty());

    // Unmuted: she is heard again.
    assert_eq!(soon(handle.set_muted(false)).await, Ok(()));
    bob.hears(A_HZ).await;

    // The server refuses the change. The flag was set at once, and it is
    // back as it was when the call returns: the microphone runs on.
    server.refuse_voice_state(Some(StatusCode::PermissionDenied));
    let mut changes = alice.client.reader(alice.session).changes();
    let refused = soon(handle.set_muted(true)).await;
    assert!(matches!(
        refused,
        Err(RequestError::PermissionDenied { .. })
    ));
    assert!(!alice.state().voice.muted);
    // The state went there and back.
    let mut flips = 0;
    while flips < 2 {
        match soon(changes.next()).await {
            Some(Update::Batch(batch)) => {
                flips += batch
                    .changes
                    .iter()
                    .filter(|change| **change == Change::Voice)
                    .count();
            }
            other => panic!("a batch of changes was expected, not {other:?}"),
        }
    }
    let refused = soon(handle.set_deafened(true)).await;
    assert!(matches!(
        refused,
        Err(RequestError::PermissionDenied { .. })
    ));
    assert!(!alice.state().voice.deafened);
    bob.hears(A_HZ).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deafen_silences_the_speakers_and_the_microphone() {
    let server = RoomServer::start(1, "Night Shift");
    let alice = Voice::in_lobby(21, &server).await;
    let bob = Voice::in_lobby(22, &server).await;
    alice.talk(A_HZ);
    bob.talk(B_HZ);
    bob.hears(A_HZ).await;
    alice.hears(B_HZ).await;
    let handle = bob.client.engine.session(bob.session).expect("the session");

    // Bob deafens himself. The server keeps sending him Alice's voice
    // (this one gets it wrong on purpose): it is his client that plays
    // none of it.
    server.set_leaky(true);
    assert_eq!(soon(handle.set_deafened(true)).await, Ok(()));
    tokio::time::sleep(SETTLE).await;
    let played = bob.listen(LISTEN).await;
    assert!(peak(&played) < 0.001, "the speakers play {}", peak(&played));
    let deafened = bob.diagnosed(|sample| sample.unplayed > 20).await;
    let played_before = deafened.played;
    // A deafened user says nothing either, as in 1.x.
    sends_nothing(&server, bob.user_id).await;
    alice.hears_no(B_HZ).await;
    assert!(!bob.state().voice.muted, "deafened is not muted");
    let still = bob
        .diagnosed(|sample| sample.unplayed > deafened.unplayed)
        .await;
    assert_eq!(still.played, played_before);

    // Undeafened: both ways are open again.
    assert_eq!(soon(handle.set_deafened(false)).await, Ok(()));
    bob.hears(A_HZ).await;
    alice.hears(B_HZ).await;

    // A moderator deafens him: he hears nothing, and may talk.
    server.server_deafen(bob.user_id, true);
    let mut reader = bob.client.reader(bob.session);
    wait_for(&mut reader, |state| state.me.server_deafened).await;
    bob.hears_no(A_HZ).await;
    alice.hears(B_HZ).await;
    server.server_deafen(bob.user_id, false);
    bob.hears(A_HZ).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_mute_stops_the_microphone_whatever_the_user_wants() {
    let server = RoomServer::start(1, "Night Shift");
    let alice = Voice::in_lobby(21, &server).await;
    let bob = Voice::in_lobby(22, &server).await;
    alice.talk(A_HZ);
    bob.hears(A_HZ).await;

    // A moderator mutes Alice. Her client stops sending by itself: the
    // server counts every datagram it gets, forwarded or not, and gets
    // none.
    server.server_mute(alice.user_id, true);
    let mut reader = alice.client.reader(alice.session);
    wait_for(&mut reader, |state| state.me.server_muted).await;
    sends_nothing(&server, alice.user_id).await;
    bob.hears_no(A_HZ).await;
    assert!(!alice.state().voice.muted, "the user did not mute");
    // Wanting to talk changes nothing.
    let handle = alice
        .client
        .engine
        .session(alice.session)
        .expect("the session");
    assert_eq!(soon(handle.set_muted(false)).await, Ok(()));
    alice.audio.set_talking(true);
    sends_nothing(&server, alice.user_id).await;
    let mut reader = alice.client.reader(alice.session);
    wait_for(&mut reader, |state| state.speaking.is_empty()).await;

    // The mute is lifted: she is heard again without doing anything.
    server.server_mute(alice.user_id, false);
    bob.hears(A_HZ).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_of_another_room_is_not_heard() {
    let server = RoomServer::start(1, "Night Shift");
    let alice = Voice::in_lobby(21, &server).await;
    let bob = Voice::in_lobby(22, &server).await;
    let carol = Voice::connect(23, &server).await;
    carol.join(STAGE).await;
    // The server forwards Alice's voice to everyone, also to the other
    // room: Carol's client knows from its mirror that Alice is not in
    // hers.
    server.set_leaky(true);
    alice.talk(A_HZ);
    bob.hears(A_HZ).await;

    let dropped = carol.diagnosed(|sample| sample.unknown_sender > 20).await;
    assert_eq!((dropped.received, dropped.played), (0, 0));
    tokio::time::sleep(SETTLE).await;
    let played = carol.listen(LISTEN).await;
    assert!(peak(&played) < 0.001, "the speakers play {}", peak(&played));
    assert!(carol.state().speaking.is_empty());

    // Carol comes over to the lobby and hears her.
    carol.join(LOBBY).await;
    carol.hears(A_HZ).await;
    // And goes back: silence again.
    carol.join(STAGE).await;
    carol.hears_no(A_HZ).await;
}

/// Why the session says it left its room, the next time it does.
async fn left_for(changes: &mut ChangeStream) -> LeaveCause {
    soon(async {
        loop {
            match changes.next().await {
                Some(Update::Batch(batch)) => {
                    for change in batch.changes.iter() {
                        if let Change::LeftRoom { cause, .. } = change {
                            return *cause;
                        }
                    }
                }
                Some(Update::Resync) => {}
                None => panic!("the session ended"),
            }
        }
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_room_on_another_server_moves_the_microphone() {
    let night = RoomServer::start(1, "Night Shift");
    let day = RoomServer::start(2, "Day Shift");
    // Alice is on both servers; Bob listens on one, Carol on the other.
    let (client, devices, audio) = Voice::engine(21);
    let night_session = client.join_link(&night.link()).await;
    let day_session = client.join_link(&day.link()).await;
    let night_user = client.state(night_session).user_id;
    let day_user = client.state(day_session).user_id;
    let bob = Voice::in_lobby(22, &night).await;
    let carol = Voice::in_lobby(23, &day).await;
    devices.feed_capture(&tone(A_HZ, 60.0));
    let mut engine = client.engine.state();
    assert_eq!(engine.engine().microphone, None);

    // A room on the first server: that session has the microphone.
    join(&client, night_session, LOBBY).await;
    soon(engine.wait_for(|state| state.microphone == Some(night_session))).await;
    bob.hears(A_HZ).await;
    carol.hears_no(A_HZ).await;

    // A room on the second: the microphone moves, and the first session
    // leaves its room, on the server and in its own state, and says why.
    let mut night_changes = client.reader(night_session).changes();
    join(&client, day_session, LOBBY).await;
    assert_eq!(left_for(&mut night_changes).await, LeaveCause::OtherParty);
    soon(engine.wait_for(|state| state.microphone == Some(day_session))).await;
    let mut reader = client.reader(night_session);
    wait_for(&mut reader, |state| {
        state.voice.channel_id.is_none() && state.own_voice_state().is_none()
    })
    .await;
    eventually("the first session left its room", || {
        !night.in_voice().iter().any(|(user, _)| *user == night_user)
    })
    .await;
    assert!(day.in_voice().contains(&(day_user, LOBBY)));
    carol.hears(A_HZ).await;
    bob.hears_no(A_HZ).await;
    sends_nothing(&night, night_user).await;

    // On hold: the session stays in its room and is silent both ways.
    assert!(client.engine.set_microphone_owner(None));
    sends_nothing(&day, day_user).await;
    carol.hears_no(A_HZ).await;
    assert!(day.in_voice().contains(&(day_user, LOBBY)));
    // And back.
    assert!(client.engine.set_microphone_owner(Some(day_session)));
    carol.hears(A_HZ).await;

    // Back to the first server, the same way.
    join(&client, night_session, LOBBY).await;
    soon(engine.wait_for(|state| state.microphone == Some(night_session))).await;
    bob.hears(A_HZ).await;
    eventually("the second session left its room", || {
        !day.in_voice().iter().any(|(user, _)| *user == day_user)
    })
    .await;

    // The session that has the microphone ends: the microphone is free
    // and the devices close.
    assert!(soon(client.engine.disconnect(night_session)).await);
    assert_eq!(client.engine.microphone_owner(), None);
    let mut audio = audio;
    soon(audio.wait_for(|state| !state.running)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reconnect_returns_to_the_room_and_the_audio_flows_again() {
    let server = RoomServer::start(1, "Night Shift");
    let alice = Voice::in_lobby(21, &server).await;
    let bob = Voice::in_lobby(22, &server).await;
    alice.talk(A_HZ);
    bob.hears(A_HZ).await;
    let first_session = alice.state().server_session_id;
    let first_track = server.track(alice.user_id);

    // Every connection is closed with a code that asks to come back.
    server.close_all(CloseCode::ServerShutdown);
    let mut reader = alice.client.reader(alice.session);
    let state = wait_for(&mut reader, |state| {
        state.connection.is_connected()
            && state.server_session_id != first_session
            && state.own_voice_state().map(|own| own.channel_id) == Some(LOBBY)
            && state
                .tracks_in(LOBBY)
                .any(|track| track.session_id == state.server_session_id)
    })
    .await;
    assert_eq!(state.voice.channel_id, Some(LOBBY));
    assert_eq!(state.connection, ConnectionState::Connected);
    // A new track on the new connection, and the voice is back for Bob,
    // who came back too.
    assert_ne!(server.track(alice.user_id), first_track);
    assert_eq!(alice.client.engine.microphone_owner(), Some(alice.session));
    bob.hears(A_HZ).await;
    // The counters of the diagnostics ran on.
    let sample = alice
        .diagnosed(|sample| sample.track == server.track(alice.user_id))
        .await;
    assert!(sample.sent > 0);

    // Muted, and disconnected again: she comes back muted. The join says
    // so, and nothing is sent.
    let handle = alice
        .client
        .engine
        .session(alice.session)
        .expect("the session");
    assert_eq!(soon(handle.set_muted(true)).await, Ok(()));
    let second_session = alice.state().server_session_id;
    server.close_all(CloseCode::ServerShutdown);
    let state = wait_for(&mut reader, |state| {
        state.connection.is_connected()
            && state.server_session_id != second_session
            && state.own_voice_state().is_some()
    })
    .await;
    assert!(state.voice.muted);
    assert!(state.own_voice_state().is_some_and(|own| own.self_muted));
    sends_nothing(&server, alice.user_id).await;
    bob.hears_no(A_HZ).await;
    assert_eq!(soon(handle.set_muted(false)).await, Ok(()));
    bob.hears(A_HZ).await;
}

/// An audio datagram of `track` with `payload_len` bytes that are not
/// Opus.
fn audio_datagram(track: u32, seq: u16, payload_len: usize) -> Bytes {
    let header = AudioHeader {
        track: TrackId(track),
        seq,
        timestamp: u32::from(seq) * 960,
        flags: AudioFlags::EMPTY,
        level: 10,
    };
    let mut datagram = BytesMut::new();
    header.encode(&mut datagram);
    datagram.put_bytes(0xA5, payload_len);
    datagram.freeze()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flood_of_datagrams_is_counted_and_dropped() {
    let server = RoomServer::start(1, "Night Shift");
    let alice = Voice::in_lobby(21, &server).await;
    let bob = Voice::in_lobby(22, &server).await;
    alice.talk(A_HZ);
    bob.hears(A_HZ).await;
    let track = server.track(alice.user_id).expect("Alice has a track");
    let before = bob.diagnosed(|sample| sample.played > 0).await;
    assert_eq!(
        (
            before.malformed,
            before.ignored,
            before.unknown_sender,
            before.rate_limited
        ),
        (0, 0, 0, 0)
    );

    // The server turns on Bob: thousands of datagrams of every kind, as
    // fast as the transport takes them.
    let started = tokio::time::Instant::now();
    let mut taken = 0u64;
    for round in 0..4_000u16 {
        let flood = [
            // Alice's track, far beyond its rate, with a payload that is
            // not Opus.
            audio_datagram(track, round, 40),
            audio_datagram(track, round.wrapping_mul(7), 3),
            // A track nobody has.
            audio_datagram(999_999, round, 40),
            // Longer than the protocol allows.
            audio_datagram(track, round, 1_001),
            // Cut short: a type and half a header.
            Bytes::from_static(&[0x01, 0x05, 0x00]),
            Bytes::from_static(&[0x01]),
            // A keyframe request, and a type this version does not know.
            Bytes::from_static(&[0x02, 0x05, 0x01]),
            Bytes::from_static(&[0x7F, 1, 2, 3]),
        ];
        for datagram in flood {
            if server.inject(bob.user_id, datagram) {
                taken += 1;
            }
        }
        // The transport gets its turn to put them on the wire.
        tokio::task::yield_now().await;
        if round % 64 == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    assert!(taken > 20_000, "the transport took {taken} datagrams");

    // Everything is counted, and nothing of it is played beyond the rate
    // cap of one track.
    let flooded = bob
        .diagnosed(|sample| {
            sample.malformed > 100
                && sample.ignored > 100
                && sample.unknown_sender > 100
                && sample.rate_limited > 100
        })
        .await;
    // One track, Alice's own voice included: 120 a second and a burst of
    // 30, whatever arrives. The two samples are up to a second old each.
    let allowed = (started.elapsed().as_secs() + 3) * 120 + 30;
    let through = flooded.received - before.received;
    assert!(
        through <= allowed,
        "{through} datagrams of one track got through, {allowed} are allowed"
    );

    // The session is alive: it answers, and it still hears Alice.
    assert!(bob.state().connection.is_connected());
    assert_eq!(
        soon(
            bob.client
                .engine
                .request(bob.session, v2::SetPresence::default())
        )
        .await,
        Ok(())
    );
    bob.hears(A_HZ).await;
    assert!(bob.audio.state().fault.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn loss_and_reordering_leave_the_audio_flowing() {
    let server = RoomServer::start(1, "Night Shift");
    // Alice reaches the server through a relay that loses a tenth of the
    // packets in each direction and delays the rest by 20 to 60 ms, which
    // puts packets that are 20 ms apart out of order.
    let relay = ImpairedRelay::start(server.address, 7).expect("a relay on loopback");
    let (client, devices, audio) = Voice::engine(21);
    let session = client.join_link(&server.link_at(relay.front_addr())).await;
    let alice = Voice {
        user_id: client.state(session).user_id,
        client,
        devices,
        audio,
        session,
    };
    alice.join(LOBBY).await;
    let bob = Voice::in_lobby(22, &server).await;
    relay.set_both(LinkImpairment::impair(0.10, 20, 40, 0.0));
    alice.talk(A_HZ);
    bob.talk(B_HZ);

    // Both directions carry the voice.
    bob.hears(A_HZ).await;
    alice.hears(B_HZ).await;
    // For a while, not for a moment: three seconds that hold the tone,
    // within ten. A second this machine left without sound says nothing
    // of the path.
    let mut held = Vec::new();
    let mut levels = Vec::new();
    while held.len() < 3 {
        assert!(levels.len() < 10, "the tone faded: {levels:.4?}");
        let played = bob.listen(Duration::from_secs(1)).await;
        let level = amplitude(&played, A_HZ);
        levels.push(level);
        if level > HEARD {
            held.push(level);
        }
    }

    // The network did what it was told, and the receiver saw it: gaps in
    // the sequence numbers, and packets after newer ones.
    assert!(relay.uplink_stats().dropped() > 0);
    assert!(relay.downlink_stats().dropped() > 0);
    let seen = bob
        .diagnosed(|sample| sample.lost > 0 && sample.late > 0 && sample.played > 100)
        .await;
    assert!(seen.lost < seen.received, "{seen:?}");
    let seen = alice
        .diagnosed(|sample| sample.lost > 0 && sample.played > 100)
        .await;
    // Loss is not a path that does not drain: the gate stays open.
    assert_eq!(seen.gate_dropped, 0);
    assert!(alice.state().connection.is_connected());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn push_to_talk_and_what_a_user_sets_for_a_member() {
    let server = RoomServer::start(1, "Night Shift");
    let alice = Voice::in_lobby(21, &server).await;
    let bob = Voice::in_lobby(22, &server).await;

    // Push-to-talk: the key is the gate.
    alice
        .audio
        .update_settings(|settings| settings.input_mode = InputMode::PushToTalk);
    alice.talk(A_HZ);
    sends_nothing(&server, alice.user_id).await;
    bob.hears_no(A_HZ).await;
    alice.audio.set_talking(true);
    assert!(alice.audio.state().talking);
    bob.hears(A_HZ).await;
    alice.audio.set_talking(false);
    sends_nothing(&server, alice.user_id).await;
    bob.hears_no(A_HZ).await;
    alice.audio.set_talking(true);
    bob.hears(A_HZ).await;

    // Bob mutes Alice for himself. She is not told and keeps sending;
    // his client drops what arrives.
    assert_eq!(
        bob.audio.set_user_muted(bob.session, alice.user_id, true),
        Ok(())
    );
    assert!(bob.audio.state().user(bob.session, alice.user_id).muted);
    bob.hears_no(A_HZ).await;
    let muted = bob.diagnosed(|sample| sample.muted > 20).await;
    let forwarded = server.traffic(alice.user_id).forwarded;
    tokio::time::sleep(LISTEN).await;
    assert!(server.traffic(alice.user_id).forwarded > forwarded);
    assert_eq!(
        bob.audio.set_user_muted(bob.session, alice.user_id, false),
        Ok(())
    );
    bob.hears(A_HZ).await;
    bob.diagnosed(|sample| sample.played > muted.played).await;

    // Her volume, all the way down and back.
    assert_eq!(
        bob.audio.set_user_volume(bob.session, alice.user_id, 0.0),
        Ok(())
    );
    bob.hears_no(A_HZ).await;
    assert_eq!(
        bob.audio.set_user_volume(bob.session, alice.user_id, 1.0),
        Ok(())
    );
    bob.hears(A_HZ).await;
    assert!(
        bob.audio.state().users.is_empty(),
        "the default is not kept"
    );

    // The volume of everything.
    bob.audio
        .update_settings(|settings| settings.output_volume = 0.0);
    bob.hears_no(A_HZ).await;
    bob.audio
        .update_settings(|settings| settings.output_volume = 1.0);
    bob.hears(A_HZ).await;

    // What cannot be set.
    assert_eq!(
        bob.audio
            .set_user_volume(bob.session, alice.user_id, f32::NAN),
        Err(parties_core::AudioError::NotANumber)
    );
    assert!(soon(bob.client.engine.disconnect(bob.session)).await);
    assert_eq!(
        bob.audio.set_user_muted(bob.session, alice.user_id, true),
        Err(parties_core::AudioError::NoSuchSession)
    );
}

/// The budget of `docs/rust-rewrite/08-client-design.md` section 9 is a
/// mouth-to-ear delay of at most 150 ms on a good network. This measures
/// the part of it the engine is responsible for, on loopback and on
/// synthetic devices: from the first sample of a tone at one engine's
/// virtual microphone to its first sample at another's virtual speakers.
/// A real device adds its own buffers on both sides.
///
/// The two virtual devices are paced by two threads, every 5 ms, so one
/// reading is good to about 10 ms. The test prints what it measured (run
/// it with `--nocapture`) and holds the median to a bound well above the
/// budget: it is here to catch a path that grew by a jitter buffer's
/// worth, not to gate on a busy machine's scheduler.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_delay_from_microphone_to_speakers_is_measured() {
    let server = RoomServer::start(1, "Night Shift");
    let alice = Voice::in_lobby(21, &server).await;
    let bob = Voice::in_lobby(22, &server).await;
    // A first talkspurt: the track's decoder and buffers are made by it.
    alice.devices.feed_capture(&tone(A_HZ, 1.0));
    bob.hears(A_HZ).await;

    let mut delays_ms = Vec::new();
    for _ in 0..5 {
        // Silence: the tone has run out and so has everything behind it.
        bob.quiet().await;
        // Both clocks start here: what Bob's speakers play from now on,
        // and a tone at Alice's microphone.
        let _ = bob.devices.take_played();
        alice.devices.feed_capture(&tone(A_HZ, 0.4));
        tokio::time::sleep(Duration::from_millis(900)).await;
        let played = bob.devices.take_played();
        let onset = played
            .chunks_exact(2)
            .position(|frame| frame[0].abs() > 0.02)
            .expect("the tone arrives within the listening time");
        delays_ms.push(onset as f64 / 48.0);
    }
    println!("microphone to speakers, loopback, synthetic devices: {delays_ms:.0?} ms");
    delays_ms.sort_by(f64::total_cmp);
    let median = delays_ms[delays_ms.len() / 2];
    assert!(median < 300.0, "the median delay is {median:.0} ms");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_without_a_track_listens() {
    let server = RoomServer::start(1, "Night Shift");
    let alice = Voice::in_lobby(21, &server).await;
    alice.talk(A_HZ);
    // The server gives Bob no track: he may not speak here.
    server.refuse_tracks(Some(StatusCode::PermissionDenied));
    let bob = Voice::connect(22, &server).await;
    bob.talk(B_HZ);
    let handle = bob.client.engine.session(bob.session).expect("the session");
    assert_eq!(soon(handle.join_voice(LOBBY, &[])).await, Ok(()));

    // He is in the room and hears it; nothing of his leaves.
    bob.hears(A_HZ).await;
    sends_nothing(&server, bob.user_id).await;
    assert_eq!(server.traffic(bob.user_id).received, 0);
    assert_eq!(bob.diagnostics().track, None);
    assert_eq!(server.track(bob.user_id), None);
    alice.hears_no(B_HZ).await;
}

/// A list of devices as an operating system would give it.
fn devices(listed: &[(&str, &str)], default: &str) -> DeviceList {
    DeviceList {
        devices: listed
            .iter()
            .map(|(id, name)| DeviceInfo::new(*id, *name))
            .collect(),
        default: Some(DeviceId::new(default)),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn devices_chosen_in_a_call_take_over_and_the_call_goes_on() {
    let server = RoomServer::start(1, "Night Shift");
    let alice = Voice::in_lobby(71, &server).await;
    let bob = Voice::in_lobby(72, &server).await;
    alice.talk(A_HZ);
    bob.talk(B_HZ);
    bob.hears(A_HZ).await;
    alice.hears(B_HZ).await;
    let mut audio = bob.audio.clone();
    let active = |state: &parties_core::AudioState| {
        (
            state
                .input
                .active
                .as_ref()
                .map(|device| device.name.clone()),
            state
                .output
                .active
                .as_ref()
                .map(|device| device.name.clone()),
        )
    };
    let named = |input: &str, output: &str| (Some(input.to_owned()), Some(output.to_owned()));
    // The call as the server and the session see it: Bob is in the room,
    // connected, and the session has the microphone.
    let in_the_call = || {
        let state = bob.state();
        assert_eq!(state.connection, ConnectionState::Connected);
        assert_eq!(
            state.own_voice_state().map(|own| own.channel_id),
            Some(LOBBY)
        );
        assert_eq!(bob.client.engine.microphone_owner(), Some(bob.session));
    };

    // Bob plugs a headset in while he talks: it is listed without a
    // restart, and nothing changes for the call.
    bob.devices.set_devices(
        Direction::Capture,
        devices(
            &[("desk", "Desk microphone"), ("headset", "Headset")],
            "desk",
        ),
    );
    bob.devices.set_devices(
        Direction::Playback,
        devices(
            &[("speakers", "Speakers"), ("phones", "Headphones")],
            "speakers",
        ),
    );
    let state = soon(audio.wait_for(|state| {
        state.input.devices.len() == 2
            && state.output.devices.len() == 2
            && active(state) == named("Desk microphone", "Speakers")
    }))
    .await;
    assert_eq!(state.input.devices[1].name, "Headset");
    drop(state);
    bob.hears(A_HZ).await;
    alice.hears(B_HZ).await;

    // He chooses its two ends: they take over at once, both ways.
    audio.set_output_device(DeviceChoice::Specific(DeviceId::new("phones")));
    soon(audio.wait_for(|state| active(state) == named("Desk microphone", "Headphones"))).await;
    bob.hears(A_HZ).await;
    audio.set_input_device(DeviceChoice::Specific(DeviceId::new("headset")));
    let state = soon(audio.wait_for(|state| active(state) == named("Headset", "Headphones"))).await;
    assert_eq!(
        (&state.input.problem, &state.output.problem),
        (&None, &None)
    );
    drop(state);
    alice.hears(B_HZ).await;
    bob.hears(A_HZ).await;
    in_the_call();

    // The microphone test in a call: Bob hears himself as well, and Alice
    // hears him as before.
    audio.set_microphone_test(true);
    bob.hears(B_HZ).await;
    alice.hears(B_HZ).await;
    bob.hears(A_HZ).await;
    // Without it, his own voice leaves his speakers once what was on its
    // way has played, however long that takes on this machine, and Alice
    // goes on being heard.
    audio.set_microphone_test(false);
    soon(async {
        loop {
            let own = bob.listen(LISTEN).await;
            if amplitude(&own, B_HZ) < SILENT && amplitude(&own, A_HZ) > HEARD {
                break;
            }
        }
    })
    .await;
    alice.hears(B_HZ).await;

    // The headset is pulled out: the default devices take over, the state
    // says so, and the call goes on.
    bob.devices.set_devices(
        Direction::Capture,
        devices(&[("desk", "Desk microphone")], "desk"),
    );
    bob.devices.set_devices(
        Direction::Playback,
        devices(&[("speakers", "Speakers")], "speakers"),
    );
    let state = soon(audio.wait_for(|state| {
        active(state) == named("Desk microphone", "Speakers")
            && state.input.problem.is_some()
            && state.output.problem.is_some()
    }))
    .await;
    assert_eq!(
        state.input.problem,
        Some(DeviceProblem::FellBack {
            wanted: "Headset".to_owned(),
            error: None,
        })
    );
    assert_eq!(
        state.output.problem,
        Some(DeviceProblem::FellBack {
            wanted: "Headphones".to_owned(),
            error: None,
        })
    );
    drop(state);
    alice.hears(B_HZ).await;
    bob.hears(A_HZ).await;
    in_the_call();
    // The same session all along: the server never saw Bob leave.
    let before = server.traffic(bob.user_id).received;
    eventually("Bob still sends", || {
        server.traffic(bob.user_id).received > before
    })
    .await;
}
