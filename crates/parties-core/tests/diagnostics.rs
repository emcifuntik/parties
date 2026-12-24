//! What the engine samples for a diagnostics view, end to end on the
//! loopback interface: engines in a voice room of a forwarding test
//! server, with synthetic audio devices
//! (`docs/architecture/08-client-design.md` sections 6.4 and 9).
//!
//! No test here opens a device of the machine. Time is real: a test waits
//! for a count to move, with a bound, and waits for a while to say that
//! one stands still.

mod support;

use core::time::Duration;
use std::sync::Arc;

use parties_audio::device::virtual_device::VirtualBackend;
use parties_core::audio::SuppressionState;
use parties_core::{AudioControl, Playout, SessionDiagnostics, SessionId};
use parties_testkit::relay::{ImpairedRelay, LinkImpairment};
use support::room::RoomServer;
use support::sound::tone;
use support::{Client, LOBBY, config, soon, wait_for};

/// The tests of this file each run several engines with audio workers:
/// one at a time, so that a count that is to stand still is not read while
/// another test holds the processor.
static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// How long a test watches a count that is to stand still: two of the
/// engine's samples.
const STILL: Duration = Duration::from_millis(2_200);

/// An engine with synthetic audio devices, signed in and in the lobby.
struct Voice {
    client: Client,
    devices: VirtualBackend,
    audio: AudioControl,
    session: SessionId,
    user_id: u64,
}

impl Voice {
    async fn in_lobby(seed: u8, link: &parties_identity::JoinLink) -> Self {
        let devices = VirtualBackend::null();
        let client = Client::with_audio(seed, config(), devices.clone());
        let audio = client.engine.audio();
        // A sine is noise to the suppressor: it would be taken out.
        audio.update_settings(|settings| settings.noise_suppression = false);
        let session = client.join_link(link).await;
        let user_id = client.state(session).user_id;
        let handle = client.engine.session(session).expect("the session");
        assert_eq!(soon(handle.join_voice(LOBBY, &[])).await, Ok(()));
        let mut reader = client.reader(session);
        wait_for(&mut reader, |state| {
            state.own_voice_state().map(|own| own.channel_id) == Some(LOBBY)
                && state
                    .tracks_in(LOBBY)
                    .any(|track| track.session_id == state.server_session_id)
        })
        .await;
        Self {
            client,
            devices,
            audio,
            session,
            user_id,
        }
    }

    /// Lets the virtual microphone hear a tone for the next minute.
    fn talk(&self) {
        self.devices.feed_capture(&tone(440.0, 60.0));
    }

    fn sampled(&self) -> Arc<SessionDiagnostics> {
        self.client.reader(self.session).session_diagnostics()
    }

    /// Waits for a sample of the session's diagnostics that satisfies
    /// `wanted`.
    async fn sampled_when(
        &self,
        wanted: impl Fn(&SessionDiagnostics) -> bool,
    ) -> Arc<SessionDiagnostics> {
        let mut reader = self.client.reader(self.session);
        soon(async {
            loop {
                let sample = reader.session_diagnostics();
                if wanted(&sample) {
                    return sample;
                }
                reader
                    .session_diagnostics_changed()
                    .await
                    .expect("the session is alive");
            }
        })
        .await
    }

