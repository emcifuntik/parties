//! The restart into an update, behind the window: when it asks first, and
//! what the shell is told about a call.

#![cfg(feature = "live")]

mod live_support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use live_support::{LOBBY, Live, ME, POLL, Setup, TestServer, snapshot, soon};
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::{self, event};
use parties_ui::Command;
use parties_ui::live::LiveOptions;
use parties_ui::model::{Prompt, RoomId, UpdateState};

/// The server has let the user into the room and has not yet told anybody
/// that they are in it: so it is for a moment with every join, and for longer
/// after a lost connection. The window asks before it ends that call, and the
/// shell has to know of the same call, or it takes a user who said yes for
/// one who joined later.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_is_asked_about_a_call_is_in_one_for_the_shell_too() {
    let restarts = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&restarts);
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let live = Live::with(Setup {
        options: LiveOptions {
            restart_to_update: Some(Arc::new(move || {
                counted.fetch_add(1, Ordering::AcqRel);
            })),
            ..LiveOptions::default()
        },
        ..Setup::default()
    })
    .await;
    live.join(&server).await;
    let mut peer = server.peer().await;
    live.core
        .set_updates(UpdateState::Ready("2.0.1".to_owned()));
    assert!(!live.core.is_in_call());

    live.dispatch(Command::JoinRoom(RoomId(LOBBY)));
    let (id, _) = peer
        .expect(|body| match body {
            Body::JoinVoice(join) => Some(join),
            _ => None,
        })
        .await;
    assert!(!live.core.is_in_call(), "the server may still say no");
    peer.ok(id, None).await;
    soon(async {
        while !live.core.is_in_call() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    assert!(live.state().me.room.is_none(), "nobody has said so yet");

    live.dispatch(Command::RestartToUpdate);
    live.until("the question", |state| {
        matches!(state.prompt, Some(Prompt::Confirm(_)))
    })
    .await;
    assert_eq!(restarts.load(Ordering::Acquire), 0);
    live.dispatch(Command::AcceptPrompt);
    live.settled().await;
    assert_eq!(restarts.load(Ordering::Acquire), 1);
    assert!(live.core.is_in_call(), "the user agreed to the end of this");

    peer.event(event::Body::VoiceStateUpdated(v2::VoiceStateUpdated {
        state: Some(v2::VoiceState {
            session_id: peer.session_id,
            user_id: ME,
            channel_id: LOBBY,
            ..v2::VoiceState::default()
        }),
    }))
    .await;
    live.until("the room", |state| state.me.room.is_some())
        .await;
    assert!(live.core.is_in_call());

    soon(live.core.stop()).await;
    drop(peer);
    server.shutdown().await;
}
