//! File transfer streams (section 7): an attachment from `BeginUpload` to
//! the message that names it, an upload that is cut off and resumes, a
//! download from an offset, a profile picture, and what is refused. There
//! is no network here: a stream is two byte buffers.

mod common;

use bytes::{Bytes, BytesMut};
use common::fixtures;
use common::hex;
use parties_proto::codes::StreamResetCode;
use parties_proto::frame::{FrameCodec, FrameError};
use parties_proto::limits::{
    CONTENT_HASH_LEN, MAX_FILE_STREAMS, MAX_PICTURE_LEN, MAX_TRACK_PREVIEW_LEN,
    MAX_TRANSFER_FRAME_LEN, TRANSFER_CHUNK_LEN, UPLOAD_TOKEN_LEN,
};
use parties_proto::prost::Message as _;
use parties_proto::stream::{StreamType, priority};
use parties_proto::transfer::{self, TransferError, TransferHeader, TransferProgress};
use parties_proto::v2::{
    Attachment, BeginUpload, BeginUploadResult, ClientFrame, DownloadAccepted, DownloadHeader,
    DownloadReply, Message, MessageResult, PictureFormat, PictureUploadHeader, Response,
    SendMessage, Status, StatusCode, UploadAccepted, UploadCompleted, UploadHeader, UploadReply,
    client_frame, download_reply, response, upload_reply,
};

/// A stand-in for the hash of `data`: this crate does not hash, and the
/// test needs only a value that both sides compute the same way.
fn stand_in_hash(data: &[u8]) -> Bytes {
    let mut state = [0u8; CONTENT_HASH_LEN];
    for (index, byte) in data.iter().enumerate() {
        let slot = index % CONTENT_HASH_LEN;
        state[slot] = state[slot].rotate_left(3) ^ byte ^ index.to_le_bytes()[0];
    }
    Bytes::copy_from_slice(&state)
}

fn file(len: usize) -> Vec<u8> {
    (0..len)
        .map(|index| (index * 31 + index / 251).to_le_bytes()[0])
        .collect()
}

/// Reads the type and the header frame a transfer stream starts with.
fn read_opening<H: TransferHeader>(stream: &mut BytesMut) -> H {
    let (stream_type, len) = StreamType::decode(stream)
        .expect("a known type")
        .expect("the type has arrived");
    assert_eq!(stream_type, H::STREAM_TYPE);
    assert!(!stream_type.allowed_before_authentication());
    assert_eq!(priority::of(stream_type), priority::FILE);
    let _ = stream.split_to(len);
    FrameCodec::TRANSFER
        .decode_message(stream)
        .expect("a well-formed header")
        .expect("a complete header")
}

fn reply<M: parties_proto::prost::Message + Default>(stream: &mut BytesMut) -> M {
    FrameCodec::TRANSFER
        .decode_message(stream)
        .expect("a well-formed reply")
        .expect("a complete reply")
}

/// The receiving side of the bytes of a file: it takes what a read gives
/// it, never more than the file has left.
fn receive(progress: &mut TransferProgress, stored: &mut Vec<u8>, stream: &mut BytesMut) {
    while !stream.is_empty() {
        let read = stream.len().min(TRANSFER_CHUNK_LEN);
        progress.advance(read).expect("within the announced size");
        stored.extend_from_slice(&stream.split_to(read));
    }
}

