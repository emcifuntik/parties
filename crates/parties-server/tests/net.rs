//! The server over the loopback interface: real connections, real clients.

mod wire;

use core::time::Duration;
use std::sync::Arc;

use parties_identity::JoinCode;
use parties_proto::bytes::{Bytes, BytesMut};
use parties_proto::codes::{CloseCode, StreamResetCode};
use parties_proto::frame::FrameCodec;
use parties_proto::ids::TrackId;
use parties_proto::media::datagram::{
    AudioFlags, AudioHeader, Datagram, KeyframeReason, KeyframeRequest,
};
use parties_proto::media::video::{
    VideoCodecId, VideoFlags, VideoFrameHeader, VideoLayer, VideoStreamHeader,
};
use parties_proto::stream::StreamType;
use parties_proto::transfer;
use parties_proto::v2::{self, client_frame::Body, event, response::Payload};
use parties_transport::handshake::client::JoinCredential;
use parties_transport::{ConnectionLost, FrameReader, Refusal};
use wire::{
    Raw, TempDir, claim, code, file_bytes, sha512, sign_in, soon, start, test_limits, whole_code,
};

const OWNER: u8 = 1;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_join_code_admits_its_bearer_once_as_the_owner() {
    let dir = TempDir::new("claim");
    let server = start(dir.path(), test_limits());
    let secret = server
        .claim
        .clone()
        .expect("a new server has a join code for its owner");

    // A wrong secret is a wrong join credential.
    let wrong: JoinCode = "00000-00000".parse().expect("a secret");
    assert_ne!(wrong, secret);
    let refused = sign_in(&server, 9, Some(JoinCredential::Code(wrong))).await;
    assert_eq!(refused.err(), Some(Refusal::JoinRequired));

    let owner = claim(&server, OWNER).await;
    assert_eq!(
        owner.session.ready.owner_id,
        owner.me(),
        "the bearer owns the server"
    );

    // Spent: the same code admits nobody else, and makes nobody the owner.
    let again = sign_in(&server, 2, Some(JoinCredential::Code(secret))).await;
    assert_eq!(again.err(), Some(Refusal::JoinRequired));
    drop(owner);
    soon(server.server.shutdown()).await.expect("stopped");
}

