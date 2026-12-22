//! What arrives over QUIC and in datagrams outside of it: everything
//! `parties-proto` parses.

use core::fmt::Debug;
use core::mem::discriminant;

use parties_proto::bulk::{self, BulkCollector};
use parties_proto::bytes::{Bytes, BytesMut};
use parties_proto::frame::{FrameCodec, FrameError, peek_frame};
use parties_proto::limits::{
    MAX_AUDIO_PAYLOAD_LEN, MAX_MESSAGE_CHARS_CEILING, MAX_PICTURE_LEN, MAX_READY_FRAMES,
    MAX_READY_ITEMS, MAX_TRACK_PREVIEW_LEN,
};
use parties_proto::media::{AudioDatagram, Datagram, VideoFrameHeader, VideoStreamHeader};
use parties_proto::prost::Message;
use parties_proto::query::{
    MAX_NAME_LEN, MIN_REQUEST_LEN, QueryReply, QueryRequest, SIGNATURE_LABEL, SIGNATURE_LEN,
};
use parties_proto::request::RequestKind;
use parties_proto::snapshot::ReadyAssembler;
use parties_proto::stream::StreamType;
use parties_proto::text::{self, TextError};
use parties_proto::transfer::{self, TransferProgress};
use parties_proto::v2::{
    BeginUpload, ClientFrame, ClientHandshake, DownloadHeader, DownloadReply, PictureUploadHeader,
    Ready, Response, ServerFrame, ServerHandshake, UploadHeader, UploadReply, client_frame,
    response, server_handshake,
};
use parties_proto::varint::VarInt;

use crate::alloc::bounded;
use crate::{Reached, Shape, Target};

const NO_WORDS: &[&[u8]] = &[];

/// The harnesses of this module.
pub const TARGETS: &[Target] = &[
    Target {
        name: "varint",
        run: varint,
        shape: Shape::Bytes,
        max_len: 24,
        inputs: 200_000,
        words: NO_WORDS,
    },
    Target {
        name: "frame",
        run: frame,
        shape: Shape::Bytes,
        max_len: 70_000,
        inputs: 40_000,
        words: &[
            &[0x80, 0x01, 0x00, 0x00],
            &[0x80, 0x01, 0x00, 0x01],
            &[0x50, 0x00],
        ],
    },
    Target {
        name: "client_frame",
        run: client_frame,
        shape: Shape::Protobuf,
        max_len: 65_536,
        inputs: 20_000,
        words: NO_WORDS,
    },
    Target {
        name: "server_frame",
        run: server_frame,
        shape: Shape::Protobuf,
        max_len: 65_536,
        inputs: 10_000,
        words: NO_WORDS,
    },
    Target {
        name: "client_handshake",
        run: client_handshake,
        shape: Shape::Protobuf,
        max_len: 4096,
        inputs: 40_000,
        words: NO_WORDS,
    },
    Target {
        name: "server_handshake",
        run: server_handshake,
        shape: Shape::Protobuf,
        max_len: 65_536,
        inputs: 4_000,
        words: NO_WORDS,
    },
    Target {
        name: "bulk_answer",
        run: bulk_answer,
        shape: Shape::Bytes,
        max_len: 140_000,
        inputs: 10_000,
        words: NO_WORDS,
    },
    Target {
        name: "transfer_header",
        run: transfer_header,
        shape: Shape::Protobuf,
        max_len: 4096,
        inputs: 40_000,
        words: NO_WORDS,
    },
    Target {
        name: "datagram",
        run: datagram,
        shape: Shape::Bytes,
        max_len: 1500,
        inputs: 100_000,
        words: NO_WORDS,
    },
    Target {
        name: "video_header",
        run: video_header,
        shape: Shape::Bytes,
        max_len: 64,
        inputs: 200_000,
        words: NO_WORDS,
    },
    Target {
        name: "server_query",
        run: server_query,
        shape: Shape::Bytes,
        max_len: 2100,
        inputs: 80_000,
        words: &[b"\xc0PARTYQ2", b"PQR2"],
    },
    Target {
        name: "text_rules",
        run: text_rules,
        shape: Shape::Text,
        max_len: 9000,
        inputs: 10_000,
        words: &[
            b"image/png",
            "\u{1f468}\u{200d}\u{1f469}".as_bytes(),
            b"../",
            b"CON",
        ],
    },
];

