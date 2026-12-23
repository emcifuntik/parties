//! The updater of the shell and the window: when the restart into an update
//! asks first, what the shell is told about a call, and how a feature that
//! the user chose, or that was removed, gets to the updater and the store.

#![cfg(feature = "live")]

mod live_support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use live_support::{LOBBY, Live, ME, POLL, Setup, TestServer, snapshot, soon};
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::{self, event};
use parties_ui::Command;
use parties_ui::live::LiveOptions;
use parties_ui::live::updates::Updater;
use parties_ui::model::{FeatureList, Prompt, RoomId, UpdateChannel, UpdateState};
use parties_update::{Channel, FeatureName, Follows};

/// An updater that writes down what it is asked.
#[derive(Default)]
struct Asked {
    restarts: AtomicUsize,
    lists: AtomicUsize,
    follows: Mutex<Vec<Follows>>,
}

impl Updater for Asked {
    fn restart(&self) {
        self.restarts.fetch_add(1, Ordering::AcqRel);
    }

    fn follow(&self, follows: Follows) {
        self.follows.lock().expect("the list").push(follows);
    }

    fn list_features(&self) {
        self.lists.fetch_add(1, Ordering::AcqRel);
    }
}

/// A client with this updater, built for `stable`.
async fn client(asked: &Arc<Asked>) -> Live {
    let live = Live::with(Setup {
        options: LiveOptions {
            updater: Some(Arc::clone(asked) as Arc<dyn Updater>),
            ..LiveOptions::default()
        },
        ..Setup::default()
    })
    .await;
    live.core.set_updater(Channel::Stable);
    live
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_feature_is_stored_and_told_to_the_updater_until_it_is_removed() {
    let asked = Arc::new(Asked::default());
    let live = client(&asked).await;
    let video = FeatureName::parse("video").expect("a name");
    live.dispatch(Command::SetUpdateChannel(UpdateChannel::Beta));
    live.dispatch(Command::OpenFeatures);
    live.until("the dialog", |state| {
        let updates = state.app.updates.as_ref();
        updates.is_some_and(|it| it.features == Some(FeatureList::Looking))
    })
    .await;
    live.settled().await;
    assert_eq!(asked.lists.load(Ordering::Acquire), 1);
    live.core.set_features(None);
    live.until("the failure", |state| {
        let updates = state.app.updates.as_ref();
        updates.is_some_and(|it| it.features == Some(FeatureList::Failed))
    })
    .await;

    live.dispatch(Command::FollowFeature(video.clone()));
    live.settled().await;
    let stored = live.store(|store| store.update_settings()).await;
    let stored = stored.expect("the settings");
    assert_eq!(stored.feature.as_deref(), Some("video"));
    // The feed does not have it any more, by the word of the updater.
    live.core.feature_removed(video.clone());
    live.settled().await;
    let stored = live.store(|store| store.update_settings()).await;
    let stored = stored.expect("the settings");
    assert_eq!(stored.feature, None);
    assert_eq!(stored.removed_feature.as_deref(), Some("video"));

    let beta = |feature| Follows::new(Some(Channel::Beta), feature, &Channel::Stable);
    let follows = asked.follows.lock().expect("the list").clone();
    assert_eq!(follows, [beta(None), beta(Some(video)), beta(None)]);
    soon(live.core.stop()).await;
}

/// The server has let the user into the room and has not yet told anybody
/// that they are in it: so it is for a moment with every join, and for longer
/// after a lost connection. The window asks before it ends that call, and the
/// shell has to know of the same call, or it takes a user who said yes for
/// one who joined later.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_is_asked_about_a_call_is_in_one_for_the_shell_too() {
    let asked = Arc::new(Asked::default());
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let live = client(&asked).await;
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
    assert_eq!(asked.restarts.load(Ordering::Acquire), 0);
    live.dispatch(Command::AcceptPrompt);
    live.settled().await;
    assert_eq!(asked.restarts.load(Ordering::Acquire), 1);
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
