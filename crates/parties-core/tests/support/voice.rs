//! A member who talks and listens: an engine on synthetic audio devices, in a
//! voice room of a forwarding test server.

use core::time::Duration;
use std::sync::Arc;

use parties_audio::device::virtual_device::VirtualBackend;
use parties_core::{AudioControl, Connect, ServerRef, SessionId, SessionState, VoiceDiagnostics};

use super::room::RoomServer;
use super::sound::{HEARD, SILENT, amplitude, peak, tone};
use super::{Client, LOBBY, STEP, config, soon, wait_for};

/// How long a test waits for a tone to arrive. A tone needs a join, a
/// track, the devices and the jitter buffer's 80 ms: well under a second
/// on an idle machine. The bound is for a busy one.
pub const ARRIVES_WITHIN: Duration = Duration::from_secs(15);

/// How long after a path was closed sound may still come out: what the
/// jitter buffers and the device still hold, and the way of the request.
pub const SETTLE: Duration = Duration::from_millis(800);

/// How long a test listens to say that nothing arrives.
pub const LISTEN: Duration = Duration::from_millis(600);

/// An engine with synthetic audio devices, signed in to a server.
pub struct Voice {
    pub client: Client,
    /// The virtual devices: the microphone is fed, the speakers are read.
    pub devices: VirtualBackend,
    pub audio: AudioControl,
    pub session: SessionId,
    pub user_id: u64,
}

impl Voice {
    /// An engine with the identity of `seed`, with virtual devices and no
    /// session yet.
    pub fn engine(seed: u8) -> (Client, VirtualBackend, AudioControl) {
        let devices = VirtualBackend::null();
        devices.record_playback(true);
        let client = Client::with_audio(seed, config(), devices.clone());
        let audio = client.engine.audio();
        // A sine is noise to the suppressor: it would be taken out.
        audio.update_settings(|settings| settings.noise_suppression = false);
        (client, devices, audio)
    }

    /// Signs an engine with the identity of `seed` in to `server`.
    pub async fn connect(seed: u8, server: &RoomServer) -> Self {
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

    /// Signs an engine with the identity of `seed` in to the party of
    /// `reference`, whose link vouches for its key.
    pub async fn signed_in(seed: u8, reference: ServerRef) -> Self {
        let (client, devices, audio) = Self::engine(seed);
        let connected = soon(client.engine.connect(reference))
            .await
            .expect("the server admits the session");
        let Connect::Connected(session) = connected else {
            panic!("a link vouches for the key");
        };
        let mut reader = client.reader(session);
        wait_for(&mut reader, |state| state.connection.is_connected()).await;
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
    pub async fn in_lobby(seed: u8, server: &RoomServer) -> Self {
        let voice = Self::connect(seed, server).await;
        voice.join(LOBBY).await;
        voice
    }

    pub fn state(&self) -> Arc<SessionState> {
        self.client.state(self.session)
    }

    pub fn diagnostics(&self) -> VoiceDiagnostics {
        self.client.reader(self.session).voice_diagnostics()
    }

    /// Joins a voice room and waits until the server has given the
    /// microphone its track there.
    pub async fn join(&self, room: u64) {
        join(&self.client, self.session, room).await;
    }

    /// Lets the virtual microphone hear a tone for the next minute.
    pub fn talk(&self, hz: f64) {
        self.devices.feed_capture(&tone(hz, 60.0));
    }

    /// What the virtual speakers play during `time`, from now.
    pub async fn listen(&self, time: Duration) -> Vec<f32> {
        let _ = self.devices.take_played();
        tokio::time::sleep(time).await;
        self.devices.take_played()
    }

    /// Waits until the speakers play a tone of `hz`.
    pub async fn hears(&self, hz: f64) {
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
    pub async fn hears_no(&self, hz: f64) {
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
    pub async fn quiet(&self) {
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
    pub async fn diagnosed(&self, wanted: impl Fn(&VoiceDiagnostics) -> bool) -> VoiceDiagnostics {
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
    pub async fn on_loudspeakers(seed: u8, server: &RoomServer) -> Self {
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
    pub async fn stops_hearing(&self, hz: f64) {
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
pub async fn join(client: &Client, session: SessionId, room: u64) {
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
pub async fn eventually(what: &str, wanted: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + STEP;
    while !wanted() {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Asserts that a member sends nothing: after what was on its way has
/// arrived, the server's count of its datagrams stands still.
pub async fn sends_nothing(server: &RoomServer, user_id: u64) {
    tokio::time::sleep(SETTLE).await;
    let before = server.traffic(user_id).received;
    tokio::time::sleep(LISTEN).await;
    let after = server.traffic(user_id).received;
    assert_eq!(after, before, "the member still sends");
}
