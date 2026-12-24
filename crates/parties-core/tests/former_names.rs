//! The names of former members in the mirror: what a session is told, what
//! it saw itself, and what it does not take
//! (`docs/architecture/03-protocol-v2.md` section 5.6, "Former members").

mod support;

use parties_core::Change;
use parties_proto::bulk;
use parties_proto::codes::CloseCode;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::response::Payload;
use parties_proto::v2::{self, FormerMember, Message, event};
use support::{Client, GENERAL, TestServer, member, next_changes, snapshot, wait_for};

fn former(user_id: u64, name: &str) -> FormerMember {
    FormerMember {
        user_id,
        name: name.to_owned(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_who_leaves_keeps_their_name() {
    let mut ready = snapshot("Night Shift");
    for present in &mut ready.members {
        if present.user_id == 8 {
            present.nickname = "Countess".to_owned();
        }
    }
    ready.members.push(member(9, "Ada"));
    let mut server = TestServer::start(1, ready);
    let client = Client::new(9);
    let session = client.join(&server).await;
    let mut peer = server.peer().await;
    let mut reader = client.reader(session);
    assert_eq!(reader.snapshot().former.get(8), None, "still a member");

    peer.event(event::Body::MemberLeft(v2::MemberLeft { user_id: 8 }))
        .await;
    let state = wait_for(&mut reader, |state| state.member(8).is_none()).await;
    assert_eq!(state.former.get(8), Some("Countess"));

    // Ada goes while the connection is lost: nothing tells it but the new
    // snapshot.
    server.script(|script| script.ready = snapshot("Day Shift"));
    peer.close(CloseCode::ServerShutdown);
    let again = server.peer().await;
    let state = wait_for(&mut reader, |state| {
        state.connection.is_connected() && state.server_session_id == again.session_id
    })
    .await;
    assert!(state.member(9).is_none());
    assert_eq!(state.former.get(9), Some("Ada"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_names_beside_events_and_results_are_kept() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);
    let session = client.join(&server).await;
    let mut peer = server.peer().await;
    let mut changes = client.reader(session).changes();

    let created = v2::MessageCreated {
        message: Some(Message {
            id: 900,
            channel_id: GENERAL,
            author_id: 8,
            ..Message::default()
        }),
        former_members: vec![former(20, "Ada"), former(21, " not a name ")],
    };
    peer.event(event::Body::MessageCreated(created)).await;
    let seen = next_changes(&mut changes).await;
    assert!(seen.contains(&Change::FormerMembers), "{seen:?}");
    let state = client.state(session);
    assert_eq!(state.former.get(20), Some("Ada"));
    assert_eq!(state.former.get(21), None);

    let edited = v2::MessageUpdated {
        channel_id: GENERAL,
        message_id: 900,
        edit: Some(v2::MessageEdit {
            former_members: vec![former(22, "Bob")],
            ..v2::MessageEdit::default()
        }),
        pinned: None,
    };
    peer.event(event::Body::MessageUpdated(edited)).await;
    next_changes(&mut changes).await;
    let changed = v2::JoinCodeChanged {
        join_code: None,
        former_members: vec![former(23, "Cleo")],
    };
    peer.event(event::Body::JoinCodeChanged(changed)).await;
    next_changes(&mut changes).await;
    let state = client.state(session);
    assert_eq!(state.former.get(22), Some("Bob"));
    assert_eq!(state.former.get(23), Some("Cleo"));

    // The caller of a request finds the names in the state the moment it
    // has the answer.
    let (answer, ()) = tokio::join!(
        client.engine.fetch(session, v2::FetchAuditLog::default()),
        async {
            let mut stream = peer.bulk().await;
            let page = v2::AuditPage {
                former_members: vec![former(24, "Dan")],
                ..v2::AuditPage::default()
            };
            let id = stream.request.request_id;
            let frames = bulk::split(id, Payload::FetchAuditLog(page)).expect("splits");
            stream.send(&frames).await;
            stream.finish();
        }
    );
    answer.expect("a page");
    assert_eq!(client.state(session).former.get(24), Some("Dan"));

    let edit = v2::EditMessage {
        message_id: 900,
        text: "again".to_owned(),
        mentions: None,
    };
    let (answer, ()) = tokio::join!(client.engine.request(session, edit), async {
        let (id, _) = peer
            .expect(|body| match body {
                Body::EditMessage(edit) => Some(edit),
                _ => None,
            })
            .await;
        let result = v2::MessageResult {
            message: Some(Message {
                id: 900,
                channel_id: GENERAL,
                author_id: 8,
                ..Message::default()
            }),
            former_members: vec![former(25, "Eve")],
        };
        peer.ok(id, Some(Payload::EditMessage(result))).await;
    });
    answer.expect("the message");
    assert_eq!(client.state(session).former.get(25), Some("Eve"));
}