/// Memory a decoder may hold for an input of `len` bytes.
///
/// A repeated message costs two bytes on the wire when it is empty and the
/// size of its struct in memory, so the factor is large; what counts is
/// that it is a factor. The frames of the protocol bound `len`: 64 KiB,
/// 4 KiB before a peer is authenticated.
const fn room(len: usize, factor: usize) -> usize {
    1024 + len * factor
}

/// The factor for what a server sends: two bytes can be an empty chat
/// message, whose struct has 240 bytes, and a vector that grows holds its
/// old and its new memory at once, three times as much as it needs at the
/// worst. A frame of 64 KiB, the longest, comes to 12 MB for a moment.
///
/// What a client sends has no such lists: 40 is enough there, 3 MB.
const FROM_SERVER: usize = 400;

/// Decodes `data` as `M` within `factor` times its length, and checks that
/// what was read survives being written and read again.
fn message<M>(data: &[u8], factor: usize) -> Option<M>
where
    M: Message + Default + PartialEq + Debug,
{
    let input = Bytes::copy_from_slice(data);
    let message = bounded(room(data.len(), factor), || M::decode(input)).ok()?;
    let written = message.encode_to_vec();
    assert_eq!(written.len(), message.encoded_len());
    let again = M::decode(written.as_slice()).expect("what was written can be read");
    assert_eq!(again, message, "a message changed on its way");
    assert_eq!(again.encode_to_vec(), written, "one message, two encodings");
    Some(message)
}

fn varint(data: &[u8]) -> Reached {
    let decoded = VarInt::decode(data);
    let mut rest = data;
    let streamed = VarInt::decode_buf(&mut rest);
    match decoded {
        Ok((value, used)) => {
            assert!(used <= data.len() && used <= VarInt::MAX_LEN);
            assert_eq!(streamed, Ok(value), "the two readers disagree");
            assert_eq!(rest.len(), data.len() - used);
            let (bytes, len) = value.to_bytes();
            // A longer spelling than needed is allowed, a shorter is not
            // possible.
            assert!(len <= used);
            assert_eq!(VarInt::decode(&bytes[..len]), Ok((value, len)));
            let kind = StreamType::decode(data);
            if let Ok(Some((kind, at))) = kind {
                assert_eq!(at, used);
                assert_eq!(u64::from(kind.code()), value.get());
            }
            Reached::at((used, len, kind.is_ok()))
        }
        Err(incomplete) => {
            assert!(streamed.is_err());
            assert_eq!(incomplete.available, data.len());
            assert!(incomplete.needed > data.len());
            Reached::at(("short", incomplete.needed))
        }
    }
}

fn frame(data: &[u8]) -> Reached {
    let mut reached = Vec::new();
    for codec in [
        FrameCodec::CONTROL_PRE_AUTH,
        FrameCodec::CONTROL,
        FrameCodec::BULK,
        FrameCodec::TRANSFER,
    ] {
        let mut stream = BytesMut::from(data);
        let peeked = peek_frame(data, codec.max_len());
        // The announced length alone must not reserve anything.
        let decoded = bounded(1024, || codec.decode(&mut stream));
        match &decoded {
            Ok(Some(body)) => {
                let (prefix, len) = peeked
                    .expect("peeking agrees")
                    .expect("peeking sees the frame");
                assert_eq!(len, body.len());
                assert!(len <= codec.max_len());
                assert_eq!(&data[prefix..prefix + len], &body[..]);
                assert_eq!(&stream[..], &data[prefix + len..]);
                let mut written = BytesMut::new();
                codec
                    .encode_bytes(body, &mut written)
                    .expect("a frame that fits");
                assert_eq!(
                    codec.decode(&mut written).expect("readable"),
                    Some(body.clone())
                );
                assert!(written.is_empty());
                reached.push(1_u8);
            }
            Ok(None) => {
                assert_eq!(&stream[..], data, "an incomplete frame was consumed");
                reached.push(2);
            }
            Err(FrameError::TooLong { .. }) => reached.push(3),
            Err(FrameError::Malformed(_)) => panic!("no message was decoded"),
        }
    }
    Reached::at(reached)
}

fn client_frame(data: &[u8]) -> Reached {
    let Some(frame) = message::<ClientFrame>(data, 40) else {
        return Reached::at("malformed");
    };
    let Some(body) = &frame.body else {
        return Reached::at("empty");
    };
    let collector = BulkCollector::new(&frame);
    if let Ok(collector) = &collector {
        assert!(collector.max_entries() > 0);
        assert!(!collector.has_failed());
    }
    if let client_frame::Body::BeginUpload(request) = body {
        let _ = transfer::check_begin_upload(request, 1 << 30);
    }
    Reached::at((RequestKind::of(body) as u32, collector.is_ok()))
}

