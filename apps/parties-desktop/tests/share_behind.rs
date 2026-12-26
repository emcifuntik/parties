//! A share the computer does not keep up with, in the whole client against
//! a real server: the notice in the window comes once, the line under the
//! stream stands while it lasts and is gone afterwards, and the system
//! notifies only a user who looks at another program and asked for it.
//!
//! The busy computer is an encoder that sleeps: nothing loads the machine,
//! and no screen, card or window is opened. Real time: the share is behind
//! after five seconds of it and well again after ten.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use parties_core::video::{OpenedSource, SourceError, SyntheticSources, VideoSources};
use parties_core::{
    ShareKind, ShareSource, ShareTargets, SyntheticPattern, SyntheticTarget, VideoHost,
};
use parties_desktop::platform::VideoChoice;
use parties_desktop::services::fake::Fakes;
use parties_encdec::backends::openh264::OpenH264EncoderFactory;
use parties_encdec::{
    Backend, Codec, CodecSet, CreateError, EncodeError, EncodedFrame, EncoderConfig,
    EncoderFactory, EncoderInfo, GpuFrame, Platform, Registry, VideoEncoder,
};
use parties_ui::model::{AppSwitch, RoomId, ShellState, StreamSource, View};
use parties_ui::{Command, ShellModel};
use parties_video::Codecs;
use support::{
    TestServer, Wire, log_dir, log_text, make_identity, setup, shows, soon, start, until,
};

/// What the notice and the notification begin with.
const TOLD: &str = "Your computer can't keep up, so your stream lags.";

/// The line under the stream.
const LINE: &str = "Your computer can't keep up: viewers see this lag";

/// How long an encode takes while the computer is busy: three frames of
/// four find the encoder taken.
const BUSY: Duration = Duration::from_millis(130);

/// Whether something else has the computer.
type Busy = Arc<AtomicBool>;

/// OpenH264 (as NVENC) on a card something else may keep busy.
struct SharedCard(Busy);

impl EncoderFactory for SharedCard {
    fn backend(&self) -> Backend {
        Backend::Nvenc
    }

    fn codecs(&self) -> Option<CodecSet> {
        Some(CodecSet::of(Codec::H264))
    }

    fn create(
        &self,
        config: &EncoderConfig,
        codec: Codec,
    ) -> Result<Box<dyn VideoEncoder>, CreateError> {
        Ok(Box::new(SharedCardEncoder {
            inner: OpenH264EncoderFactory.create(config, codec)?,
            busy: Arc::clone(&self.0),
        }))
    }
}

struct SharedCardEncoder {
    inner: Box<dyn VideoEncoder>,
    busy: Busy,
}

impl VideoEncoder for SharedCardEncoder {
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        if self.busy.load(Ordering::Acquire) {
            std::thread::sleep(BUSY);
        }
        self.inner.encode(frame, force_keyframe)
    }

    fn set_bitrate(&mut self, bits_per_second: u32) {
        self.inner.set_bitrate(bits_per_second);
    }

    fn info(&self) -> EncoderInfo {
        EncoderInfo {
            backend: Backend::Nvenc,
            ..self.inner.info()
        }
    }
}

/// One small pattern that moves all the time, in place of the screens.
struct SmallPattern;

impl VideoSources for SmallPattern {
    fn targets(&self) -> ShareTargets {
        ShareTargets {
            synthetic: vec![SyntheticTarget {
                name: "Small pattern".to_owned(),
                pattern: SyntheticPattern {
                    kind: ShareKind::Screen,
                    width: 320,
                    height: 180,
                    fps: 30,
                    detail: 0,
                },
            }],
            ..ShareTargets::default()
        }
    }

    fn open(&self, source: &ShareSource) -> Result<OpenedSource, SourceError> {
        SyntheticSources::open_pattern(source)
    }
}

fn video(busy: &Busy) -> VideoHost {
    // The chain of Windows on every platform: it has both encoders.
    let registry = || Registry::new(Platform::Windows);
    let mut primary = registry();
    primary
        .register_encoder(Box::new(SharedCard(Arc::clone(busy))))
        .expect("NVENC is in the chain");
    VideoHost::new(
        Codecs::new(Arc::new(primary), Arc::new(registry())),
        CodecSet::of(Codec::H264),
        SmallPattern,
    )
}

/// The line under the user's own stream; `None` while there is none.
fn note(state: &ShellState) -> Option<&str> {
    state
        .voice_rooms
        .iter()
        .flat_map(|room| &room.streams)
        .find(|stream| stream.owner == state.me.user && stream.source == StreamSource::Screen)
        .map(|stream| stream.note.as_str())
}

