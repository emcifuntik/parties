//! Requests: the round trip, every class of error, bulk streams, and the
//! bounds between a session and its callers
//! (`docs/architecture/03-protocol-v2.md` sections 5.1 and 7).

mod support;

use core::time::Duration;

use parties_core::limits::{MAX_BULK_STREAMS, MAX_IN_FLIGHT_REQUESTS, MAX_UNANSWERED_PER_CLASS};
use parties_core::{Change, RequestError, Row, SessionId};
use parties_perm::{Permissions, Rule};
use parties_proto::bulk;
use parties_proto::v2::client_frame::Body;
use parties_proto::v2::event;
use parties_proto::v2::response::Payload;
use parties_proto::v2::{
    self, ChannelKind, HierarchyRule, JoinCode, JoinCodePage, Status, StatusCode, VideoCodec,
    VoiceState,
};
use support::{Client, LOBBY, ME, TestServer, channel, config, next_changes, snapshot, soon};

async fn connected() -> (TestServer, Client, SessionId, support::Peer) {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let client = Client::new(9);
    let session = client.join(&server).await;
    let peer = server.peer().await;
    (server, client, session, peer)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_returns_its_typed_result() {
    let (_server, client, session, mut peer) = connected().await;

    // A request with a result: the channel the server made.
    let made = channel(60, ChannelKind::Text, "lounge");
    let (answer, ()) = tokio::join!(
        client.engine.request(
            session,
            v2::CreateChannel {
                kind: ChannelKind::Text as i32,
                name: "lounge".to_owned(),
                ..v2::CreateChannel::default()
            },
        ),
        async {
            let (id, create) = peer
                .expect(|body| match body {
                    Body::CreateChannel(create) => Some(create),
                    _ => None,
                })
                .await;
            assert_eq!(create.name, "lounge");
            peer.ok(
                id,
                Some(Payload::CreateChannel(v2::ChannelResult {
                    channel: Some(made.clone()),
                })),
            )
            .await;
        }
    );
    assert_eq!(answer, Ok(made));

    // A request without one, with a reason for the audit log.
    let handle = client.engine.session(session).expect("the session");
    let (answer, ()) = tokio::join!(
        handle.request_with_reason(v2::KickMember { user_id: 8 }, "spam"),
        async {
            let frame = peer.request().await;
            assert_eq!(frame.reason, "spam");
            assert_eq!(
                frame.body,
                Some(Body::KickMember(v2::KickMember { user_id: 8 }))
            );
            peer.ok(frame.request_id, None).await;
        }
    );
    assert_eq!(answer, Ok(()));

    // An answer that lacks the result of its request.
    let (answer, ()) = tokio::join!(
        client.engine.request(session, v2::CreateRole::default()),
        async {
            let frame = peer.request().await;
            peer.ok(frame.request_id, None).await;
        }
    );
    assert_eq!(answer, Err(RequestError::MalformedResponse));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_class_of_error_is_typed() {
    // `RATE_LIMITED` is not among them: what the session does with it is in
    // `rates.rs`.
    let (_server, client, session, mut peer) = connected().await;
    let why = || "why".to_owned();
    let cases = [
        (
            StatusCode::PermissionDenied,
            RequestError::PermissionDenied {
                missing: Permissions::KICK_MEMBERS,
                rule: Some(Rule::H5),
                message: why(),
            },
        ),
        (
            StatusCode::NotFound,
            RequestError::NotFound { message: why() },
        ),
        (
            StatusCode::Invalid,
            RequestError::Invalid { message: why() },
        ),
        (
            StatusCode::Conflict,
            RequestError::Conflict { message: why() },
        ),
        (
            StatusCode::LimitExceeded,
            RequestError::LimitExceeded { message: why() },
        ),
        (
            StatusCode::FailedPrecondition,
            RequestError::FailedPrecondition { message: why() },
        ),
        (StatusCode::Unsupported, RequestError::Unsupported),
        (
            StatusCode::Internal,
            RequestError::Internal { message: why() },
        ),
    ];
    for (code, expected) in cases {
        let (answer, ()) = tokio::join!(
            client
                .engine
                .request(session, v2::KickMember { user_id: 8 }),
            async {
                let frame = peer.request().await;
                peer.status(
                    frame.request_id,
                    Status {
                        code: code as i32,
                        message: why(),
                        retry_after_ms: 1500,
                        missing_permissions: Permissions::KICK_MEMBERS.bits(),
                        rule: HierarchyRule::H5 as i32,
                    },
                )
                .await;
            }
        );
        assert_eq!(answer, Err(expected), "{code:?}");
    }

    // A status of a later version keeps its number.
    let (answer, ()) = tokio::join!(client.engine.request(session, v2::LeaveVoice {}), async {
        let frame = peer.request().await;
        peer.status(
            frame.request_id,
            Status {
                code: 4242,
                ..Status::default()
            },
        )
        .await;
    });
    assert_eq!(
        answer,
        Err(RequestError::UnknownStatus {
            code: 4242,
            message: String::new()
        })
    );

    // A session that does not exist.
    let (_other_server, other, elsewhere, _other_peer) = connected().await;
    other.engine.disconnect(elsewhere).await;
    assert_eq!(
        other.engine.request(elsewhere, v2::LeaveVoice {}).await,
        Err(RequestError::NoSuchSession)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_without_an_answer_times_out_and_a_late_answer_is_ignored() {
    let mut server = TestServer::start(1, snapshot("Night Shift"));
    let mut config = config();
    config.request_timeout = Duration::from_millis(200);
    let client = Client::with_config(9, config);
    let session = client.join(&server).await;
    let mut peer = server.peer().await;

    let (answer, late) = tokio::join!(client.engine.request(session, v2::LeaveVoice {}), async {
        peer.request().await.request_id
    });
    assert_eq!(answer, Err(RequestError::TimedOut));

    // The answer comes after all, and one to a request that never was.
    peer.ok(late, None).await;
    peer.ok(9999, None).await;
    // The session goes on: the next request gets its own answer.
    let (answer, ()) = tokio::join!(
        client.engine.request(session, v2::SetPresence::default()),
        async {
            let frame = peer.request().await;
            assert_ne!(frame.request_id, late);
            peer.ok(frame.request_id, None).await;
        }
    );
    assert_eq!(answer, Ok(()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn more_requests_than_may_be_in_flight_are_refused_at_once() {
    let (_server, client, session, mut peer) = connected().await;
    let handle = client.engine.session(session).expect("the session");

    // As many requests as may wait for an answer, none answered yet. They
    // act on different members, so none waits for another.
    let mut waiting = Vec::new();
    for user_id in 0..MAX_IN_FLIGHT_REQUESTS as u64 {
        let handle = handle.clone();
        waiting.push(tokio::spawn(async move {
            handle.request(v2::KickMember { user_id }).await
        }));
    }
    // The server gets no more of them than it reads of one session at once.
    let mut ids = Vec::new();
    for _ in 0..MAX_UNANSWERED_PER_CLASS {
        ids.push(peer.request().await.request_id);
    }
    let more = tokio::time::timeout(Duration::from_millis(100), peer.request());
    assert!(more.await.is_err(), "the others wait for an answer");

    // One more is refused without being sent. (A mute, or "Leave", has room
    // of its own: `rates/rooms.rs`.)
    let one_more = v2::KickMember {
        user_id: MAX_IN_FLIGHT_REQUESTS as u64,
    };
    assert_eq!(
        soon(handle.request(one_more)).await,
        Err(RequestError::Busy)
    );

    // Once the answers arrive the others follow, and there is room again.
    for id in &ids {
        peer.ok(*id, None).await;
    }
    while ids.len() < MAX_IN_FLIGHT_REQUESTS {
        let id = peer.request().await.request_id;
        peer.ok(id, None).await;
        ids.push(id);
    }
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), MAX_IN_FLIGHT_REQUESTS, "each has its own id");
    for request in waiting {
        assert_eq!(soon(request).await.expect("the request ran"), Ok(()));
    }
    let (answer, ()) = tokio::join!(handle.request(v2::LeaveVoice {}), async {
        let frame = peer.request().await;
        assert_eq!(frame.body, Some(Body::LeaveVoice(v2::LeaveVoice {})));
        peer.ok(frame.request_id, None).await;
    });
    assert_eq!(answer, Ok(()));
}

fn join_codes(count: u64) -> Vec<JoinCode> {
    (1..=count)
        .map(|id| JoinCode {
            id,
            label: format!("Invitation number {id}"),
            creator_id: ME,
            max_uses: 1,
            ..JoinCode::default()
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bulk_request_collects_its_page_from_several_frames() {
    let (_server, client, session, mut peer) = connected().await;
    let page = JoinCodePage {
        join_codes: join_codes(40),
        reached_end: true,
        former_members: Vec::new(),
    };

    let (answer, ()) = tokio::join!(
        client.engine.fetch(
            session,
            v2::ListJoinCodes {
                include_inactive: true,
                ..v2::ListJoinCodes::default()
            },
        ),
        async {
            let mut stream = peer.bulk().await;
            let Some(Body::ListJoinCodes(list)) = &stream.request.body else {
                panic!("the stream carries another request: {:?}", stream.request);
            };
            assert!(list.include_inactive);
            // Frames of at most 256 bytes: the page takes many of them.
            let frames = bulk::split_with(
                stream.request.request_id,
                Payload::ListJoinCodes(page.clone()),
                256,
            )
            .expect("the page splits");
            assert!(frames.len() > 4);
            stream.send(&frames).await;
            stream.finish();
        }
    );
    assert_eq!(answer, Ok(page));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bulk_request_can_be_refused_or_malformed() {
    let (_server, client, session, mut peer) = connected().await;

    // Refused: the status is the typed error, whatever came before it.
    let (answer, ()) = tokio::join!(
        client.engine.fetch(session, v2::ListBans::default()),
        async {
            let mut stream = peer.bulk().await;
            let id = stream.request.request_id;
            let denied = Status {
                code: StatusCode::PermissionDenied as i32,
                missing_permissions: Permissions::BAN_MEMBERS.bits(),
                ..Status::default()
            };
            stream.send(&[bulk::failure(id, denied)]).await;
            stream.finish();
        }
    );
    assert_eq!(
        answer,
        Err(RequestError::PermissionDenied {
            missing: Permissions::BAN_MEMBERS,
            rule: None,
            message: String::new(),
        })
    );

    // More entries than the request asked for: the client does not buffer
    // them.
    let (answer, ()) = tokio::join!(
        client.engine.fetch(
            session,
            v2::ListJoinCodes {
                limit: 3,
                ..v2::ListJoinCodes::default()
            },
        ),
        async {
            let mut stream = peer.bulk().await;
            let page = JoinCodePage {
                join_codes: join_codes(4),
                reached_end: false,
                former_members: Vec::new(),
            };
            let frames = bulk::split(stream.request.request_id, Payload::ListJoinCodes(page))
                .expect("the page splits");
            stream.send(&frames).await;
            stream.finish();
        }
    );
    assert_eq!(answer, Err(RequestError::MalformedResponse));

    // A stream that ends without a frame is no result.
    let (answer, ()) = tokio::join!(
        client.engine.fetch(session, v2::ListMembers::default()),
        async { peer.bulk().await.finish() }
    );
    assert_eq!(answer, Err(RequestError::MalformedResponse));

    // The control stream is as good as before.
    let (answer, ()) = tokio::join!(client.engine.request(session, v2::LeaveVoice {}), async {
        let frame = peer.request().await;
        peer.ok(frame.request_id, None).await;
    });
    assert_eq!(answer, Ok(()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bulk_requests_beyond_the_stream_limit_wait_their_turn() {
    let (_server, client, session, mut peer) = connected().await;
    let handle = client.engine.session(session).expect("the session");

    let mut fetching = Vec::new();
    for _ in 0..=MAX_BULK_STREAMS {
        let handle = handle.clone();
        fetching.push(tokio::spawn(async move {
            handle.fetch(v2::ListBans::default()).await
        }));
    }
    // As many streams as the protocol allows are opened, and no more.
    let mut streams = Vec::new();
    for _ in 0..MAX_BULK_STREAMS {
        streams.push(peer.bulk().await);
    }
    let one_more =
        tokio::time::timeout(Duration::from_millis(300), peer.connection.accept_stream()).await;
    assert!(one_more.is_err(), "a fifth bulk stream was opened");

    // One result ends; the request that waited gets its stream.
    let empty =
        |id| bulk::split(id, Payload::ListBans(v2::BanPage::default())).expect("the page splits");
    let mut first = streams.remove(0);
    first.send(&empty(first.request.request_id)).await;
    first.finish();
    streams.push(peer.bulk().await);
    for mut stream in streams {
        stream.send(&empty(stream.request.request_id)).await;
        stream.finish();
    }
    for fetch in fetching {
        assert_eq!(
            soon(fetch).await.expect("the fetch ran"),
            Ok(v2::BanPage::default())
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_voice_helpers_carry_the_users_flags() {
    let (_server, client, session, mut peer) = connected().await;
    let handle = client.engine.session(session).expect("the session");
    let reader = client.reader(session);
    let mut changes = reader.changes();

    // Not in a voice channel: the flag is the user's, the server is not
    // asked.
    assert_eq!(soon(handle.set_muted(true)).await, Ok(()));
    assert_eq!(next_changes(&mut changes).await, [Change::Voice]);
    let voice = reader.snapshot().voice.clone();
    assert!(voice.muted && !voice.deafened && voice.channel_id.is_none());

    // Joining says what the user's flags are.
    let (answer, ()) = tokio::join!(handle.join_voice(LOBBY, &[VideoCodec::Av1]), async {
        let (id, join) = peer
            .expect(|body| match body {
                Body::JoinVoice(join) => Some(join),
                _ => None,
            })
            .await;
        assert_eq!(join.channel_id, LOBBY);
        assert_eq!(join.decode_codecs, [VideoCodec::Av1 as i32]);
        assert!(join.self_muted && !join.self_deafened);
        peer.ok(id, None).await;
    });
    assert_eq!(answer, Ok(()));
    assert_eq!(next_changes(&mut changes).await, [Change::Voice]);
    assert_eq!(reader.snapshot().voice.channel_id, Some(LOBBY));

    // The server says where the session is.
    peer.event(event::Body::VoiceStateUpdated(v2::VoiceStateUpdated {
        state: Some(VoiceState {
            session_id: peer.session_id,
            user_id: ME,
            channel_id: LOBBY,
            self_muted: true,
            ..VoiceState::default()
        }),
    }))
    .await;
    assert!(matches!(
        next_changes(&mut changes).await.as_slice(),
        [Change::VoiceState(_)]
    ));

    // In a voice channel a flag is the user's and the server is told.
    let (answer, ()) = tokio::join!(handle.set_deafened(true), async {
        let (id, flags) = peer
            .expect(|body| match body {
                Body::SetVoiceState(flags) => Some(flags),
                _ => None,
            })
            .await;
        assert_eq!((flags.self_muted, flags.self_deafened), (None, Some(true)));
        peer.refuse(id, StatusCode::Internal).await;
    });
    // The server refused: the flag was set at once, and is put back so
    // that the user and the server agree.
    assert!(matches!(answer, Err(RequestError::Internal { .. })));
    assert_eq!(next_changes(&mut changes).await, [Change::Voice]);
    assert_eq!(next_changes(&mut changes).await, [Change::Voice]);
    assert!(!reader.snapshot().voice.deafened);

    // The server agrees: the flag stays.
    let (answer, ()) = tokio::join!(handle.set_deafened(true), async {
        let frame = peer.request().await;
        assert!(matches!(frame.body, Some(Body::SetVoiceState(_))));
        peer.ok(frame.request_id, None).await;
    });
    assert_eq!(answer, Ok(()));
    assert_eq!(next_changes(&mut changes).await, [Change::Voice]);
    assert!(reader.snapshot().voice.deafened);

    // A moderator disconnects the session from voice: the session is in
    // no channel, and a reconnect would not join one.
    peer.event(event::Body::VoiceStateUpdated(v2::VoiceStateUpdated {
        state: Some(VoiceState {
            session_id: peer.session_id,
            user_id: ME,
            channel_id: 0,
            ..VoiceState::default()
        }),
    }))
    .await;
    assert_eq!(
        next_changes(&mut changes).await,
        [
            Change::VoiceState(Row::Removed(peer.session_id)),
            Change::Voice
        ]
    );
    assert_eq!(reader.snapshot().voice.channel_id, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_request_too_long_for_a_frame_is_not_sent() {
    let (_server, client, session, mut peer) = connected().await;
    let handle = client.engine.session(session).expect("the session");

    // A reason of 70 KiB: more than a control frame carries.
    let reason = "x".repeat(70 * 1024);
    assert_eq!(
        soon(handle.request_with_reason(v2::KickMember { user_id: 8 }, &reason)).await,
        Err(RequestError::TooLarge)
    );

    // Nothing of it reached the stream: the next frame the server reads is
    // the next request, whole.
    let (answer, ()) = tokio::join!(handle.request(v2::LeaveVoice {}), async {
        let frame = peer.request().await;
        assert_eq!(frame.body, Some(Body::LeaveVoice(v2::LeaveVoice {})));
        peer.ok(frame.request_id, None).await;
    });
    assert_eq!(answer, Ok(()));
}
