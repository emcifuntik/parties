//! The diagnostics behind the window, end to end: two windows (their view
//! models, without a window) in one voice room of the real server in
//! process, each behind an impaired relay. One shares a screen with its
//! sound and talks; the other watches with the diagnostics on show.
//!
//! What is asserted is what the card of the stream, the card of the share
//! and the overlay say: that a number is there, that it moves when its
//! reason happens (loss on the way, an outage, a link that carries too
//! little) and stands still when it does not, and that nothing at all is
//! sampled while no diagnostics are on show.
//!
//! Nothing here opens a window, a screen, a camera, a sound device or a
//! graphics card: test patterns, the software codecs, a virtual
//! microphone and virtual speakers.
//!
//! These run in real time and in debug builds, on machines that may be
//! busy with anything else: every wait is for a condition, with a
//! generous bound, and the tests of this file run one at a time
//! ([`ALONE`]) so that one does not take the processor from another.
//! What has ended is waited for until its counts stand still, not for a
//! time. "A clean path loses nothing, plays nothing late and never
//! freezes" is true of a path, not of a machine whose every core is busy,
//! where a packet is late because its thread was: so it is asked of a
//! stretch of a clean path, and a test waits for a stretch in which the
//! machine let the counts stand.

#![cfg(feature = "live")]

mod live_support;

use core::time::Duration;
use std::sync::Arc;

use live_support::real::RealServer;
use live_support::sound::tone;
use live_support::{Live, Setup};
use parties_audio::device::virtual_device::VirtualBackend;
use parties_core::video::{OpenedSource, SourceError, SyntheticSources, VideoSources};
use parties_core::{
    ShareKind as VideoKind, ShareSource as EngineSource, ShareTargets, SyntheticPattern,
    SyntheticTarget, VideoHost,
};
use parties_encdec::{Codec, CodecSet};
use parties_identity::JoinLink;
use parties_testkit::relay::{ImpairedRelay, LinkImpairment, Outage};
use parties_ui::Command;
use parties_ui::model::{
    AppSwitch, Diagnostics, FreezeKind, GRAPH_SAMPLES, Overlay, Prompt, ShellState, StreamCard,
    StreamSource, UNKNOWN, UserId, View,
};
use parties_video::Codecs;
use parties_video::stream_audio::SyntheticStreamAudio;

/// The tests of this file each run a server, two engines with their audio
/// workers, an encoder and a decoder: one at a time.
static ALONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// How long a test watches a count that is to stand still: more than two
/// samples.
const STILL: Duration = Duration::from_millis(2_400);

/// How long a test waits for the diagnostics to say something. A sample a
/// second, a software encoder in a debug build, a busy machine.
const SHOWS_WITHIN: Duration = Duration::from_secs(30);

/// The size of the pattern that is shared as a screen.
const SCREEN: (u32, u32) = (320, 180);

/// A small test pattern in place of the screens of a machine: the
/// engine's own patterns are 720 pixels high, which the software encoder
/// of a debug build does not keep up with.
struct SmallPattern;

impl VideoSources for SmallPattern {
    fn targets(&self) -> ShareTargets {
        ShareTargets {
            synthetic: vec![SyntheticTarget {
                name: "Small pattern".to_owned(),
                pattern: SyntheticPattern {
                    kind: VideoKind::Screen,
                    width: SCREEN.0,
                    height: SCREEN.1,
                    fps: 30,
                    detail: 0,
                },
            }],
            ..ShareTargets::default()
        }
    }

    fn open(&self, source: &EngineSource) -> Result<OpenedSource, SourceError> {
        SyntheticSources::open_pattern(source)
    }
}

/// A small test pattern and the software codecs.
fn host() -> VideoHost {
    VideoHost::new(
        Codecs::software(),
        CodecSet::of(Codec::Av1).with(Codec::H264),
        SmallPattern,
    )
}

/// `link` with the address of `relay` in place of the one it names: the
/// server's own, or the relay of whoever made the link.
fn through(link: &JoinLink, relay: &ImpairedRelay) -> String {
    let uri = link.to_uri();
    let rest = uri
        .as_str()
        .strip_prefix("parties://")
        .expect("a join link starts with its scheme");
    let end = rest
        .find(['/', '#'])
        .expect("a join link has a path or a key after its address");
    format!("parties://{}{}", relay.front_addr(), &rest[end..])
}

