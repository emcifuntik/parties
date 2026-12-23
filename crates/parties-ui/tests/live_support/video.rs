//! What the tests of video behind the window share: clients on small test
//! patterns and the software codecs, a server with two of them in one
//! voice room, and the reading of what a window is about to draw.
//!
//! Nothing here opens a window, a screen, a camera or a graphics card.
//! The pattern draws its number into every picture, so what a surface
//! holds is read back and checked: it is a picture of the pattern, and a
//! later one than the one before.

use core::time::Duration;

use parties_core::video::{OpenedSource, SourceError, SyntheticSources, VideoSources};
use parties_core::{
    SessionId, ShareKind as VideoKind, ShareSource as EngineSource, ShareTargets, SyntheticPattern,
    SyntheticTarget, VideoFrames, VideoHost,
};
use parties_encdec::convert::nv12_to_i420;
use parties_encdec::{Codec, CodecSet};
use parties_identity::JoinLink;
use parties_ui::model::{
    Prompt, RoomId, RoomStream, ShellState, StreamSource, ToastKind, UserId, View,
};
use parties_ui::view_model::StreamSurface;
use parties_ui::{Command, ShellModel};
use parties_video::Codecs;
use parties_video::source::synthetic::read_index;

use super::real::RealServer;
use super::{Live, POLL, Setup, soon};

/// The size of the pattern a test shares as a screen, and as a camera.
pub const SCREEN: (u32, u32) = (320, 180);
pub const CAMERA: (u32, u32) = (192, 144);

/// Small test patterns in place of the screens and cameras of a machine.
/// The engine's own patterns are 720 pixels high, which the software
/// encoder of a debug build does not keep up with.
pub struct SmallPatterns;

impl SmallPatterns {
    pub const fn pattern(kind: VideoKind, (width, height): (u32, u32)) -> SyntheticPattern {
        SyntheticPattern {
            kind,
            width,
            height,
            fps: 30,
            detail: 0,
        }
    }
}

impl VideoSources for SmallPatterns {
    fn targets(&self) -> ShareTargets {
        ShareTargets {
            synthetic: vec![
                SyntheticTarget {
                    name: "Small pattern".to_owned(),
                    pattern: Self::pattern(VideoKind::Screen, SCREEN),
                },
                SyntheticTarget {
                    name: "Small pattern (camera)".to_owned(),
                    pattern: Self::pattern(VideoKind::Camera, CAMERA),
                },
            ],
            ..ShareTargets::default()
        }
    }

    fn open(&self, source: &EngineSource) -> Result<OpenedSource, SourceError> {
        SyntheticSources::open_pattern(source)
    }
}

/// Small test patterns and the software codecs.
pub fn host() -> VideoHost {
    VideoHost::new(
        Codecs::software(),
        CodecSet::of(Codec::Av1).with(Codec::H264),
        SmallPatterns,
    )
}

/// A client with the identity of `seed` and the name `name`, on small test
/// patterns and the software codecs.
pub async fn client(seed: u8, name: &'static str) -> Live {
    client_on(seed, name, host()).await
}

/// The same on a video host the test made.
pub async fn client_on(seed: u8, name: &'static str, video: VideoHost) -> Live {
    Live::with(Setup {
        identity: Some(seed),
        name,
        video: Some(video),
        ..Setup::default()
    })
    .await
}

/// Comes into a new server as its owner, with the first join code of the
/// server pasted into the join dialog.
pub async fn claim(live: &Live, server: &RealServer) {
    live.dispatch(Command::JoinWithCode);
    live.model
        .join_code_dialog_signal()
        .set(server.first_code());
    live.dispatch(Command::ContinueJoin);
    live.until("the party it owns", |state| {
        matches!(state.switcher.view, View::Party(_)) && state.party.owned
    })
    .await;
}

/// The owner makes a join code through the party menu; this is its link.
pub async fn invite(owner: &Live) -> JoinLink {
    owner.dispatch(Command::CreatePartyJoinCode);
    owner
        .until(
            "the dialog of a new join code",
            |state| matches!(&state.prompt, Some(Prompt::JoinCode(code)) if !code.is_made()),
        )
        .await;
    owner.dispatch(Command::AcceptPrompt);
    let state = owner
        .until(
            "the new join code",
            |state| matches!(&state.prompt, Some(Prompt::JoinCode(code)) if code.is_made()),
        )
        .await;
    let Some(Prompt::JoinCode(code)) = state.prompt else {
        unreachable!("the dialog shows the code");
    };
    owner.dispatch(Command::CancelPrompt);
    code.link.parse().expect("a join link")
}

