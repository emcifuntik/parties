//! Typed streams, the framing on them, and how a connection ends
//! (`docs/rust-rewrite/03-protocol-v2.md` sections 2, 3 and 10).

mod common;

use core::time::Duration;

use common::{Pair, TestServer, USER, admit_everyone, established, key, raw, served, soon};
use parties_proto::bytes::BytesMut;
use parties_proto::codes::{ClientReaction, CloseCode, StreamResetCode};
use parties_proto::frame::{FrameCodec, FrameError};
use parties_proto::stream::StreamType;
use parties_proto::v2::{ClientFrame, LeaveVoice, Response, ServerFrame, Status, client_frame};
use parties_proto::varint::VarInt;
use parties_transport::{
    ConnectionLost, FrameReadError, FrameReader, FrameWriter, IncomingStreamError, OpenStreamError,
    ServerSession, Side, StreamError,
};

fn request(request_id: u32) -> ClientFrame {
    ClientFrame {
        request_id,
        reason: String::new(),
        body: Some(client_frame::Body::LeaveVoice(LeaveVoice {})),
    }
}

fn response(request_id: u32) -> ServerFrame {
    ServerFrame::from(Response {
        request_id,
        status: None,
        payload: None,
    })
}

/// A session whose client is the raw one, signed in by hand.
async fn raw_session() -> (TestServer, raw::Client, raw::Control, ServerSession) {
    let server = TestServer::start();
    let task = server.serve(admit_everyone());
    let client = raw::connect(server.address).await;
    let control = raw::sign_in(&client.connection, &key(USER)).await;
    let session = served(task).await.expect("the handshake succeeds");
    (server, client, control, session)
}

// ---------------------------------------------------------------------------
// Streams by type
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_unknown_stream_type_is_reset_and_the_connection_stays_up() {
    let (_server, client, _control, session) = raw_session().await;

    // A newer client opens a kind of stream this server has never heard of.
    let mut unknown = raw::Control::open_with_type(&client.connection, 0x3F).await;
    unknown.write(b"whatever such a stream carries").await;

    let incoming = soon(session.connection.accept_stream())
        .await
        .expect("a stream");
    let error = soon(incoming.accept()).await.expect_err("unknown");
    assert_eq!(error, IncomingStreamError::UnknownType(0x3F));
    assert_eq!(error.reset_code(), Some(StreamResetCode::UnknownStreamType));

    // Both directions of the stream carry the code of the document.
    let stopped = soon(unknown.send.stopped()).await.expect("stopped");
    assert_eq!(stopped.map(quinn::VarInt::into_inner), Some(0x101));
    let mut sink = [0; 16];
    match soon(unknown.recv.read(&mut sink)).await {
        Err(quinn::ReadError::Reset(code)) => assert_eq!(code.into_inner(), 0x101),
        other => panic!("the stream was reset: {other:?}"),
    }

    // The connection is still there: a stream of a known type works.
    assert_eq!(session.connection.close_reason(), None);
    let mut bulk = raw::Control::open_with_type(&client.connection, 0x01).await;
    bulk.send(&request(5)).await;
    let incoming = soon(session.connection.accept_stream())
        .await
        .expect("a stream");
    let (stream_type, send, recv) = soon(incoming.accept()).await.expect("a bulk stream");
    assert_eq!(stream_type, StreamType::Bulk);
    let mut reader = FrameReader::<ClientFrame>::new(recv, FrameCodec::BULK);
    assert_eq!(
        soon(reader.next()).await.expect("a frame"),
        Some(request(5))
    );
    let mut writer = FrameWriter::<ServerFrame>::new(send, FrameCodec::BULK);
    soon(writer.send(&response(5))).await.expect("sent");
    assert_eq!(bulk.receive::<ServerFrame>().await, Some(response(5)));
}

#[tokio::test]
async fn a_stream_type_that_may_not_be_opened_again_is_not_allowed() {
    let (_server, client, _control, session) = raw_session().await;
    // A second control stream, and a video frame on a bidirectional stream.
    for (stream_type, expected) in [(0x00, StreamType::Control), (0x10, StreamType::VideoFrame)] {
        let stream = raw::Control::open_with_type(&client.connection, stream_type).await;
        let incoming = soon(session.connection.accept_stream())
            .await
            .expect("a stream");
        assert_eq!(
            soon(incoming.accept()).await.expect_err("not allowed"),
            IncomingStreamError::NotAllowed(expected)
        );
        let stopped = soon(stream.send.stopped()).await.expect("stopped");
        assert_eq!(stopped.map(quinn::VarInt::into_inner), Some(0x102));
    }
    assert_eq!(session.connection.close_reason(), None);
}

