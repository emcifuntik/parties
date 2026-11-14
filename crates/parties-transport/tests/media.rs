//! The media plane on an authenticated connection
//! (`docs/rust-rewrite/03-protocol-v2.md` section 6): datagrams as the
//! types of `parties_proto::media`, the bounded send queue, and one stream
//! per video frame.

mod common;

use common::{Pair, USER, admit_everyone, client_config, established, established_with, key, raw};
use common::{TestServer, served, server_config, soon};
use parties_proto::bytes::{Bytes, BytesMut};
use parties_proto::codes::StreamResetCode;
use parties_proto::ids::TrackId;
use parties_proto::limits::{MAX_AUDIO_PAYLOAD_LEN, MAX_VIDEO_FRAME_STREAM_LEN};
use parties_proto::media::{
    AudioFlags, AudioHeader, Datagram, DatagramError, KeyframeReason, KeyframeRequest,
    VideoCodecId, VideoFlags, VideoFrameHeader, VideoLayer, VideoStreamHeader,
};
use parties_proto::stream::StreamType;
use parties_transport::config::DEFAULT_DATAGRAM_SEND_BUFFER;
use parties_transport::stream::priority;
use parties_transport::{
    ClientConfig, IncomingStreamError, SendDatagramError, StreamError, TransportProfile,
};

fn audio_header(seq: u16) -> AudioHeader {
    AudioHeader {
        track: TrackId(21),
        seq,
        timestamp: u32::from(seq) * 960,
        flags: AudioFlags::EMPTY,
        level: 35,
    }
}

fn video_header(frame_seq: u32, flags: VideoFlags) -> VideoStreamHeader {
    VideoStreamHeader {
        track: TrackId(300),
        frame: VideoFrameHeader {
            frame_seq,
            capture_ts_ms: frame_seq * 16,
            flags,
            layer: VideoLayer::BASE,
            codec: VideoCodecId::AV1,
            width: 2560,
            height: 1440,
        },
    }
}

// ---------------------------------------------------------------------------
// Datagrams
// ---------------------------------------------------------------------------

#[tokio::test]
async fn datagrams_round_trip_as_media_types() {
    let Pair {
        client, session, ..
    } = &established().await;
    let (client, server) = (&client.connection, &session.connection);

    // Audio, client to server.
    let opus = [0x5A; 60];
    client.send_audio(&audio_header(1), &opus).expect("queued");
    let received = soon(server.read_datagram()).await.expect("a datagram");
    let Ok(Datagram::Audio(audio)) = received.decode() else {
        panic!("an audio datagram");
    };
    assert_eq!(audio.header, audio_header(1));
    assert_eq!(audio.payload, &opus);

    // The server forwards the same bytes, without a copy.
    let forwarded = received.clone().into_bytes();
    assert_eq!(forwarded.as_ptr(), received.bytes().as_ptr());
    server.send_datagram(forwarded).expect("queued");
    let echoed = soon(client.read_datagram()).await.expect("a datagram");
    assert_eq!(echoed, received);

    // A keyframe request, server to client.
    let request = KeyframeRequest {
        track: TrackId(300),
        reason: KeyframeReason::NEW_VIEWER,
    };
    server.send_keyframe_request(request).expect("queued");
    let received = soon(client.read_datagram()).await.expect("a datagram");
    assert_eq!(received.decode(), Ok(Datagram::KeyframeRequest(request)));

    // A type this version does not know arrives and is the receiver's to
    // ignore; a datagram cut short is the receiver's to drop.
    client
        .send_datagram(Bytes::from_static(&[0x0F, 1, 2, 3]))
        .expect("queued");
    let received = soon(server.read_datagram()).await.expect("a datagram");
    assert_eq!(received.decode(), Ok(Datagram::Unknown(0x0F)));
    client
        .send_datagram(Bytes::from_static(&[0x01, 21, 0, 0]))
        .expect("queued");
    let received = soon(server.read_datagram()).await.expect("a datagram");
    assert_eq!(received.decode(), Err(DatagramError::Truncated));
}

