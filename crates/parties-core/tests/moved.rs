//! A member taken to another voice room by somebody else, against the real
//! server: their voice goes with them, everybody's list says where they are,
//! and what the server refuses is told to who asked
//! (`docs/architecture/05-permissions-and-roles.md` section 7.2).

mod support;

use parties_core::{RequestError, ServerRef, SessionHandle};
use parties_proto::v2::{self, ChannelKind};
use parties_server::net::limits::NetLimits;
use support::real::RealServer;
use support::voice::Voice;
use support::{soon, wait_for};

const TONE_HZ: f64 = 440.0;

/// The owner and Jonas in one voice room, Kai in the other.
struct Party {
    server: RealServer,
    owner: Voice,
    jonas: Voice,
    kai: Voice,
    here: u64,
    there: u64,
}

fn handle(voice: &Voice) -> SessionHandle {
    let engine = &voice.client.engine;
    engine.session(voice.session).expect("the session")
}

impl Party {
    async fn start(seed: u8) -> Self {
        let server = RealServer::start_with_limits(seed, NetLimits::default());
        let link = || ServerRef::link(&server.link(None)).expect("a link");
        let owner = link()
            .with_display_name("Mila")
            .with_join_code(server.owner_code());
        let owner = Voice::signed_in(seed + 1, owner).await;
        let hers = handle(&owner);
        let mut rooms = Vec::new();
        for name in ["here", "there"] {
            let made = soon(hers.request(v2::CreateChannel {
                kind: ChannelKind::Voice as i32,
                name: name.to_owned(),
                ..v2::CreateChannel::default()
            }))
            .await
            .expect("a voice room");
            rooms.push(made.id);
        }
        let code = soon(hers.request(v2::CreateJoinCode {
            max_uses: 2,
            ..v2::CreateJoinCode::default()
        }))
        .await
        .expect("a join code")
        .code;
        let guest = |name: &str| {
            link()
                .with_display_name(name)
                .with_join_code(support::real::secret(&code))
        };
        let jonas = Voice::signed_in(seed + 2, guest("Jonas")).await;
        let kai = Voice::signed_in(seed + 3, guest("Kai")).await;
        let (here, there) = (rooms[0], rooms[1]);
        owner.join(here).await;
        jonas.join(here).await;
        kai.join(there).await;
        Self {
            server,
            owner,
            jonas,
            kai,
            here,
            there,
        }
    }

    async fn moves(&self, by: &Voice, user_id: u64, to: u64) -> Result<(), RequestError> {
        let session = handle(by);
        let asked = session.request(v2::MoveMember {
            user_id,
            channel_id: to,
            session_id: 0,
        });
        soon(asked).await.map(|_| ())
    }
}

/// Waits until `voice` lists `user` in `room` and nowhere else.
async fn lists(voice: &Voice, user: u64, room: u64) {
    let mut reader = voice.client.reader(voice.session);
    wait_for(&mut reader, |state| {
        let mut rooms = state
            .voice_states
            .values()
            .filter(|state| state.user_id == user)
            .map(|state| state.channel_id);
        rooms.next() == Some(room) && rooms.next().is_none()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_moved_member_is_heard_in_the_new_room_and_no_longer_in_the_old_one() {
    let party = Party::start(130).await;
    let jonas = party.jonas.user_id;
    party.jonas.talk(TONE_HZ);
    party.owner.hears(TONE_HZ).await;
    party.kai.hears_no(TONE_HZ).await;

    party
        .moves(&party.owner, jonas, party.there)
        .await
        .expect("the owner may move everybody");
    for voice in [&party.owner, &party.jonas, &party.kai] {
        lists(voice, jonas, party.there).await;
    }
    party.jonas.talk(TONE_HZ);
    party.kai.hears(TONE_HZ).await;
    party.owner.hears_no(TONE_HZ).await;

    // And he hears the room he is in now.
    party.kai.talk(TONE_HZ);
    party.jonas.hears(TONE_HZ).await;
    party.server.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_move_is_told_and_leaves_everybody_where_they_are() {
    let party = Party::start(140).await;
    let (jonas, kai) = (party.jonas.user_id, party.kai.user_id);

    let refused = party.moves(&party.jonas, kai, party.here).await;
    assert!(
        matches!(refused, Err(RequestError::PermissionDenied { .. })),
        "{refused:?}"
    );
    soon(handle(&party.jonas).leave_voice())
        .await
        .expect("left");
    let mut owner = party.owner.client.reader(party.owner.session);
    wait_for(&mut owner, |state| {
        !state
            .voice_states
            .values()
            .any(|state| state.user_id == jonas)
    })
    .await;
    let nowhere = party.moves(&party.owner, jonas, party.there).await;
    assert!(
        matches!(nowhere, Err(RequestError::FailedPrecondition { .. })),
        "{nowhere:?}"
    );
    lists(&party.owner, kai, party.there).await;
    party.server.shutdown().await;
}