#[tokio::test]
async fn a_bulk_stream_carries_a_request_and_its_result_chunks() {
    let Pair {
        client, session, ..
    } = &established().await;
    assert_eq!(client.connection.side(), Side::Client);
    assert_eq!(session.connection.side(), Side::Server);

    let (send, recv) = soon(client.connection.open_stream(StreamType::Bulk))
        .await
        .expect("a stream opens");
    let mut requests = FrameWriter::<ClientFrame>::new(send, FrameCodec::BULK);
    let mut results = FrameReader::<ServerFrame>::new(recv, FrameCodec::BULK);
    soon(requests.send(&request(11))).await.expect("sent");

    let incoming = soon(session.connection.accept_stream())
        .await
        .expect("a stream");
    let (stream_type, send, recv) = soon(incoming.accept()).await.expect("accepted");
    assert_eq!(stream_type, StreamType::Bulk);
    let mut at_server = FrameReader::<ClientFrame>::new(recv, FrameCodec::BULK);
    assert_eq!(
        soon(at_server.next()).await.expect("a frame"),
        Some(request(11))
    );
    // Any number of result chunks, then the end of the stream.
    let mut chunks = FrameWriter::<ServerFrame>::new(send, FrameCodec::BULK);
    for chunk in 0..3 {
        soon(chunks.send(&response(chunk))).await.expect("sent");
    }
    chunks.stream_mut().finish().expect("finished once");

    for chunk in 0..3 {
        assert_eq!(
            soon(results.next()).await.expect("a frame"),
            Some(response(chunk))
        );
    }
    assert_eq!(soon(results.next()).await.expect("the end"), None);
}

#[tokio::test]
async fn every_client_stream_type_can_be_opened_and_is_accepted_as_such() {
    let Pair {
        client, session, ..
    } = &established().await;
    for stream_type in [
        StreamType::Bulk,
        StreamType::Upload,
        StreamType::Download,
        StreamType::PictureUpload,
    ] {
        let (mut send, _recv) = soon(client.connection.open_stream(stream_type))
            .await
            .expect("a stream opens");
        soon(send.write_all(b"what the stream carries"))
            .await
            .expect("written");
        send.finish().expect("finished once");
        let incoming = soon(session.connection.accept_stream())
            .await
            .expect("a stream");
        let (accepted, _send, mut recv) = soon(incoming.accept()).await.expect("accepted");
        assert_eq!(accepted, stream_type);
        // The type was read byte-exact: the content starts right behind it.
        assert_eq!(
            soon(recv.read_to_end(100)).await.expect("the content"),
            &b"what the stream carries"[..]
        );
    }
}

#[tokio::test]
async fn each_side_opens_only_the_streams_that_are_its_to_open() {
    let Pair {
        client, session, ..
    } = &established().await;
    // The control stream exists; a video frame has a call of its own.
    for stream_type in [StreamType::Control, StreamType::VideoFrame] {
        assert_eq!(
            soon(client.connection.open_stream(stream_type))
                .await
                .expect_err("not this way"),
            OpenStreamError::NotAllowed(stream_type)
        );
    }
    // Bulk and file streams are opened by the client.
    for stream_type in StreamType::ALL {
        assert_eq!(
            soon(session.connection.open_stream(stream_type))
                .await
                .expect_err("not by a server"),
            OpenStreamError::NotAllowed(stream_type)
        );
    }
}

#[tokio::test]
async fn a_half_that_is_dropped_cancels_its_stream() {
    let Pair {
        client, session, ..
    } = &established().await;

    // The writer goes away in the middle of a frame.
    let (mut send, _recv) = soon(client.connection.open_stream(StreamType::Upload))
        .await
        .expect("a stream opens");
    soon(send.write_all(b"half an up")).await.expect("written");
    let incoming = soon(session.connection.accept_stream())
        .await
        .expect("a stream");
    let (_, _send, mut recv) = soon(incoming.accept()).await.expect("accepted");
    drop(send);
    // Not the end of a complete stream: a reset with a code of the
    // protocol.
    assert_eq!(
        soon(recv.read_to_end(1000)).await,
        Err(StreamError::Reset(StreamResetCode::Cancelled))
    );

    // The reader goes away before the stream ended.
    let (mut send, _recv) = soon(client.connection.open_stream(StreamType::Upload))
        .await
        .expect("a stream opens");
    soon(send.write_all(b"more")).await.expect("written");
    let incoming = soon(session.connection.accept_stream())
        .await
        .expect("a stream");
    let (_, _send, recv) = soon(incoming.accept()).await.expect("accepted");
    drop(recv);
    assert_eq!(
        soon(send.acknowledged()).await,
        Err(StreamError::Stopped(StreamResetCode::Cancelled))
    );
}