#[tokio::test]
async fn datagrams_that_cannot_be_sent_are_refused_when_queued() {
    let Pair { client, .. } = &established().await;
    let client = &client.connection;

    // The largest audio datagram of the protocol fits a datagram of the
    // transport on any path.
    let max = client
        .max_datagram_len()
        .expect("the server takes datagrams");
    assert!(max >= AudioHeader::MAX_LEN + MAX_AUDIO_PAYLOAD_LEN, "{max}");
    client
        .send_audio(&audio_header(1), &[0; MAX_AUDIO_PAYLOAD_LEN])
        .expect("the longest payload");

    assert_eq!(
        client.send_audio(&audio_header(2), &[0; MAX_AUDIO_PAYLOAD_LEN + 1]),
        Err(SendDatagramError::Invalid(DatagramError::PayloadTooLong {
            len: MAX_AUDIO_PAYLOAD_LEN + 1
        }))
    );
    assert_eq!(
        client.send_datagram(Bytes::from(vec![0; max + 1])),
        Err(SendDatagramError::TooLarge)
    );
}

#[tokio::test]
async fn a_flooded_send_queue_drops_the_oldest_datagrams() {
    // Room for about a dozen datagrams of this size.
    const QUEUE: usize = 2048;
    const FLOOD: u16 = 400;
    let payload = [0xAB; 100];

    let Pair {
        client, session, ..
    } = &established_with(
        server_config(),
        ClientConfig {
            profile: TransportProfile {
                datagram_send_buffer: QUEUE,
                ..TransportProfile::default()
            },
            ..client_config()
        },
    )
    .await;
    let (client, server) = (&client.connection, &session.connection);
    assert!(client.datagram_send_buffer_space() <= QUEUE);

    // The whole flood is queued before the connection gets to send: this
    // test runs on one thread and does not yield in the loop.
    for seq in 0..FLOOD {
        client
            .send_audio(&audio_header(seq), &payload)
            .expect("queued; older datagrams make room");
    }
    assert!(client.datagram_send_buffer_space() < payload.len() + 64);

    // What arrives is the newest part of the flood, in order.
    let mut received = Vec::new();
    loop {
        let datagram = soon(server.read_datagram()).await.expect("a datagram");
        let Ok(Datagram::Audio(audio)) = datagram.decode() else {
            panic!("an audio datagram");
        };
        assert_eq!(audio.payload, &payload);
        received.push(audio.header.seq);
        if audio.header.seq == FLOOD - 1 {
            break;
        }
    }
    assert!(
        received.windows(2).all(|pair| pair[0] < pair[1]),
        "{received:?}"
    );
    let first = received[0];
    assert!(first > 0, "the oldest datagrams were dropped: {received:?}");
    // Every datagram from the first survivor on is there: the queue drops
    // from the old end only.
    assert_eq!(
        received,
        (first..FLOOD).collect::<Vec<_>>(),
        "a contiguous tail"
    );
    assert!(
        received.len() * payload.len() <= QUEUE,
        "{} datagrams survived a queue of {QUEUE} bytes",
        received.len()
    );
}

#[test]
fn the_default_send_queue_holds_about_200_ms_of_a_full_room() {
    // Eight speakers, 10 frames of 20 ms each, 320 bytes of Opus (128
    // kbit/s) behind a 13-byte header, and the 32 bytes the QUIC library
    // counts per queued datagram.
    let room = 8 * 10 * (320 + 13 + 32);
    assert!(DEFAULT_DATAGRAM_SEND_BUFFER >= room);
    assert!(DEFAULT_DATAGRAM_SEND_BUFFER < 2 * room);
    assert_eq!(
        TransportProfile::default().datagram_send_buffer,
        DEFAULT_DATAGRAM_SEND_BUFFER
    );
}

