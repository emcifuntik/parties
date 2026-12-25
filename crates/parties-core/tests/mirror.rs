//! The mirror of a server's state: the snapshot, and what every kind of
//! event changes and announces
//! (`docs/architecture/03-protocol-v2.md` sections 5.3 and 5.5).

mod support;

use std::sync::Arc;

use parties_core::limits::CHANGE_STREAM_CAPACITY;
use parties_core::{Change, ConnectionState, DisconnectReason, Row, Update};
use parties_perm::Permissions;
use parties_proto::bytes::Bytes;
use parties_proto::codes::CloseCode;
use parties_proto::v2::event::Body;
use parties_proto::v2::{
    self, ChannelKind, ChannelPermissions, Mentions, Message, MessageCreated, Presence, ReadState,
    Role, Track, TrackKind, VoiceState,
};
use parties_transport::{ConnectionLost, ReadyFrames};
use support::{
    Client, EVERYONE, GENERAL, LOBBY, ME, TestServer, channel, member, next_changes, snapshot,
    soon, wait_for,
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_snapshot_is_the_state() {
    let mut ready = snapshot("Night Shift");
    ready.voice_states = vec![VoiceState {
        session_id: 80,
        user_id: 8,
        channel_id: LOBBY,
        self_muted: true,
        ..VoiceState::default()
    }];
    ready.tracks = vec![Track {
        id: 5,
        kind: TrackKind::Voice as i32,
        session_id: 80,
        user_id: 8,
        channel_id: LOBBY,
        ..Track::default()
    }];
    ready.read_states = vec![ReadState {
        channel_id: GENERAL,
        last_read_id: 10,
        last_message_id: 12,
        mention_count: 1,
    }];
    ready.server_permissions = Permissions::KICK_MEMBERS.bits();
    ready.limits = Some(v2::RoleLimits {
        max_video_height: 1080,
        ..v2::RoleLimits::default()
    });

    let mut server = TestServer::start(1, ready.clone());
    let client = Client::new(9);
    let session = client.join(&server).await;
    let peer = server.peer().await;

    // The state is there the moment `connect` returns.
    let state = client.state(session);
    assert_eq!(state.connection, ConnectionState::Connected);
    assert_eq!(state.seq, 10);
    assert_eq!(state.user_id, ME);
    assert_eq!(state.server_session_id, peer.session_id);
    assert_eq!(*state.settings, ready.settings.clone().unwrap());
    assert_eq!(state.owner_id, 1);
    assert_eq!(state.everyone_role_id, EVERYONE);
    assert_eq!(*state.me, member(ME, "Mila"));
    assert_eq!(
        state
            .roles
            .values()
            .map(|role| (**role).clone())
            .collect::<Vec<_>>(),
        ready.roles
    );
    assert_eq!(state.channels.ids().collect::<Vec<_>>(), [LOBBY, GENERAL]);
    assert_eq!(state.members.ids().collect::<Vec<_>>(), [ME, 8]);
    assert_eq!(state.member_count, 2);
    assert!(!state.members_partial);
    assert_eq!(**state.voice_states.get(80).unwrap(), ready.voice_states[0]);
    assert_eq!(**state.tracks.get(5).unwrap(), ready.tracks[0]);
    assert_eq!(
        **state.read_states.get(GENERAL).unwrap(),
        ready.read_states[0]
    );
    assert!(state.is_unread(GENERAL));
    assert_eq!(state.server_permissions, Permissions::KICK_MEMBERS);
    assert_eq!(
        state.channel_permissions[&LOBBY],
        Permissions::from_bits_truncate(0x3)
    );
    assert_eq!(state.limits.max_video_height, 1080);
    assert_eq!(state.voice.channel_id, None);

    // The engine's list of sessions shows it.
    let engine = client.engine.state().engine();
    let summary = engine.session(session).expect("the session is listed");
    assert_eq!(summary.name, "Night Shift");
    assert_eq!(summary.server_key, server.key);
    assert_eq!(summary.connection, ConnectionState::Connected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_large_snapshot_arrives_in_several_frames() {
    let mut ready = snapshot("Night Shift");
    ready.members = (1..=3000u64)
        .map(|id| {
            let mut member = member(id, &format!("Member number {id:05}"));
            member.picture_sha512 = Bytes::from(vec![0xA5; 64]);
            member.role_ids = vec![EVERYONE + 1, EVERYONE + 2];
            member
        })
        .collect();
    ready.member_count = 3000;
    ready.roles.extend((1..=200u64).map(|n| Role {
        id: EVERYONE + n,
        name: format!("Role {n}"),
        position: u32::try_from(n).unwrap(),
        ..Role::default()
    }));
    let frames = ReadyFrames::split(ready.clone()).expect("the snapshot fits its frames");
    assert!(
        frames.len() > 3,
        "the snapshot needs {} frame(s)",
        frames.len()
    );

    let mut server = TestServer::start(1, ready.clone());
    let client = Client::new(9);
    let session = client.join(&server).await;
    server.peer().await;

    let state = client.state(session);
    assert_eq!(state.members.len(), 3000);
    assert_eq!(state.roles.len(), 201);
    // Every row arrived, in whichever frame it travelled.
    for expected in &ready.members {
        assert_eq!(**state.members.get(expected.user_id).unwrap(), *expected);
    }
    assert_eq!(state.server_name(), "Night Shift");
    assert_eq!(state.channels.len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_kind_of_event_changes_the_state_and_announces_its_rows() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);
    let session = client.join(&server).await;
    let mut peer = server.peer().await;
    let reader = client.reader(session);
    let mut changes = reader.changes();
    let start = reader.snapshot();

    // Members.
    let ada = member(9, "Ada");
    peer.event(Body::MemberJoined(v2::MemberJoined {
        member: Some(ada.clone()),
    }))
    .await;
    assert_eq!(
        next_changes(&mut changes).await,
        [
            Change::Server,
            Change::Member(Row::Upserted(9, Arc::new(ada.clone())))
        ]
    );
    let state = reader.snapshot();
    assert_eq!(state.member_count, 3);
    assert_eq!(**state.members.get(9).unwrap(), ada);
    assert_eq!(state.seq, 11);
    assert_eq!(state.revision, start.revision + 1);
    // The snapshot taken before is what it was: nobody can change it.
    assert!(!start.members.contains(9));

    let mut renamed = ada.clone();
    renamed.nickname = "Countess".to_owned();
    peer.event(Body::MemberUpdated(v2::MemberUpdated {
        member: Some(renamed.clone()),
    }))
    .await;
    assert_eq!(
        next_changes(&mut changes).await,
        [Change::Member(Row::Upserted(9, Arc::new(renamed)))]
    );

    let mut me = member(ME, "Mila");
    me.role_ids = vec![EVERYONE + 1];
    peer.event(Body::MemberUpdated(v2::MemberUpdated {
        member: Some(me.clone()),
    }))
    .await;
    assert_eq!(
        next_changes(&mut changes).await,
        [
            Change::Member(Row::Upserted(ME, Arc::new(me.clone()))),
            Change::Me
        ]
    );
    assert_eq!(*reader.snapshot().me, me);

    peer.event(Body::PresenceUpdated(v2::PresenceUpdated {
        user_id: 8,
        presence: Presence::Idle as i32,
        last_seen_at_ms: 0,
    }))
    .await;
    assert!(matches!(
        next_changes(&mut changes).await.as_slice(),
        [Change::Member(Row::Upserted(8, jonas))] if jonas.presence == Presence::Idle as i32
    ));

    peer.event(Body::PresenceUpdated(v2::PresenceUpdated {
        user_id: 4000,
        presence: Presence::Online as i32,
        last_seen_at_ms: 0,
    }))
    .await;
    assert_eq!(
        next_changes(&mut changes).await,
        [Change::UnknownMember(4000)]
    );

    peer.event(Body::MemberLeft(v2::MemberLeft { user_id: 9 }))
        .await;
    assert_eq!(
        next_changes(&mut changes).await,
        [Change::Server, Change::Member(Row::Removed(9))]
    );
    assert_eq!(reader.snapshot().member_count, 2);

    // The member's own permissions.
    peer.event(Body::PermissionsUpdated(v2::PermissionsUpdated {
        server_permissions: Permissions::KICK_MEMBERS.bits(),
        channel_permissions: vec![ChannelPermissions {
            channel_id: GENERAL,
            permissions: Permissions::SEND_MESSAGES.bits(),
        }],
        limits: None,
    }))
    .await;
    assert_eq!(next_changes(&mut changes).await, [Change::Permissions]);
    let state = reader.snapshot();
    assert_eq!(state.server_permissions, Permissions::KICK_MEMBERS);
    assert_eq!(
        state.permissions_in(GENERAL, 0),
        Some(Permissions::SEND_MESSAGES)
    );

    // Voice and tracks.
    let voice = VoiceState {
        session_id: 80,
        user_id: 8,
        channel_id: LOBBY,
        ..VoiceState::default()
    };
    peer.event(Body::VoiceStateUpdated(v2::VoiceStateUpdated {
        state: Some(voice.clone()),
    }))
    .await;
    assert_eq!(
        next_changes(&mut changes).await,
        [Change::VoiceState(Row::Upserted(
            80,
            Arc::new(voice.clone())
        ))]
    );

    let track = Track {
        id: 5,
        kind: TrackKind::Screen as i32,
        session_id: 80,
        user_id: 8,
        channel_id: LOBBY,
        ..Track::default()
    };
    peer.event(Body::TrackPublished(v2::TrackPublished {
        track: Some(track),
    }))
    .await;
    assert_eq!(
        next_changes(&mut changes).await,
        [Change::Track(Row::Upserted(5, Arc::new(track)))]
    );

    let resized = Track {
        width: 1920,
        height: 1080,
        ..track
    };
    peer.event(Body::TrackUpdated(v2::TrackUpdated {
        track: Some(resized),
    }))
    .await;
    assert_eq!(
        next_changes(&mut changes).await,
        [Change::Track(Row::Upserted(5, Arc::new(resized)))]
    );

    let watching = Body::SubscriberChanged(v2::SubscriberChanged {
        track_id: 5,
        user_id: ME,
        session_id: peer.session_id,
        subscribed: true,
    });
    peer.event(watching.clone()).await;
    assert_eq!(
        next_changes(&mut changes).await,
        [Change::Event(Arc::new(watching))]
    );

    peer.event(Body::TrackUnpublished(v2::TrackUnpublished { track_id: 5 }))
        .await;
    assert_eq!(
        next_changes(&mut changes).await,
        [Change::Track(Row::Removed(5))]
    );

    peer.event(Body::VoiceStateUpdated(v2::VoiceStateUpdated {
        state: Some(VoiceState {
            channel_id: 0,
            ..voice
        }),
    }))
    .await;
    assert_eq!(
        next_changes(&mut changes).await,
        [Change::VoiceState(Row::Removed(80))]
    );
    assert!(reader.snapshot().voice_states.is_empty());

    // Channels.
    let stage = channel(52, ChannelKind::Voice, "Stage");
    peer.event(Body::ChannelCreated(v2::ChannelCreated {
        channel: Some(stage.clone()),
    }))
    .await;
    assert_eq!(
        next_changes(&mut changes).await,
        [Change::Channel(Row::Upserted(52, Arc::new(stage)))]
    );
    // The server sent no permissions for the new channel: they are
    // computed here, from roles that grant nothing.
    assert_eq!(
        reader.snapshot().permissions_in(52, 0),
        Some(Permissions::EMPTY)
    );

    let main_stage = channel(52, ChannelKind::Voice, "Main stage");
    peer.event(Body::ChannelUpdated(v2::ChannelUpdated {
        channels: vec![main_stage.clone()],
    }))
    .await;
    assert_eq!(
        next_changes(&mut changes).await,
        [Change::Channel(Row::Upserted(52, Arc::new(main_stage)))]
    );

    peer.event(Body::ChannelDeleted(v2::ChannelDeleted { channel_id: 52 }))
        .await;
    assert_eq!(
        next_changes(&mut changes).await,
        [Change::Channel(Row::Removed(52))]
    );

    // Roles.
    let role = Role {
        id: EVERYONE + 1,
        name: "Regular".to_owned(),
        position: 1,
        ..Role::default()
    };
    peer.event(Body::RoleCreated(v2::RoleCreated {
        role: Some(role.clone()),
    }))
    .await;
    assert_eq!(
        next_changes(&mut changes).await,
        [Change::Role(Row::Upserted(
            EVERYONE + 1,
            Arc::new(role.clone())
        ))]
    );

    let promoted = Role {
        permissions: Permissions::KICK_MEMBERS.bits(),
        ..role
    };
    peer.event(Body::RoleUpdated(v2::RoleUpdated {
        roles: vec![promoted.clone()],
    }))
    .await;
    assert_eq!(
        next_changes(&mut changes).await,
        [Change::Role(Row::Upserted(
            EVERYONE + 1,
            Arc::new(promoted)
        ))]
    );

    peer.event(Body::RoleDeleted(v2::RoleDeleted {
        role_id: EVERYONE + 1,
    }))
    .await;
    assert_eq!(
        next_changes(&mut changes).await,
        [Change::Role(Row::Removed(EVERYONE + 1))]
    );

    // The server itself.
    let mut settings = snapshot("Day Shift").settings.unwrap();
    settings.revision = 2;
    peer.event(Body::ServerUpdated(v2::ServerUpdated {
        settings: Some(settings),
        owner_id: ME,
    }))
    .await;
    assert_eq!(next_changes(&mut changes).await, [Change::Server]);
    let state = reader.snapshot();
    assert_eq!(state.server_name(), "Day Shift");
    assert_eq!(state.owner_id, ME);
    // The list of sessions follows the name.
    let mut engine = client.engine.state();
    let listed = soon(engine.wait_for(|engine| {
        engine
            .session(session)
            .is_some_and(|summary| summary.name == "Day Shift")
    }))
    .await;
    assert_eq!(listed.sessions.len(), 1);

    let code = Body::JoinCodeChanged(v2::JoinCodeChanged {
        join_code: Some(v2::JoinCode {
            id: 77,
            uses: 1,
            ..v2::JoinCode::default()
        }),
        former_members: Vec::new(),
    });
    peer.event(code.clone()).await;
    assert_eq!(
        next_changes(&mut changes).await,
        [Change::Event(Arc::new(code))]
    );

    // The chat is passed on; the unread marker of the channel moves.
    let message = Message {
        id: 900,
        channel_id: GENERAL,
        author_id: 8,
        text: "hello".to_owned(),
        mentions: Some(Mentions {
            everyone: true,
            ..Mentions::default()
        }),
        ..Message::default()
    };
    let created = Body::MessageCreated(MessageCreated {
        message: Some(message),
        former_members: Vec::new(),
    });
    peer.event(created.clone()).await;
    let marker = ReadState {
        channel_id: GENERAL,
        last_read_id: 0,
        last_message_id: 900,
        mention_count: 1,
    };
    assert_eq!(
        next_changes(&mut changes).await,
        [
            Change::ReadState(Row::Upserted(GENERAL, Arc::new(marker))),
            Change::Event(Arc::new(created))
        ]
    );
    assert!(reader.snapshot().is_unread(GENERAL));

    // A gap in the sequence numbers is no fault: a session sees only the
    // events it may see.
    peer.event_at(500, Body::TypingStarted(v2::TypingStarted::default()))
        .await;
    assert!(matches!(
        next_changes(&mut changes).await.as_slice(),
        [Change::Event(_)]
    ));
    assert_eq!(reader.snapshot().seq, 500);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_event_out_of_order_ends_the_connection() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);
    let session = client.join(&server).await;
    let mut peer = server.peer().await;
    let mut reader = client.reader(session);

    // The snapshot is current as of 10: an event numbered 10 is stale.
    peer.event_at(10, Body::MemberLeft(v2::MemberLeft { user_id: 8 }))
        .await;
    assert_eq!(
        peer.closed().await,
        ConnectionLost::ClosedByPeer(CloseCode::ProtocolViolation)
    );
    let state = wait_for(&mut reader, |state| !state.connection.is_connected()).await;
    assert_eq!(
        state.connection,
        ConnectionState::Disconnected(DisconnectReason::ServerFault)
    );
    // The event was not applied, and the client does not come back to a
    // server that breaks the protocol.
    assert!(state.members.contains(8));
    tokio::time::sleep(core::time::Duration::from_millis(300)).await;
    assert!(server.no_peer());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subscriber_that_falls_behind_is_told_to_read_the_snapshot() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);
    let session = client.join(&server).await;
    let mut peer = server.peer().await;
    let mut reader = client.reader(session);
    let mut changes = reader.changes();

    // More batches than a subscriber may be behind, none of them read.
    let events = u64::try_from(CHANGE_STREAM_CAPACITY).unwrap() + 40;
    for n in 0..events {
        peer.event(Body::MemberJoined(v2::MemberJoined {
            member: Some(member(1000 + n, "Guest")),
        }))
        .await;
    }
    let state = wait_for(&mut reader, |state| state.seq == 10 + events).await;
    assert_eq!(state.members.len(), 2 + usize::try_from(events).unwrap());

    // The session did not wait for the subscriber; the subscriber learns
    // that it missed something and goes on from what is still held.
    assert_eq!(soon(changes.next()).await, Some(Update::Resync));
    let batch = soon(async {
        loop {
            match changes.next().await {
                Some(Update::Batch(batch)) => break batch,
                // The last batch may be published just now and push the
                // oldest one out once more.
                Some(Update::Resync) => {}
                None => panic!("the stream goes on after a resync"),
            }
        }
    })
    .await;
    assert!(batch.revision <= state.revision);
    assert!(matches!(
        batch.changes.as_ref(),
        [Change::Server, Change::Member(Row::Upserted(..))]
    ));
}