#[test]
fn an_attachment_is_announced_uploaded_resumed_sent_and_downloaded() {
    let content = file(200_000);
    let hash = stand_in_hash(&content);
    let channel = fixtures::general_channel();
    let control = FrameCodec::CONTROL;

    // --- BeginUpload on the control stream. ---
    let begin = BeginUpload {
        channel_id: channel,
        name: "boss-fight.png".to_owned(),
        size: content.len() as u64,
        media_type: "image/png".to_owned(),
        sha512: hash.clone(),
        width: 2560,
        height: 1440,
    };
    // The member's upload limit is 50 MiB.
    transfer::check_begin_upload(&begin, 50 * 1024 * 1024).expect("within the limit");
    let mut to_server = BytesMut::new();
    control
        .encode(
            &ClientFrame {
                request_id: 1,
                reason: String::new(),
                body: Some(client_frame::Body::BeginUpload(begin.clone())),
            },
            &mut to_server,
        )
        .expect("fits");
    let announced: ClientFrame = control
        .decode_message(&mut to_server)
        .expect("well-formed")
        .expect("complete");
    assert_eq!(
        announced.body,
        Some(client_frame::Body::BeginUpload(begin.clone()))
    );
    let mut to_client = BytesMut::new();
    control
        .encode(
            &Response {
                request_id: announced.request_id,
                status: None,
                payload: Some(response::Payload::BeginUpload(BeginUploadResult {
                    token: (100..116).collect(),
                })),
            },
            &mut to_client,
        )
        .expect("fits");
    let granted: Response = control
        .decode_message(&mut to_client)
        .expect("well-formed")
        .expect("complete");
    let Some(response::Payload::BeginUpload(BeginUploadResult { token })) = granted.payload else {
        panic!("the result of BeginUpload");
    };
    assert_eq!(token.len(), UPLOAD_TOKEN_LEN);

    // --- First attempt: header, then the bytes at once. ---
    let mut up = BytesMut::new();
    let mut down = BytesMut::new();
    let header = UploadHeader {
        token: token.clone(),
        resume: false,
    };
    transfer::open(&header, &mut up).expect("the header fits");
    // The connection breaks after 70,000 bytes.
    up.extend_from_slice(&content[..70_000]);

    let received: UploadHeader = read_opening(&mut up);
    assert_eq!(
        transfer::upload_token(&received),
        Ok(<[u8; 16]>::try_from(&token[..]).expect("16"))
    );
    assert!(!received.resume);
    FrameCodec::TRANSFER
        .encode(&UploadReply::from(UploadAccepted { offset: 0 }), &mut down)
        .expect("fits");
    let mut stored = Vec::new();
    let mut progress = TransferProgress::new(begin.size, 0).expect("from the start");
    receive(&mut progress, &mut stored, &mut up);
    // The stream ended early: what arrived is not the file. The server
    // keeps it, because the upload may resume.
    assert_eq!(
        progress.finish(),
        Err(TransferError::Truncated {
            transferred: 70_000,
            size: 200_000
        })
    );
    let held = progress.transferred();

    // --- Second attempt, on a new stream: resume. ---
    let mut up = BytesMut::new();
    let mut down = BytesMut::new();
    let header = UploadHeader {
        token: token.clone(),
        resume: true,
    };
    transfer::open(&header, &mut up).expect("the header fits");
    let received: UploadHeader = read_opening(&mut up);
    assert!(received.resume);
    assert!(up.is_empty(), "a resuming client waits for the offset");
    FrameCodec::TRANSFER
        .encode(
            &UploadReply::from(UploadAccepted { offset: held }),
            &mut down,
        )
        .expect("fits");

    let Some(upload_reply::Kind::Accepted(accepted)) = reply::<UploadReply>(&mut down).kind else {
        panic!("the upload is accepted");
    };
    assert_eq!(accepted.offset, 70_000);
    // The client sends the rest, a chunk at a time.
    let mut sending = TransferProgress::new(begin.size, accepted.offset).expect("within the file");
    let mut writes = 0;
    while !sending.is_complete() {
        let start = usize::try_from(sending.transferred()).expect("fits");
        let chunk = sending.next_chunk_len();
        assert!(chunk <= TRANSFER_CHUNK_LEN);
        up.extend_from_slice(&content[start..start + chunk]);
        sending.advance(chunk).expect("within the file");
        writes += 1;
    }
    assert_eq!(writes, 2, "130,000 bytes in chunks of 64 KiB");
    assert_eq!(sending.finish(), Ok(()));

    let mut progress = TransferProgress::new(begin.size, held).expect("within the file");
    receive(&mut progress, &mut stored, &mut up);
    assert_eq!(progress.finish(), Ok(()));
    assert_eq!(stored, content);
    // The server checks what it holds against the announced hash, finds
    // the media type in the content, and stores the file.
    assert_eq!(stand_in_hash(&stored), begin.sha512);
    let attachment = Attachment {
        id: fixtures::id(179, 900),
        name: begin.name.clone(),
        size: begin.size,
        media_type: "image/png".to_owned(),
        sha512: begin.sha512.clone(),
        width: begin.width,
        height: begin.height,
    };
    FrameCodec::TRANSFER
        .encode(
            &UploadReply::from(UploadCompleted {
                attachment: Some(attachment.clone()),
            }),
            &mut down,
        )
        .expect("fits");
    let Some(upload_reply::Kind::Completed(completed)) = reply::<UploadReply>(&mut down).kind
    else {
        panic!("the upload is complete");
    };
    assert_eq!(completed.attachment, Some(attachment.clone()));
    assert!(down.is_empty());

    // --- The message names the finished attachment. ---
    let send = SendMessage {
        channel_id: channel,
        text: "look at this".to_owned(),
        attachment_ids: vec![attachment.id],
        ..SendMessage::default()
    };
    let sent = Response {
        request_id: 2,
        status: None,
        payload: Some(response::Payload::SendMessage(MessageResult {
            message: Some(Message {
                id: fixtures::message_id(0, 1),
                channel_id: send.channel_id,
                author_id: fixtures::member_id(fixtures::ME),
                text: send.text.clone(),
                attachments: vec![attachment.clone()],
                ..Message::default()
            }),
            former_members: Vec::new(),
        })),
    };
    let decoded = Response::decode(sent.encode_to_vec().as_slice()).expect("decodes");
    let Some(response::Payload::SendMessage(result)) = decoded.payload else {
        panic!("the result of SendMessage");
    };
    let message = result.message.expect("the message");
    assert_eq!(message.attachments, core::slice::from_ref(&attachment));
    assert_eq!(send.attachment_ids, [message.attachments[0].id]);

    // --- Another member downloads it, the second half first. ---
    let mut up = BytesMut::new();
    let mut down = BytesMut::new();
    transfer::open(
        &DownloadHeader {
            attachment_id: attachment.id,
            offset: 100_000,
        },
        &mut up,
    )
    .expect("the header fits");
    let asked: DownloadHeader = read_opening(&mut up);
    assert!(up.is_empty(), "a download stream carries nothing else");
    assert_eq!(asked.attachment_id, attachment.id);
    let mut serving = TransferProgress::new(attachment.size, asked.offset).expect("within");
    FrameCodec::TRANSFER
        .encode(
            &DownloadReply::from(DownloadAccepted {
                size: attachment.size,
                offset: asked.offset,
                sha512: attachment.sha512.clone(),
            }),
            &mut down,
        )
        .expect("fits");
    while !serving.is_complete() {
        let start = usize::try_from(serving.transferred()).expect("fits");
        let chunk = serving.next_chunk_len();
        down.extend_from_slice(&stored[start..start + chunk]);
        serving.advance(chunk).expect("within the file");
    }

    let Some(download_reply::Kind::Accepted(accepted)) = reply::<DownloadReply>(&mut down).kind
    else {
        panic!("the download is accepted");
    };
    assert_eq!((accepted.size, accepted.offset), (200_000, 100_000));
    assert_eq!(accepted.sha512, attachment.sha512);
    // The client already holds the first half, from an earlier attempt.
    let mut local = content[..100_000].to_vec();
    let mut receiving = TransferProgress::new(accepted.size, accepted.offset).expect("within");
    receive(&mut receiving, &mut local, &mut down);
    assert_eq!(receiving.finish(), Ok(()));
    // It checks the whole file against the hash of the attachment record.
    assert_eq!(stand_in_hash(&local), attachment.sha512);
    assert_eq!(local, content);
}