fn server_frame(data: &[u8]) -> Reached {
    let Some(frame) = message::<ServerFrame>(data, FROM_SERVER) else {
        return Reached::at("malformed");
    };
    Reached::at(frame.kind.as_ref().map(discriminant))
}

fn client_handshake(data: &[u8]) -> Reached {
    let Some(frame) = message::<ClientHandshake>(data, 40) else {
        return Reached::at("malformed");
    };
    Reached::at(frame.kind.as_ref().map(discriminant))
}

fn server_handshake(data: &[u8]) -> Reached {
    let Some(frame) = message::<ServerHandshake>(data, FROM_SERVER) else {
        return Reached::at("malformed");
    };
    let place = frame.kind.as_ref().map(discriminant);
    let Some(server_handshake::Kind::Ready(ready)) = frame.kind else {
        return Reached::at(place);
    };
    // The same part again and again, as a hostile server would send it: the
    // assembler ends it by its number of frames or of items.
    let mut assembler = ReadyAssembler::new();
    let more = Ready {
        more: true,
        ..ready
    };
    let mut pushed = 0;
    let ended = loop {
        pushed += 1;
        assert!(pushed <= MAX_READY_FRAMES + 1, "a snapshot without an end");
        let last = pushed == 3 && data.len().is_multiple_of(2);
        let part = Ready {
            more: !last,
            ..more.clone()
        };
        match assembler.push(part) {
            Ok(None) => {}
            Ok(Some(whole)) => {
                let items = whole.roles.len()
                    + whole.channels.len()
                    + whole.members.len()
                    + whole.tracks.len();
                assert!(items <= MAX_READY_ITEMS);
                break true;
            }
            Err(_) => break false,
        }
    };
    Reached::at((place, ended, pushed))
}

/// The frames of a bulk stream. The first byte says which request they
/// answer; then each frame has its length in two bytes.
fn bulk_answer(data: &[u8]) -> Reached {
    use client_frame::Body;
    use parties_proto::v2;
    let Some((&kind, mut rest)) = data.split_first() else {
        return Reached::at("nothing");
    };
    let hash = Bytes::from_static(&[1; 64]);
    let pictures = v2::FetchPicture {
        sha512: vec![hash; usize::from(kind >> 4) + 1],
    };
    let body = match kind % 9 {
        0 => Body::FetchHistory(v2::FetchHistory::default()),
        1 => Body::SearchMessages(v2::SearchMessages::default()),
        2 => Body::FetchPins(v2::FetchPins::default()),
        3 => Body::ListMembers(v2::ListMembers::default()),
        4 => Body::ListBans(v2::ListBans::default()),
        5 => Body::ListJoinCodes(v2::ListJoinCodes::default()),
        6 => Body::FetchAuditLog(v2::FetchAuditLog::default()),
        7 => Body::FetchPicture(pictures.clone()),
        _ => Body::FetchTrackPreview(v2::FetchTrackPreview::default()),
    };
    let request = ClientFrame {
        request_id: 1,
        body: Some(body),
        ..ClientFrame::default()
    };
    let Ok(mut collector) = BulkCollector::new(&request) else {
        return Reached::at("no such request");
    };
    let mut frames = 0_u32;
    while let Some((len, after)) = rest.split_first_chunk::<2>() {
        let len = usize::from(u16::from_be_bytes(*len)).min(after.len());
        let (frame, after) = after.split_at(len);
        rest = after;
        let Some(mut answer) = message::<Response>(frame, FROM_SERVER) else {
            return Reached::at("malformed");
        };
        answer.request_id = 1;
        if let Err(error) = collector.push(answer) {
            return Reached::at((kind % 9, discriminant(&error)));
        }
        frames += 1;
    }
    let Ok(answer) = collector.finish() else {
        return Reached::at("no frame");
    };
    match answer.payload {
        Some(response::Payload::FetchPicture(page)) => {
            let read = bounded(room(data.len(), 4) + MAX_PICTURE_LEN, || {
                bulk::pictures(&pictures, page)
            });
            if let Ok(read) = &read {
                assert_eq!(read.len(), pictures.sha512.len());
                for (index, picture) in (0..).zip(read) {
                    let Some(picture) = picture else { continue };
                    assert!((1..=MAX_PICTURE_LEN).contains(&picture.data.len()));
                    let parts = bulk::picture_parts(index, picture.format, &picture.data);
                    let whole: Vec<u8> = parts.iter().flat_map(|part| part.data.to_vec()).collect();
                    assert_eq!(whole, picture.data);
                }
            }
            Reached::at((
                "pictures",
                frames.min(4),
                read.err().map(|e| discriminant(&e)),
            ))
        }
        Some(response::Payload::FetchTrackPreview(page)) => {
            let read = bounded(room(data.len(), 4) + MAX_TRACK_PREVIEW_LEN, || {
                bulk::track_preview(page.clone())
            });
            if let Ok(Some(preview)) = &read {
                assert!(parties_proto::preview::dimensions_allowed(
                    preview.width,
                    preview.height
                ));
                assert_eq!(
                    bulk::track_preview_page(
                        preview.version,
                        preview.width,
                        preview.height,
                        &preview.data
                    ),
                    page,
                    "a preview has one page"
                );
            }
            Reached::at(("preview", read.err().map(|e| discriminant(&e))))
        }
        Some(page) => {
            // What was put together can be sent again.
            let split = bulk::split(1, page);
            Reached::at((kind % 9, frames.min(4), split.is_ok()))
        }
        None => Reached::at("failed"),
    }
}

