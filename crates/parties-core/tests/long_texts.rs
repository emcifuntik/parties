//! A server that sends names, topics and descriptions of any length: the
//! client holds as much of them as the protocol allows, wherever they came
//! in (`docs/architecture/04-connection-security.md` section 7).

mod support;

use parties_proto::bulk;
use parties_proto::limits::{
    MAX_DESCRIPTION_CHARS, MAX_DISPLAY_NAME_CHARS, MAX_NAME_CHARS, MAX_TOPIC_CHARS,
};
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::response::Payload;
use parties_proto::v2::{self, event};
use support::{Client, GENERAL, TestServer, snapshot, wait_for};

/// Ten thousand characters of more than one byte.
fn long(first: char) -> String {
    format!("{first}{}", "\u{e9}".repeat(9999))
}

/// As much of [`long`] as a text of at most `chars` characters keeps.
fn kept(first: char, chars: usize) -> String {
    long(first).chars().take(chars).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_server_says_is_held_to_the_length_it_may_have() {
    let mut ready = snapshot("Night Shift");
    let settings = ready.settings.as_mut().expect("the settings");
    settings.name = long('s');
    settings.description = long('d');
    for channel in &mut ready.channels {
        channel.name = long('c');
        channel.topic = long('t');
    }
    for member in &mut ready.members {
        member.display_name = long('m');
        member.nickname = long('n');
    }
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    server.script(|script| script.ready = ready);
    let client = Client::new(9);
    let session = client.join(&server).await;
    let mut peer = server.peer().await;
    let mut reader = client.reader(session);

    let state = reader.snapshot();
    assert_eq!(state.server_name(), kept('s', MAX_NAME_CHARS));
    let description = &state.settings.description;
    assert_eq!(*description, kept('d', MAX_DESCRIPTION_CHARS));
    let general = state.channels.get(GENERAL).expect("the channel");
    assert_eq!(general.name, kept('c', MAX_NAME_CHARS));
    assert_eq!(general.topic, kept('t', MAX_TOPIC_CHARS));
    let member = state.member(8).expect("the member");
    assert_eq!(member.display_name, kept('m', MAX_DISPLAY_NAME_CHARS));
    assert_eq!(member.nickname, kept('n', MAX_DISPLAY_NAME_CHARS));

    let renamed = v2::Channel {
        name: long('r'),
        ..v2::Channel::clone(general)
    };
    peer.event(event::Body::ChannelUpdated(v2::ChannelUpdated {
        channels: vec![renamed.clone()],
    }))
    .await;
    wait_for(&mut reader, |state| {
        let channel = state.channels.get(GENERAL).expect("the channel");
        channel.name == kept('r', MAX_NAME_CHARS)
    })
    .await;

    let role = v2::CreateRole::default();
    let (answer, ()) = tokio::join!(client.engine.request(session, role), async {
        let (id, _) = peer
            .expect(|body| match body {
                Body::CreateRole(role) => Some(role),
                _ => None,
            })
            .await;
        let role = v2::Role {
            id: 900,
            name: long('g'),
            ..v2::Role::default()
        };
        let result = v2::RoleResult { role: Some(role) };
        peer.ok(id, Some(Payload::CreateRole(result))).await;
    });
    let role = answer.expect("the role");
    assert_eq!(role.name, kept('g', MAX_NAME_CHARS));

    let (answer, ()) = tokio::join!(
        client.engine.fetch(session, v2::ListMembers::default()),
        async {
            let mut stream = peer.bulk().await;
            let page = v2::MemberPage {
                members: vec![support::member(12, &long('p'))],
                ..v2::MemberPage::default()
            };
            let id = stream.request.request_id;
            let frames = bulk::split(id, Payload::ListMembers(page)).expect("splits");
            stream.send(&frames).await;
            stream.finish();
        }
    );
    let page = answer.expect("a page");
    let name = &page.members[0].display_name;
    assert_eq!(*name, kept('p', MAX_DISPLAY_NAME_CHARS));
}