#[test]
fn a_profile_picture_is_uploaded_when_the_server_wants_it() {
    let picture = file(90_000);
    let header = PictureUploadHeader {
        sha512: stand_in_hash(&picture),
        format: PictureFormat::Jpeg.into(),
        size: 90_000,
        preview_track_id: 0,
    };
    let mut up = BytesMut::new();
    let mut down = BytesMut::new();
    transfer::open(&header, &mut up).expect("the header fits");
    up.extend_from_slice(&picture);

    let received: PictureUploadHeader = read_opening(&mut up);
    assert_eq!(
        transfer::check_picture_header(&received),
        Ok(PictureFormat::Jpeg)
    );
    let mut progress = TransferProgress::new(u64::from(received.size), 0).expect("from the start");
    let mut stored = Vec::new();
    receive(&mut progress, &mut stored, &mut up);
    assert_eq!(progress.finish(), Ok(()));
    assert_eq!(stand_in_hash(&stored), received.sha512);
    // One reply: the picture is stored. It names no attachment.
    FrameCodec::TRANSFER
        .encode(&UploadReply::from(UploadCompleted::default()), &mut down)
        .expect("fits");
    assert_eq!(
        reply::<UploadReply>(&mut down).kind,
        Some(upload_reply::Kind::Completed(UploadCompleted {
            attachment: None
        }))
    );
}