/// Joins through a link pasted into the join dialog.
pub async fn join(live: &Live, link: &JoinLink) {
    live.dispatch(Command::JoinWithCode);
    live.model
        .join_code_dialog_signal()
        .set(link.to_uri().as_str().to_owned());
    live.dispatch(Command::ContinueJoin);
    live.until("the party it joined", |state| {
        matches!(state.switcher.view, View::Party(_)) && state.me.user.0 != 0
    })
    .await;
}

/// A server with its owner Mila and a member Jonas, both in the voice room
/// a new server has.
pub struct Stage {
    pub server: RealServer,
    pub mila: Live,
    pub jonas: Live,
    pub room: RoomId,
}

impl Stage {
    pub async fn start(seed: u8) -> Self {
        let mila = client(seed.wrapping_add(1), "Mila").await;
        let jonas = client(seed.wrapping_add(2), "Jonas").await;
        Self::with(seed, mila, jonas).await
    }

    /// The same with clients the test made: other hosts, other devices.
    pub async fn with(seed: u8, mila: Live, jonas: Live) -> Self {
        Self::on(RealServer::start(seed), mila, jonas).await
    }

    /// The same on a server the test started.
    pub async fn on(server: RealServer, mila: Live, jonas: Live) -> Self {
        claim(&mila, &server).await;
        let link = invite(&mila).await;
        join(&jonas, &link).await;
        let room = mila
            .until("a voice room", |state| !state.voice_rooms.is_empty())
            .await
            .voice_rooms[0]
            .id;
        for live in [&mila, &jonas] {
            live.dispatch(Command::JoinRoom(room));
            live.until("the room", |state| {
                state.me.room.as_ref().is_some_and(|own| own.id == room)
                    // Both are there: the member list of the room is whole.
                    && own_room(state).is_some()
            })
            .await;
        }
        for live in [&mila, &jonas] {
            live.until("the two of them in the room", |state| {
                own_room(state).is_some_and(|room| room.members.len() == 2)
            })
            .await;
        }
        Self {
            server,
            mila,
            jonas,
            room,
        }
    }

    pub async fn stop(self) {
        self.mila.core.stop().await;
        self.jonas.core.stop().await;
        self.server.shutdown().await;
    }
}

/// The voice room the user is in.
pub fn own_room(state: &ShellState) -> Option<&parties_ui::model::VoiceRoom> {
    let own = state.me.room.as_ref()?;
    state.voice_rooms.iter().find(|room| room.id == own.id)
}

/// The stream `owner` shares into the room the user is in.
pub fn stream_of(state: &ShellState, owner: UserId, source: StreamSource) -> Option<&RoomStream> {
    own_room(state)?
        .streams
        .iter()
        .find(|stream| stream.owner == owner && stream.source == source)
}

/// Opens the share dialog (`source` is the screen: a camera has
/// [`start_camera`]), waits for what can be shared, and shares what the
/// dialog chose.
pub async fn share(live: &Live, source: StreamSource) -> ShellState {
    live.dispatch(Command::ChooseShare(source));
    let state = live
        .until("what can be shared", |state| {
            state
                .share
                .as_ref()
                .is_some_and(|dialog| dialog.chosen().is_some())
        })
        .await;
    live.dispatch(Command::StartSharing);
    state
}

/// Turns the camera on through its own menu: opens it, waits for the
/// cameras the engine lists, and starts the one the menu chose.
pub async fn start_camera(live: &Live) -> ShellState {
    live.dispatch(Command::ChooseShare(StreamSource::Camera));
    let state = live
        .until("the cameras of the machine", |state| {
            state
                .camera_menu
                .as_ref()
                .is_some_and(|menu| menu.chosen().is_some())
        })
        .await;
    live.dispatch(Command::StartCamera);
    state
}