fn transfer_header(data: &[u8]) -> Reached {
    let mut reached = Vec::new();
    if let Some(header) = message::<UploadHeader>(data, 40) {
        reached.push(transfer::upload_token(&header).is_ok());
    }
    if let Some(request) = message::<BeginUpload>(data, 40) {
        let checked = transfer::check_begin_upload(&request, 1 << 30);
        // An empty file is a file.
        if checked.is_ok() {
            assert!(request.size <= 1 << 30);
        }
        reached.push(checked.is_ok());
    }
    if let Some(header) = message::<PictureUploadHeader>(data, 40) {
        let picture = transfer::check_picture_header(&header);
        let preview = transfer::check_preview_header(&header);
        if picture.is_ok() {
            assert!((1..=MAX_PICTURE_LEN).contains(&(header.size as usize)));
        }
        if preview.is_ok() {
            assert!((1..=MAX_TRACK_PREVIEW_LEN).contains(&(header.size as usize)));
        }
        reached.push(picture.is_ok());
        reached.push(preview.is_ok());
    }
    if let Some(header) = message::<DownloadHeader>(data, 40)
        && let Ok(mut progress) = TransferProgress::new(1 << 20, header.offset)
    {
        assert_eq!(progress.transferred() + progress.remaining(), 1 << 20);
        while !progress.is_complete() {
            let chunk = progress.next_chunk_len();
            assert!(chunk > 0, "a transfer that does not advance");
            progress.advance(chunk).expect("the chunk it asked for");
        }
        assert!(progress.finish().is_ok());
        assert!(progress.advance(1).is_err());
        reached.push(true);
    }
    let _ = message::<UploadReply>(data, 40);
    let _ = message::<DownloadReply>(data, 40);
    Reached::at(reached)
}

fn datagram(data: &[u8]) -> Reached {
    match bounded(0, || Datagram::decode(data)) {
        Ok(Datagram::Audio(audio)) => {
            assert!(audio.payload.len() <= MAX_AUDIO_PAYLOAD_LEN);
            assert!(audio.header.level_dbov() <= 127);
            let mut written = Vec::new();
            audio.encode(&mut written).expect("a payload that fits");
            let Ok(Datagram::Audio(again)) = Datagram::decode(&written) else {
                panic!("a voice packet became something else");
            };
            assert_eq!(again, audio);
            // What the server forwards is the datagram with another track:
            // the payload must stay in place.
            let forwarded = AudioDatagram {
                header: audio.header,
                payload: again.payload,
            };
            assert_eq!(forwarded, audio);
            Reached::at((
                "audio",
                audio.header.flags.bits(),
                data.len() - written.len(),
            ))
        }
        Ok(Datagram::KeyframeRequest(request)) => {
            let mut written = Vec::new();
            request.encode(&mut written);
            assert_eq!(written.len(), request.encoded_len());
            assert_eq!(
                Datagram::decode(&written),
                Ok(Datagram::KeyframeRequest(request))
            );
            Reached::at(("keyframe", request.reason.0.min(4)))
        }
        Ok(Datagram::Unknown(kind)) => {
            assert_eq!(data.first(), Some(&kind));
            Reached::at("unknown")
        }
        Err(error) => Reached::at(discriminant(&error)),
    }
}

