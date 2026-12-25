//! What the user presses about their own voice, through the live core, while
//! the server puts off everything else or has not answered the press before
//! (`docs/architecture/08-client-design.md` section 2).

#![cfg(feature = "live")]

mod live_support;

use core::time::Duration;

use live_support::{GENERAL, LOBBY, Live, ME, Peer, TestServer, channel, snapshot, soon};
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::{self, ChannelKind, Status, StatusCode, event};
use parties_ui::Command;
use parties_ui::live::limits::MAX_EFFECTS_IN_FLIGHT;
use parties_ui::model::{MessageId, RoomId};

/// The second voice room.
const STAGE: u64 = 60;

/// The message the reactions are for.
const MESSAGE: u64 = 900;

/// How long the server puts a request off: longer than a test takes.
const PUT_OFF: Duration = Duration::from_secs(20);

/// A client in a party with two voice rooms, and in none of them.
async fn in_the_party() -> (TestServer, Live, Peer) {
    let mut ready = snapshot("Night Shift");
    ready
        .channels
        .push(channel(STAGE, ChannelKind::Voice, "stage"));
    let mut server = TestServer::start(1, ready);
    let live = Live::start().await;
    live.join(&server).await;
    let peer = server.peer().await;
    (server, live, peer)
}

/// The same in the lobby, with a message on show.
async fn in_the_lobby() -> (TestServer, Live, Peer) {
    let (server, live, mut peer) = in_the_party().await;
    let message = v2::Message {
        id: MESSAGE,
        channel_id: GENERAL,
        author_id: 8,
        text: "hello".to_owned(),
        ..v2::Message::default()
    };
    peer.any_bulk().await.history(vec![message], true).await;
    live.until("the message", |state| !state.chat.items.is_empty())
        .await;
    live.dispatch(Command::JoinRoom(RoomId(LOBBY)));
    let (id, room) = join(&mut peer).await;
    assert_eq!(room, LOBBY);
    moved_to(&mut peer, LOBBY).await;
    peer.ok(id, None).await;
    live.until("the user in the lobby", |state| state.me.room.is_some())
        .await;
    (server, live, peer)
}

/// The next request, which joins a room.
async fn join(peer: &mut Peer) -> (u32, u64) {
    peer.expect(|body| match body {
        Body::JoinVoice(join) => Some(join.channel_id),
        _ => None,
    })
    .await
}

async fn moved_to(peer: &mut Peer, channel_id: u64) {
    let state = v2::VoiceState {
        session_id: peer.session_id,
        user_id: ME,
        channel_id,
        ..v2::VoiceState::default()
    };
    peer.event(event::Body::VoiceStateUpdated(v2::VoiceStateUpdated {
        state: Some(state),
    }))
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mute_does_not_wait_for_the_reactions_that_do() {
    let (_server, live, mut peer) = in_the_lobby().await;
    // As many as the window has under way at once, and all of them are put
    // off.
    let faces = (0x1F600..).filter_map(char::from_u32);
    for face in faces.take(MAX_EFFECTS_IN_FLIGHT) {
        live.dispatch(Command::React {
            message: MessageId(MESSAGE),
            emoji: face.to_string(),
        });
    }
    live.dispatch(Command::ToggleMute);
    let mut reactions = 0;
    let muted = async {
        loop {
            let frame = peer.request().await;
            match frame.body {
                Some(Body::AddReaction(_)) => {
                    reactions += 1;
                    let put_off = Status {
                        code: StatusCode::RateLimited as i32,
                        retry_after_ms: u32::try_from(PUT_OFF.as_millis()).expect("short"),
                        ..Status::default()
                    };
                    peer.status(frame.request_id, put_off).await;
                }
                Some(Body::SetVoiceState(flags)) => break flags.self_muted,
                other => panic!("the client sent another request: {other:?}"),
            }
        }
    };
    let muted = tokio::time::timeout(PUT_OFF / 4, muted)
        .await
        .expect("the mute does not wait for the reactions");
    assert_eq!(muted, Some(true));
    // None was needed to be answered, but the first at least was asked for.
    assert!(reactions <= MAX_EFFECTS_IN_FLIGHT, "{reactions}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn back_to_the_room_one_is_in_before_the_other_let_one_in() {
    let (_server, live, mut peer) = in_the_lobby().await;
    live.dispatch(Command::JoinRoom(RoomId(STAGE)));
    let (id, room) = join(&mut peer).await;
    assert_eq!(room, STAGE);
    // The window still shows the user in the lobby.
    live.dispatch(Command::JoinRoom(RoomId(LOBBY)));
    // The press reaches the session before the server answers the other.
    tokio::time::sleep(Duration::from_millis(50)).await;
    moved_to(&mut peer, STAGE).await;
    peer.ok(id, None).await;
    let (id, room) = soon(join(&mut peer)).await;
    assert_eq!(room, LOBBY, "the last press counts");
    moved_to(&mut peer, LOBBY).await;
    peer.ok(id, None).await;
    let state = live
        .until("the user back in the lobby", |state| {
            let room = state.me.room.as_ref();
            room.is_some_and(|room| room.name == "Lobby")
        })
        .await;
    assert!(state.toasts.is_empty());
}

/// The room the window says the user is on the way into.
fn ahead(live: &Live) -> Option<RoomId> {
    live.state().me.room_ahead().map(|room| room.id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_way_into_a_room_lasts_from_the_press_to_its_answer() {
    let (_server, live, mut peer) = in_the_party().await;
    live.dispatch(Command::JoinRoom(RoomId(LOBBY)));
    assert_eq!(ahead(&live), Some(RoomId(LOBBY)), "in the same call");
    let (id, _) = join(&mut peer).await;
    assert_eq!(ahead(&live), Some(RoomId(LOBBY)));
    peer.refuse(id, StatusCode::PermissionDenied).await;
    let refused = live
        .until("a refused way to end", |state| !state.me.can_leave())
        .await;
    assert_eq!(refused.toasts.len(), 1, "and it is said why");

    live.dispatch(Command::JoinRoom(RoomId(LOBBY)));
    let (id, _) = join(&mut peer).await;
    moved_to(&mut peer, LOBBY).await;
    peer.ok(id, None).await;
    live.until("the user in the lobby", |state| state.me.room.is_some())
        .await;
    assert_eq!(ahead(&live), None);
    // Nothing of the way is left for when a moderator puts them out.
    moved_to(&mut peer, 0).await;
    live.until("the user in no room, and on the way into none", |state| {
        !state.me.can_leave()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_press_that_found_no_room_in_the_queue_leads_nowhere() {
    let (_server, live, _peer) = in_the_party().await;
    // The server answers none of them. The press that is turned away says so.
    let is_turned_away = (0..20_000).any(|press| {
        let room = if press % 2 == 0 { LOBBY } else { STAGE };
        live.dispatch(Command::JoinRoom(RoomId(room)));
        !live.state().toasts.is_empty()
    });
    assert!(is_turned_away, "the queue never was full");
    assert_eq!(live.state().me.going_into, None);
}