/// A join code holds everything a new person needs: the address the host
/// configured, the port the server listens on, the server's key and the
/// secret. Nothing else is told to them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_join_code_names_the_server_it_was_made_by() {
    let dir = TempDir::new("whole");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, OWNER).await;
    let text = owner.create_code().await;

    let whole = whole_code(&text);
    assert_eq!(whole.host().to_string(), "127.0.0.1");
    assert_eq!(
        whole.port(),
        server.address.port(),
        "a public address without a port is the port the server listens on"
    );
    assert!(whole.key_hash().matches(&server.key.public_key()));
    assert!(whole.join_code().is_some());
    // As it is sent: in one piece, and in the format's one form.
    assert_eq!(whole.to_code().as_str(), text);
    assert!(text.len() <= parties_proto::limits::MAX_JOIN_CODE_TEXT_LEN);

    // The statistics page shows the host what its codes carry.
    let Some(Payload::FetchServerStats(stats)) = owner
        .ok(Body::FetchServerStats(v2::FetchServerStats {}))
        .await
    else {
        panic!("the statistics");
    };
    let host = stats.host.expect("the host's configuration");
    assert_eq!(host.public_address, "127.0.0.1");
    assert_eq!(host.public_port, u32::from(server.address.port()));
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_join_code_admits_and_events_reach_the_other_client_before_responses() {
    let dir = TempDir::new("code");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, OWNER).await;
    let text = owner.create_code().await;
    let general = owner.channel("general");

    assert_eq!(
        sign_in(&server, 2, None).await.err(),
        Some(Refusal::JoinRequired)
    );
    let mut friend = sign_in(&server, 2, Some(code(&text)))
        .await
        .expect("the code admits");
    let joined = owner
        .event(|event| matches!(event.body, Some(event::Body::MemberJoined(_))))
        .await;
    assert!(joined.seq > 0);

    let sent = owner
        .ok(Body::SendMessage(v2::SendMessage {
            channel_id: general,
            text: "hello".to_owned(),
            ..v2::SendMessage::default()
        }))
        .await;
    assert!(matches!(sent, Some(Payload::SendMessage(_))));
    // The sender saw the event before the response.
    assert!(
        owner
            .events
            .iter()
            .any(|event| matches!(event.body, Some(event::Body::MessageCreated(_))))
    );
    // The server's own notice of the join is a message too: wait for the
    // owner's.
    let owner_id = owner.me();
    let created = friend
        .event(|event| match &event.body {
            Some(event::Body::MessageCreated(created)) => created
                .message
                .as_ref()
                .is_some_and(|message| message.author_id == owner_id),
            _ => false,
        })
        .await;
    let Some(event::Body::MessageCreated(created)) = created.body else {
        unreachable!()
    };
    assert_eq!(created.message.expect("a message").text, "hello");

    // `LinkReport` is the connection's own answer, from the transport's
    // statistics.
    let Some(Payload::LinkReport(link)) = friend.ok(Body::LinkReport(v2::LinkReport {})).await
    else {
        panic!("a link report");
    };
    assert!(link.srtt_us > 0);
    assert!(link.loss_permille <= 1000);
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bulk_request_returns_its_pages() {
    let dir = TempDir::new("bulk");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, OWNER).await;
    let general = owner.channel("general");
    let session = parties_proto::ids::SessionId(owner.session_id());
    // Thirty messages straight into the world: the chat rate limit is not
    // what this test is about.
    server
        .server
        .with_world(move |world, now| {
            let mut outcome = parties_server::outcome::Outcome::default();
            for n in 0..30 {
                let handled = world.handle(
                    session,
                    v2::ClientFrame {
                        request_id: 1000 + n,
                        reason: String::new(),
                        body: Some(Body::SendMessage(v2::SendMessage {
                            channel_id: general,
                            text: format!("message {n}"),
                            ..v2::SendMessage::default()
                        })),
                    },
                    now,
                );
                outcome.events.extend(handled.outcome.events);
            }
            ((), outcome)
        })
        .await
        .expect("the world answers");

    let first = owner
        .bulk(Body::FetchHistory(v2::FetchHistory {
            channel_id: general,
            limit: 20,
            ..v2::FetchHistory::default()
        }))
        .await;
    let page = |frames: &[v2::Response]| -> Vec<v2::Message> {
        frames
            .iter()
            .filter_map(|frame| match &frame.payload {
                Some(Payload::FetchHistory(page)) => Some(page.messages.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    };
    let messages = page(&first);
    assert_eq!(messages.len(), 20);
    let oldest = messages
        .iter()
        .map(|message| message.id)
        .min()
        .expect("one");
    let second = owner
        .bulk(Body::FetchHistory(v2::FetchHistory {
            channel_id: general,
            limit: 20,
            anchor: Some(v2::fetch_history::Anchor::BeforeId(oldest)),
        }))
        .await;
    // The rest: the thirty, and the server's notice that the owner joined.
    let rest = page(&second);
    assert_eq!(rest.len(), 11);
    assert!(rest.iter().all(|message| message.id < oldest));
    soon(server.server.shutdown()).await.expect("stopped");
}

fn audio(track: u32, seq: u16) -> AudioHeader {
    AudioHeader {
        track: TrackId(track),
        seq,
        timestamp: u32::from(seq) * 960,
        flags: AudioFlags::default(),
        level: 30,
    }
}

/// Collects audio datagrams for `track` for a while.
async fn received_audio(raw: &Raw, track: u32, wait: Duration) -> usize {
    let mut count = 0;
    let deadline = tokio::time::Instant::now() + wait;
    while let Ok(Ok(datagram)) =
        tokio::time::timeout_at(deadline, raw.session.connection.read_datagram()).await
    {
        if let Ok(Datagram::Audio(audio)) = datagram.decode()
            && audio.header.track == TrackId(track)
        {
            count += 1;
        }
    }
    count
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn voice_reaches_the_room_only_and_never_from_a_server_muted_speaker() {
    let dir = TempDir::new("voice");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, OWNER).await;
    let text = owner.create_code().await;
    let mut speaker = sign_in(&server, 2, Some(code(&text)))
        .await
        .expect("admitted");
    let outsider = sign_in(&server, 3, Some(code(&text)))
        .await
        .expect("admitted");
    let room = owner.channel("General");
    owner.join_voice(room).await;
    speaker.join_voice(room).await;
    let track = speaker.publish(v2::TrackKind::Voice).await;

    let send = |speaker: &Raw, from: u16| {
        for seq in from..from + 20 {
            speaker
                .session
                .connection
                .send_audio(&audio(track, seq), &[1, 2, 3, 4])
                .expect("sent");
        }
    };
    send(&speaker, 0);
    let heard = received_audio(&owner, track, Duration::from_millis(500)).await;
    assert!(heard >= 15, "the room hears the speaker: {heard}");
    assert_eq!(
        received_audio(&outsider, track, Duration::from_millis(200)).await,
        0,
        "nobody outside the room does"
    );
    // Another session may not speak on that track.
    for seq in 0..10 {
        owner
            .session
            .connection
            .send_audio(&audio(track, seq), &[9])
            .expect("sent");
    }
    assert_eq!(
        received_audio(&speaker, track, Duration::from_millis(300)).await,
        0
    );

    owner
        .ok(Body::ServerMute(v2::ServerMute {
            user_id: speaker.me(),
            muted: true,
        }))
        .await;
    send(&speaker, 100);
    assert_eq!(
        received_audio(&owner, track, Duration::from_millis(500)).await,
        0,
        "a server-muted speaker is not forwarded"
    );
    assert!(server.server.probe().audio_dropped >= 20);
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_video_frame_is_forwarded_and_keyframe_requests_reach_the_publisher() {
    let dir = TempDir::new("video");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, OWNER).await;
    let text = owner.create_code().await;
    let mut viewer = sign_in(&server, 2, Some(code(&text)))
        .await
        .expect("admitted");
    let room = owner.channel("General");
    owner.join_voice(room).await;
    viewer.join_voice(room).await;
    let track = owner.publish(v2::TrackKind::Screen).await;
    viewer
        .ok(Body::Subscribe(v2::Subscribe {
            track_id: track,
            audio_only: false,
        }))
        .await;

    // A new viewer: the publisher is asked for a keyframe.
    let request = soon(async {
        loop {
            let datagram = owner
                .session
                .connection
                .read_datagram()
                .await
                .expect("open");
            if let Ok(Datagram::KeyframeRequest(request)) = datagram.decode() {
                return request;
            }
        }
    })
    .await;
    assert_eq!(request.track, TrackId(track));

    let header = VideoStreamHeader {
        track: TrackId(track),
        frame: VideoFrameHeader {
            frame_seq: 1,
            capture_ts_ms: 0,
            flags: VideoFlags::KEYFRAME,
            layer: VideoLayer::BASE,
            codec: VideoCodecId::AV1,
            width: 1280,
            height: 720,
        },
    };
    let payload = Bytes::from(file_bytes(50_000, 7));
    let mut writer = soon(owner.session.connection.open_video_frame(&header))
        .await
        .expect("a frame stream");
    soon(writer.write(payload.clone())).await.expect("written");
    writer.finish().expect("finished");

    let incoming = soon(viewer.session.connection.accept_video_frame())
        .await
        .expect("the frame is forwarded");
    let reader = soon(incoming.read_header()).await.expect("a header");
    assert_eq!(*reader.header(), header);
    let received = soon(reader.read_payload()).await.expect("the payload");
    assert_eq!(received, payload);

    // The viewer asks for a keyframe: after the cooldown the publisher is
    // asked.
    viewer
        .session
        .connection
        .send_keyframe_request(KeyframeRequest {
            track: TrackId(track),
            reason: KeyframeReason::LOSS,
        })
        .expect("sent");
    let again = soon(async {
        loop {
            let datagram = owner
                .session
                .connection
                .read_datagram()
                .await
                .expect("open");
            if let Ok(Datagram::KeyframeRequest(request)) = datagram.decode() {
                return request;
            }
        }
    })
    .await;
    assert_eq!(again.track, TrackId(track));
    assert!(server.server.probe().video_forwarded >= 1);
    soon(server.server.shutdown()).await.expect("stopped");
}

/// Begins an upload as `raw`; its token.
async fn begin_upload(raw: &mut Raw, channel: u64, data: &[u8], announced: u64) -> Vec<u8> {
    match raw
        .ok(Body::BeginUpload(v2::BeginUpload {
            channel_id: channel,
            name: "notes.bin".to_owned(),
            size: announced,
            media_type: "application/octet-stream".to_owned(),
            sha512: sha512(data),
            ..v2::BeginUpload::default()
        }))
        .await
    {
        Some(Payload::BeginUpload(result)) => result.token.to_vec(),
        other => panic!("an upload token: {other:?}"),
    }
}

/// Sends `data` as the preview of `track` on a picture upload stream,
/// announcing `announced` bytes; the reply of the server.
async fn send_preview(raw: &Raw, track: u32, announced: u32, data: &[u8]) -> v2::UploadReply {
    let (mut send, recv) = soon(
        raw.session
            .connection
            .open_stream(StreamType::PictureUpload),
    )
    .await
    .expect("a picture upload stream");
    let mut header = BytesMut::new();
    transfer::open(&transfer::preview_header(track, announced), &mut header).expect("a header");
    // `open` writes the stream type too; the stream has it already.
    let header = header.split_off(1);
    soon(send.write_all(&header)).await.expect("written");
    // A server that refuses the header stops the stream: what is written
    // after that goes nowhere.
    let _ = soon(send.write_all(data)).await;
    let _ = send.finish();
    let mut reader = FrameReader::<v2::UploadReply>::new(recv, FrameCodec::TRANSFER);
    soon(reader.next())
        .await
        .expect("a reply")
        .expect("a frame")
}

/// The status a refused upload was answered with.
#[track_caller]
fn refusal(reply: &v2::UploadReply) -> v2::StatusCode {
    match &reply.kind {
        Some(v2::upload_reply::Kind::Refused(status)) => {
            v2::StatusCode::try_from(status.code).expect("a status code")
        }
        other => panic!("a refusal: {other:?}"),
    }
}

/// A PNG as far as the server looks: the signature and a header chunk
/// with this size, `len` bytes in all.
fn preview_png(width: u32, height: u32, len: usize) -> Vec<u8> {
    let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
    data.extend_from_slice(&13_u32.to_be_bytes());
    data.extend_from_slice(b"IHDR");
    data.extend_from_slice(&width.to_be_bytes());
    data.extend_from_slice(&height.to_be_bytes());
    data.extend(file_bytes(len.saturating_sub(data.len()), 9));
    data.truncate(len);
    data
}

/// The preview picture of a stream, over real streams: its publisher
/// sends it on a picture upload stream, the members of the room learn of
/// it by an event, and who may watch fetches the bytes on a bulk stream.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_preview_of_a_stream_is_sent_announced_and_fetched() {
    let dir = TempDir::new("preview");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, OWNER).await;
    let text = owner.create_code().await;
    let mut viewer = sign_in(&server, 2, Some(code(&text)))
        .await
        .expect("admitted");
    let mut outsider = sign_in(&server, 3, Some(code(&text)))
        .await
        .expect("admitted");
    let room = owner.channel("General");
    owner.join_voice(room).await;
    viewer.join_voice(room).await;
    let track = owner.publish(v2::TrackKind::Screen).await;
    let fetch = || Body::FetchTrackPreview(v2::FetchTrackPreview { track_id: track });
    let page = |frames: Vec<v2::Response>| {
        let mut collector = parties_proto::bulk::BulkCollector::new(&v2::ClientFrame {
            request_id: 1,
            reason: String::new(),
            body: Some(Body::FetchTrackPreview(v2::FetchTrackPreview {
                track_id: track,
            })),
        })
        .expect("a bulk request");
        for frame in frames {
            collector.push(frame).expect("a frame of the page");
        }
        match collector.finish().expect("a result").payload {
            Some(Payload::FetchTrackPreview(page)) => {
                parties_proto::bulk::track_preview(page).expect("a page that keeps the rules")
            }
            other => panic!("the page of a preview: {other:?}"),
        }
    };

    // None yet.
    assert_eq!(page(viewer.bulk(fetch()).await), None);

    // What the server refuses before it reads a byte: a track of somebody
    // else, a track that does not exist, more bytes than a preview has.
    let picture = preview_png(640, 360, 150_000);
    let len = u32::try_from(picture.len()).expect("fits");
    let refused = send_preview(&viewer, track, len, &picture).await;
    assert_eq!(refusal(&refused), v2::StatusCode::NotFound);
    let refused = send_preview(&owner, track + 100, len, &picture).await;
    assert_eq!(refusal(&refused), v2::StatusCode::NotFound);
    let over = u32::try_from(parties_proto::limits::MAX_TRACK_PREVIEW_LEN + 1).expect("fits");
    let refused = send_preview(&owner, track, over, &picture).await;
    assert_eq!(refusal(&refused), v2::StatusCode::LimitExceeded);
    // And what it refuses once it has the bytes: no PNG, a PNG whose
    // header states a size over the limit, other bytes than announced.
    let refused = send_preview(&owner, track, 4000, &file_bytes(4000, 1)).await;
    assert_eq!(refusal(&refused), v2::StatusCode::Invalid);
    let huge = preview_png(3840, 2160, 4000);
    let refused = send_preview(&owner, track, 4000, &huge).await;
    assert_eq!(refusal(&refused), v2::StatusCode::LimitExceeded);
    let refused = send_preview(&owner, track, len - 1, &picture).await;
    assert_eq!(refusal(&refused), v2::StatusCode::Invalid);
    assert_eq!(page(viewer.bulk(fetch()).await), None, "nothing was kept");

    // The preview itself.
    let reply = send_preview(&owner, track, len, &picture).await;
    assert!(
        matches!(reply.kind, Some(v2::upload_reply::Kind::Completed(_))),
        "{reply:?}"
    );
    for client in [&mut owner, &mut viewer, &mut outsider] {
        let event = client
            .event(|event| matches!(event.body, Some(event::Body::TrackPreviewChanged(_))))
            .await;
        assert_eq!(
            event.body,
            Some(event::Body::TrackPreviewChanged(v2::TrackPreviewChanged {
                track_id: track,
                version: 1,
            }))
        );
    }
    let fetched = page(viewer.bulk(fetch()).await).expect("the preview");
    assert_eq!(
        (fetched.version, fetched.width, fetched.height),
        (1, 640, 360)
    );
    assert_eq!(&fetched.data[..], &picture[..]);

    // The next one at once is too soon.
    let refused = send_preview(&owner, track, len, &picture).await;
    assert_eq!(refusal(&refused), v2::StatusCode::RateLimited);
    match refused.kind {
        Some(v2::upload_reply::Kind::Refused(status)) => assert!(status.retry_after_ms > 0),
        other => panic!("a refusal: {other:?}"),
    }

    // Who may not watch the stream cannot fetch its preview: a member who
    // is in no room, and the publisher itself.
    let frames = outsider.bulk(fetch()).await;
    assert_eq!(frames.len(), 1);
    assert_eq!(
        frames[0].status.as_ref().map(|status| status.code),
        Some(v2::StatusCode::FailedPrecondition as i32)
    );
    let frames = owner.bulk(fetch()).await;
    assert_eq!(
        frames[0].status.as_ref().map(|status| status.code),
        Some(v2::StatusCode::Invalid as i32)
    );

    // The stream ends, and the preview with it.
    owner
        .ok(Body::UnpublishTrack(v2::UnpublishTrack { track_id: track }))
        .await;
    let frames = viewer.bulk(fetch()).await;
    assert_eq!(
        frames[0].status.as_ref().map(|status| status.code),
        Some(v2::StatusCode::NotFound as i32)
    );
    let refused = send_preview(&owner, track, len, &picture).await;
    assert_eq!(refusal(&refused), v2::StatusCode::NotFound);
    soon(server.server.shutdown()).await.expect("stopped");
}

