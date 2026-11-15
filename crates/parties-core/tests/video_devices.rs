//! Video on the real things: the screen, the cameras and the GPU of this
//! machine, through the system's video host.
//!
//! **Every test here is ignored, and none was ever run.** They capture the
//! screen or open a camera, make a Direct3D device and use the hardware
//! codecs, on a machine somebody is using. Run them on a machine of your
//! own:
//!
//! ```text
//! cargo test -p parties-core --test video_devices -- --ignored --test-threads 1
//! ```

#![cfg(windows)]

mod support;

use core::time::Duration;
use std::sync::Arc;

use parties_core::video::{Codec, Scale};
use parties_core::{
    Connect, ServerRef, SessionId, ShareKind, SharePhase, ShareSettings, ShareSource, VideoHost,
};
use parties_proto::v2::{self, ChannelKind};
use support::real::RealServer;
use support::{Client, soon, wait_for};

async fn connect(client: &Client, reference: ServerRef) -> SessionId {
    match soon(client.engine.connect(reference))
        .await
        .expect("the server admits the session")
    {
        Connect::Connected(session) => session,
        Connect::TrustNeeded(_) => panic!("a link vouches for the key"),
    }
}

/// A sharer and a watcher on the system's video host, both in one voice
/// room of a real server.
async fn room() -> (RealServer, Client, SessionId, Client, SessionId) {
    let server = RealServer::start(216);
    let link = ServerRef::link(&server.link(None)).expect("a link");
    let mila = Client::with_video(45, VideoHost::system());
    let owner = connect(
        &mila,
        link.clone()
            .with_display_name("Mila")
            .with_owner_claim(server.claim_token()),
    )
    .await;
    let handle = mila.engine.session(owner).expect("the session");
    let room = soon(handle.request(v2::CreateChannel {
        kind: ChannelKind::Voice as i32,
        name: "stage".to_owned(),
        ..v2::CreateChannel::default()
    }))
    .await
    .expect("a voice room")
    .id;
    let code = soon(handle.request(v2::CreateJoinCode::default()))
        .await
        .expect("a join code")
        .code;
    let jonas = Client::with_video(46, VideoHost::system());
    let member = connect(
        &jonas,
        link.with_display_name("Jonas")
            .with_join_code(code.parse().expect("a join code")),
    )
    .await;
    let viewer = jonas.engine.session(member).expect("the session");
    let mut reader = jonas.reader(member);
    wait_for(&mut reader, |state| state.channels.contains(room)).await;
    let codecs = mila.engine.video().decode_codecs();
    soon(handle.join_voice(room, &codecs))
        .await
        .expect("joined");
    soon(viewer.join_voice(room, &codecs))
        .await
        .expect("joined");
    let mut own = mila.reader(owner);
    wait_for(&mut own, |state| state.own_voice_state().is_some()).await;
    wait_for(&mut reader, |state| state.own_voice_state().is_some()).await;
    (server, mila, owner, jonas, member)
}

/// Shares `source` from the first client and waits for pictures at the
/// second.
async fn share_and_watch(kind: ShareKind, source: ShareSource) {
    let (server, mila, owner, jonas, member) = room().await;
    let settings = ShareSettings {
        scale: Scale::Full,
        codec: Codec::Av1,
        ..ShareSettings::of(kind)
    };
    soon(mila.engine.video().share(owner, source, settings))
        .await
        .expect("the share goes live");
    let state = mila.state(owner);
    let share = Arc::clone(state.shares.get(kind).expect("the share"));
    assert_eq!(share.phase, SharePhase::Live);
    let track = share.track_id.expect("its track");

    let mut reader = jonas.reader(member);
    wait_for(&mut reader, |state| {
        state.streams.get(track).is_some_and(|stream| stream.live)
    })
    .await;
    soon(jonas.engine.video().watch(member, track))
        .await
        .expect("watched");
    let frames = jonas
        .engine
        .video()
        .frames(member, track)
        .expect("the slot of the stream");
    soon(async {
        while frames.generation() < 30 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    let sample = soon(reader.video_diagnostics_changed())
        .await
        .expect("the session is alive");
    println!("watched: {:?}", sample.watched(track));
    println!(
        "sent: {:?}",
        mila.engine
            .session(owner)
            .map(|handle| handle.video_diagnostics())
    );
    drop((mila, jonas));
    server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "captures the screen or a camera and uses the GPU"]
async fn the_system_host_lists_screens_windows_and_cameras() {
    let client = Client::with_video(47, VideoHost::system());
    let targets = soon(client.engine.video().targets()).await;
    println!("{targets:#?}");
    assert!(!targets.screens.is_empty(), "a machine has a display");
    assert!(targets.synthetic.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "captures the screen or a camera and uses the GPU"]
async fn the_primary_screen_reaches_a_viewer() {
    let client = Client::with_video(48, VideoHost::system());
    let targets = soon(client.engine.video().targets()).await;
    let screen = targets
        .screens
        .iter()
        .find(|screen| screen.primary)
        .or(targets.screens.first())
        .expect("a display");
    share_and_watch(ShareKind::Screen, ShareSource::Screen { id: screen.id }).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "captures the screen or a camera and uses the GPU"]
async fn a_window_reaches_a_viewer() {
    let client = Client::with_video(49, VideoHost::system());
    let targets = soon(client.engine.video().targets()).await;
    let window = targets.windows.first().expect("a window to share");
    share_and_watch(
        ShareKind::Screen,
        ShareSource::Window {
            id: window.id,
            process_id: window.process_id,
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "captures the screen or a camera and uses the GPU"]
async fn a_camera_reaches_a_viewer() {
    let client = Client::with_video(50, VideoHost::system());
    let targets = soon(client.engine.video().targets()).await;
    let camera = targets.cameras.first().expect("a camera");
    share_and_watch(
        ShareKind::Camera,
        ShareSource::Camera {
            id: camera.id.clone(),
        },
    )
    .await;
}