// ---------------------------------------------------------------------------
// Video frame streams
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_video_frame_travels_on_a_stream_of_its_own_and_is_forwarded_unchanged() {
    let Pair {
        client, session, ..
    } = &established().await;
    let (publisher, server) = (&client.connection, &session.connection);

    // Publisher to server: a keyframe in two writes.
    let header = video_header(1, VideoFlags::KEYFRAME);
    let payload = Bytes::from(vec![0xC3; 150_000]);
    let mut writer = soon(publisher.open_video_frame(&header))
        .await
        .expect("a stream opens");
    soon(writer.write(payload.slice(..100_000)))
        .await
        .expect("written");
    soon(writer.write(payload.slice(100_000..)))
        .await
        .expect("written");
    writer.finish().expect("finished once");

    let incoming = soon(server.accept_video_frame()).await.expect("a stream");
    let reader = soon(incoming.read_header()).await.expect("a video frame");
    assert_eq!(reader.header(), &header);
    let mut encoded = BytesMut::new();
    header.encode(&mut encoded);
    assert_eq!(reader.raw_header(), &encoded.freeze());
    let raw_header = reader.raw_header().clone();
    let keyframe = reader.header().frame.is_keyframe();
    let frame = soon(reader.read_payload()).await.expect("the whole frame");
    assert_eq!(frame, payload);

    // The transport tells the publisher when the frame has arrived: its
    // bytes are no longer outstanding.
    soon(writer.acknowledged()).await.expect("acknowledged");

    // Server to viewer: a new stream with the bytes as they came.
    let mut forward = soon(server.forward_video_frame(raw_header.clone(), keyframe))
        .await
        .expect("a stream opens");
    soon(forward.write(frame.clone())).await.expect("written");
    forward.finish().expect("finished once");
    let incoming = soon(publisher.accept_video_frame())
        .await
        .expect("a stream");
    let mut reader = soon(incoming.read_header()).await.expect("a video frame");
    assert_eq!(reader.header(), &header);
    assert_eq!(reader.raw_header(), &raw_header);
    let mut viewed = BytesMut::new();
    while let Some(chunk) = soon(reader.read_chunk()).await.expect("a chunk") {
        viewed.extend_from_slice(&chunk);
    }
    assert_eq!(viewed.freeze(), payload);
}

#[tokio::test]
async fn frames_on_separate_streams_do_not_wait_for_each_other() {
    let Pair {
        client, session, ..
    } = &established().await;
    let (publisher, server) = (&client.connection, &session.connection);

    // The first frame is opened and left unfinished; the second is whole.
    let mut slow = soon(publisher.open_video_frame(&video_header(1, VideoFlags::EMPTY)))
        .await
        .expect("a stream opens");
    soon(slow.write(Bytes::from_static(b"half of frame one")))
        .await
        .expect("written");
    let mut fast = soon(publisher.open_video_frame(&video_header(2, VideoFlags::KEYFRAME)))
        .await
        .expect("a stream opens");
    soon(fast.write(Bytes::from_static(b"frame two")))
        .await
        .expect("written");
    fast.finish().expect("finished once");

    let mut readers = Vec::new();
    for _ in 0..2 {
        let incoming = soon(server.accept_video_frame()).await.expect("a stream");
        readers.push(soon(incoming.read_header()).await.expect("a video frame"));
    }
    readers.sort_by_key(|reader| reader.header().frame.frame_seq);
    let second = readers.pop().expect("frame two");
    let first = readers.pop().expect("frame one");
    assert!(second.header().frame.is_keyframe());
    assert_eq!(
        soon(second.read_payload())
            .await
            .expect("frame two is whole"),
        &b"frame two"[..]
    );

    // The publisher gives up on the first frame: the server learns why.
    slow.reset(StreamResetCode::FrameDropped);
    assert_eq!(
        soon(first.read_payload()).await,
        Err(StreamError::Reset(StreamResetCode::FrameDropped))
    );
}