/// How many notices of a share that lags the window shows.
fn notices(state: &ShellState) -> usize {
    let told = |toast: &&parties_ui::model::Toast| toast.text.starts_with(TOLD);
    state.toasts.iter().filter(told).count()
}

/// Shares the pattern on a computer that is not busy.
async fn share(model: &ShellModel) {
    model.dispatch(Command::ChooseShare(StreamSource::Screen));
    shows(model, "what can be shared", |state| {
        let dialog = state.share.as_ref();
        dialog.is_some_and(|dialog| dialog.chosen().is_some())
    })
    .await;
    // There is no sound to go with it, and the line would say so.
    model.dispatch(Command::SetShareWithAudio(false));
    model.dispatch(Command::StartSharing);
    shows(model, "the share", |state| note(state) == Some("")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_that_falls_behind_is_told_in_the_window_and_outside_of_it() {
    log_dir();
    let dir = tempfile::tempdir().expect("a directory");
    let server = TestServer::start(dir.path());
    let mut owner = Wire::claim(&server, 1).await;
    let code = owner.create_code().await;
    let room = RoomId(owner.voice_room());

    let busy = Busy::default();
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let mut settings = setup(data.path(), false);
    settings.video = VideoChoice::Custom(video(&busy));
    let shell = start(settings, &fakes).await;
    let model = shell.model();
    make_identity(&shell).await;
    model.dispatch(Command::JoinWithCode);
    model.join_code_dialog_signal().set(code);
    model.dispatch(Command::ContinueJoin);
    shows(&model, "the party", |state| {
        matches!(state.switcher.view, View::Party(_)) && !state.voice_rooms.is_empty()
    })
    .await;
    model.dispatch(Command::JoinRoom(room));
    shows(&model, "the user in the room", |state| {
        state.me.room.as_ref().is_some_and(|own| own.id == room)
    })
    .await;

    // 1. The user looks at the window. The notice, and the line.
    fakes.window.set_in_front(true);
    let told = || {
        let shown = fakes.notifier.shown();
        shown
            .iter()
            .filter(|notice| notice.body.starts_with(TOLD))
            .count()
    };
    share(&model).await;
    busy.store(true, Ordering::Release);
    let state = shows(&model, "the notice", |state| notices(state) == 1).await;
    assert_eq!(note(&state), Some(LINE));
    // It lasts: the notice leaves after its time and does not come back,
    // the line stays.
    shows(&model, "the notice gone", |state| notices(state) == 0).await;
    let until_then = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < until_then {
        let state = model.snapshot();
        assert_eq!(notices(&state), 0, "one notice");
        assert_eq!(note(&state), Some(LINE));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // The computer has room again.
    busy.store(false, Ordering::Release);
    shows(&model, "the line gone", |state| note(state) == Some("")).await;
    assert_eq!(told(), 0, "nothing for a user who sees the window");
    // The log has when it began and when it ended, and the measures.
    let logged = |line: &str| {
        let text = String::from_utf8_lossy(&log_text()).into_owned();
        text.lines().filter(|have| have.contains(line)).count()
    };
    until("the lines of the log", || {
        logged("a share falls behind") == 1 && logged("a share keeps up again") == 1
    })
    .await;
    assert!(logged("handover_ms_max=") > 2, "the ten-second lines too");

    // 2. Another share, and the user in their game. A new client has no
    // notification for it, whatever else is on: the window says it alone.
    for other in [
        AppSwitch::NoticeMentions,
        AppSwitch::NoticeRoom,
        AppSwitch::NoticeStreams,
    ] {
        model.dispatch(Command::SetAppSwitch(other, true));
    }
    model.dispatch(Command::ToggleStream(StreamSource::Screen));
    shows(&model, "no share", |state| note(state).is_none()).await;
    fakes.window.set_in_front(false);
    share(&model).await;
    busy.store(true, Ordering::Release);
    shows(&model, "the notice again", |state| notices(state) == 1).await;
    // By the time it left the system would long have been asked.
    shows(&model, "the notice gone again", |state| notices(state) == 0).await;
    assert_eq!(told(), 0, "nobody asked for it");
    busy.store(false, Ordering::Release);
    shows(&model, "the line gone again", |state| {
        note(state) == Some("")
    })
    .await;

    // 3. The same with its own switch.
    model.dispatch(Command::SetAppSwitch(AppSwitch::NoticeOwnStream, true));
    model.dispatch(Command::ToggleStream(StreamSource::Screen));
    shows(&model, "no share", |state| note(state).is_none()).await;
    share(&model).await;
    busy.store(true, Ordering::Release);
    until("the notification", || told() == 1).await;
    shows(&model, "the line", |state| note(state) == Some(LINE)).await;

    soon(shell.stop()).await;
    drop(owner);
    server.shutdown().await;
}