/// A server with its owner Mila and a member Jonas in its voice room, each
/// behind a relay of their own. Mila shares a small test pattern with its
/// sound and talks; Jonas listens on virtual speakers.
struct Stage {
    server: RealServer,
    mila: Live,
    jonas: Live,
    /// Mila's microphone.
    microphone: VirtualBackend,
    /// What lies between Mila and the server, and between Jonas and it.
    milas_link: ImpairedRelay,
    jonas_link: ImpairedRelay,
    mila_id: UserId,
}

impl Stage {
    async fn start(seed: u8) -> Self {
        let microphone = VirtualBackend::null();
        let mila = Live::with(Setup {
            identity: Some(seed.wrapping_add(1)),
            name: "Mila",
            audio: Some(microphone.clone()),
            video: Some(host().with_stream_audio(Arc::new(SyntheticStreamAudio::default()))),
            ..Setup::default()
        })
        .await;
        let jonas = Live::with(Setup {
            identity: Some(seed.wrapping_add(2)),
            name: "Jonas",
            audio: Some(VirtualBackend::null()),
            video: Some(host()),
            ..Setup::default()
        })
        .await;
        let server = RealServer::start(seed);
        let milas_link =
            ImpairedRelay::start(server.address, u64::from(seed)).expect("a relay on loopback");
        let jonas_link = ImpairedRelay::start(server.address, u64::from(seed) + 100)
            .expect("a relay on loopback");

        // Mila comes into the new server as its owner.
        mila.dispatch(Command::JoinWithCode);
        mila.model.join_code_dialog_signal().set(through(
            &server.code_with(server.claim.clone()),
            &milas_link,
        ));
        mila.dispatch(Command::ContinueJoin);
        mila.until("the party it owns", |state| {
            matches!(state.switcher.view, View::Party(_)) && state.party.owned
        })
        .await;
        // She makes a join code, and Jonas joins with it.
        mila.dispatch(Command::CreatePartyJoinCode);
        mila.until(
            "the dialog of a new join code",
            |state| matches!(&state.prompt, Some(Prompt::JoinCode(code)) if !code.is_made()),
        )
        .await;
        mila.dispatch(Command::AcceptPrompt);
        let state = mila
            .until(
                "the new join code",
                |state| matches!(&state.prompt, Some(Prompt::JoinCode(code)) if code.is_made()),
            )
            .await;
        let Some(Prompt::JoinCode(code)) = state.prompt else {
            unreachable!("the dialog shows the code");
        };
        mila.dispatch(Command::CancelPrompt);
        let link: JoinLink = code.link.parse().expect("a join link");
        jonas.dispatch(Command::JoinWithCode);
        jonas
            .model
            .join_code_dialog_signal()
            .set(through(&link, &jonas_link));
        jonas.dispatch(Command::ContinueJoin);
        jonas
            .until("the party it joined", |state| {
                matches!(state.switcher.view, View::Party(_)) && state.me.user.0 != 0
            })
            .await;

        // A sine is noise to the suppressor: it would be taken out.
        mila.dispatch(Command::SetNoiseSuppression(false));
        let room = mila
            .until("a voice room", |state| !state.voice_rooms.is_empty())
            .await
            .voice_rooms[0]
            .id;
        for live in [&mila, &jonas] {
            live.dispatch(Command::JoinRoom(room));
        }
        for live in [&mila, &jonas] {
            live.until("the two of them in the room", |state| {
                own_room(state).is_some_and(|room| room.members.len() == 2)
            })
            .await;
        }
        let mila_id = mila.state().me.user;
        Self {
            server,
            mila,
            jonas,
            microphone,
            milas_link,
            jonas_link,
            mila_id,
        }
    }

    /// Mila shares the small pattern with its sound and talks for the
    /// next two minutes; Jonas sees the stream in the room.
    async fn share_and_talk(&self) {
        self.microphone.feed_capture(&tone(440.0, 120.0));
        self.mila
            .dispatch(Command::ChooseShare(StreamSource::Screen));
        self.mila
            .until("what can be shared", |state| {
                state
                    .share
                    .as_ref()
                    .is_some_and(|dialog| dialog.chosen().is_some())
            })
            .await;
        self.mila.dispatch(Command::StartSharing);
        let mila_id = self.mila_id;
        self.jonas
            .until("the stream of Mila, with its sound", |state| {
                own_room(state).is_some_and(|room| {
                    room.streams.iter().any(|stream| {
                        stream.owner == mila_id
                            && stream.source == StreamSource::Screen
                            && stream.sound
                    })
                })
            })
            .await;
    }

    /// Jonas opens Mila's stream.
    fn watch(&self) {
        self.jonas
            .dispatch(Command::WatchStream(self.mila_id, StreamSource::Screen));
    }

