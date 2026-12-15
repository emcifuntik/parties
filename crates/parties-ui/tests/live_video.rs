//! Video behind the window, end to end: two windows (their view models,
//! without a window) in one voice room of the real server in process. One
//! shares, the other sees the stream appear, watches it and is shown
//! pictures; the share stops and leaves both.
//!
//! Nothing here opens a window, a screen, a camera or a graphics card. The
//! clients share test patterns and run on the software codecs. The pattern
//! draws its number into every picture, so what a window is about to draw
//! is read back from its surface and checked: it is a picture of the
//! pattern, and a later one than the one before.
//!
//! These run in real time, in debug builds and next to each other: the
//! pictures are small and the bounds generous.

#![cfg(feature = "live")]

mod live_support;

use core::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use live_support::real::RealServer;
use live_support::{Live, POLL, Setup, soon};
use parties_audio::device::virtual_device::VirtualBackend;
use parties_core::video::{OpenedSource, SourceError, SyntheticSources, VideoSources};
use parties_core::{
    ShareKind as VideoKind, ShareSource as EngineSource, ShareTargets, SyntheticPattern,
    SyntheticTarget, VideoHost,
};
use parties_encdec::convert::nv12_to_i420;
use parties_encdec::{Codec, CodecSet};
use parties_identity::JoinLink;
use parties_perm::Permissions;
use parties_ui::commands::AdminCommand;
use parties_ui::live::video::PictureCounters;
use parties_ui::live::{ApplyOn, LiveOptions};
use parties_ui::model::{
    ListField, PartySettingsPage, Prompt, RoleKind, RoomId, RoomStream, ShareKind, ShellState,
    StreamSource, ToastKind, UserId, View,
};
use parties_ui::view_model::StreamSurface;
use parties_ui::{Command, ShellModel};
use parties_video::Codecs;
use parties_video::source::synthetic::read_index;
use parties_video::stream_audio::SyntheticStreamAudio;

/// The size of the pattern a test shares as a screen, and as a camera.
const SCREEN: (u32, u32) = (320, 180);
const CAMERA: (u32, u32) = (192, 144);

/// Small test patterns in place of the screens and cameras of a machine.
/// The engine's own patterns are 720 pixels high, which the software
/// encoder of a debug build does not keep up with.
struct SmallPatterns;