#[tokio::test]
async fn the_server_can_turn_a_frame_away_and_the_publisher_learns_the_code() {
    let Pair {
        client, session, ..
    } = &established().await;
    let (publisher, server) = (&client.connection, &session.connection);

    let mut writer = soon(publisher.open_video_frame(&video_header(1, VideoFlags::EMPTY)))
        .await
        .expect("a stream opens");
    soon(writer.write(Bytes::from(vec![0; 1000])))
        .await
        .expect("written");

    // The session does not publish that track: that is the server's call.
    let incoming = soon(server.accept_video_frame()).await.expect("a stream");
    let reader = soon(incoming.read_header()).await.expect("a video frame");
    assert_eq!(reader.header().track, TrackId(300));
    reader.reject(StreamResetCode::NotAllowed);

    assert_eq!(
        soon(writer.acknowledged()).await,
        Err(StreamError::Stopped(StreamResetCode::NotAllowed))
    );
    // The connection is none the worse.
    publisher
        .send_keyframe_request(KeyframeRequest {
            track: TrackId(1),
            reason: KeyframeReason::LOSS,
        })
        .expect("queued");
    soon(server.read_datagram()).await.expect("a datagram");
}

#[tokio::test]
async fn a_video_frame_stream_may_not_exceed_its_limit() {
    assert_eq!(MAX_VIDEO_FRAME_STREAM_LEN, 4 * 1024 * 1024);
    let limit = usize::try_from(MAX_VIDEO_FRAME_STREAM_LEN).expect("fits");

    // The writer refuses to send more than a frame stream may carry.
    let Pair { client, .. } = &established().await;
    let header = video_header(1, VideoFlags::KEYFRAME);
    let room = limit - header.encoded_len();
    let mut writer = soon(client.connection.open_video_frame(&header))
        .await
        .expect("a stream opens");
    assert_eq!(
        soon(writer.write(Bytes::from(vec![0; room + 1]))).await,
        Err(StreamError::TooLarge {
            limit: MAX_VIDEO_FRAME_STREAM_LEN
        })
    );

    // A sender that does not care is stopped by the reader.
    let server = TestServer::start();
    let task = server.serve(admit_everyone());
    let raw = raw::connect(server.address).await;
    let _control = raw::sign_in(&raw.connection, &key(USER)).await;
    let session = served(task).await.expect("the handshake succeeds");

    let mut send = soon(raw.connection.open_uni()).await.expect("a stream");
    let mut stream = BytesMut::new();
    header.encode(&mut stream);
    stream.resize(limit + 1, 0x77);
    let sending = tokio::spawn(async move {
        // The write fails once the reader has stopped the stream.
        let _ = send.write_all(&stream).await;
        send.stopped().await
    });

    let incoming = soon(session.connection.accept_video_frame())
        .await
        .expect("a stream");
    let reader = soon(incoming.read_header()).await.expect("a video frame");
    assert_eq!(
        soon(reader.read_payload()).await,
        Err(StreamError::TooLarge {
            limit: MAX_VIDEO_FRAME_STREAM_LEN
        })
    );
    let stopped = soon(sending).await.expect("no panic").expect("stopped");
    assert_eq!(
        stopped.map(quinn::VarInt::into_inner),
        Some(u64::from(StreamResetCode::TooLarge.code()))
    );
}