fn video_header(data: &[u8]) -> Reached {
    if let Some(bytes) = data.first_chunk::<{ VideoFrameHeader::LEN }>() {
        let header = VideoFrameHeader::from_bytes(bytes);
        assert_eq!(VideoFrameHeader::from_bytes(&header.to_bytes()), header);
    }
    match VideoStreamHeader::decode(data) {
        Ok(Some((header, used))) => {
            assert!(used <= data.len() && used <= VideoStreamHeader::MAX_LEN + VarInt::MAX_LEN);
            let mut written = Vec::new();
            header.encode(&mut written);
            assert_eq!(written.len(), header.encoded_len());
            assert_eq!(
                VideoStreamHeader::decode(&written),
                Ok(Some((header, written.len())))
            );
            // The server reads the type and the rest apart.
            let (_, kind) = VarInt::decode(data).expect("the type was read");
            assert_eq!(
                VideoStreamHeader::decode_after_type(&data[kind..]),
                Ok(Some((header, used - kind)))
            );
            Reached::at((used, header.frame.codec.known().is_some()))
        }
        Ok(None) => {
            assert!(data.len() < VideoStreamHeader::MAX_LEN + VarInt::MAX_LEN);
            Reached::at("short")
        }
        Err(error) => Reached::at(discriminant(&error)),
    }
}

fn server_query(data: &[u8]) -> Reached {
    let request = QueryRequest::decode(data);
    if let Ok(request) = &request {
        assert!(data.len() >= MIN_REQUEST_LEN);
        assert_eq!(QueryRequest::decode(&request.encode()), Ok(*request));
    }
    let reply = bounded(MAX_NAME_LEN, || QueryReply::decode(data));
    if let Ok(reply) = &reply {
        // The signature covers the bytes as they came, known or not.
        let covered = &data[4..data.len() - SIGNATURE_LEN];
        let signed = reply.signed_bytes();
        assert_eq!(
            signed.strip_prefix(SIGNATURE_LABEL),
            Some(&[&[0], covered].concat()[..])
        );
        let written = reply
            .info
            .encode_reply(reply.token, &reply.signature)
            .expect("a name that fits");
        assert!(written.len() <= MIN_REQUEST_LEN);
        let again = QueryReply::decode(&written).expect("readable");
        assert_eq!((&again.info, again.token), (&reply.info, reply.token));
    }
    Reached::at((
        request.err().map(|e| discriminant(&e)),
        reply.err().map(|e| discriminant(&e)),
    ))
}

fn text_rules(data: &[u8]) -> Reached {
    let Ok(input) = core::str::from_utf8(data) else {
        return Reached::at("not text");
    };
    type Rule = fn(&str) -> Result<String, TextError>;
    let rules: [Rule; 9] = [
        |text| text::display_name(text).map(Into::into),
        |text| text::nickname(text).map(|name| name.map(Into::into).unwrap_or_default()),
        |text| text::channel_name(text).map(Into::into),
        |text| text::topic(text).map(Into::into),
        |text| text::description(text).map(Into::into),
        |text| text::reason(text).map(Into::into),
        |text| text::label(text).map(Into::into),
        |text| text::search_query(text).map(Into::into),
        |text| text::file_name(text).map(Into::into),
    ];
    let mut reached = Vec::new();
    for rule in rules {
        let Ok(clean) = rule(input) else {
            reached.push(0_u8);
            continue;
        };
        // The clean text is its own clean text: the client checks a name
        // the server cleaned by cleaning it again
        // (`parties-core/src/chat/validate.rs`).
        assert_eq!(rule(&clean).as_ref(), Ok(&clean), "cleaning twice differs");
        assert!(!clean.chars().any(text::is_forbidden_in_names));
        assert_eq!(clean.trim(), clean);
        reached.push(if clean == input { 1 } else { 2 });
    }
    if let Ok(name) = text::file_name(input) {
        assert!(!name.contains(['/', '\\', '\0']) && !name.is_empty());
    }
    reached.push(u8::from(
        text::message(input, MAX_MESSAGE_CHARS_CEILING, 0).is_ok(),
    ));
    reached.push(u8::from(text::reaction_emoji(input).is_ok()));
    reached.push(u8::from(text::media_type(input).is_ok()));
    Reached::at(reached)
}