#[tokio::test]
async fn a_stream_longer_than_its_reader_allows_is_stopped() {
    let Pair {
        client, session, ..
    } = &established().await;
    let (mut send, _recv) = soon(client.connection.open_stream(StreamType::PictureUpload))
        .await
        .expect("a stream opens");
    soon(send.write_all(&[7; 2000])).await.expect("written");
    send.finish().expect("finished once");
    let incoming = soon(session.connection.accept_stream())
        .await
        .expect("a stream");
    let (_, _send, mut recv) = soon(incoming.accept()).await.expect("accepted");
    assert_eq!(
        soon(recv.read_to_end(1999)).await,
        Err(StreamError::TooLarge { limit: 1999 })
    );
}

// ---------------------------------------------------------------------------
// Frames
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_frame_over_the_limit_after_authentication_is_a_protocol_violation() {
    let (_server, client, mut control, mut session) = raw_session().await;

    // 64 KiB is fine now ...
    let large = ClientFrame {
        request_id: 1,
        reason: "r".repeat(65_000),
        body: None,
    };
    control.send(&large).await;
    assert_eq!(
        soon(session.control_rx.next()).await.expect("a frame"),
        Some(large)
    );

    // ... and one byte more is not. The length prefix alone is enough.
    let mut prefix = Vec::new();
    VarInt::from_u32(65_537).encode(&mut prefix);
    control.write(&prefix).await;
    assert_eq!(
        soon(session.control_rx.next()).await,
        Err(FrameReadError::Frame(FrameError::TooLong {
            len: 65_537,
            max: 65_536
        }))
    );
    assert_eq!(
        raw::close_code(&client.connection).await,
        u64::from(CloseCode::ProtocolViolation.code())
    );
    assert_eq!(
        session.connection.close_reason(),
        Some(ConnectionLost::ClosedLocally)
    );
}

#[tokio::test]
async fn a_frame_that_does_not_decode_is_a_protocol_violation() {
    let (_server, client, mut control, mut session) = raw_session().await;
    // Field 1 announces a 64-bit value and stops after two bytes.
    control.write(&[0x03, 0x09, 0x01, 0x02]).await;
    assert!(matches!(
        soon(session.control_rx.next()).await,
        Err(FrameReadError::Frame(FrameError::Malformed(_)))
    ));
    assert_eq!(
        raw::close_code(&client.connection).await,
        u64::from(CloseCode::ProtocolViolation.code())
    );
}

