//! Dropping an engine stops its video: every thread of every pipeline
//! ends.
//!
//! `parties_video::live_threads` counts the pipeline threads of the whole
//! process, so this test has a binary of its own.

mod support;

use core::time::Duration;

use parties_core::video::{Codec, Scale};
use parties_core::{
    Connect, ServerRef, SessionId, ShareKind, ShareSettings, ShareSource, SyntheticPattern,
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

async fn settled(threads: usize) {
    soon(async {
        while parties_video::live_threads() != threads {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dropping_the_engines_ends_every_pipeline_thread() {
    assert_eq!(parties_video::live_threads(), 0);
    let server = RealServer::start(215);
    let link = ServerRef::link(&server.link(None)).expect("a link");
    let mila = Client::new(43);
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
    let jonas = Client::new(44);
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

    // A share with its two threads, and a watcher with its two.
    let share = ShareSource::Synthetic(SyntheticPattern {
        kind: ShareKind::Screen,
        width: 320,
        height: 180,
        fps: 30,
        detail: 0,
    });
    let settings = ShareSettings {
        scale: Scale::Full,
        max_height: None,
        fps: 30,
        bitrate_bps: 1_000_000,
        codec: Codec::H264,
        audio: false,
    };
    soon(mila.engine.video().share(owner, share, settings))
        .await
        .expect("the share goes live");
    let state = wait_for(&mut reader, |state| !state.streams.is_empty()).await;
    let track = state.streams.ids().next().expect("the stream");
    soon(jonas.engine.video().watch(member, track))
        .await
        .expect("watched");
    settled(4).await;
    let frames = jonas
        .engine
        .video()
        .frames(member, track)
        .expect("the slot of the stream");
    soon(async {
        while frames.generation() < 5 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;

    // The watcher's engine goes: its pipeline goes with it, and a slot a
    // renderer still holds stays readable and empty.
    drop(viewer);
    drop(jonas);
    settled(2).await;
    let _ = frames.latest();

    // The sharer's engine goes in the middle of its share.
    drop(handle);
    drop(mila);
    settled(0).await;
    server.shutdown().await;
}