impl SmallPatterns {
    const fn pattern(kind: VideoKind, (width, height): (u32, u32)) -> SyntheticPattern {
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
fn host() -> VideoHost {
    VideoHost::new(
        Codecs::software(),
        CodecSet::of(Codec::Av1).with(Codec::H264),
        SmallPatterns,
    )
}

/// A client with the identity of `seed` and the name `name`, on small test
/// patterns and the software codecs.
async fn client(seed: u8, name: &'static str) -> Live {
    Live::with(Setup {
        identity: Some(seed),
        name,
        video: Some(host()),
        ..Setup::default()
    })
    .await
}

/// The claim token of a server as its operator reads it.
fn hex(token: &[u8; 32]) -> String {
    token.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Comes into a new server as its owner, with the claim token typed into
/// the field of the join code.
async fn claim(live: &Live, server: &RealServer) {
    live.dispatch(Command::AddPartyByAddress);
    live.model
        .join_address_signal()
        .set(server.link(None).to_uri().as_str().to_owned());
    live.model
        .join_code_dialog_signal()
        .set(hex(&server.claim.expect("an open claim")));
    live.dispatch(Command::ContinueJoin);
    live.until("the party it owns", |state| {
        matches!(state.switcher.view, View::Party(_)) && state.party.owned
    })
    .await;
}

/// The owner makes a join code through the party menu; this is its link.
async fn invite(owner: &Live) -> JoinLink {
    owner.dispatch(Command::CreatePartyJoinCode);
    let state = owner
        .until("the new join code", |state| {
            matches!(state.prompt, Some(Prompt::JoinCode(_)))
        })
        .await;
    let Some(Prompt::JoinCode(code)) = state.prompt else {
        unreachable!("the dialog shows the code");
    };
    owner.dispatch(Command::CancelPrompt);
    code.link.parse().expect("a join link")
}

/// Joins through a link pasted into the join dialog.
async fn join(live: &Live, link: &JoinLink) {
    live.dispatch(Command::AddPartyByAddress);
    live.model
        .join_address_signal()
        .set(link.to_uri().as_str().to_owned());
    live.dispatch(Command::ContinueJoin);
    live.until("the party it joined", |state| {
        matches!(state.switcher.view, View::Party(_)) && state.me.user.0 != 0
    })
    .await;
}

/// A server with its owner Mila and a member Jonas, both in the voice room
/// a new server has.
struct Stage {
    server: RealServer,
    mila: Live,
    jonas: Live,
    room: RoomId,
}

impl Stage {
    async fn start(seed: u8) -> Self {
        let mila = client(seed.wrapping_add(1), "Mila").await;
        let jonas = client(seed.wrapping_add(2), "Jonas").await;
        Self::with(seed, mila, jonas).await
    }

    /// The same with clients the test made: other hosts, other devices.
    async fn with(seed: u8, mila: Live, jonas: Live) -> Self {
        let server = RealServer::start(seed);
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

/// The stream `owner` shares into the room the user is in.
fn stream_of(state: &ShellState, owner: UserId, source: StreamSource) -> Option<&RoomStream> {
    own_room(state)?
        .streams
        .iter()
        .find(|stream| stream.owner == owner && stream.source == source)
}

/// Opens the share dialog for `source`, waits for what can be shared, and
/// shares what the dialog chose.
async fn share(live: &Live, source: StreamSource) -> ShellState {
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

/// The surface the window draws the stream of `owner` on, once it has one.
async fn surface(model: &ShellModel, owner: UserId, source: StreamSource) -> StreamSurface {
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
fn number(surface: &StreamSurface) -> u32 {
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
async fn numbers(surface: &StreamSurface, count: usize) -> Vec<u32> {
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
async fn numbers_on_show(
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
fn assert_moving(drawn: &[u32], what: &str) {
    assert!(
        drawn.windows(2).all(|pair| pair[1] >= pair[0]),
        "{what}: the pictures go forward: {drawn:?}"
    );
    assert!(
        drawn.last() > drawn.first(),
        "{what}: the picture moves: {drawn:?}"
    );
}

fn failures(state: &ShellState) -> Vec<&str> {
    state
        .toasts
        .iter()
        .filter(|toast| toast.kind == ToastKind::Failed)
        .map(|toast| toast.text.as_str())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_window_shares_and_the_other_watches() {
    let stage = Stage::start(220).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = mila.state().me.user;
    assert!(mila.model.stream_surfaces().is_empty());

    // ----- The share dialog lists what the engine can share -----
    let state = share(mila, StreamSource::Screen).await;
    let dialog = state.share.clone().expect("the share dialog");
    assert_eq!(dialog.room, own_room(&state).expect("the room").name);
    assert_eq!(
        dialog
            .sources
            .iter()
            .map(|source| (source.kind, source.title.as_str(), source.detail.as_str()))
            .collect::<Vec<_>>(),
        [
            (ShareKind::Screen, "Small pattern", "320 \u{d7} 180, 30 fps"),
            (
                ShareKind::Camera,
                "Small pattern (camera)",
                "192 \u{d7} 144, 30 fps"
            ),
        ]
    );
    // A client without windows opens on its screens.
    assert_eq!(dialog.tab, ShareKind::Screen);

    // ----- The share is the user's, and live -----
    let state = mila
        .until("her own stream, live", |state| {
            state.share.is_none()
                && state.me.streams.screen
                && stream_of(state, mila_id, StreamSource::Screen)
                    .is_some_and(|stream| stream.quality == "180p, H.264")
        })
        .await;
    assert!(!state.me.streams.camera);
    assert_eq!(
        stream_of(&state, mila_id, StreamSource::Screen).map(|stream| stream.watching),
        Some(Some(0)),
        "nobody watches yet"
    );

    // ----- Her own preview: pictures as they were captured -----
    // Nobody watches, so the party forwards nothing: these pictures did
    // not come over the network.
    let preview = surface(&mila.model, mila_id, StreamSource::Screen).await;
    assert_eq!((preview.image.width(), preview.image.height()), SCREEN);
    assert_moving(&numbers(&preview, 8).await, "the preview");
    assert_eq!(stage.server.server.probe().video_forwarded, 0);

    // A picture on show costs one copy, and every one of them could be
    // drawn. The other window, which shows no stream, copied nothing.
    let counted = mila.core.picture_counters();
    assert!(counted.copied >= 8, "{counted:?}");
    assert_eq!(counted.undrawable, 0);
    assert_eq!(jonas.core.picture_counters(), PictureCounters::default());
    // With the chat in the middle nobody sees the room: the surface goes,
    // and nothing is copied, while the share itself goes on.
    mila.dispatch(Command::ShowChat);
    soon(async {
        while !mila.model.stream_surfaces().is_empty() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    let at_rest = mila.core.picture_counters().copied;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        mila.core.picture_counters().copied,
        at_rest,
        "no picture is copied for a room nobody sees"
    );
    assert!(mila.state().me.streams.screen);
    mila.dispatch(Command::ShowRoom);
    let preview = surface(&mila.model, mila_id, StreamSource::Screen).await;
    assert_moving(&numbers(&preview, 4).await, "the preview, in view again");

    // ----- The other window sees the stream appear -----
    let state = jonas
        .until("the stream of Mila", |state| {
            stream_of(state, mila_id, StreamSource::Screen)
                .is_some_and(|stream| stream.quality == "180p, H.264")
        })
        .await;
    assert_eq!(state.stream_view, None, "nothing is watched by itself");
    assert!(!state.me.streams.screen);
    assert!(
        jonas.model.stream_surfaces().is_empty(),
        "and nothing is drawn"
    );
    // Who shares a screen is marked among the people of the room.
    assert!(own_room(&state).is_some_and(|room| {
        room.members.iter().any(|member| {
            member.user == mila_id
                && member.activity == parties_ui::model::RoomActivity::SharingScreen
        })
    }));

    // ----- It watches, and is shown pictures -----
    jonas.dispatch(Command::WatchStream(mila_id, StreamSource::Screen));
    let state = jonas
        .until("the stream on show", |state| state.stream_view.is_some())
        .await;
    assert_eq!(state.stream_view.map(|view| view.owner), Some(mila_id));
    let watched = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert_eq!((watched.image.width(), watched.image.height()), SCREEN);
    assert_moving(&numbers(&watched, 12).await, "the watched stream");
    assert!(stage.server.server.probe().video_forwarded > 0);

    // The one who shares is told that somebody watches.
    mila.until("one viewer", |state| {
        stream_of(state, mila_id, StreamSource::Screen)
            .is_some_and(|stream| stream.watching == Some(1))
    })
    .await;

    // ----- The diagnostics card shows what the pipeline measured -----
    jonas.dispatch(Command::SetStreamDiagnostics(true));
    let state = jonas
        .until("the numbers of the stream", |state| {
            state.stream_view.as_ref().is_some_and(|view| {
                view.diagnostics_open && view.stats.fps > 0 && view.stats.bitrate != "0 kbps"
            })
        })
        .await;
    let stats = state.stream_view.expect("on show").stats;
    assert!(stats.rtt.ends_with(" ms"), "{stats:?}");
    assert_eq!(stats.loss, "0.0 %", "{stats:?}");

    // A turn of the projection is not what moves the picture: the surface
    // is the same one, and it went on.
    let again = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert!(again == watched, "the same surface as before");
    assert!(again.image.version() > 12);

    // ----- The Video and sharing page changes the share that runs -----
    // Half the size: the encoder is made anew, the party is told the new
    // size, and both windows show it.
    mila.dispatch(Command::OpenList(ListField::ShareResolution));
    assert_eq!(
        mila.state().open_list.map(|list| list.options.len()),
        Some(4)
    );
    mila.dispatch(Command::ChooseListOption(2));
    for live in [mila, jonas] {
        live.until("the stream at half its size", |state| {
            stream_of(state, mila_id, StreamSource::Screen)
                .is_some_and(|stream| stream.quality == "90p, H.264")
        })
        .await;
    }
    assert_eq!(mila.state().video.share_resolution, "Half");
    // The pictures of the stream have another size now: the window that
    // watches draws them on a new surface, without being asked.
    let smaller = soon(async {
        loop {
            let found = surface(&jonas.model, mila_id, StreamSource::Screen).await;
            if (found.image.width(), found.image.height()) == (SCREEN.0 / 2, SCREEN.1 / 2) {
                break found;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    assert!(smaller != watched, "another picture of the toolkit");
    let drawn = smaller.image.version();
    soon(async {
        while smaller.image.version() < drawn + 4 {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    // The preview is what was captured, before it is scaled.
    let preview = surface(&mila.model, mila_id, StreamSource::Screen).await;
    assert_eq!((preview.image.width(), preview.image.height()), SCREEN);
    assert_eq!(jonas.core.picture_counters().undrawable, 0);

    // ----- The share stops, and leaves both windows -----
    mila.dispatch(Command::ChooseShare(StreamSource::Screen));
    for live in [mila, jonas] {
        let state = live
            .until("no stream any more", |state| {
                own_room(state).is_some_and(|room| room.streams.is_empty())
                    && state.stream_view.is_none()
                    && !state.me.streams.screen
            })
            .await;
        assert_eq!(state.share, None);
        soon(async {
            while !live.model.stream_surfaces().is_empty() {
                tokio::time::sleep(POLL).await;
            }
        })
        .await;
    }
    // Stopping one's own share, and a stream that ended while it was
    // watched, are no news: nobody was told anything.
    mila.settled().await;
    jonas.settled().await;
    assert_eq!(failures(&mila.state()), Vec::<&str>::new());
    assert_eq!(failures(&jonas.state()), Vec::<&str>::new());
    stage.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_the_party_refuses_is_one_notice() {
    let stage = Stage::start(224).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let jonas_id = jonas.state().me.user;

    // The owner takes the permission to share a screen from everyone,
    // through the role editor.
    mila.dispatch(Command::ShowPartySettings(PartySettingsPage::Roles));
    let everyone = mila
        .until("the roles", |state| {
            state
                .party_admin
                .roles
                .list
                .iter()
                .any(|role| role.kind == RoleKind::Everyone)
        })
        .await
        .party_admin
        .roles
        .list
        .into_iter()
        .find(|role| role.kind == RoleKind::Everyone)
        .expect("the role every member has");
    assert!(everyone.permissions.contains(Permissions::STREAM_SCREEN));
    mila.dispatch(Command::Admin(AdminCommand::SelectRole(everyone.id)));
    mila.dispatch(Command::Admin(AdminCommand::SetRolePermission(
        Permissions::STREAM_SCREEN,
        false,
    )));
    mila.dispatch(Command::Admin(AdminCommand::SaveRole));
    mila.until("the role as the party has it now", |state| {
        state
            .party_admin
            .roles
            .get(everyone.id)
            .is_some_and(|role| !role.permissions.contains(Permissions::STREAM_SCREEN))
    })
    .await;
    mila.dispatch(Command::ClosePartySettings);

    // Jonas tries: the party says no, and the window says so once, in its
    // own words.
    share(jonas, StreamSource::Screen).await;
    let state = jonas
        .until("the refusal", |state| !state.toasts.is_empty())
        .await;
    jonas.settled().await;
    let state_after = jonas.state();
    assert_eq!(
        failures(&state_after),
        ["Could not share your screen. You need the permission \"Share screen\" for that."],
        "one notice: {:?}",
        state.toasts
    );
    let refusal = state_after.toasts[0].id;
    assert_eq!(state_after.share, None, "the dialog closed with the try");
    assert!(!state_after.me.streams.screen);
    assert!(own_room(&state_after).is_some_and(|room| room.streams.is_empty()));
    assert!(jonas.model.stream_surfaces().is_empty());
    assert!(
        mila.state()
            .voice_rooms
            .iter()
            .all(|room| room.streams.is_empty()),
        "nothing reached the room"
    );

    // The camera is another permission: it goes into the room.
    share(jonas, StreamSource::Camera).await;
    jonas
        .until("the camera", |state| {
            state.me.streams.camera
                && stream_of(state, jonas_id, StreamSource::Camera)
                    .is_some_and(|stream| stream.quality == "144p, H.264")
        })
        .await;
    mila.until("the camera of Jonas", |state| {
        stream_of(state, jonas_id, StreamSource::Camera).is_some()
    })
    .await;
    let preview = surface(&jonas.model, jonas_id, StreamSource::Camera).await;
    assert_eq!((preview.image.width(), preview.image.height()), CAMERA);
    // Nothing else was said: the one notice, or by now none.
    assert!(
        jonas.state().toasts.iter().all(|toast| toast.id == refusal),
        "no second notice"
    );
    stage.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_that_ends_with_its_room_says_nothing() {
    let stage = Stage::start(228).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = mila.state().me.user;

    share(mila, StreamSource::Screen).await;
    jonas
        .until("the stream of Mila", |state| {
            stream_of(state, mila_id, StreamSource::Screen)
                .is_some_and(|stream| stream.quality == "180p, H.264")
        })
        .await;
    jonas.dispatch(Command::WatchStream(mila_id, StreamSource::Screen));
    let watched = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert_moving(&numbers(&watched, 4).await, "the watched stream");
    drop(watched);
    // The room is in view in both windows: going back to the tiles gives
    // the stream back, and opening it again asks for it again.
    jonas.dispatch(Command::ShowRoom);
    jonas
        .until("the tiles again", |state| state.stream_view.is_none())
        .await;
    soon(async {
        while !jonas.model.stream_surfaces().is_empty() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    mila.until("nobody watches", |state| {
        stream_of(state, mila_id, StreamSource::Screen)
            .is_some_and(|stream| stream.watching == Some(0))
    })
    .await;
    jonas.dispatch(Command::WatchStream(mila_id, StreamSource::Screen));
    let watched = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert_moving(&numbers(&watched, 4).await, "the stream, watched again");

    // Mila leaves the room without stopping her share: it ends with the
    // room. That is her own doing, and her window says nothing about it.
    mila.dispatch(Command::LeaveRoom);
    mila.until("out of the room", |state| {
        state.me.room.is_none() && !state.me.streams.screen
    })
    .await;
    mila.settled().await;
    assert_eq!(failures(&mila.state()), [""; 0]);
    assert!(mila.model.stream_surfaces().is_empty());

    // The stream leaves the other window: its tile, the stream on show and
    // its last picture. That is no news there.
    let state = jonas
        .until("no stream any more", |state| {
            own_room(state).is_some_and(|room| room.streams.is_empty())
                && state.stream_view.is_none()
        })
        .await;
    assert_eq!(state.me.room.map(|room| room.id), Some(stage.room));
    soon(async {
        while !jonas.model.stream_surfaces().is_empty() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    jonas.settled().await;
    assert_eq!(failures(&jonas.state()), Vec::<&str>::new());
    stage.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn with_a_pump_the_pictures_are_given_on_the_callers_thread() {
    let server = RealServer::start(232);
    let wakes = Arc::new(AtomicUsize::new(0));
    let live = Live::with(Setup {
        identity: Some(233),
        name: "Mila",
        video: Some(host()),
        options: LiveOptions {
            apply: ApplyOn::Pump,
            wake: Some({
                let wakes = Arc::clone(&wakes);
                Arc::new(move || {
                    wakes.fetch_add(1, Ordering::Relaxed);
                })
            }),
            ..LiveOptions::default()
        },
        ..Setup::default()
    })
    .await;
    // The window's thread applies what the driver has: this test is it.
    let pumped = async |what: &str, wanted: &dyn Fn(&ShellState) -> bool| {
        let deadline = tokio::time::Instant::now() + live_support::STEP;
        loop {
            live.core.pump();
            let state = live.state();
            if wanted(&state) {
                return state;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the window never showed: {what}"
            );
            tokio::time::sleep(POLL).await;
        }
    };

    live.dispatch(Command::AddPartyByAddress);
    live.model
        .join_address_signal()
        .set(server.link(None).to_uri().as_str().to_owned());
    live.model
        .join_code_dialog_signal()
        .set(hex(&server.claim.expect("an open claim")));
    live.dispatch(Command::ContinueJoin);
    let state = pumped("the party", &|state| {
        state.party.owned && !state.voice_rooms.is_empty()
    })
    .await;
    live.dispatch(Command::JoinRoom(state.voice_rooms[0].id));
    pumped("the room", &|state| state.me.room.is_some()).await;
    live.dispatch(Command::ChooseShare(StreamSource::Screen));
    pumped("what can be shared", &|state| {
        state
            .share
            .as_ref()
            .is_some_and(|dialog| dialog.chosen().is_some())
    })
    .await;
    let me = live.state().me.user;

    // From here on nothing pumps for a while. The share starts and its
    // pictures flow; the driver makes the surface and says so, and writes
    // nothing of the view model from its own threads.
    let before = wakes.load(Ordering::Relaxed);
    live.dispatch(Command::StartSharing);
    soon(async {
        while wakes.load(Ordering::Relaxed) == before {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(
        live.model.stream_surfaces().is_empty(),
        "no surface before the pump"
    );
    assert!(!live.state().me.streams.screen, "and no state");

    // The window's thread takes both.
    pumped("the share", &|state| state.me.streams.screen).await;
    let preview = soon(async {
        loop {
            live.core.pump();
            if let Some(found) = live.model.stream_surfaces().into_iter().next() {
                break found;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    assert_eq!((preview.owner, preview.source), (me, StreamSource::Screen));
    // The pictures themselves need no pump: they are drawn into the
    // surface the window has.
    assert_moving(&numbers(&preview, 6).await, "the preview");

    // Stopping takes the surface away, on the pump again.
    live.dispatch(Command::ChooseShare(StreamSource::Screen));
    soon(async {
        loop {
            live.core.pump();
            if live.model.stream_surfaces().is_empty() && !live.state().me.streams.screen {
                break;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    live.core.stop().await;
    server.shutdown().await;
}

/// A screen higher than the roles of a new server allow (1080 pixels),
/// and narrow, so that the software encoder of a debug build keeps up.
const TALL: (u32, u32) = (128, 1200);

/// One test pattern in place of the screens of a machine: a tall one.
struct TallPattern;

impl VideoSources for TallPattern {
    fn targets(&self) -> ShareTargets {
        ShareTargets {
            synthetic: vec![SyntheticTarget {
                name: "Tall pattern".to_owned(),
                pattern: SmallPatterns::pattern(VideoKind::Screen, TALL),
            }],
            ..ShareTargets::default()
        }
    }

    fn open(&self, source: &EngineSource) -> Result<OpenedSource, SourceError> {
        SyntheticSources::open_pattern(source)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_higher_than_the_roles_allow_says_so_on_its_tile() {
    // The owner of a party has no limits; a member has those of the role
    // everyone has. Jonas is a member, and his screen is the tall one.
    let server = RealServer::start(236);
    let mila = client(237, "Mila").await;
    claim(&mila, &server).await;
    let link = invite(&mila).await;
    let jonas = Live::with(Setup {
        identity: Some(238),
        name: "Jonas",
        // With a capture of its sound: a share that was to have sound and
        // has none says that on its tile before anything else.
        video: Some(
            VideoHost::new(
                Codecs::software(),
                CodecSet::of(Codec::Av1).with(Codec::H264),
                TallPattern,
            )
            .with_stream_audio(Arc::new(SyntheticStreamAudio::default())),
        ),
        ..Setup::default()
    })
    .await;
    join(&jonas, &link).await;
    let room = jonas
        .until("a voice room", |state| !state.voice_rooms.is_empty())
        .await
        .voice_rooms[0]
        .id;
    for live in [&mila, &jonas] {
        live.dispatch(Command::JoinRoom(room));
        live.until("the room", |state| {
            state.me.room.as_ref().is_some_and(|own| own.id == room) && own_room(state).is_some()
        })
        .await;
    }
    let me = jonas.state().me.user;

    // "Screen" opens the dialog on the screens, and the pattern is the one
    // there is.
    let dialog = share(&jonas, StreamSource::Screen)
        .await
        .share
        .expect("the share dialog");
    assert_eq!(dialog.tab, ShareKind::Screen);
    assert_eq!(
        dialog.chosen().map(|source| source.detail.as_str()),
        Some("128 \u{d7} 1200, 30 fps")
    );

    // The pattern is 1200 pixels high and the roles of a new server allow
    // 1080: the share goes out scaled, and its tile says so. Nobody opened
    // the diagnostics: the note comes without them.
    let state = jonas
        .until("what holds the share, on its tile", |state| {
            stream_of(state, me, StreamSource::Screen).is_some_and(|stream| !stream.note.is_empty())
        })
        .await;
    assert_eq!(state.stream_view, None);
    let stream = stream_of(&state, me, StreamSource::Screen).expect("the share");
    assert_eq!(stream.note, "Sent at 1080p: the limit of your roles");
    // The share has its sound, and its tile says so to both.
    jonas
        .until("the sound of the share", |state| {
            stream_of(state, me, StreamSource::Screen).is_some_and(|stream| stream.sound)
        })
        .await;
    assert!(
        stream.quality.starts_with("1080p"),
        "announced as {}",
        stream.quality
    );
    // Only who shares is told: the tile Mila sees says what the stream is.
    let seen = mila
        .until("the stream of Jonas", |state| {
            stream_of(state, me, StreamSource::Screen)
                .is_some_and(|stream| stream.quality.starts_with("1080p"))
        })
        .await;
    assert_eq!(
        stream_of(&seen, me, StreamSource::Screen).map(|stream| stream.note.as_str()),
        Some("")
    );

    // The share stops, and the note leaves with its tile.
    jonas.dispatch(Command::ChooseShare(StreamSource::Screen));
    jonas
        .until("no stream any more", |state| {
            own_room(state).is_some_and(|room| room.streams.is_empty())
        })
        .await;
    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}

/// How many pictures the engine of `live` has decoded of each stream it
/// watches, as the statistics of its sessions say right now: empty while
/// nothing is watched, whatever the window believes.
fn decoded(live: &Live) -> Vec<u64> {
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

/// Waits until the engine of `live` decodes one stream and has decoded
/// more pictures of it than `more_than`.
async fn decoding(live: &Live, more_than: u64) -> u64 {
    soon(async {
        loop {
            if let [count] = decoded(live)[..]
                && count > more_than
            {
                return count;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await
}

/// Waits until the engine of `live` watches nothing: its statistics list
/// no stream, and the one who shares is told that nobody watches.
async fn not_decoding(live: &Live, sharer: &Live, owner: UserId) {
    soon(async {
        while !decoded(live).is_empty() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    sharer
        .until("nobody watches", |state| {
            stream_of(state, owner, StreamSource::Screen)
                .is_some_and(|stream| stream.watching == Some(0))
        })
        .await;
    soon(async {
        while !live.model.stream_surfaces().is_empty() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stream_is_watched_only_while_its_room_is_in_view() {
    let stage = Stage::start(232).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = mila.state().me.user;

    share(mila, StreamSource::Screen).await;
    jonas
        .until("the stream of Mila", |state| {
            stream_of(state, mila_id, StreamSource::Screen)
                .is_some_and(|stream| stream.quality == "180p, H.264")
        })
        .await;
    assert!(decoded(jonas).is_empty(), "nothing is decoded unasked");
    jonas.dispatch(Command::WatchStream(mila_id, StreamSource::Screen));
    let watched = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert_moving(&numbers(&watched, 4).await, "the watched stream");
    drop(watched);
    // The engine decodes it, and goes on decoding.
    let first = decoding(jonas, 0).await;
    decoding(jonas, first).await;

    // ----- A text channel of the same party -----
    let channel = jonas.state().text_channels[0].id;
    jonas.dispatch(Command::SelectChannel(channel));
    not_decoding(jonas, mila, mila_id).await;
    // Nothing reaches this client any more, and nothing is decoded or
    // copied: the party forwards no frame, the engine's statistics list no
    // stream, and the window's counter of copied pictures stands still.
    let forwarded = stage.server.server.probe().video_forwarded;
    let copied = jonas.core.picture_counters().copied;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(
        stage.server.server.probe().video_forwarded,
        forwarded,
        "no frame is forwarded to a viewer who reads a text channel"
    );
    assert!(decoded(jonas).is_empty(), "and none is decoded");
    assert_eq!(jonas.core.picture_counters().copied, copied);
    // The stream is still the one on show, though nothing draws it.
    let state = jonas.state();
    assert_eq!(
        state
            .stream_view
            .as_ref()
            .map(|view| (view.owner, view.source)),
        Some((mila_id, StreamSource::Screen))
    );
    assert_eq!(state.center, parties_ui::model::CenterView::Chat);

    // ----- Back in the room: the same stream, without being asked for -----
    jonas.dispatch(Command::ShowRoom);
    let again = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert_moving(&numbers(&again, 4).await, "the stream, in view again");
    drop(again);
    // A new subscription, decoded from its own first picture on.
    let resumed = decoding(jonas, 0).await;
    decoding(jonas, resumed).await;
    mila.until("one viewer again", |state| {
        stream_of(state, mila_id, StreamSource::Screen)
            .is_some_and(|stream| stream.watching == Some(1))
    })
    .await;
    assert!(stage.server.server.probe().video_forwarded > forwarded);

    // ----- A window that is not on the screen -----
    jonas.core.set_shown(false);
    not_decoding(jonas, mila, mila_id).await;
    assert!(jonas.state().stream_view.is_some());
    jonas.core.set_shown(true);
    let shown = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert_moving(&numbers(&shown, 4).await, "the stream, on the screen again");
    drop(shown);
    decoding(jonas, 0).await;

    // ----- Out and back at once -----
    // The view changes twice before anything could follow: the stream is
    // watched at the end, whichever of the two the driver saw. When it
    // saw the first, it takes the pictures away and brings them back on a
    // new surface, and it may do so a moment after the two commands: the
    // surface that is in the window right now can be the one from before,
    // which is then never drawn on again. So the pictures are read from
    // what the window draws at every look, not from a surface taken once.
    jonas.dispatch(Command::ShowChat);
    jonas.dispatch(Command::ShowRoom);
    assert_moving(
        &numbers_on_show(&jonas.model, mila_id, StreamSource::Screen, 4).await,
        "the stream, after a glance away",
    );
    mila.until("one viewer in the end", |state| {
        stream_of(state, mila_id, StreamSource::Screen)
            .is_some_and(|stream| stream.watching == Some(1))
    })
    .await;
    jonas.settled().await;
    // None of it was news.
    assert_eq!(failures(&jonas.state()), [""; 0]);
    assert_eq!(failures(&mila.state()), [""; 0]);
    stage.stop().await;
}

/// The glance of the test above, in the one order that the scheduler
/// gives it only now and then: the driver follows the first half (the
/// room leaves the view, the pictures go) before the second arrives. The
/// stream comes back on a new surface, and the surface from before the
/// glance is never drawn on again. A test that kept that one and waited
/// for its next pictures waited for ever: that was the failure of "out
/// and back at once" under load.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_glance_the_driver_follows_puts_the_stream_on_a_new_surface() {
    let stage = Stage::start(244).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = mila.state().me.user;

    share(mila, StreamSource::Screen).await;
    jonas
        .until("the stream of Mila", |state| {
            stream_of(state, mila_id, StreamSource::Screen).is_some()
        })
        .await;
    jonas.dispatch(Command::WatchStream(mila_id, StreamSource::Screen));
    let before = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert_moving(&numbers(&before, 4).await, "the watched stream");

    // Out, and back as soon as the driver has followed: the surface has
    // left the window. Nothing else is waited for.
    jonas.dispatch(Command::ShowChat);
    soon(async {
        while !jonas.model.stream_surfaces().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await;
    jonas.dispatch(Command::ShowRoom);

    // The stream is in the window again, with pictures that move.
    let drawn = numbers_on_show(&jonas.model, mila_id, StreamSource::Screen, 4).await;
    assert_moving(&drawn, "the stream, after a glance the driver followed");
    let after = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert!(after != before, "on a surface of its own");
    // The surface from before the glance holds its last picture, and is
    // not drawn on while the new one goes on.
    let last = before.image.version();
    assert_moving(&numbers(&after, 8).await, "the new surface");
    assert_eq!(
        before.image.version(),
        last,
        "a surface from before the pictures went is not drawn on again"
    );
    assert!(!jonas.model.stream_surfaces().contains(&before));

    mila.until("one viewer in the end", |state| {
        stream_of(state, mila_id, StreamSource::Screen)
            .is_some_and(|stream| stream.watching == Some(1))
    })
    .await;
    jonas.settled().await;
    assert_eq!(failures(&jonas.state()), [""; 0]);
    assert_eq!(failures(&mila.state()), [""; 0]);
    stage.stop().await;
}

/// The amplitude of the component of `hz` on one channel (0 left, 1 right)
/// of what virtual speakers were handed: interleaved stereo at 48 kHz.
fn level(stereo: &[f32], channel: usize, hz: f64) -> f64 {
    let frames = stereo.len() / 2;
    if frames == 0 {
        return 0.0;
    }
    let (mut sine, mut cosine) = (0.0_f64, 0.0_f64);
    for (n, frame) in stereo.chunks_exact(2).enumerate() {
        let phase = core::f64::consts::TAU * hz * n as f64 / 48_000.0;
        let sample = f64::from(frame[channel]);
        sine += sample * phase.sin();
        cosine += sample * phase.cos();
    }
    2.0 * sine.hypot(cosine) / frames as f64
}

/// How loud the two tones of the synthetic sound of a share are in what
/// the speakers are handed during `time`, from now: 440 Hz on the left,
/// 1 kHz on the right, captured at a quarter of full scale.
async fn tones(speakers: &VirtualBackend, time: Duration) -> (f64, f64) {
    let _ = speakers.take_played();
    tokio::time::sleep(time).await;
    let played = speakers.take_played();
    (level(&played, 0, 440.0), level(&played, 1, 1_000.0))
}

/// Waits until the speakers play both tones at least `floor` loud.
async fn hears(speakers: &VirtualBackend, floor: f64) -> (f64, f64) {
    soon(async {
        loop {
            let heard = tones(speakers, Duration::from_millis(300)).await;
            if heard.0 > floor && heard.1 > floor {
                return heard;
            }
        }
    })
    .await
}

/// Waits until the speakers play neither tone.
async fn hears_nothing(speakers: &VirtualBackend) {
    soon(async {
        loop {
            let heard = tones(speakers, Duration::from_millis(300)).await;
            if heard.0 < 0.01 && heard.1 < 0.01 {
                return;
            }
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_sound_of_a_watched_stream_goes_on_while_its_pictures_stop() {
    // Mila's client captures the sound of what it shares; Jonas listens
    // on virtual speakers.
    let speakers = VirtualBackend::null();
    speakers.record_playback(true);
    let mila = Live::with(Setup {
        identity: Some(241),
        name: "Mila",
        video: Some(host().with_stream_audio(Arc::new(SyntheticStreamAudio::default()))),
        ..Setup::default()
    })
    .await;
    let jonas = Live::with(Setup {
        identity: Some(242),
        name: "Jonas",
        video: Some(host()),
        audio: Some(speakers.clone()),
        ..Setup::default()
    })
    .await;
    let stage = Stage::with(240, mila, jonas).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = mila.state().me.user;

    share(mila, StreamSource::Screen).await;
    // The tile of the stream says that it has sound, and nothing of it is
    // heard unasked.
    jonas
        .until("the stream of Mila, with its sound", |state| {
            stream_of(state, mila_id, StreamSource::Screen).is_some_and(|stream| stream.sound)
        })
        .await;
    hears_nothing(&speakers).await;
    // Mila's own tile has no note: the sound could be had.
    assert_eq!(
        stream_of(&mila.state(), mila_id, StreamSource::Screen).map(|stream| stream.note.clone()),
        Some(String::new())
    );

    jonas.dispatch(Command::WatchStream(mila_id, StreamSource::Screen));
    let watched = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert_moving(&numbers(&watched, 4).await, "the watched stream");
    drop(watched);
    let unity = hears(&speakers, 0.15).await;
    let shown = jonas.state().stream_view.expect("the stream is on show");
    assert_eq!(
        (shown.volume, shown.has_sound, shown.muted),
        (100, true, false)
    );

    // ----- A text channel: the pictures stop, the sound goes on -----
    let channel = jonas.state().text_channels[0].id;
    jonas.dispatch(Command::SelectChannel(channel));
    soon(async {
        while !decoded(jonas).is_empty() || !jonas.model.stream_surfaces().is_empty() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    // What was on its way is let through first.
    tokio::time::sleep(Duration::from_millis(400)).await;
    let forwarded = stage.server.server.probe().video_forwarded;
    let heard = tones(&speakers, Duration::from_millis(800)).await;
    assert!(
        heard.0 > 0.15 && heard.1 > 0.15,
        "the sound stopped with the pictures: {heard:?}"
    );
    assert_eq!(
        stage.server.server.probe().video_forwarded,
        forwarded,
        "no frame is forwarded to a viewer who reads a text channel"
    );
    assert!(decoded(jonas).is_empty(), "and none is decoded");
    // The one who shares still counts the viewer.
    assert_eq!(
        stream_of(&mila.state(), mila_id, StreamSource::Screen).and_then(|stream| stream.watching),
        Some(1)
    );

    // ----- A window that is not on the screen: the same -----
    jonas.dispatch(Command::ShowRoom);
    let again = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert_moving(&numbers(&again, 4).await, "the stream, in view again");
    drop(again);
    jonas.core.set_shown(false);
    soon(async {
        while !decoded(jonas).is_empty() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    hears(&speakers, 0.15).await;
    jonas.core.set_shown(true);
    let shown = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert_moving(&numbers(&shown, 4).await, "the stream, on the screen again");
    drop(shown);

    // ----- The slider and the speaker of the bar -----
    jonas.model.stream_volume_signal().set(50);
    jonas.dispatch(Command::SetStreamDiagnostics(false));
    jonas
        .until("the volume the slider stands at", |state| {
            state
                .stream_view
                .as_ref()
                .is_some_and(|view| view.volume == 50)
        })
        .await;
    jonas.settled().await;
    let half = hears(&speakers, 0.01).await;
    let quiet = tones(&speakers, Duration::from_millis(600)).await;
    assert!(
        quiet.0 < unity.0 * 0.5 && quiet.0 > 0.01,
        "half the slider: {quiet:?} after {half:?}, {unity:?} at full"
    );
    jonas.dispatch(Command::SetStreamMuted(true));
    jonas
        .until("the stream is muted", |state| {
            state.stream_view.as_ref().is_some_and(|view| view.muted)
        })
        .await;
    hears_nothing(&speakers).await;
    jonas.dispatch(Command::SetStreamMuted(false));
    hears(&speakers, 0.01).await;

    // ----- The user closes the stream: its sound ends with it -----
    jonas.dispatch(Command::ShowRoom);
    jonas
        .until("the tiles of the room again", |state| {
            state.stream_view.is_none()
        })
        .await;
    hears_nothing(&speakers).await;
    mila.until("nobody watches", |state| {
        stream_of(state, mila_id, StreamSource::Screen)
            .is_some_and(|stream| stream.watching == Some(0))
    })
    .await;
    jonas.settled().await;
    assert_eq!(failures(&jonas.state()), [""; 0]);
    assert_eq!(failures(&mila.state()), [""; 0]);
    stage.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_shell_is_told_when_the_stream_fills_the_screen_and_when_it_leaves_it() {
    let server = RealServer::start(236);
    let mila = client(237, "Mila").await;
    claim(&mila, &server).await;
    let link = invite(&mila).await;
    // Jonas's shell writes down what it is told about the whole screen.
    let told = Arc::new(std::sync::Mutex::new(Vec::<bool>::new()));
    let jonas = Live::with(Setup {
        identity: Some(238),
        name: "Jonas",
        video: Some(host()),
        options: LiveOptions {
            full_screen: Some({
                let told = Arc::clone(&told);
                Arc::new(move |on| told.lock().expect("a list").push(on))
            }),
            ..LiveOptions::default()
        },
        ..Setup::default()
    })
    .await;
    join(&jonas, &link).await;
    let told = move || told.lock().expect("a list").clone();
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
    share(&mila, StreamSource::Screen).await;
    jonas
        .until("the stream of Mila", |state| {
            stream_of(state, mila_id, StreamSource::Screen).is_some()
        })
        .await;

    // Nothing on show: nothing fills the screen, and the shell hears
    // nothing.
    jonas.dispatch(Command::SetStreamFullscreen(true));
    assert_eq!(told(), [false; 0]);

    jonas.dispatch(Command::WatchStream(mila_id, StreamSource::Screen));
    surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert_eq!(told(), [false; 0], "a stream opens in the window");

    // The button of the bar: once, however many turns follow.
    jonas.dispatch(Command::SetStreamFullscreen(true));
    assert!(jonas.model.stream_fullscreen());
    jonas.dispatch(Command::SetStreamFullscreen(true));
    jonas.dispatch(Command::SetStreamDiagnostics(true));
    jonas.settled().await;
    assert_eq!(told(), [true]);
    // It is still watched, on the whole screen.
    let full = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert_moving(&numbers(&full, 4).await, "the stream on the whole screen");
    drop(full);

    // Escape, or the button again.
    jonas.dispatch(Command::SetStreamFullscreen(false));
    assert!(!jonas.model.stream_fullscreen());
    assert_eq!(told(), [true, false]);
    assert!(jonas.state().stream_view.is_some(), "still on show");

    // The stream ends while it fills the screen: the shell is told to
    // bring the window back, without a command of the user.
    jonas.dispatch(Command::SetStreamFullscreen(true));
    assert_eq!(told(), [true, false, true]);
    mila.dispatch(Command::ChooseShare(StreamSource::Screen));
    jonas
        .until("no stream any more", |state| state.stream_view.is_none())
        .await;
    assert!(!jonas.model.stream_fullscreen());
    assert_eq!(told(), [true, false, true, false]);

    mila.core.stop().await;
    jonas.core.stop().await;
    server.shutdown().await;
}