#[tokio::test]
async fn a_reader_that_is_cancelled_loses_nothing() {
    let (_server, _client, mut control, mut session) = raw_session().await;

    // The frame arrives in three pieces, with pauses between them. A
    // connection task polls its reader inside `select!`, so every poll may
    // be dropped before the frame is whole.
    let mut frame = BytesMut::new();
    FrameCodec::CONTROL
        .encode(&request(9), &mut frame)
        .expect("fits");
    let pieces: Vec<Vec<u8>> = frame.chunks(2).map(<[u8]>::to_vec).collect();
    assert!(pieces.len() >= 3);
    let sending = tokio::spawn(async move {
        for piece in pieces {
            control.write(&piece).await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        control
    });

    let mut cancelled = 0;
    let received = loop {
        match tokio::time::timeout(Duration::from_millis(5), session.control_rx.next()).await {
            Ok(frame) => break frame.expect("a well-formed frame"),
            Err(_) => cancelled += 1,
        }
        assert!(cancelled < 1000, "the frame never completed");
    };
    assert_eq!(received, Some(request(9)));
    assert!(cancelled > 0, "the reader was never cancelled");
    soon(sending).await.expect("no panic");
}

#[tokio::test]
async fn a_writer_that_is_cancelled_never_cuts_a_frame_short() {
    // A client with a window of 8 KiB: a frame of 50 kB cannot be written
    // in one go, so the write can be cancelled half way.
    let server = TestServer::start();
    let task = server.serve(admit_everyone());
    let mut transport = quinn::TransportConfig::default();
    transport.stream_receive_window(quinn::VarInt::from_u32(8 * 1024));
    let client = raw::connect_with_transport(server.address, transport).await;
    let mut control = raw::sign_in(&client.connection, &key(USER)).await;
    let mut session = served(task).await.expect("the handshake succeeds");

    let large = ServerFrame::from(Response {
        request_id: 1,
        status: Some(Status {
            message: "m".repeat(50_000),
            ..Status::default()
        }),
        payload: None,
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(100), session.control_tx.send(&large))
            .await
            .is_err(),
        "the client does not read: the write cannot finish"
    );
    // The frame was taken whole; a part of it is still queued.
    let queued = session.control_tx.pending_len();
    assert!(queued > 0 && queued < 50_000, "{queued}");

    // The client starts to read. The next send writes the rest of the
    // cancelled frame first: the two frames arrive whole and in order.
    let reading = tokio::spawn(async move {
        let first: Option<ServerFrame> = control.receive().await;
        let second: Option<ServerFrame> = control.receive().await;
        (first, second)
    });
    soon(session.control_tx.send(&response(2)))
        .await
        .expect("sent");
    assert_eq!(session.control_tx.pending_len(), 0);
    let (first, second) = soon(reading).await.expect("no panic");
    assert_eq!(first, Some(large));
    assert_eq!(second, Some(response(2)));
}

#[tokio::test]
async fn the_control_stream_keeps_requests_and_responses_in_order() {
    let Pair {
        client, session, ..
    } = &mut established().await;
    // Requests may be sent back to back.
    for id in 1..=20 {
        soon(client.control_tx.send(&request(id)))
            .await
            .expect("sent");
    }
    for id in 1..=20 {
        assert_eq!(
            soon(session.control_rx.next()).await.expect("a frame"),
            Some(request(id))
        );
        soon(session.control_tx.send(&response(id)))
            .await
            .expect("sent");
    }
    for id in 1..=20 {
        assert_eq!(
            soon(client.control_rx.next()).await.expect("a frame"),
            Some(response(id))
        );
    }
    assert_eq!(client.control_tx.pending_len(), 0);
}

// ---------------------------------------------------------------------------
// Close codes
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_close_is_reported_to_the_peer_as_its_code() {
    for code in CloseCode::ALL {
        let Pair {
            client, session, ..
        } = &mut established().await;
        session.connection.close(code);

        let lost = soon(client.connection.closed()).await;
        assert_eq!(lost, ConnectionLost::ClosedByPeer(code), "{}", code.name());
        assert_eq!(lost.close_code(), Some(code));
        assert_eq!(client.connection.close_reason(), Some(lost.clone()));
        // Whatever the client was waiting for ends with the same code.
        assert_eq!(
            soon(client.control_rx.next()).await,
            Err(FrameReadError::Stream(StreamError::Connection(
                lost.clone()
            )))
        );
        assert_eq!(
            soon(client.connection.read_datagram()).await,
            Err(lost.clone())
        );
        // The end that closed knows it did.
        assert_eq!(
            session.connection.close_reason(),
            Some(ConnectionLost::ClosedLocally)
        );
    }
}

#[tokio::test]
async fn the_reconnect_policy_can_key_off_the_reported_code() {
    let Pair {
        client, session, ..
    } = &established().await;
    session.connection.close(CloseCode::Kicked);
    let reaction = soon(client.connection.closed())
        .await
        .close_code()
        .map(CloseCode::client_reaction);
    assert_eq!(reaction, Some(ClientReaction::StayDisconnected));
    assert!(!ClientReaction::StayDisconnected.reconnects());
}

#[tokio::test]
async fn a_server_that_shuts_down_tells_every_client_why() {
    let pair = established().await;
    soon(pair.server.endpoint.shutdown()).await;
    assert_eq!(
        soon(pair.client.connection.closed()).await,
        ConnectionLost::ClosedByPeer(CloseCode::ServerShutdown)
    );
    assert_eq!(pair.server.endpoint.open_connections(), 0);
}

#[tokio::test]
async fn a_client_that_goes_away_closes_with_the_normal_code() {
    let Pair {
        client,
        session,
        client_endpoint,
        ..
    } = established().await;
    drop(client);
    assert_eq!(
        soon(session.connection.closed()).await,
        ConnectionLost::ClosedByPeer(CloseCode::Normal)
    );
    soon(client_endpoint.wait_idle()).await;
}

#[tokio::test]
async fn a_close_code_of_another_version_is_reported_as_unknown() {
    let (_server, client, _control, session) = raw_session().await;
    client
        .connection
        .close(quinn::VarInt::from_u32(77), b"a reason nobody parses");
    let lost = soon(session.connection.closed()).await;
    assert_eq!(lost, ConnectionLost::ClosedByPeerUnknown(77));
    assert_eq!(lost.close_code(), None);
}

#[tokio::test]
async fn the_seventeenth_stream_of_a_member_has_to_wait() {
    // The stream limit is enforced by the QUIC layer itself: an honest peer
    // cannot open a stream beyond it, and waits until one has ended.
    let Pair { client, .. } = &established().await;
    let mut held = Vec::new();
    for _ in 0..15 {
        held.push(
            soon(client.connection.open_stream(StreamType::Bulk))
                .await
                .expect("within the limit"),
        );
    }
    assert!(
        tokio::time::timeout(
            Duration::from_millis(150),
            client.connection.open_stream(StreamType::Bulk)
        )
        .await
        .is_err(),
        "the control stream and fifteen more are sixteen"
    );
}