#[tokio::test]
async fn a_unidirectional_stream_that_is_no_video_frame_is_turned_away() {
    let server = TestServer::start();
    let task = server.serve(admit_everyone());
    let raw = raw::connect(server.address).await;
    let _control = raw::sign_in(&raw.connection, &key(USER)).await;
    let session = served(task).await.expect("the handshake succeeds");
    let connection = &session.connection;

    /// Opens a stream with the given first bytes, lets the server read its
    /// header, and returns the server's verdict and the code the sender was
    /// stopped with.
    async fn turned_away(
        raw: &quinn::Connection,
        connection: &parties_transport::Connection,
        start: &[u8],
        finish: bool,
    ) -> (IncomingStreamError, Option<u64>) {
        let mut send = soon(raw.open_uni()).await.expect("a stream");
        soon(send.write_all(start)).await.expect("written");
        if finish {
            send.finish().expect("finished once");
        }
        let incoming = soon(connection.accept_video_frame())
            .await
            .expect("a stream");
        let error = soon(incoming.read_header())
            .await
            .expect_err("not a video frame");
        let stopped = soon(send.stopped()).await.expect("the stream ends");
        (error, stopped.map(quinn::VarInt::into_inner))
    }

    // A type this version does not know.
    let (error, stopped) = turned_away(&raw.connection, connection, &[0x21, 1, 2, 3], false).await;
    assert_eq!(error, IncomingStreamError::UnknownType(0x21));
    assert_eq!(error.reset_code(), Some(StreamResetCode::UnknownStreamType));
    assert_eq!(stopped, Some(0x101));

    // A known type that is not a video frame stream.
    let (error, stopped) = turned_away(&raw.connection, connection, &[0x01, 1, 2, 3], false).await;
    assert_eq!(error, IncomingStreamError::NotAllowed(StreamType::Bulk));
    assert_eq!(stopped, Some(0x102));

    // A track id that does not fit 32 bits: an 8-byte integer of 2^32.
    let mut start = vec![0x10, 0xC0, 0, 0, 1, 0, 0, 0, 0];
    start.extend_from_slice(&[0; VideoFrameHeader::LEN]);
    let (error, stopped) = turned_away(&raw.connection, connection, &start, false).await;
    assert_eq!(error, IncomingStreamError::Malformed);
    assert_eq!(stopped, Some(0x105));

    // A stream that ends inside its header.
    let (error, _) = turned_away(&raw.connection, connection, &[0x10, 5, 0, 0], true).await;
    assert_eq!(error, IncomingStreamError::Malformed);

    // The connection has taken no harm: a proper frame still arrives.
    let header = video_header(9, VideoFlags::EMPTY);
    let mut send = soon(raw.connection.open_uni()).await.expect("a stream");
    let mut stream = BytesMut::new();
    header.encode(&mut stream);
    stream.extend_from_slice(b"payload");
    soon(send.write_all(&stream)).await.expect("written");
    send.finish().expect("finished once");
    let incoming = soon(connection.accept_video_frame())
        .await
        .expect("a stream");
    let reader = soon(incoming.read_header()).await.expect("a video frame");
    assert_eq!(reader.header(), &header);
    assert_eq!(
        soon(reader.read_payload()).await.expect("the frame"),
        &b"payload"[..]
    );
}

#[test]
fn keyframes_go_out_ahead_of_delta_frames_and_control_ahead_of_everything() {
    // Highest first: control, keyframes, delta frames, bulk requests, files.
    let order = [
        priority::CONTROL,
        priority::VIDEO_KEYFRAME,
        priority::VIDEO_DELTA,
        priority::BULK,
        priority::FILE,
    ];
    assert!(order.windows(2).all(|pair| pair[0] > pair[1]), "{order:?}");
    // A stream nobody set a priority on has the library's 0: a bulk request.
    assert_eq!(priority::BULK, 0);
    assert_eq!(priority::of(StreamType::Control), priority::CONTROL);
    assert_eq!(priority::of(StreamType::Bulk), priority::BULK);
    assert_eq!(priority::of(StreamType::VideoFrame), priority::VIDEO_DELTA);
    for file in [
        StreamType::Upload,
        StreamType::Download,
        StreamType::PictureUpload,
    ] {
        assert_eq!(priority::of(file), priority::FILE);
    }
}
