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
//!
//! The test of a stream's sound listens to virtual speakers in real time,
//! on a machine that may be busy with anything else: a thread that wakes
//! late leaves a gap in a tone, and a gap makes a tone sound softer. So a
//! level is waited for, a stretch at a time, and is never read from one
//! stretch alone to judge another.

#![cfg(feature = "live")]

mod live_support;

use core::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use live_support::real::RealServer;
use live_support::video::*;
use live_support::{Live, POLL, Setup, soon};
use parties_audio::device::virtual_device::VirtualBackend;
use parties_core::video::{OpenedSource, SourceError, SyntheticSources, VideoSources};
use parties_core::{
    ShareKind as VideoKind, ShareSource as EngineSource, ShareTargets, SyntheticTarget, VideoHost,
};
use parties_encdec::{Codec, CodecSet};
use parties_perm::Permissions;
use parties_ui::Command;
use parties_ui::commands::AdminCommand;
use parties_ui::live::video::PictureCounters;
use parties_ui::live::{ApplyOn, LiveOptions};
use parties_ui::model::{
    ListField, PartySettingsPage, RoleKind, ShareKind, ShellState, StreamSource, UserId,
};
use parties_video::Codecs;
use parties_video::stream_audio::{SyntheticStreamAudio, SyntheticTone};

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
        // The pattern that stands for a camera is not here: a camera is
        // turned on from its own menu.
        [(ShareKind::Screen, "Small pattern", "320 \u{d7} 180, 30 fps")]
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
    // Each copy after the first, which made the surface, is a new
    // version of the one picture on show: what wakes the window to draw
    // it, and nothing else does.
    assert!(preview.image.version() + 1 >= counted.copied);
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
    let version_at_rest = preview.image.version();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        mila.core.picture_counters().copied,
        at_rest,
        "no picture is copied for a room nobody sees"
    );
    assert_eq!(
        preview.image.version(),
        version_at_rest,
        "and nothing has the window draw"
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

    // ----- The Video and sharing page is for the next share -----
    // Half the size on the page: the share that runs keeps its own format,
    // and the window that watches keeps drawing the same pictures.
    mila.dispatch(Command::OpenList(ListField::ShareResolution));
    assert_eq!(
        mila.state().open_list.map(|list| list.options.len()),
        Some(4)
    );
    mila.dispatch(Command::ChooseListOption(2));
    mila.until("the page at half", |state| {
        state.video.share_resolution == "Half"
    })
    .await;
    mila.settled().await;
    jonas.settled().await;
    for live in [mila, jonas] {
        assert!(
            stream_of(&live.state(), mila_id, StreamSource::Screen)
                .is_some_and(|stream| stream.quality == "180p, H.264"),
            "the share keeps its size"
        );
    }
    let same = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert!(same == watched, "the same surface as before");
    assert_eq!((same.image.width(), same.image.height()), SCREEN);
    assert_moving(&numbers(&same, 4).await, "the watched stream, unchanged");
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
    // The answer to the command and the state of the session come by two
    // ways: the notice may be there a moment before the share is gone.
    let state_after = jonas
        .until("no share any more", |state| !state.me.streams.screen)
        .await;
    assert_eq!(
        failures(&state_after),
        ["Could not share your screen. You need the permission \"Share screen\" for that."],
        "one notice: {:?}",
        state.toasts
    );
    let refusal = state_after.toasts[0].id;
    assert_eq!(state_after.share, None, "the dialog closed with the try");
    assert!(own_room(&state_after).is_some_and(|room| room.streams.is_empty()));
    assert!(jonas.model.stream_surfaces().is_empty());
    assert!(
        mila.state()
            .voice_rooms
            .iter()
            .all(|room| room.streams.is_empty()),
        "nothing reached the room"
    );

    // The camera is another permission, and a stream of its own: it goes
    // into the room, from its own menu.
    start_camera(jonas).await;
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

    live.dispatch(Command::JoinWithCode);
    live.model
        .join_code_dialog_signal()
        .set(server.first_code());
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
    assert!(live.model.stream_surfaces().is_empty(), "no surface yet");
    assert_eq!(live.model.pictures_drawn(), 0, "none is announced");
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
    // surface the window has. That they were is said on the pump.
    assert_moving(&numbers(&preview, 6).await, "the preview");
    live.core.pump();
    assert!(live.model.pictures_drawn() >= 6, "each is announced");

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

/// A screen higher than the roles of a new server allow (2160 pixels),
/// and narrow, so that the software encoder of a debug build keeps up.
const TALL: (u32, u32) = (128, 2400);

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
        Some("128 \u{d7} 2400, 30 fps")
    );

    // The pattern is 2400 pixels high and the roles of a new server allow
    // 2160: the share goes out scaled, and its tile says so. Nobody opened
    // the diagnostics: the note comes without them.
    let state = jonas
        .until("what holds the share, on its tile", |state| {
            stream_of(state, me, StreamSource::Screen).is_some_and(|stream| !stream.note.is_empty())
        })
        .await;
    assert_eq!(state.stream_view, None);
    let stream = stream_of(&state, me, StreamSource::Screen).expect("the share");
    assert_eq!(stream.note, "Sent at 2160p: the limit of your roles");
    // The share has its sound, and its tile says so to both.
    jonas
        .until("the sound of the share", |state| {
            stream_of(state, me, StreamSource::Screen).is_some_and(|stream| stream.sound)
        })
        .await;
    assert!(
        stream.quality.starts_with("2160p"),
        "announced as {}",
        stream.quality
    );
    // Only who shares is told: the tile Mila sees says what the stream is.
    let seen = mila
        .until("the stream of Jonas", |state| {
            stream_of(state, me, StreamSource::Screen)
                .is_some_and(|stream| stream.quality.starts_with("2160p"))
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
    // What was on its way is let through first: the count of the server
    // stands still once it has, however long that takes here.
    let forwarded = soon(async {
        let mut last = stage.server.server.probe().video_forwarded;
        loop {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let now = stage.server.server.probe().video_forwarded;
            if now == last {
                return now;
            }
            last = now;
        }
    })
    .await;
    // The sound goes on: 800 ms of both tones, from the first moment the
    // speakers were handed that much without a gap.
    soon(async {
        loop {
            let heard = tones(&speakers, Duration::from_millis(800)).await;
            if heard.0 > 0.15 && heard.1 > 0.15 {
                return;
            }
        }
    })
    .await;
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
    // Half the slider is 10 dB less, a third of the amplitude: the tone
    // was captured at a quarter of full scale, and is heard at less than
    // half of that, and not at nothing. A gap only makes it softer, so
    // the bound above holds of every stretch; a stretch is waited for
    // that has the tone.
    let full = f64::from(SyntheticTone::DEFAULT.amplitude);
    println!("at full: {unity:?} of a tone at {full}");
    soon(async {
        loop {
            let quiet = tones(&speakers, Duration::from_millis(600)).await;
            assert!(
                quiet.0 < full * 0.5,
                "half the slider: {quiet:?}, {unity:?} at full"
            );
            if quiet.0 > 0.01 {
                return;
            }
        }
    })
    .await;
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

/// A decoder that leaves its pictures on the graphics card as long as it is
/// told of one, on a machine whose window cannot draw them there.
#[cfg(windows)]
mod left_on_the_card {
    use std::fs::File;
    use std::sync::{Arc, Mutex};

    use parties_encdec::backends::openh264::OpenH264DecoderFactory;
    use parties_encdec::card::{CardPicture, CardTexture, CardTextures};
    use parties_encdec::{
        Backend, Codec, CodecSet, CreateError, DecodeError, DecoderConfig, DecoderFactory,
        DecoderInfo, EncodedFrame, GpuFrame, PixelFormat, Surface, SurfaceLayout, VideoDecoder,
    };

    /// OpenH264 under the name of NVDEC. `told` is what each decoder was
    /// told: whether to leave its pictures on a card.
    pub struct Factory {
        pub told: Arc<Mutex<Vec<bool>>>,
    }

    impl DecoderFactory for Factory {
        fn backend(&self) -> Backend {
            Backend::Nvdec
        }

        fn codecs(&self) -> Option<CodecSet> {
            Some(CodecSet::of(Codec::H264))
        }

        fn create(&self, config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
            self.told.lock().unwrap().push(config.card.is_some());
            // No texture: nothing opens the handle in this test.
            let textures = config.card.map(|_| {
                let file = File::open(std::env::current_exe().unwrap()).unwrap();
                CardTextures::new(vec![CardTexture::Nv12(file.into())])
            });
            Ok(Box::new(Decoder {
                inner: OpenH264DecoderFactory.create(config)?,
                textures,
            }))
        }
    }

    struct Decoder {
        inner: Box<dyn VideoDecoder>,
        textures: Option<CardTextures>,
    }

    impl VideoDecoder for Decoder {
        fn decode(&mut self, frame: &EncodedFrame) -> Result<Option<GpuFrame>, DecodeError> {
            let mut picture = self.inner.decode(frame)?;
            if let (Some(picture), Some(textures)) = (&mut picture, &self.textures) {
                let layout =
                    SurfaceLayout::uncropped(picture.width, picture.height, PixelFormat::Nv12);
                picture.surface =
                    Surface::Card(CardPicture::new(textures.clone(), 0, layout, Arc::new(())));
            }
            Ok(picture)
        }

        fn info(&self) -> DecoderInfo {
            DecoderInfo {
                backend: Backend::Nvdec,
                ..self.inner.info()
            }
        }
    }
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn textures_the_window_cannot_take_give_way_to_pictures_in_memory() {
    use parties_encdec::{Platform, Registry, backends::openh264::OpenH264EncoderFactory};

    let told = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut registry = Registry::new(Platform::Windows);
    registry
        .register_decoder(Box::new(left_on_the_card::Factory {
            told: Arc::clone(&told),
        }))
        .unwrap();
    registry
        .register_encoder(Box::new(OpenH264EncoderFactory))
        .unwrap();
    pictures_the_window_cannot_take(registry).await;
    assert_eq!(*told.lock().unwrap(), [true, false], "one decoder of each");
}

/// The same with the decoder of a Mac, which is not a stand-in: it runs
/// where the machine has one.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn buffers_the_window_cannot_take_give_way_to_pictures_in_memory() {
    use parties_encdec::backends::video_toolbox::{VideoToolboxDecoderFactory, hardware_decodes};
    use parties_encdec::{Platform, Registry, backends::openh264::OpenH264EncoderFactory};

    if !hardware_decodes(Codec::H264) {
        println!("this machine decodes nothing in hardware: not tested");
        return;
    }
    let mut registry = Registry::new(Platform::MacOs);
    registry
        .register_decoder(Box::new(VideoToolboxDecoderFactory))
        .unwrap();
    registry
        .register_encoder(Box::new(OpenH264EncoderFactory))
        .unwrap();
    pictures_the_window_cannot_take(registry).await;
}

/// Watches a stream with the decoder of `registry`, which leaves its
/// pictures on the card, in a window that takes none from there.
#[cfg(any(windows, target_os = "macos"))]
async fn pictures_the_window_cannot_take(registry: parties_encdec::Registry) {
    use parties_core::video::DrawingCard;
    use parties_ui::live::video::CardOpener;

    let registry = Arc::new(registry);
    let video = VideoHost::new(
        Codecs::new(Arc::clone(&registry), registry),
        CodecSet::of(Codec::H264),
        SmallPatterns,
    )
    .with_drawing_card(|| Some(DrawingCard::new((1, 0), true)));
    let tried = Arc::new(AtomicUsize::new(0));
    let opener = Arc::clone(&tried);
    let jonas = Live::with(Setup {
        identity: Some(232),
        name: "Jonas",
        video: Some(video),
        options: LiveOptions {
            card: CardOpener::new(move |_| {
                opener.fetch_add(1, Ordering::AcqRel);
                None
            }),
            ..LiveOptions::default()
        },
        ..Setup::default()
    })
    .await;
    let stage = Stage::with(230, client(231, "Mila").await, jonas).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = mila.state().me.user;
    share(mila, StreamSource::Screen).await;
    jonas
        .until("the stream of Mila", |state| {
            stream_of(state, mila_id, StreamSource::Screen).is_some()
        })
        .await;
    jonas.dispatch(Command::WatchStream(mila_id, StreamSource::Screen));
    // The window has no picture until it has one it draws.
    let watched = surface(&jonas.model, mila_id, StreamSource::Screen).await;
    assert_eq!((watched.image.width(), watched.image.height()), SCREEN);
    assert_moving(&numbers(&watched, 8).await, "the stream, from memory");
    assert_eq!(
        tried.load(Ordering::Acquire),
        1,
        "the textures are tried once"
    );
    let counted = jonas.core.picture_counters();
    assert!(counted.undrawable > 0 && counted.copied >= 8, "{counted:?}");
    assert_eq!(counted.on_card, 0);
    // It mended itself: nobody is told of it.
    assert_eq!(failures(&jonas.state()), Vec::<&str>::new());
    stage.stop().await;
}
