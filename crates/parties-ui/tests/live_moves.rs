//! A member taken to another voice room, behind the window: against the real
//! server, from the command to the lists of everybody and to what each of
//! them is told; and against a scripted one, what a full queue does.

#![cfg(feature = "live")]

mod live_support;

use live_support::video::{Stage, client, invite, join};
use live_support::{LOBBY, Live, ME, TestServer, channel, snapshot, soon};
use parties_perm::Permissions;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::{self, ChannelKind};
use parties_ui::Command;
use parties_ui::commands::AdminCommand;
use parties_ui::live::limits::{EFFECT_QUEUE_CAPACITY, MAX_EFFECTS_IN_FLIGHT};
use parties_ui::model::{PartySettingsPage, Prompt, RoomId, ShellState, ToastKind, UserId};

/// The member of the scripted party, and its other voice room.
const JONAS: UserId = UserId(8);
const OTHER: u64 = 52;

/// The room somebody is in, as the window lists it.
fn room_of(state: &ShellState, user: UserId) -> Option<RoomId> {
    let mut rooms = state.voice_rooms.iter();
    let room = rooms.find(|room| room.members.iter().any(|member| member.user == user));
    room.map(|room| room.id)
}

async fn new_room(owner: &Live, name: &str) -> RoomId {
    let named = |state: &ShellState| {
        let mut rooms = state.voice_rooms.iter();
        rooms.find(|room| room.name == name).map(|room| room.id)
    };
    owner.dispatch(Command::AskCreateChannel { voice: true });
    owner
        .until("the dialog", |state| {
            matches!(state.prompt, Some(Prompt::CreateChannel(_)))
        })
        .await;
    owner.model.prompt_name_signal().set(name.to_owned());
    owner.dispatch(Command::AcceptPrompt);
    let state = owner
        .until("the new room", |state| named(state).is_some())
        .await;
    named(&state).expect("it is listed")
}

async fn enters(live: &Live, room: RoomId) {
    live.dispatch(Command::JoinRoom(room));
    live.until("their room", |state| {
        state.me.room.as_ref().is_some_and(|own| own.id == room)
    })
    .await;
}

fn said(state: &ShellState, kind: &ToastKind, text: &str) -> bool {
    let mut toasts = state.toasts.iter();
    toasts.any(|toast| toast.kind == *kind && toast.text == text)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_is_moved_and_everybody_sees_and_hears_of_it() {
    let Stage {
        server,
        mila,
        jonas,
        room: first,
    } = Stage::start(211).await;
    let second = new_room(&mila, "Late night").await;
    let kai = client(214, "Kai").await;
    join(&kai, &invite(&mila).await).await;
    enters(&kai, first).await;
    let (mila_id, jonas_id) = (mila.state().me.user, jonas.state().me.user);
    jonas.dispatch(Command::ShowRoom);

    let state = mila
        .until("Jonas in the room", |state| {
            room_of(state, jonas_id) == Some(first)
        })
        .await;
    assert!(state.moves.movable(jonas_id).is_some());
    mila.dispatch(Command::Admin(AdminCommand::MoveMember {
        user: jonas_id,
        room: second,
    }));
    assert_eq!(
        room_of(&mila.state(), jonas_id),
        Some(first),
        "the row waits for the party"
    );
    for live in [&mila, &jonas, &kai] {
        live.until("Jonas in the other room", |state| {
            room_of(state, jonas_id) == Some(second)
        })
        .await;
    }
    // He is told, and quietly; whoever moved him is not.
    let state = jonas
        .until("the notice", |state| !state.toasts.is_empty())
        .await;
    let text = "You were moved to Late night.";
    assert!(said(&state, &ToastKind::Moved, text), "{:?}", state.toasts);
    assert_eq!(state.me.room.map(|room| room.id), Some(second));
    let state = mila
        .until("the end of the move", |state| {
            state.moves.under_way.is_empty()
        })
        .await;
    assert_eq!(state.toasts, []);

    // A member without the permission holds nobody but themself, and the
    // party refuses what is asked for all the same.
    let state = jonas.state();
    assert!(state.moves.movable(mila_id).is_none());
    jonas.dispatch(Command::Admin(AdminCommand::MoveMember {
        user: mila_id,
        room: second,
    }));
    let state = jonas
        .until("the refusal", |state| state.toasts.len() > 1)
        .await;
    let told = state.toasts.last().expect("a notice");
    assert_eq!(told.kind, ToastKind::Failed);
    assert!(told.text.starts_with("Could not move Mila. "), "{told:?}");
    assert_eq!(room_of(&mila.state(), mila_id), Some(first));

    for live in [mila, jonas, kai] {
        soon(live.core.stop()).await;
    }
    server.shutdown().await;
}

/// Jonas in the lobby of a party whose owner is the user, and another voice
/// room.
fn with_jonas_in_the_lobby() -> v2::Ready {
    let mut ready = snapshot("Night Shift");
    ready.owner_id = ME;
    ready.server_permissions = Permissions::ALL.bits();
    // Everybody may be in every room.
    ready.roles[0].permissions = parties_perm::ENTER_VOICE.bits();
    let other = channel(OTHER, ChannelKind::Voice, "Late night");
    ready.channels.push(other);
    let allowed = |channel_id| v2::ChannelPermissions {
        channel_id,
        permissions: Permissions::ALL.bits(),
    };
    ready.channel_permissions = [LOBBY, OTHER].map(allowed).to_vec();
    ready.voice_states.push(v2::VoiceState {
        session_id: 80,
        user_id: JONAS.0,
        channel_id: LOBBY,
        ..v2::VoiceState::default()
    });
    ready
}

/// The queue of what the window asks for is full: the party is not asked, no
/// answer will come, and the member can be moved again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_move_that_finds_no_place_in_the_queue_is_not_under_way() {
    let mut server = TestServer::start(1, with_jonas_in_the_lobby());
    let live = Live::start().await;
    live.join(&server).await;
    let mut peer = server.peer().await;
    let to_other = Command::Admin(AdminCommand::MoveMember {
        user: JONAS,
        room: RoomId(OTHER),
    });
    // With a place in the queue it is under way until the party answers.
    live.dispatch(to_other.clone());
    assert_eq!(live.state().moves.under_way.len(), 1);
    let (id, ()) = peer
        .expect(|body| matches!(body, Body::MoveMember(_)).then_some(()))
        .await;
    let refused = v2::Status {
        code: v2::StatusCode::FailedPrecondition as i32,
        ..v2::Status::default()
    };
    peer.status(id, refused).await;
    live.until("the refusal", |state| state.moves.under_way.is_empty())
        .await;

    // Lists the server does not send: each keeps its place.
    let told = live.state().toasts.len();
    for _ in 0..=(EFFECT_QUEUE_CAPACITY + MAX_EFFECTS_IN_FLIGHT) / 2 {
        for page in [PartySettingsPage::Bans, PartySettingsPage::JoinCodes] {
            live.dispatch(Command::ShowPartySettings(page));
        }
    }
    assert!(live.state().toasts.len() > told, "the queue is full");
    live.dispatch(to_other);
    let state = live.state();
    assert_eq!(state.moves.under_way, []);
    assert!(state.moves.movable(JONAS).is_some(), "he can be held again");
}