/// Opens an upload stream and sends `data`, finishing when `finish`.
async fn upload(
    raw: &Raw,
    token: &[u8],
    resume: bool,
    data: &[u8],
    finish: bool,
) -> (
    FrameReader<v2::UploadReply>,
    parties_transport::SendStream,
    u64,
) {
    let (mut send, recv) = soon(raw.session.connection.open_stream(StreamType::Upload))
        .await
        .expect("an upload stream");
    let mut header = BytesMut::new();
    transfer::open(
        &v2::UploadHeader {
            token: Bytes::copy_from_slice(token),
            resume,
        },
        &mut header,
    )
    .expect("a header");
    // `open` writes the stream type too; the stream has it already.
    let header = header.split_off(1);
    soon(send.write_all(&header)).await.expect("written");
    let mut reader = FrameReader::<v2::UploadReply>::new(recv, FrameCodec::TRANSFER);
    let offset = match soon(reader.next())
        .await
        .expect("a reply")
        .expect("a frame")
        .kind
    {
        Some(v2::upload_reply::Kind::Accepted(accepted)) => accepted.offset,
        other => panic!("accepted: {other:?}"),
    };
    let from = usize::try_from(offset).expect("an offset");
    soon(send.write_all(&data[from.min(data.len())..]))
        .await
        .expect("written");
    if finish {
        send.finish().expect("finished");
    }
    (reader, send, offset)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_go_up_resume_and_come_down_with_their_hash() {
    let dir = TempDir::new("files");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, OWNER).await;
    let text = owner.create_code().await;
    let mut friend = sign_in(&server, 2, Some(code(&text)))
        .await
        .expect("admitted");
    let general = owner.channel("general");

    // An upload cut off halfway, then resumed.
    let data = file_bytes(300_000, 3);
    let token = begin_upload(&mut owner, general, &data, data.len() as u64).await;
    let (_reader, mut send, _) = upload(&owner, &token, false, &data[..120_000], false).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    send.reset(StreamResetCode::FrameDropped);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (mut reader, _send, offset) = upload(&owner, &token, true, &data, true).await;
    assert!(offset > 0 && offset <= 120_000, "resumed at {offset}");
    let attachment = match soon(reader.next())
        .await
        .expect("a reply")
        .expect("a frame")
        .kind
    {
        Some(v2::upload_reply::Kind::Completed(completed)) => completed.attachment.expect("one"),
        other => panic!("completed: {other:?}"),
    };
    owner
        .ok(Body::SendMessage(v2::SendMessage {
            channel_id: general,
            text: "a file".to_owned(),
            attachment_ids: vec![attachment.id],
            ..v2::SendMessage::default()
        }))
        .await;

    // The friend downloads it.
    let (mut send, mut recv) = soon(friend.session.connection.open_stream(StreamType::Download))
        .await
        .expect("a download stream");
    let mut header = BytesMut::new();
    transfer::open(
        &v2::DownloadHeader {
            attachment_id: attachment.id,
            offset: 0,
        },
        &mut header,
    )
    .expect("a header");
    soon(send.write_all(&header.split_off(1)))
        .await
        .expect("written");
    send.finish().expect("finished");
    // Read whole and then taken apart: the first bytes of the file may come
    // together with the reply.
    let whole = soon(recv.read_to_end(1 << 20)).await.expect("the bytes");
    let mut rest = BytesMut::from(&whole[..]);
    let accepted = match FrameCodec::TRANSFER
        .decode_message::<v2::DownloadReply>(&mut rest)
        .expect("a reply")
        .expect("a frame")
        .kind
    {
        Some(v2::download_reply::Kind::Accepted(accepted)) => accepted,
        other => panic!("accepted: {other:?}"),
    };
    assert_eq!(accepted.size, data.len() as u64);
    assert_eq!(accepted.sha512, sha512(&data));
    assert_eq!(sha512(&rest), sha512(&data));
    let _ = &mut friend;

    // A lie about the length: one byte more is refused at once.
    let short = file_bytes(1000, 4);
    let token = begin_upload(&mut owner, general, &short, 999).await;
    let (mut reader, _send, _) = upload(&owner, &token, false, &short, true).await;
    let refused = soon(reader.next()).await;
    assert!(
        matches!(
            refused,
            Ok(Some(v2::UploadReply {
                kind: Some(v2::upload_reply::Kind::Refused(_))
            })) | Err(_)
        ),
        "{refused:?}"
    );
    // A lie about the hash.
    let token = begin_upload(&mut owner, general, &short, short.len() as u64).await;
    let mut other = short.clone();
    other[10] ^= 1;
    let (mut reader, _send, _) = upload(&owner, &token, false, &other, true).await;
    let refused = soon(reader.next())
        .await
        .expect("a reply")
        .expect("a frame");
    assert!(matches!(
        refused.kind,
        Some(v2::upload_reply::Kind::Refused(_))
    ));
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn kick_and_ban_close_with_their_codes_and_a_banned_key_stays_out() {
    let dir = TempDir::new("moderation");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, OWNER).await;
    let text = owner.create_code().await;
    let kicked = sign_in(&server, 2, Some(code(&text)))
        .await
        .expect("admitted");
    let banned = sign_in(&server, 3, Some(code(&text)))
        .await
        .expect("admitted");

    owner
        .ok(Body::KickMember(v2::KickMember {
            user_id: kicked.me(),
        }))
        .await;
    assert_eq!(
        soon(kicked.session.connection.closed()).await,
        ConnectionLost::ClosedByPeer(CloseCode::Kicked)
    );
    owner
        .ok(Body::BanMember(v2::BanMember {
            user_id: banned.me(),
            ..v2::BanMember::default()
        }))
        .await;
    assert_eq!(
        soon(banned.session.connection.closed()).await,
        ConnectionLost::ClosedByPeer(CloseCode::Banned)
    );
    let again = sign_in(&server, 3, Some(code(&text))).await;
    assert!(matches!(again.err(), Some(Refusal::Banned { .. })));
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_keeps_members_channels_messages_and_files() {
    let dir = TempDir::new("restart");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, OWNER).await;
    let general = owner.channel("general");
    let data = file_bytes(10_000, 5);
    let token = begin_upload(&mut owner, general, &data, data.len() as u64).await;
    let (mut reader, _send, _) = upload(&owner, &token, false, &data, true).await;
    let attachment = match soon(reader.next())
        .await
        .expect("a reply")
        .expect("a frame")
        .kind
    {
        Some(v2::upload_reply::Kind::Completed(completed)) => completed.attachment.expect("one"),
        other => panic!("completed: {other:?}"),
    };
    owner
        .ok(Body::SendMessage(v2::SendMessage {
            channel_id: general,
            text: "still here".to_owned(),
            attachment_ids: vec![attachment.id],
            ..v2::SendMessage::default()
        }))
        .await;
    let owner_id = owner.me();
    drop(owner);
    let world = soon(server.server.shutdown()).await.expect("stopped");
    let key = Arc::clone(&server.key);
    drop(world);

    let server = wire::restart(
        dir.path(),
        wire::open_world(dir.path(), &key),
        key,
        test_limits(),
        wire::transport(),
        None,
    );
    let mut owner = sign_in(&server, OWNER, None)
        .await
        .expect("a member gets in");
    assert_eq!(owner.me(), owner_id);
    assert_eq!(owner.session.ready.owner_id, owner_id);
    assert_eq!(owner.channel("general"), general);
    let frames = owner
        .bulk(Body::FetchHistory(v2::FetchHistory {
            channel_id: general,
            limit: 10,
            ..v2::FetchHistory::default()
        }))
        .await;
    let found = frames.iter().any(|frame| match &frame.payload {
        Some(Payload::FetchHistory(page)) => page
            .messages
            .iter()
            .any(|message| message.text == "still here" && message.attachments.len() == 1),
        _ => false,
    });
    assert!(found, "the message and its attachment are kept");
    assert!(dir.path().join("files").exists());
    let stored = std::fs::read_dir(dir.path().join("files"))
        .expect("the file store")
        .filter_map(Result::ok)
        .any(|entry| entry.path().is_dir());
    assert!(stored, "the file is on disk");
    soon(server.server.shutdown()).await.expect("stopped");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_real_client_joins_with_a_join_code_alone() {
    use parties_core::{Connect, Engine, EngineConfig, HeadlessPlatform, ServerRef};
    use parties_identity::{JoinLink, PhraseV2};
    use parties_store::{IdentitySecret, Keystore, MemoryKeystore, NewKey, Store, Timestamp};
    use parties_transport::handshake::client::ClientInfo;

    let dir = TempDir::new("engine");
    let server = start(dir.path(), test_limits());
    let mut owner = claim(&server, OWNER).await;
    let text = owner.create_code().await;

    let keystore = Arc::new(MemoryKeystore::new());
    let mut store = Store::open_in_memory().expect("a database in memory");
    let phrase = PhraseV2::from_entropy(&[42; 16]).expect("a phrase");
    let secret = IdentitySecret::from_phrase(phrase);
    store
        .add_key(
            &*keystore,
            NewKey::Device {
                secret: &secret,
                label: "This device",
            },
            Timestamp::from_unix_millis(1_760_000_000_000),
        )
        .expect("the identity is stored");
    let keystore: Arc<dyn Keystore> = keystore;
    let platform = HeadlessPlatform::new(
        keystore,
        ClientInfo {
            name: "parties-server tests".to_owned(),
            version: "0".to_owned(),
            platform: "test".to_owned(),
        },
    );
    let engine = Engine::with_config(Arc::new(platform), store, EngineConfig::default())
        .expect("inside a runtime");
    // The code is all the client is given: no address, no key, no link.
    let whole = JoinLink::read(&text).expect("a join code");
    let connected = soon(engine.connect(ServerRef::link(&whole).expect("a code")))
        .await
        .expect("the server admits the client");
    let Connect::Connected(session) = connected else {
        panic!("a join code vouches for the key");
    };
    let joined = owner
        .event(|event| matches!(event.body, Some(event::Body::MemberJoined(_))))
        .await;
    assert!(joined.seq > 0);
    let room = owner.channel("General");
    soon(engine.request(
        session,
        v2::JoinVoice {
            channel_id: room,
            ..v2::JoinVoice::default()
        },
    ))
    .await
    .expect("the engine's request is answered");
    let created = owner
        .event(|event| matches!(event.body, Some(event::Body::VoiceStateUpdated(_))))
        .await;
    assert!(created.seq > joined.seq);
    soon(engine.disconnect(session)).await;
    soon(server.server.shutdown()).await.expect("stopped");
}