#[test]
fn transfer_headers_golden_bytes() {
    let mut stream = BytesMut::new();
    transfer::open(
        &UploadHeader {
            token: (0..16).collect(),
            resume: true,
        },
        &mut stream,
    )
    .expect("fits");
    // Stream type 0x02, a frame of 20 bytes: token = 1, resume = 2.
    assert_eq!(
        &stream[..],
        hex("02 14 0a 10 00 01 02 03 04 05 06 07 08 09 0a 0b 0c 0d 0e 0f 10 01")
    );

    let mut stream = BytesMut::new();
    transfer::open(
        &DownloadHeader {
            attachment_id: 300,
            offset: 1000,
        },
        &mut stream,
    )
    .expect("fits");
    // Stream type 0x03: attachment_id = 1, offset = 2.
    assert_eq!(&stream[..], hex("03 06 08 ac 02 10 e8 07"));

    let mut stream = BytesMut::new();
    transfer::open(
        &PictureUploadHeader {
            sha512: Bytes::from_static(&[0xEE; 2]),
            format: PictureFormat::Png.into(),
            size: 300,
            preview_track_id: 0,
        },
        &mut stream,
    )
    .expect("fits");
    // Stream type 0x04: sha512 = 1, format = 2, size = 3.
    assert_eq!(&stream[..], hex("04 09 0a 02 ee ee 10 02 18 ac 02"));

    // A whole download with offset 0 is an empty header: one zero byte.
    let mut stream = BytesMut::new();
    transfer::open(&DownloadHeader::default(), &mut stream).expect("fits");
    assert_eq!(&stream[..], hex("03 00"));

    let refused = UploadReply {
        kind: Some(upload_reply::Kind::Refused(Status {
            code: StatusCode::NotFound.into(),
            ..Status::default()
        })),
    };
    // refused = 3; Status.code = 2.
    assert_eq!(refused.encode_to_vec(), hex("1a 02 08 02"));
    let accepted = UploadReply::from(UploadAccepted { offset: 70_000 });
    assert_eq!(accepted.encode_to_vec(), hex("0a 04 08 f0 a2 04"));
}