    /// Waits until what the jitter buffers did satisfies `wanted`.
    async fn played_when(&self, wanted: impl Fn(&Playout) -> bool) -> Playout {
        soon(async {
            loop {
                let playout = self.audio.playout();
                if wanted(&playout) {
                    return playout;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
    }

    /// The track the room lists for the microphone of `user_id`.
    fn track_of(&self, user_id: u64) -> u32 {
        self.client
            .state(self.session)
            .tracks_in(LOBBY)
            .find(|track| track.user_id == user_id)
            .map(|track| track.id)
            .expect("the member has a track")
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_is_sampled_until_a_diagnostics_view_is_on_show() {
    let _alone = ALONE.lock().await;
    let server = RoomServer::start(1, "Night Shift");
    let alice = Voice::in_lobby(21, &server.link()).await;
    let bob = Voice::in_lobby(22, &server.link()).await;
    alice.talk();
    // Bob hears her: the voice flows, and its own diagnostics say so.
    let mut voice = bob.client.reader(bob.session);
    soon(async {
        while voice.voice_diagnostics().played < 50 {
            voice.voice_diagnostics_changed().await.expect("alive");
        }
    })
    .await;

    // Nobody looks: the connection was never read for a view, and the
    // audio worker copied nothing.
    let diagnostics = bob.client.engine.diagnostics();
    assert!(!diagnostics.on_show());
    tokio::time::sleep(STILL).await;
    assert_eq!(*bob.sampled(), SessionDiagnostics::default());
    let unread = bob.audio.playout();
    assert_eq!(unread.copies, 0);
    assert!(unread.sources.is_empty(), "{unread:?}");

    // A view comes on show: the session samples about once a second.
    diagnostics.set_on_show(true);
    let first = bob.sampled_when(|sample| sample.samples >= 1).await;
    let link = first.link.expect("the session is connected");
    assert_eq!(link.remote, server.address);
    assert!(link.remote.is_ipv4());
    assert!(link.stats.sent_bytes > 0);
    assert!(link.stats.received_bytes > 0);
    assert!(link.stats.received_datagrams > 0);
    assert!(link.stats.congestion_window > 0);
    assert!(link.stats.current_mtu >= 1_200);
    assert!(link.datagram_space > 0);
    // Alice's microphone is the one track Bob receives: every packet
    // counted, none lost on loopback.
    let track = bob.track_of(alice.user_id);
    let counted = bob
        .sampled_when(|sample| {
            sample
                .track(track)
                .is_some_and(|track| track.received > 100)
        })
        .await;
    assert_eq!(counted.tracks.len(), 1, "{:?}", counted.tracks);
    let heard = counted.track(track).expect("her track");
    assert_eq!(heard.user_id, alice.user_id);
    assert!(!heard.stream);
    assert_eq!(heard.lost, 0);
    // The bytes go on counting in the samples after it. Not always in the
    // very next one: on a machine that stood still for a moment two samples
    // follow each other with nothing received between them.
    let before = counted.link.expect("connected").stats.received_bytes;
    bob.sampled_when(|sample| {
        sample.samples > counted.samples
            && sample
                .link
                .is_some_and(|link| link.stats.received_bytes > before)
    })
    .await;
    // And the audio worker says what its jitter buffer did with them.
    let playout = bob
        .played_when(|playout| {
            playout
                .source(track)
                .is_some_and(|source| source.stats.played > 100)
        })
        .await;
    assert_eq!(playout.session, Some(bob.session));
    assert_eq!(playout.sources.len(), 1, "{:?}", playout.sources);
    let source = playout.source(track).expect("her voice");
    assert_eq!(source.user_id, Some(alice.user_id));
    assert!(!source.stream);
    assert_eq!(source.stats.late, 0);
    assert!(source.stats.level > 0.0, "{source:?}");
    assert!(playout.copies >= 1);
    // Alice receives nothing: Bob says nothing.
    alice.client.engine.diagnostics().set_on_show(true);
    let hers = alice.sampled_when(|sample| sample.samples >= 1).await;
    assert!(hers.tracks.iter().all(|track| track.received == 0));

    // The view leaves: both stand still, whatever goes on flowing.
    diagnostics.set_on_show(false);
    // What was under way when the view left has ended by then.
    tokio::time::sleep(Duration::from_millis(600)).await;
    let (samples, copies) = (bob.sampled().samples, bob.audio.playout().copies);
    let played = bob.client.reader(bob.session).voice_diagnostics().played;
    tokio::time::sleep(STILL).await;
    assert_eq!(bob.sampled().samples, samples);
    assert_eq!(bob.audio.playout().copies, copies);
    assert!(
        bob.client.reader(bob.session).voice_diagnostics().played > played,
        "the voice went on meanwhile"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn loss_on_the_way_shows_per_track_and_in_the_jitter_buffer() {
    let _alone = ALONE.lock().await;
    let server = RoomServer::start(2, "Night Shift");
    // Bob reaches the server through a relay that loses a tenth of what
    // the server sends him and delays the rest by 20 to 60 ms, which puts
    // packets that are 20 ms apart out of order.
    let relay = ImpairedRelay::start(server.address, 7).expect("a relay on loopback");
    let alice = Voice::in_lobby(31, &server.link()).await;
    let bob = Voice::in_lobby(32, &server.link_at(relay.front_addr())).await;
    bob.client.engine.diagnostics().set_on_show(true);
    relay.set_downlink(LinkImpairment::impair(0.10, 20, 40, 0.0));
    alice.talk();

    let track = bob.track_of(alice.user_id);
    let counted = bob
        .sampled_when(|sample| {
            sample
                .track(track)
                .is_some_and(|track| track.received > 200 && track.lost > 0 && track.late > 0)
        })
        .await;
    assert!(relay.downlink_stats().dropped() > 0);
    let heard = counted.track(track).expect("her track");
    assert!(heard.lost < heard.received, "{heard:?}");
    // The link is the relay's, not the server's.
    assert_eq!(counted.link.expect("connected").remote, relay.front_addr());
    // What did not come in time was rebuilt or concealed, and what came
    // after its frame was dropped as late.
    let playout = bob
        .played_when(|playout| {
            playout.source(track).is_some_and(|source| {
                source.stats.played > 100 && source.stats.recovered + source.stats.concealed > 0
            })
        })
        .await;
    let source = playout.source(track).expect("her voice");
    assert!(source.stats.played > source.stats.concealed, "{source:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_playout_says_whether_noise_is_suppressed() {
    let _alone = ALONE.lock().await;
    let server = RoomServer::start(1, "Night Shift");
    let alice = Voice::in_lobby(33, &server.link()).await;
    alice.talk();
    // `in_lobby` switched it off.
    assert_eq!(alice.audio.playout().suppression, SuppressionState::Off);

    let suppress = |on| {
        alice
            .audio
            .update_settings(|settings| settings.noise_suppression = on);
    };
    suppress(true);
    // Its network is read first; a machine under load may be too slow for it.
    alice
        .played_when(|playout| {
            matches!(
                playout.suppression,
                SuppressionState::Working | SuppressionState::TooSlow
            )
        })
        .await;
    suppress(false);
    alice
        .played_when(|playout| playout.suppression == SuppressionState::Off)
        .await;
}