    async fn stop(self) {
        self.mila.core.stop().await;
        self.jonas.core.stop().await;
        self.server.shutdown().await;
    }
}

/// The voice room the user is in.
fn own_room(state: &ShellState) -> Option<&parties_ui::model::VoiceRoom> {
    let own = state.me.room.as_ref()?;
    state.voice_rooms.iter().find(|room| room.id == own.id)
}

/// The number a reading starts with: "21604", "8.2 Mbps", "34 ms", "0.4
/// %", "-23 dB". `None` for a dash and for words.
fn number(text: &str) -> Option<f64> {
    let digits: String = text
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))
        .collect();
    digits.parse().ok()
}

/// A rate as bits a second: "8.2 Mbps", "640 kbps".
fn bits(text: &str) -> Option<f64> {
    let value = number(text)?;
    Some(if text.ends_with("Mbps") {
        value * 1e6
    } else {
        value * 1e3
    })
}

/// Waits until the diagnostics of a window satisfy `wanted`, and returns
/// them.
async fn shows(live: &Live, what: &str, wanted: impl Fn(&Diagnostics) -> bool) -> Diagnostics {
    let deadline = tokio::time::Instant::now() + SHOWS_WITHIN;
    loop {
        let shown = live.state().diagnostics;
        if wanted(&shown) {
            return shown;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the diagnostics never showed: {what}\n{shown:#?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Waits until the card of the stream on show satisfies `wanted`.
async fn card_shows(live: &Live, what: &str, wanted: impl Fn(&StreamCard) -> bool) -> StreamCard {
    shows(live, what, |shown| {
        shown.stream.as_ref().is_some_and(&wanted)
    })
    .await
    .stream
    .expect("the card is open")
}

/// Waits until the overlay satisfies `wanted`.
async fn overlay_shows(live: &Live, what: &str, wanted: impl Fn(&Overlay) -> bool) -> Overlay {
    shows(live, what, |shown| {
        shown.overlay.as_ref().is_some_and(&wanted)
    })
    .await
    .overlay
    .expect("the overlay is on")
}

/// What one reading of a card says, as a number.
fn read(card: &StreamCard, group: &str, key: &str) -> Option<f64> {
    number(card.value(group, key))
}

/// How often the engine of a window has sampled its session for a
/// diagnostics view.
fn engine_samples(live: &Live) -> u64 {
    let engine = live.reader.engine();
    engine
        .sessions
        .iter()
        .filter_map(|session| live.reader.session(session.id))
        .map(|session| session.session_diagnostics().samples)
        .sum()
}

/// Waits until no sample is taken any more, in the window or in the
/// engine, for [`STILL`]: what was under way when the last reader went has
/// ended, however long that took. A sampler that goes on never stands
/// still, and fails the wait. Returns the counts.
async fn samples_stand_still(live: &Live) -> (u64, u64) {
    let deadline = tokio::time::Instant::now() + SHOWS_WITHIN;
    let counts = || (live.core.diagnostics_samples(), engine_samples(live));
    let mut before = counts();
    loop {
        tokio::time::sleep(STILL).await;
        let now = counts();
        if now == before {
            return now;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the samples went on: {before:?}, then {now:?}"
        );
        before = now;
    }
}

/// The longest freeze the card of a stream speaks of, in milliseconds; 0
/// when it speaks of none.
fn longest_freeze_ms(card: &StreamCard) -> f64 {
    card.summary
        .split("longest ")
        .nth(1)
        .and_then(number)
        .unwrap_or(0.0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_is_sampled_while_no_diagnostics_are_on_show() {
    let _alone = ALONE.lock().await;
    let stage = Stage::start(60).await;
    stage.share_and_talk().await;
    stage.watch();
    let jonas = &stage.jonas;
    // The stream is on show with its card closed, pictures flow, the
    // voice is heard: nobody looks at a number.
    jonas
        .until("the stream on show", |state| state.stream_view.is_some())
        .await;
    tokio::time::sleep(STILL).await;
    assert_eq!(jonas.core.diagnostics_samples(), 0);
    assert_eq!(engine_samples(jonas), 0, "the engine sampled for nobody");
    assert_eq!(jonas.state().diagnostics, Diagnostics::default());

    // The card opens: a sample a second, each of them one of the engine's.
    jonas.dispatch(Command::SetStreamDiagnostics(true));
    card_shows(jonas, "the first numbers", |card| {
        read(card, "picture", "received").is_some_and(|frames| frames > 0.0)
    })
    .await;
    assert!(jonas.core.diagnostics_samples() >= 1);
    assert!(engine_samples(jonas) >= 1);
    // A second, not a sixtieth of one: over five seconds a handful.
    let before = jonas.core.diagnostics_samples();
    tokio::time::sleep(Duration::from_secs(5)).await;
    let taken = jonas.core.diagnostics_samples() - before;
    assert!((2..=7).contains(&taken), "{taken} samples in five seconds");
    // And a graph has a bar for each of them, never more than a minute.
    let card = jonas.state().diagnostics.stream.expect("the card is open");
    let bars = card.graph("fps").expect("the frame rate").samples.len();
    assert!((2..=GRAPH_SAMPLES).contains(&bars), "{bars} bars");

    // The card closes: nothing is sampled any more, here or in the engine,
    // whatever goes on flowing.
    jonas.dispatch(Command::SetStreamDiagnostics(false));
    jonas
        .until("the card closed", |state| !state.diagnostics.any())
        .await;
    samples_stand_still(jonas).await;
    assert_eq!(jonas.state().diagnostics, Diagnostics::default());

    // Opened again, the card starts over: what it shows is of now, and its
    // graphs have nothing from before.
    jonas.dispatch(Command::SetStreamDiagnostics(true));
    let card = card_shows(jonas, "numbers again", |card| {
        read(card, "picture", "received").is_some()
    })
    .await;
    assert!(card.graph("fps").expect("the frame rate").samples.len() <= 3);
    jonas.dispatch(Command::SetStreamDiagnostics(false));
    jonas
        .until("the card closed", |state| !state.diagnostics.any())
        .await;
    let (window, _) = samples_stand_still(jonas).await;

    // The overlay: sampled while its switch is on and the window is on
    // the screen, and at no other time.
    jonas.dispatch(Command::SetAppSwitch(AppSwitch::DiagnosticsOverlay, true));
    overlay_shows(jonas, "the connection", |overlay| {
        overlay.connection.value("address") != UNKNOWN
    })
    .await;
    assert!(jonas.core.diagnostics_samples() > window);
    // In the tray nobody reads it.
    jonas.core.set_shown(false);
    jonas
        .until("the overlay gone with the window", |state| {
            !state.diagnostics.any()
        })
        .await;
    let (window, _) = samples_stand_still(jonas).await;
    // Back on the screen it is sampled again, as the switch still says.
    jonas.core.set_shown(true);
    overlay_shows(jonas, "the connection again", |overlay| {
        overlay.connection.value("address") != UNKNOWN
    })
    .await;
    assert!(jonas.core.diagnostics_samples() > window);
    // The hotkey turns the same switch: off.
    jonas.dispatch(Command::SetAppSwitch(AppSwitch::DiagnosticsOverlay, false));
    jonas
        .until("the overlay off", |state| !state.diagnostics.any())
        .await;
    samples_stand_still(jonas).await;
    stage.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_cards_and_the_overlay_show_what_the_engine_measures() {
    let _alone = ALONE.lock().await;
    let stage = Stage::start(70).await;
    stage.share_and_talk().await;
    stage.watch();
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    jonas.dispatch(Command::SetStreamDiagnostics(true));
    jonas.dispatch(Command::SetAppSwitch(AppSwitch::DiagnosticsOverlay, true));

    // ----- The card of the stream Jonas watches -----
    let card = card_shows(jonas, "every group of the stream", |card| {
        read(card, "picture", "decoded").is_some_and(|pictures| pictures > 30.0)
            && read(card, "picture", "shown").is_some_and(|pictures| pictures > 30.0)
            && read(card, "sound", "packets").is_some_and(|packets| packets > 50.0)
            && read(card, "sound", "buffer").is_some()
            && read(card, "network", "rtt").is_some()
            && card
                .graph("bitrate")
                .is_some_and(|graph| graph.samples.len() >= 3)
    })
    .await;
    assert!(!card.own);
    assert_eq!(card.value("picture", "size"), "320 \u{d7} 180");
    assert!(matches!(card.value("picture", "codec"), "AV1" | "H.264"));
    // The software codecs: no graphics card is opened by a test.
    let decoder = card.value("picture", "decoder");
    assert!(decoder.ends_with("software"), "{decoder}");
    assert_eq!(card.value("picture", "source"), "memory");
    let received = read(&card, "picture", "received").expect("frames arrived");
    let decoded = read(&card, "picture", "decoded").expect("pictures were made");
    let shown = read(&card, "picture", "shown").expect("pictures were drawn");
    assert!(decoded <= received && shown <= decoded, "{card:#?}");
    assert!(read(&card, "picture", "keyframes").is_some_and(|keyframes| keyframes >= 1.0));
    assert!(
        card.value("picture", "requests").ends_with("sent")
            || card.value("picture", "requests").contains("held back")
    );
    assert!(bits(card.value("network", "bitrate")).is_some_and(|rate| rate > 10_000.0));
    assert!(read(&card, "timing", "decode").is_some_and(|millis| millis > 0.0));
    assert!(read(&card, "timing", "delay").is_some());
    assert!(read(&card, "timing", "jitter").is_some());
    // The pictures keep time with the sound of the stream: the row says
    // by how much.
    let card = card_shows(jonas, "how the pictures keep time with the sound", |card| {
        card.value("timing", "sync").ends_with(" ms")
    })
    .await;
    let sync = card.value("timing", "sync");
    assert!(sync.starts_with('+') || sync.starts_with('-'), "{sync}");
    // The graphs are of this stream and never longer than a minute.
    for key in ["fps", "bitrate", "delay", "loss"] {
        let graph = card.graph(key).expect("the graph");
        assert!(!graph.samples.is_empty() && graph.samples.len() <= GRAPH_SAMPLES);
        assert_ne!(graph.now, UNKNOWN, "{key}");
    }
    let fps = number(&card.graph("fps").expect("the frame rate").now).expect("a rate");
    assert!((5.0..=40.0).contains(&fps), "{fps} fps of a pattern at 30");
    // The counts go on from one sample to the next.
    let later = card_shows(jonas, "more frames", |later| {
        read(later, "picture", "received").is_some_and(|frames| frames > received + 20.0)
    })
    .await;
    assert!(read(&later, "sound", "packets") > read(&card, "sound", "packets"));

    // ----- The overlay of Jonas: the session as a whole -----
    let overlay = overlay_shows(
        jonas,
        "the connection, the server and the voice",
        |overlay| {
            number(overlay.connection.value("down")).is_some()
                && number(overlay.server.value("rtt")).is_some()
                && overlay.speakers.len() == 1
                && number(&overlay.speakers[0].packets).is_some_and(|packets| packets > 50.0)
                && overlay.speakers[0].buffer != UNKNOWN
                && !overlay.streams.is_empty()
        },
    )
    .await;
    assert_eq!(overlay.connection.value("state"), "connected");
    assert_eq!(overlay.connection.value("address"), "IPv4");
    assert!(!overlay.connection.value("party").is_empty());
    assert!(overlay.connection.value("rtt").contains("least"));
    assert!(bits(overlay.connection.value("down")).is_some_and(|rate| rate > 10_000.0));
    assert!(bits(overlay.connection.value("up")).is_some());
    assert!(number(overlay.connection.value("window")).is_some_and(|window| window > 0.0));
    assert!(number(overlay.connection.value("mtu")).is_some_and(|size| size >= 1200.0));
    assert!(overlay.connection.value("queued").contains("datagram"));
    // The real server says how it sees the connection.
    assert!(overlay.server.value("queued").contains(" of "));
    assert!(number(overlay.server.value("dropped")).is_some());
    assert!(number(overlay.connection.value("loss-down")).is_some());
    // Jonas hears Mila; he says nothing himself, and nothing of his is
    // lost: his microphone hears silence.
    assert_eq!(overlay.speakers[0].name, "Mila");
    assert_eq!(overlay.speakers[0].user, stage.mila_id);
    assert_eq!(overlay.microphone.value("gate"), "closed");
    assert_eq!(overlay.microphone.value("sent"), "0 packets");
    assert!(number(overlay.voice.value("received")).is_some_and(|packets| packets > 50.0));
    assert_ne!(overlay.microphone.value("denoise"), "off", "on, or why not");
    assert_eq!(overlay.streams.len(), 1);
    assert_eq!(overlay.streams[0].name, "Mila \u{b7} screen");
    assert!(!overlay.streams[0].own);
    assert!(overlay.streams[0].format.starts_with("180p "));
    assert!(overlay.streams[0].text.contains(" fps "));
    // No platform of a test says how much memory the process holds.
    assert_eq!(overlay.process.value("memory"), UNKNOWN);
    for key in ["down", "up", "rtt", "loss"] {
        let graph = overlay.graph(key).expect("the graph");
        assert!(!graph.samples.is_empty() && graph.samples.len() <= GRAPH_SAMPLES);
    }

    // ----- Mila's own share: over the tiles of her room -----
    mila.dispatch(Command::ShowRoom);
    mila.dispatch(Command::SetShareDiagnostics(Some(StreamSource::Screen)));
    let shown = shows(mila, "the card of the share", |shown| {
        shown.share.as_ref().is_some_and(|share| {
            read(&share.card, "frames", "sent").is_some_and(|frames| frames > 30.0)
                && read(&share.card, "sound", "packets").is_some_and(|packets| packets > 50.0)
                && share.card.value("network", "watching") == "1"
        })
    })
    .await;
    assert!(shown.stream.is_none());
    let share = shown.share.expect("the card of the share");
    assert_eq!(share.source, StreamSource::Screen);
    let card = share.card;
    assert!(card.own);
    assert_eq!(card.value("encoder", "size"), "320 \u{d7} 180");
    assert_eq!(card.value("encoder", "captured"), "320 \u{d7} 180");
    assert_eq!(card.value("encoder", "scaling"), "none");
    assert!(card.value("encoder", "encoder").ends_with("software"));
    assert!(card.value("encoder", "target").contains(" fps, "));
    // Mila owns the party: no role limits what she shares, and the card
    // says so in words. This read "60 fps, 2.0 Mbps, 65534p".
    assert_eq!(card.value("encoder", "limit"), "no limit");
    assert_eq!(card.value("sound", "state"), "on");
    let captured = read(&card, "frames", "captured").expect("frames were captured");
    let encoded = read(&card, "frames", "encoded").expect("frames were encoded");
    let sent = read(&card, "frames", "sent").expect("frames were sent");
    assert!(sent <= encoded && encoded <= captured, "{card:#?}");
    assert!(read(&card, "frames", "keyframes").is_some_and(|keyframes| keyframes >= 1.0));
    assert!(read(&card, "frames", "encode").is_some_and(|millis| millis > 0.0));
    assert!(bits(card.value("network", "bitrate")).is_some_and(|rate| rate > 10_000.0));
    assert!(read(&card, "network", "rtt").is_some());
    assert!(card.freezes.is_empty());
    // She talks: her overlay says what her microphone sends.
    mila.dispatch(Command::SetAppSwitch(AppSwitch::DiagnosticsOverlay, true));
    let overlay = overlay_shows(mila, "what the microphone sends", |overlay| {
        number(overlay.microphone.value("sent")).is_some_and(|packets| packets > 50.0)
            && !overlay.streams.is_empty()
    })
    .await;
    assert_eq!(overlay.microphone.value("gate"), "open");
    assert_eq!(overlay.microphone.value("denoise"), "off");
    assert!(number(overlay.microphone.value("level")).is_some_and(|db| db > -40.0));
    assert_eq!(overlay.streams[0].name, "You \u{b7} screen");
    assert!(overlay.streams[0].own);
    // Jonas is in the room and says nothing: his row says that nothing
    // of him arrived, and what a jitter buffer would have done with it is
    // not known, since none was made for him.
    assert_eq!(overlay.speakers.len(), 1);
    let jonas_row = &overlay.speakers[0];
    assert_eq!(jonas_row.name, "Jonas");
    assert_eq!(
        (jonas_row.packets.as_str(), jonas_row.lost.as_str()),
        ("0", "0")
    );
    assert_eq!(jonas_row.concealed, UNKNOWN);
    assert_eq!(jonas_row.buffer, UNKNOWN);
    stage.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_number_moves_for_its_own_reason() {
    let _alone = ALONE.lock().await;
    let stage = Stage::start(80).await;
    stage.share_and_talk().await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    mila.dispatch(Command::ShowRoom);
    mila.dispatch(Command::SetShareDiagnostics(Some(StreamSource::Screen)));
    mila.dispatch(Command::SetAppSwitch(AppSwitch::DiagnosticsOverlay, true));

    // ----- Nobody watches yet: nobody asks for a keyframe -----
    let unwatched = shows(mila, "a share nobody watches", |shown| {
        shown.share.as_ref().is_some_and(|share| {
            read(&share.card, "frames", "sent").is_some_and(|frames| frames > 15.0)
        })
    })
    .await
    .share
    .expect("the card of the share")
    .card;
    assert_eq!(unwatched.value("frames", "requests"), "0");
    assert_eq!(unwatched.value("network", "watching"), "0");
    let keyframes = read(&unwatched, "frames", "keyframes").expect("the first keyframe");
    // Jonas opens the stream: a viewer needs a keyframe to start from,
    // and the one who shares is asked for it.
    stage.watch();
    jonas.dispatch(Command::SetStreamDiagnostics(true));
    jonas.dispatch(Command::SetAppSwitch(AppSwitch::DiagnosticsOverlay, true));
    shows(mila, "the keyframe a viewer asked for", |shown| {
        shown.share.as_ref().is_some_and(|share| {
            let card = &share.card;
            read(card, "frames", "requests").is_some_and(|requests| requests >= 1.0)
                && read(card, "frames", "keyframes").is_some_and(|sent| sent > keyframes)
                && card.value("network", "watching") == "1"
        })
    })
    .await;

    // ----- A clean path: nothing is lost, nothing is late -----
    let warm = |shown: &Diagnostics| {
        shown.stream.as_ref().is_some_and(|card| {
            read(card, "picture", "received").is_some_and(|frames| frames > 60.0)
                && read(card, "sound", "packets").is_some_and(|packets| packets > 100.0)
        }) && shown.overlay.as_ref().is_some_and(|overlay| {
            overlay
                .speakers
                .first()
                .is_some_and(|mila| number(&mila.packets).is_some_and(|packets| packets > 100.0))
        })
    };
    // A stretch of three seconds of a clean path in which nothing is
    // lost, nothing is late and nothing freezes: what the path does. A
    // machine that keeps the threads of a test from running in time makes
    // a packet late and a picture freeze; such a stretch is not counted,
    // and the next one is looked at.
    let counts = |shown: &Diagnostics| {
        let card = shown.stream.as_ref().expect("the card");
        let overlay = shown.overlay.as_ref().expect("the overlay");
        [
            card.value("picture", "lost").to_owned(),
            card.value("sound", "lost").to_owned(),
            overlay.speakers[0].lost.clone(),
            overlay.voice.value("lost").to_owned(),
            overlay.voice.value("late").to_owned(),
            card.freezes.len().to_string(),
        ]
    };
    let deadline = tokio::time::Instant::now() + SHOWS_WITHIN * 2;
    let mut before = shows(jonas, "a stream that runs", warm).await;
    let mut stretches = 0;
    let clean = loop {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let now = shows(jonas, "a stream that runs", warm).await;
        stretches += 1;
        if counts(&now) == counts(&before) {
            break now;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no stretch of a clean path without loss or a freeze: {:?}, then {:?}",
            counts(&before),
            counts(&now)
        );
        before = now;
    };
    println!(
        "a clean stretch after {stretches} of three seconds: {:?}",
        counts(&clean)
    );
    let card = clean.stream.expect("the card");
    // The relay dropped nothing on the clean path: whatever the counts
    // say was lost before the stretch was lost on this machine.
    assert_eq!(stage.jonas_link.downlink_stats().dropped(), 0);
    let clean_requests = card.value("picture", "requests").to_owned();
    let clean_delay = read(&card, "timing", "delay").expect("the delay");

    // ----- Loss and reordering on the way to Jonas -----
    // A tenth of what the server sends him is lost, and the rest takes 20
    // to 80 ms: packets that were 20 ms apart arrive out of order.
    stage
        .jonas_link
        .set_downlink(LinkImpairment::impair(0.10, 20, 60, 0.0));
    let lossy = shows(jonas, "voice that is lost and late", |shown| {
        shown.overlay.as_ref().is_some_and(|overlay| {
            let Some(mila) = overlay.speakers.first() else {
                return false;
            };
            number(&mila.lost).is_some_and(|lost| lost > 0.0)
                && number(&mila.concealed).is_some_and(|concealed| concealed > 0.0)
                && number(overlay.voice.value("lost")).is_some_and(|lost| lost > 0.0)
                && number(overlay.voice.value("late")).is_some_and(|late| late > 0.0)
        }) && shown.stream.as_ref().is_some_and(|card| {
            // The sound of the stream goes the same way as the voice.
            read(card, "sound", "lost").is_some_and(|lost| lost > 0.0)
                // Frames arrive unevenly: the playout delay follows.
                && read(card, "timing", "jitter").is_some_and(|jitter| jitter >= 10.0)
                && read(card, "timing", "delay").is_some_and(|delay| delay > clean_delay)
        })
    })
    .await;
    assert!(stage.jonas_link.downlink_stats().dropped() > 0);
    // The server sees the loss on its way to him.
    overlay_shows(jonas, "the loss as the server sees it", |overlay| {
        number(overlay.connection.value("loss-down")).is_some_and(|loss| loss > 0.0)
    })
    .await;
    // His own way to the server is clean: nothing he sends is lost. (He
    // sends acknowledgements, and little else.)
    let overlay = lossy.overlay.expect("the overlay");
    assert_eq!(overlay.microphone.value("sent"), "0 packets");
    stage.jonas_link.clear();

    // ----- An outage on the way to Jonas: the stream freezes -----
    // Nothing reaches him for a second and a half.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let outage_at = tokio::time::Instant::now();
    stage
        .jonas_link
        .set_downlink(LinkImpairment::NONE.with_outage(Outage {
            starts_after: Duration::ZERO,
            lasts: Duration::from_millis(1_500),
        }));
    // The line of the outage's own freeze: it ended after the outage began,
    // and lasted as long, less what the playout may hold back. A machine
    // that stalls on the side of the one who shares makes shorter ones.
    let outage_line = |card: &StreamCard| {
        let since = outage_at.elapsed().as_secs_f64() + 1.0;
        card.freezes
            .iter()
            .find(|line| {
                let mut parts = line.text.split(" \u{b7} ");
                let age = parts.next().and_then(number);
                let ms = parts.next().and_then(number);
                age.is_some_and(|age| age <= since) && ms.is_some_and(|ms| ms >= 1_200.0)
            })
            .cloned()
    };
    let frozen = card_shows(jonas, "the freeze of the outage", |card| {
        longest_freeze_ms(card) >= 1_200.0 && outage_line(card).is_some()
    })
    .await;
    stage.jonas_link.clear();
    assert!(
        frozen.summary.contains("in the last minute"),
        "{}",
        frozen.summary
    );
    // It was the way, or what the server did about it: never the one who
    // shares, whose pictures kept coming, and never the decoder.
    let line = outage_line(&frozen).expect("the long freeze is listed");
    assert!(
        matches!(line.kind, FreezeKind::Network | FreezeKind::Lost),
        "{line:?}"
    );
    assert!(line.text.contains(" s ago"));
    // The second it froze in is marked in the graph of the frame rate.
    let fps = card_shows(jonas, "the mark of the freeze", |card| {
        card.graph("fps")
            .is_some_and(|graph| graph.marks.iter().any(|marked| *marked))
    })
    .await;
    let graph = fps.graph("fps").expect("the frame rate");
    assert_eq!(graph.marks.len(), graph.samples.len());
    // The overlay lists it with whose stream it was.
    let overlay = overlay_shows(jonas, "the freeze in the overlay", |overlay| {
        !overlay.freezes.is_empty()
    })
    .await;
    assert!(
        overlay.freezes[0].text.contains("Mila"),
        "{:?}",
        overlay.freezes
    );
    // The stream goes on afterwards.
    let before = read(&frozen, "picture", "decoded").expect("pictures");
    card_shows(jonas, "pictures after the outage", |card| {
        read(card, "picture", "decoded").is_some_and(|pictures| pictures > before + 30.0)
    })
    .await;
    let _ = clean_requests;

    // ----- Mila's way to the server carries too little -----
    // Her card was clean so far.
    let share = shows(mila, "the card of the share", |shown| {
        shown
            .share
            .as_ref()
            .is_some_and(|share| read(&share.card, "frames", "sent").is_some())
    })
    .await
    .share
    .expect("the card of the share")
    .card;
    assert_eq!(share.value("network", "decreases"), "0", "{share:#?}");
    assert!(
        share
            .group("frames")
            .is_some_and(|frames| frames.reading("drop-admission").is_none())
    );
    // 120 kbit/s, with a tenth of it lost: less than the pattern and its
    // sound take.
    stage
        .milas_link
        .set_uplink(LinkImpairment::impair(0.10, 10, 0, 120_000.0));
    let held = shows(mila, "a share the connection holds back", |shown| {
        shown.share.as_ref().is_some_and(|share| {
            let card = &share.card;
            read(card, "network", "decreases").is_some_and(|decreases| decreases >= 1.0)
                && read(card, "network", "loss").is_some_and(|loss| loss > 0.0)
        }) && shown.overlay.as_ref().is_some_and(|overlay| {
            overlay
                .graph("loss")
                .is_some_and(|graph| graph.samples.iter().any(|sample| *sample > 0))
        })
    })
    .await;
    assert!(stage.milas_link.uplink_stats().dropped() > 0);
    let card = held.share.expect("the card of the share").card;
    // The bitrate the controller settled on is under what was set.
    assert!(bits(card.value("network", "goodput")).is_some());
    stage.milas_link.clear();
    stage.stop().await;
}