#[test]
fn a_transfer_is_refused_with_a_reply_or_a_reset() {
    // A token that is not one.
    let short = UploadHeader {
        token: Bytes::from_static(&[1; 15]),
        resume: false,
    };
    let error = transfer::upload_token(&short).expect_err("15 bytes");
    assert_eq!(error, TransferError::BadToken { len: 15 });
    assert_eq!(error.reset_code(), StreamResetCode::Malformed);

    // An unknown token: the server answers with a reply and stops the
    // client.
    let refused = UploadReply {
        kind: Some(upload_reply::Kind::Refused(Status {
            code: StatusCode::NotFound.into(),
            ..Status::default()
        })),
    };
    let mut down = BytesMut::new();
    FrameCodec::TRANSFER
        .encode(&refused, &mut down)
        .expect("fits");
    let Some(upload_reply::Kind::Refused(status)) = reply::<UploadReply>(&mut down).kind else {
        panic!("refused");
    };
    assert_eq!(status.code(), StatusCode::NotFound);

    // A download from behind the end of the file.
    let error = TransferProgress::new(1000, 1001).expect_err("behind the end");
    assert_eq!(
        error,
        TransferError::OffsetBeyondEnd {
            offset: 1001,
            size: 1000
        }
    );
    assert_eq!(error.status_code(), StatusCode::Invalid);
    // Asking for nothing is allowed: the client holds the whole file.
    let nothing = TransferProgress::new(1000, 1000).expect("at the end");
    assert!(nothing.is_complete());
    assert_eq!(nothing.next_chunk_len(), 0);

    // BeginUpload: a hash of the wrong length, a file over the limit.
    let begin = BeginUpload {
        size: 10,
        sha512: Bytes::from_static(&[0; 32]),
        ..BeginUpload::default()
    };
    assert_eq!(
        transfer::check_begin_upload(&begin, 100),
        Err(TransferError::BadHash { len: 32 })
    );
    let begin = BeginUpload {
        size: 101,
        sha512: Bytes::from_static(&[0; 64]),
        ..BeginUpload::default()
    };
    let error = transfer::check_begin_upload(&begin, 100).expect_err("over the limit");
    assert_eq!(
        error,
        TransferError::BadSize {
            size: 101,
            max: 100
        }
    );
    assert_eq!(error.status_code(), StatusCode::LimitExceeded);
    // An empty file is a file.
    let empty = BeginUpload {
        size: 0,
        sha512: Bytes::from_static(&[0; 64]),
        ..BeginUpload::default()
    };
    assert_eq!(transfer::check_begin_upload(&empty, 100), Ok(()));
    let done = TransferProgress::new(0, 0).expect("empty");
    assert_eq!(done.finish(), Ok(()));

    // Four file streams at most are open per connection; a fifth is reset
    // with LIMIT_EXCEEDED.
    assert_eq!(MAX_FILE_STREAMS, 4);
}

#[test]
fn one_byte_more_than_announced_is_refused_as_it_arrives() {
    let mut progress = TransferProgress::new(100_000, 0).expect("from the start");
    assert_eq!(progress.advance(TRANSFER_CHUNK_LEN), Ok(()));
    assert_eq!(progress.remaining(), 100_000 - 65_536);
    assert_eq!(progress.next_chunk_len(), 34_464);
    // The read that crosses the announced size is refused whole: nothing of
    // it is counted, and the receiver resets the stream.
    let error = progress.advance(34_465).expect_err("one byte too many");
    assert_eq!(error, TransferError::Overrun { size: 100_000 });
    assert_eq!(error.reset_code(), StreamResetCode::TooLarge);
    assert_eq!(progress.transferred(), 65_536);
    assert_eq!(progress.advance(34_464), Ok(()));
    assert!(progress.is_complete());
    assert_eq!(
        progress.advance(1),
        Err(TransferError::Overrun { size: 100_000 })
    );
    assert_eq!(progress.advance(0), Ok(()));
    assert_eq!(progress.size(), 100_000);

    // The largest sizes do not overflow.
    let mut huge = TransferProgress::new(u64::MAX, u64::MAX - 5).expect("near the end");
    assert_eq!(huge.next_chunk_len(), 5);
    assert_eq!(
        huge.advance(usize::MAX),
        Err(TransferError::Overrun { size: u64::MAX })
    );
    assert_eq!(huge.advance(5), Ok(()));
    assert_eq!(huge.finish(), Ok(()));
}