/// The surface the window draws the stream of `owner` on, once it has one.
pub async fn surface(model: &ShellModel, owner: UserId, source: StreamSource) -> StreamSurface {
    soon(async {
        loop {
            let found = model
                .stream_surfaces()
                .into_iter()
                .find(|surface| surface.owner == owner && surface.source == source);
            if let Some(found) = found {
                return found;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await
}

/// The number the pattern drew into the picture a surface holds right now.
pub fn number(surface: &StreamSurface) -> u32 {
    let image = &surface.image;
    let (width, height) = (image.width(), image.height());
    let pixels = image.data_arc();
    let planes = nv12_to_i420(
        &pixels,
        width as usize,
        width as usize * height as usize,
        width,
        height,
    )
    .expect("the surface holds an NV12 picture of its size");
    read_index(&planes).expect("the picture is one of the pattern, with its number")
}

/// Reads a surface as the window draws it until it has shown `count`
/// pictures, and returns the numbers the pattern drew into them.
pub async fn numbers(surface: &StreamSurface, count: usize) -> Vec<u32> {
    soon(async {
        let mut drawn = Vec::new();
        let mut seen = None;
        while drawn.len() < count {
            let version = surface.image.version();
            if seen != Some(version) {
                seen = Some(version);
                drawn.push(number(surface));
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        drawn
    })
    .await
}

/// Reads what the window draws for the stream of `owner`, whichever
/// surface that is from look to look, until one surface has shown `count`
/// pictures, and returns the numbers the pattern drew into them.
///
/// [`numbers`] reads one surface, which is right while the window keeps
/// it. When the pictures of a stream go and come back, the window draws
/// them on a new surface, and one that was taken before is never drawn on
/// again. A test that cannot know whether the driver has followed a
/// change of the view yet (a view that changes twice at once) therefore
/// follows the window: a surface that takes the place of another starts
/// the count over, so the pictures counted are those of the surface on
/// show at the end.
pub async fn numbers_on_show(
    model: &ShellModel,
    owner: UserId,
    source: StreamSource,
    count: usize,
) -> Vec<u32> {
    soon(async {
        let mut drawn = Vec::new();
        let mut reading: Option<StreamSurface> = None;
        let mut seen = None;
        loop {
            let on_show = model
                .stream_surfaces()
                .into_iter()
                .find(|surface| surface.owner == owner && surface.source == source);
            if on_show != reading {
                // Another surface, or none: what was read so far is of a
                // surface the window draws no more.
                drawn.clear();
                seen = None;
                reading = on_show;
            }
            if let Some(surface) = &reading {
                let version = surface.image.version();
                if seen != Some(version) {
                    seen = Some(version);
                    drawn.push(number(surface));
                }
                if drawn.len() >= count {
                    return drawn;
                }
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
}

/// A surface shows pictures of the pattern, and later ones as time goes
/// on. Two reads may see the same picture, and the reader may miss some:
/// what must hold is that the numbers never go back and do move.
pub fn assert_moving(drawn: &[u32], what: &str) {
    assert!(
        drawn.windows(2).all(|pair| pair[1] >= pair[0]),
        "{what}: the pictures go forward: {drawn:?}"
    );
    assert!(
        drawn.last() > drawn.first(),
        "{what}: the picture moves: {drawn:?}"
    );
}

pub fn failures(state: &ShellState) -> Vec<&str> {
    state
        .toasts
        .iter()
        .filter(|toast| toast.kind == ToastKind::Failed)
        .map(|toast| toast.text.as_str())
        .collect()
}

/// How many pictures the engine of `live` has decoded of each stream it
/// watches, as the statistics of its sessions say right now: empty while
/// nothing is watched, whatever the window believes.
pub fn decoded(live: &Live) -> Vec<u64> {
    live.reader
        .engine()
        .sessions
        .iter()
        .filter_map(|session| live.reader.session(session.id))
        .flat_map(|session| {
            session
                .video_diagnostics()
                .watched
                .iter()
                .map(|stream| stream.stats.pictures_decoded)
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The session and the track of the stream of `kind` that `live` watches.
pub fn watched_track(live: &Live, kind: VideoKind) -> Option<(SessionId, u32)> {
    let session = live.reader.engine().sessions.first()?.id;
    let diagnostics = live.reader.session(session)?.video_diagnostics();
    let stream = diagnostics
        .watched
        .iter()
        .find(|stream| stream.kind == kind)?;
    Some((session, stream.track_id))
}

/// The picture slot of the stream of `kind` that `live` watches, once it
/// has one: what a test reads past the window.
pub async fn watched_frames(live: &Live, kind: VideoKind) -> VideoFrames {
    let slot = || {
        let (session, track) = watched_track(live, kind)?;
        live.video.frames(session, track)
    };
    soon(async {
        loop {
            if let Some(frames) = slot() {
                return frames;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await
}