#[test]
fn a_picture_header_is_checked_before_a_byte_is_kept() {
    let good = PictureUploadHeader {
        sha512: Bytes::from_static(&[7; 64]),
        format: PictureFormat::Png.into(),
        size: 131_072,
        preview_track_id: 0,
    };
    assert_eq!(MAX_PICTURE_LEN, 131_072);
    assert_eq!(
        transfer::check_picture_header(&good),
        Ok(PictureFormat::Png)
    );

    let with = |change: fn(&mut PictureUploadHeader)| {
        let mut header = good.clone();
        change(&mut header);
        transfer::check_picture_header(&header)
    };
    assert_eq!(
        with(|header| header.size = 131_073),
        Err(TransferError::BadSize {
            size: 131_073,
            max: 131_072
        })
    );
    assert_eq!(
        with(|header| header.size = 0),
        Err(TransferError::BadSize {
            size: 0,
            max: 131_072
        })
    );
    assert_eq!(
        with(|header| header.format = 0),
        Err(TransferError::UnknownFormat { format: 0 })
    );
    assert_eq!(
        with(|header| header.format = 77),
        Err(TransferError::UnknownFormat { format: 77 })
    );
    assert_eq!(
        with(|header| header.sha512 = Bytes::new()),
        Err(TransferError::BadHash { len: 0 })
    );
}

#[test]
fn the_header_of_a_preview_is_checked_before_a_byte_is_kept() {
    // The preview of track 9: a PNG, no hash, nobody asked for it.
    let good = transfer::preview_header(9, 200_000);
    assert!(transfer::is_preview(&good));
    assert_eq!(transfer::check_preview_header(&good), Ok(9));
    // A profile picture is none.
    assert!(!transfer::is_preview(&PictureUploadHeader {
        sha512: Bytes::from_static(&[7; 64]),
        format: PictureFormat::Png.into(),
        size: 100,
        preview_track_id: 0,
    }));

    let mut stream = BytesMut::new();
    transfer::open(&transfer::preview_header(9, 300), &mut stream).expect("fits");
    // Stream type 0x04: format = 2, size = 3, preview_track_id = 4.
    assert_eq!(&stream[..], hex("04 07 10 02 18 ac 02 20 09"));

    let with = |change: fn(&mut PictureUploadHeader)| {
        let mut header = good.clone();
        change(&mut header);
        transfer::check_preview_header(&header)
    };
    let max = u64::try_from(MAX_TRACK_PREVIEW_LEN).expect("fits");
    assert_eq!(
        with(|header| header.size = u32::try_from(MAX_TRACK_PREVIEW_LEN).expect("fits")),
        Ok(9)
    );
    let over = with(|header| header.size = u32::try_from(MAX_TRACK_PREVIEW_LEN + 1).expect("fits"));
    assert_eq!(over, Err(TransferError::BadSize { size: max + 1, max }));
    assert_eq!(
        over.expect_err("over the limit").status_code(),
        StatusCode::LimitExceeded
    );
    assert_eq!(
        with(|header| header.size = 0),
        Err(TransferError::BadSize { size: 0, max })
    );
    // A preview is a PNG and nothing else.
    assert_eq!(
        with(|header| header.format = PictureFormat::Jpeg.into()),
        Err(TransferError::UnknownFormat { format: 1 })
    );
    assert_eq!(
        with(|header| header.format = 0),
        Err(TransferError::UnknownFormat { format: 0 })
    );
    assert_eq!(
        with(|header| header.sha512 = Bytes::from_static(&[7; 64])),
        Err(TransferError::BadHash { len: 64 })
    );
}

#[test]
fn a_header_over_the_frame_limit_is_not_written() {
    assert_eq!(MAX_TRANSFER_FRAME_LEN, 4096);
    assert_eq!(FrameCodec::TRANSFER.max_len(), 4096);
    let mut stream = BytesMut::from(&b"before"[..]);
    let oversized = UploadHeader {
        token: Bytes::from(vec![0; 5000]),
        resume: false,
    };
    assert!(matches!(
        transfer::open(&oversized, &mut stream),
        Err(FrameError::TooLong { max: 4096, .. })
    ));
    assert_eq!(&stream[..], b"before", "not even the stream type");

    // A receiver refuses such a header on its length prefix alone.
    let mut received = BytesMut::from(&hex("02 50 01")[..]);
    let _ = received.split_to(1);
    assert!(matches!(
        FrameCodec::TRANSFER.decode_message::<UploadHeader>(&mut received),
        Err(FrameError::TooLong {
            len: 4097,
            max: 4096
        })
    ));
}
