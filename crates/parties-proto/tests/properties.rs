//! Property tests for everything that reads bytes from the network:
//!
//! - a decoder never panics, whatever the input, and never reads past it;
//! - encoding and then decoding gives back what was encoded;
//! - what a decoder accepted, encoded again, decodes to the same value.

mod common;

use bytes::{Buf, Bytes, BytesMut};
use common::strategies::{
    audio_header, bulk_page, bulk_request, client_frame, config, history_page, keyframe_request,
    ready, server_frame, track_id, varint_value, video_frame_header, video_stream_header,
};
use parties_proto::bulk::{self, BulkCollector, BulkSplitError};
use parties_proto::frame::{FrameCodec, FrameError, peek_frame};
use parties_proto::ids::TimeSortableId;
use parties_proto::limits::{
    MAX_AUDIO_PAYLOAD_LEN, MAX_PICTURE_LEN, MAX_READY_FRAMES, PICTURE_PART_LEN,
};
use parties_proto::media::{
    AudioDatagram, Datagram, DatagramError, VideoFrameHeader, VideoStreamHeader,
};
use parties_proto::prost::Message;
use parties_proto::query::{self, QueryError, QueryFlags, QueryInfo, QueryReply, QueryRequest};
use parties_proto::snapshot::{ReadyAssembler, ReadyFrames, SnapshotSplitError};
use parties_proto::stream::StreamType;
use parties_proto::text::{self, TextError};
use parties_proto::transfer::{self, TransferProgress};
use parties_proto::v2::{
    ClientFrame, ClientHandshake, DownloadHeader, DownloadReply, FetchPicture, PictureFormat,
    PicturePage, PicturePart, PictureUploadHeader, Ready, Response, ServerFrame, ServerHandshake,
    Status, UploadHeader, UploadReply, response, server_frame, server_handshake,
};
use parties_proto::varint::VarInt;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::Index;

const REGRESSIONS: &str = "tests/regressions/properties.txt";

/// Decodes `bytes` as `M`. When that works, the message encodes to
/// something that decodes to the same message again.
fn decode_is_stable<M: Message + Default + PartialEq>(bytes: &[u8]) -> Result<(), TestCaseError> {
    if let Ok(message) = M::decode(bytes) {
        let again = M::decode(message.encode_to_vec().as_slice());
        prop_assert!(
            again.as_ref() == Ok(&message),
            "re-encoding changed the message"
        );
    }
    Ok(())
}

/// Cuts `bytes` into the reads a receiver might see: `cuts` picks where.
fn reads<'a>(bytes: &'a [u8], cuts: &[Index]) -> Vec<&'a [u8]> {
    let mut positions: Vec<usize> = cuts.iter().map(|cut| cut.index(bytes.len() + 1)).collect();
    positions.push(bytes.len());
    positions.sort_unstable();
    let mut start = 0;
    positions
        .into_iter()
        .map(|end| {
            let read = &bytes[start..end];
            start = end;
            read
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Variable-length integers and stream types
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(config(1024, REGRESSIONS))]

    #[test]
    fn a_varint_round_trips(value in varint_value(), trailing in vec(any::<u8>(), 0..4)) {
        let varint = VarInt::new(value).expect("in range");
        let mut encoded = Vec::new();
        varint.encode(&mut encoded);
        prop_assert_eq!(encoded.len(), varint.encoded_len());
        prop_assert_eq!(VarInt::len_from_first_byte(encoded[0]), encoded.len());
        let (array, len) = varint.to_bytes();
        prop_assert_eq!(&array[..len], &encoded[..]);

        // What follows the integer does not change it.
        let len = encoded.len();
        encoded.extend_from_slice(&trailing);
        prop_assert_eq!(VarInt::decode(&encoded), Ok((varint, len)));
        let mut buffer = &encoded[..];
        prop_assert_eq!(VarInt::decode_buf(&mut buffer), Ok(varint));
        prop_assert_eq!(buffer, &trailing[..]);

        // Every shorter input is incomplete, not a different value.
        for cut in 0..len {
            prop_assert!(VarInt::decode(&encoded[..cut]).is_err());
        }
    }

    #[test]
    fn a_varint_is_never_out_of_range(value in (1_u64 << 62)..) {
        prop_assert!(VarInt::new(value).is_err());
    }

    #[test]
    fn decoding_a_varint_never_panics(bytes in vec(any::<u8>(), 0..12)) {
        let from_slice = VarInt::decode(&bytes);
        if let Ok((value, len)) = from_slice {
            prop_assert!(len <= bytes.len());
            prop_assert!([1, 2, 4, 8].contains(&len));
            prop_assert!(value <= VarInt::MAX);
            // The shortest form of the value decodes to the same value.
            let mut shortest = Vec::new();
            value.encode(&mut shortest);
            prop_assert!(shortest.len() <= len);
            prop_assert_eq!(VarInt::decode(&shortest), Ok((value, shortest.len())));
        }
        // The two decoders agree, and the buffer moves only on success.
        let mut buffer = &bytes[..];
        let from_buffer = VarInt::decode_buf(&mut buffer);
        prop_assert_eq!(from_buffer, from_slice.map(|(value, _)| value));
        let consumed = bytes.len() - buffer.remaining();
        prop_assert_eq!(consumed, from_slice.map_or(0, |(_, len)| len));
    }

    #[test]
    fn decoding_a_stream_type_never_panics(bytes in vec(any::<u8>(), 0..12)) {
        match StreamType::decode(&bytes) {
            Ok(Some((stream_type, len))) => {
                prop_assert!(len <= bytes.len());
                let (code, _) = VarInt::decode(&bytes).expect("it decoded");
                prop_assert_eq!(u64::from(stream_type.code()), code.get());
            }
            Ok(None) => prop_assert!(VarInt::decode(&bytes).is_err()),
            Err(unknown) => prop_assert!(StreamType::from_code(unknown.0).is_err()),
        }
    }
}

// ---------------------------------------------------------------------------
// Media plane
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(config(1024, REGRESSIONS))]

    #[test]
    fn an_audio_datagram_round_trips(
        header in audio_header(),
        payload in vec(any::<u8>(), 0..=MAX_AUDIO_PAYLOAD_LEN),
    ) {
        let audio = AudioDatagram { header, payload: &payload };
        let mut encoded = Vec::new();
        prop_assert_eq!(audio.encode(&mut encoded), Ok(()));
        prop_assert_eq!(encoded.len(), header.encoded_len() + payload.len());
        prop_assert_eq!(Datagram::decode(&encoded), Ok(Datagram::Audio(audio)));

        // The header alone, with the payload written behind it, is the same
        // datagram.
        let mut by_parts = Vec::new();
        header.encode(&mut by_parts);
        by_parts.extend_from_slice(&payload);
        prop_assert_eq!(by_parts, encoded);
    }

    #[test]
    fn an_audio_payload_over_the_limit_is_refused(
        header in audio_header(),
        extra in 1_usize..64,
    ) {
        let payload = vec![0; MAX_AUDIO_PAYLOAD_LEN + extra];
        let len = payload.len();
        let audio = AudioDatagram { header, payload: &payload };
        let mut encoded = Vec::new();
        prop_assert_eq!(audio.encode(&mut encoded), Err(DatagramError::PayloadTooLong { len }));
        prop_assert!(encoded.is_empty());

        header.encode(&mut encoded);
        encoded.extend_from_slice(&payload);
        prop_assert_eq!(Datagram::decode(&encoded), Err(DatagramError::PayloadTooLong { len }));
    }

    #[test]
    fn a_keyframe_request_round_trips(
        request in keyframe_request(),
        trailing in vec(any::<u8>(), 0..8),
    ) {
        let mut encoded = Vec::new();
        request.encode(&mut encoded);
        prop_assert_eq!(encoded.len(), request.encoded_len());
        // Bytes a later version appends are ignored.
        encoded.extend_from_slice(&trailing);
        prop_assert_eq!(Datagram::decode(&encoded), Ok(Datagram::KeyframeRequest(request)));
    }

    #[test]
    fn decoding_a_datagram_never_panics(bytes in vec(any::<u8>(), 0..1100)) {
        match Datagram::decode(&bytes) {
            Ok(Datagram::Audio(audio)) => {
                prop_assert!(audio.payload.len() <= MAX_AUDIO_PAYLOAD_LEN);
                // The payload is the tail of the input, not a copy.
                let tail = &bytes[bytes.len() - audio.payload.len()..];
                prop_assert_eq!(audio.payload.as_ptr(), tail.as_ptr());
                // What was accepted encodes to something that decodes to
                // the same datagram.
                let mut again = Vec::new();
                prop_assert_eq!(audio.encode(&mut again), Ok(()));
                prop_assert_eq!(Datagram::decode(&again), Ok(Datagram::Audio(audio)));
            }
            Ok(Datagram::KeyframeRequest(request)) => {
                let mut again = Vec::new();
                request.encode(&mut again);
                prop_assert_eq!(Datagram::decode(&again), Ok(Datagram::KeyframeRequest(request)));
            }
            Ok(Datagram::Unknown(datagram_type)) => {
                prop_assert_eq!(datagram_type, bytes[0]);
                prop_assert!(!(1..=2).contains(&datagram_type));
            }
            Err(DatagramError::Empty) => prop_assert!(bytes.is_empty()),
            Err(_) => prop_assert!((1..=2).contains(&bytes[0])),
        }
    }

    #[test]
    fn decoding_a_datagram_of_a_known_type_never_panics(
        datagram_type in 1_u8..=2,
        body in vec(any::<u8>(), 0..40),
    ) {
        // Random bytes rarely start with a known type; these always do.
        let mut bytes = vec![datagram_type];
        bytes.extend_from_slice(&body);
        let _ = Datagram::decode(&bytes);
    }

    #[test]
    fn any_16_bytes_are_a_video_frame_header(bytes in any::<[u8; 16]>()) {
        let header = VideoFrameHeader::from_bytes(&bytes);
        // Encoding clears what is reserved and keeps everything else.
        let encoded = header.to_bytes();
        prop_assert_eq!(VideoFrameHeader::from_bytes(&encoded), header);
        prop_assert_eq!(encoded[11], 0, "the reserved byte");
        prop_assert_eq!(encoded[8], bytes[8] & 0b111, "the flags");
        for index in (0..16).filter(|index| ![8, 11].contains(index)) {
            prop_assert_eq!(encoded[index], bytes[index], "byte {}", index);
        }
    }

    #[test]
    fn a_video_frame_header_round_trips(header in video_frame_header()) {
        prop_assert_eq!(VideoFrameHeader::from_bytes(&header.to_bytes()), header);
    }

    #[test]
    fn a_video_stream_header_round_trips(
        header in video_stream_header(),
        payload in vec(any::<u8>(), 0..64),
    ) {
        let mut stream = Vec::new();
        header.encode(&mut stream);
        let header_len = stream.len();
        prop_assert_eq!(header_len, header.encoded_len());
        prop_assert!(header_len <= VideoStreamHeader::MAX_LEN);
        stream.extend_from_slice(&payload);

        prop_assert_eq!(VideoStreamHeader::decode(&stream), Ok(Some((header, header_len))));
        prop_assert_eq!(&stream[header_len..], &payload[..]);
        prop_assert_eq!(
            VideoStreamHeader::decode_after_type(&stream[1..]),
            Ok(Some((header, header_len - 1)))
        );
        // Until the header is complete, the decoder asks for more.
        for cut in 0..header_len {
            prop_assert_eq!(VideoStreamHeader::decode(&stream[..cut]), Ok(None));
        }
    }

    #[test]
    fn decoding_a_video_stream_header_never_panics(
        bytes in vec(any::<u8>(), 0..48),
        track in track_id(),
    ) {
        if let Ok(Some((header, len))) = VideoStreamHeader::decode(&bytes) {
            prop_assert!(len <= bytes.len());
            let mut again = Vec::new();
            header.encode(&mut again);
            prop_assert_eq!(VideoStreamHeader::decode(&again), Ok(Some((header, again.len()))));
        }
        if let Ok(Some((_, len))) = VideoStreamHeader::decode_after_type(&bytes) {
            prop_assert!(len <= bytes.len());
        }

        // Random bytes rarely start with the right type and a track id that
        // fits; these always do.
        let mut stream = Vec::new();
        StreamType::VideoFrame.encode(&mut stream);
        VarInt::from_u32(track.0).encode(&mut stream);
        stream.extend_from_slice(&bytes);
        match VideoStreamHeader::decode(&stream) {
            Ok(Some((header, _))) => {
                prop_assert_eq!(header.track, track);
                prop_assert!(bytes.len() >= VideoFrameHeader::LEN);
            }
            Ok(None) => prop_assert!(bytes.len() < VideoFrameHeader::LEN),
            Err(error) => prop_assert!(false, "{error}"),
        }
    }
}

// ---------------------------------------------------------------------------
// Frames
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(config(512, REGRESSIONS))]

    #[test]
    fn frames_survive_any_split_across_reads(
        messages in vec(vec(any::<u8>(), 0..300), 0..8),
        cuts in vec(any::<Index>(), 0..6),
    ) {
        let codec = FrameCodec::new(299);
        let mut wire = BytesMut::new();
        for message in &messages {
            codec.encode_bytes(message, &mut wire).expect("at most 299 bytes");
        }

        let mut received = BytesMut::new();
        let mut decoded = Vec::new();
        for read in reads(&wire, &cuts) {
            received.extend_from_slice(read);
            while let Some(frame) = codec.decode(&mut received).expect("well-formed") {
                decoded.push(frame.to_vec());
            }
        }
        prop_assert_eq!(decoded, messages);
        prop_assert!(received.is_empty());
    }

    #[test]
    fn the_frame_decoder_never_panics(
        bytes in vec(any::<u8>(), 0..600),
        max_len in 0_usize..200,
        cuts in vec(any::<Index>(), 0..4),
    ) {
        let codec = FrameCodec::new(max_len);
        let mut received = BytesMut::new();
        'stream: for read in reads(&bytes, &cuts) {
            received.extend_from_slice(read);
            loop {
                let before = received.len();
                match codec.decode(&mut received) {
                    Ok(Some(frame)) => {
                        prop_assert!(frame.len() <= max_len);
                        prop_assert!(received.len() < before, "a frame consumes its bytes");
                    }
                    Ok(None) => {
                        prop_assert_eq!(received.len(), before, "nothing is consumed");
                        // What is kept waiting is bounded: the length prefix
                        // and at most one message.
                        prop_assert!(received.len() < VarInt::MAX_LEN + max_len);
                        break;
                    }
                    Err(FrameError::TooLong { len, max }) => {
                        prop_assert!(len > max_len as u64);
                        prop_assert_eq!(max, max_len);
                        // The connection is closed: the stream is not read
                        // any further.
                        break 'stream;
                    }
                    Err(FrameError::Malformed(error)) => {
                        prop_assert!(false, "splitting does not decode: {error}");
                    }
                }
            }
        }
    }

    #[test]
    fn peeking_agrees_with_decoding(bytes in vec(any::<u8>(), 0..300), max_len in 0_usize..200) {
        let peeked = peek_frame(&bytes, max_len);
        let mut buffer = BytesMut::from(&bytes[..]);
        let decoded = FrameCodec::new(max_len).decode(&mut buffer);
        match (peeked, decoded) {
            (Ok(Some((prefix_len, len))), Ok(Some(frame))) => {
                prop_assert_eq!(&bytes[prefix_len..prefix_len + len], &frame[..]);
                prop_assert_eq!(buffer.len(), bytes.len() - prefix_len - len);
            }
            (Ok(None), Ok(None)) => prop_assert_eq!(&buffer[..], &bytes[..]),
            (Err(peeked), Err(decoded)) => prop_assert_eq!(peeked, decoded),
            (peeked, decoded) => prop_assert!(false, "{peeked:?} against {decoded:?}"),
        }
    }
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(config(256, REGRESSIONS))]

    #[test]
    fn a_request_round_trips_through_its_frame(frame in client_frame()) {
        let codec = FrameCodec::CONTROL;
        let mut wire = BytesMut::new();
        codec.encode(&frame, &mut wire).expect("fits");
        prop_assert_eq!(codec.decode_message::<ClientFrame>(&mut wire), Ok(Some(frame)));
        prop_assert!(wire.is_empty());
    }

    #[test]
    fn a_response_or_an_event_round_trips_through_its_frame(frame in server_frame()) {
        let codec = FrameCodec::CONTROL;
        let mut wire = BytesMut::new();
        codec.encode(&frame, &mut wire).expect("fits");
        prop_assert_eq!(codec.decode_message::<ServerFrame>(&mut wire), Ok(Some(frame)));
        prop_assert!(wire.is_empty());
    }

    #[test]
    fn a_snapshot_round_trips_and_reassembles(
        ready in ready(),
        cuts in vec(any::<Index>(), 0..MAX_READY_FRAMES - 1),
    ) {
        let decoded = Ready::decode(ready.encode_to_vec().as_slice());
        prop_assert_eq!(decoded.as_ref(), Ok(&ready));

        // Cut the member directory at arbitrary places into frames, as a
        // server does with a large snapshot.
        let mut bounds: Vec<usize> =
            cuts.iter().map(|cut| cut.index(ready.members.len() + 1)).collect();
        bounds.sort_unstable();
        let mut parts = vec![Ready { members: Vec::new(), ..ready.clone() }];
        let mut start = 0;
        for end in bounds.into_iter().chain([ready.members.len()]) {
            parts.push(Ready { members: ready.members[start..end].to_vec(), ..Ready::default() });
            start = end;
        }
        let last = parts.len() - 1;
        let mut assembler = ReadyAssembler::new();
        let mut assembled = None;
        for (index, mut part) in parts.into_iter().enumerate() {
            part.more = index != last;
            prop_assert!(assembled.is_none());
            // Each frame crosses the wire on its own.
            let part = Ready::decode(part.encode_to_vec().as_slice()).expect("decodes");
            assembled = assembler.push(part).expect("at most 16 frames");
        }
        prop_assert_eq!(assembled, Some(ready));
    }

    #[test]
    fn decoding_a_message_from_arbitrary_bytes_never_panics(bytes in vec(any::<u8>(), 0..400)) {
        decode_is_stable::<ClientHandshake>(&bytes)?;
        decode_is_stable::<ServerHandshake>(&bytes)?;
        decode_is_stable::<ClientFrame>(&bytes)?;
        decode_is_stable::<ServerFrame>(&bytes)?;
    }

    #[test]
    fn decoding_a_damaged_message_never_panics(
        frame in client_frame(),
        snapshot in ready(),
        damage in vec((any::<Index>(), any::<u8>()), 1..6),
        cut in any::<Index>(),
    ) {
        // Arbitrary bytes are rarely deep protobuf. A valid encoding with a
        // few bytes changed and its end cut off is.
        for mut bytes in [frame.encode_to_vec(), ServerHandshake::from(snapshot).encode_to_vec()] {
            if bytes.is_empty() {
                continue;
            }
            for (position, value) in &damage {
                let position = position.index(bytes.len());
                bytes[position] = *value;
            }
            bytes.truncate(cut.index(bytes.len() + 1));
            decode_is_stable::<ClientHandshake>(&bytes)?;
            decode_is_stable::<ServerHandshake>(&bytes)?;
            decode_is_stable::<ClientFrame>(&bytes)?;
            decode_is_stable::<ServerFrame>(&bytes)?;
        }
    }
}

// ---------------------------------------------------------------------------
// Snapshot frames, bulk streams and file transfers
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(config(256, REGRESSIONS))]

    #[test]
    fn splitting_a_snapshot_and_assembling_it_is_the_identity(
        snapshot in ready(),
        max_frame_len in 1500_usize..70_000,
    ) {
        let frames = match ReadyFrames::split_with(snapshot.clone(), max_frame_len) {
            Ok(frames) => frames,
            // A generated entry may be larger than a small frame.
            Err(SnapshotSplitError::PartTooLarge { len }) => {
                prop_assert!(len + 16 > max_frame_len);
                return Ok(());
            }
            Err(SnapshotSplitError::TooManyFrames) => return Ok(()),
            Err(error) => return Err(TestCaseError::fail(error.to_string())),
        };
        prop_assert!(!frames.is_empty() && frames.len() <= MAX_READY_FRAMES);
        let codec = FrameCodec::new(max_frame_len.min(FrameCodec::CONTROL.max_len()));
        let mut wire = BytesMut::new();
        for frame in frames.frames() {
            wire.extend_from_slice(frame);
        }
        prop_assert_eq!(wire.len(), frames.wire_len());
        let mut assembler = ReadyAssembler::new();
        let mut assembled = None;
        while let Some(frame) = codec.decode_message::<ServerHandshake>(&mut wire).expect("fits") {
            prop_assert!(assembled.is_none(), "nothing follows the last frame");
            let Some(server_handshake::Kind::Ready(part)) = frame.kind else {
                return Err(TestCaseError::fail("not a Ready frame"));
            };
            assembled = assembler.push(part).expect("within the limits");
        }
        prop_assert_eq!(assembled, Some(snapshot));
    }

    #[test]
    fn splitting_a_page_and_collecting_it_is_the_identity(
        page in bulk_page(),
        request_id in any::<u32>(),
        max_frame_len in 3000_usize..70_000,
    ) {
        let frames = match bulk::split_with(request_id, page.clone(), max_frame_len) {
            Ok(frames) => frames,
            Err(BulkSplitError::PartTooLarge { len }) => {
                prop_assert!(len + 16 > max_frame_len);
                return Ok(());
            }
            Err(error) => return Err(TestCaseError::fail(error.to_string())),
        };
        prop_assert!(!frames.is_empty());
        let codec = FrameCodec::new(max_frame_len.min(FrameCodec::BULK.max_len()));
        let mut wire = BytesMut::new();
        for frame in &frames {
            prop_assert_eq!(frame.request_id, request_id);
            codec.encode(frame, &mut wire).expect("a frame fits its limit");
        }
        // Protobuf's own merge of the frames gives the page back.
        let mut merged = Response::default();
        let mut decoded = Vec::new();
        while let Some(frame) = codec.decode(&mut wire).expect("well-formed") {
            merged.merge(frame.clone()).expect("decodes");
            decoded.push(Response::decode(frame).expect("decodes"));
        }
        prop_assert_eq!(&decoded, &frames);
        prop_assert_eq!(merged.payload, Some(page));
    }

    #[test]
    fn a_collector_never_panics_and_never_exceeds_its_bound(
        request in bulk_request(),
        frames in vec(server_frame(), 0..6),
        own in vec((bulk_page(), any::<bool>()), 0..4),
    ) {
        let request = ClientFrame { request_id: 7, reason: String::new(), body: Some(request) };
        let Ok(mut collector) = BulkCollector::new(&request) else {
            return Ok(());
        };
        let max = collector.max_entries();
        // Frames a server might send: responses of any kind, some with a
        // failure. A wrong request id is refused at once, so all of them
        // carry the right one and reach the checks behind it.
        let responses = frames
            .into_iter()
            .filter_map(|frame| match frame.kind {
                Some(server_frame::Kind::Response(response)) => Some(response),
                _ => None,
            })
            .chain(own.into_iter().map(|(payload, fail)| Response {
                request_id: 7,
                status: fail.then(|| Status { code: 9, ..Status::default() }),
                payload: Some(payload),
            }));
        let mut accepted = true;
        for mut response in responses {
            response.request_id = 7;
            if collector.push(response).is_err() {
                accepted = false;
                break;
            }
        }
        if accepted && let Ok(result) = collector.finish() {
            let entries = match result.payload {
                Some(response::Payload::FetchHistory(page)) => page.messages.len(),
                Some(response::Payload::SearchMessages(page)) => page.messages.len(),
                Some(response::Payload::ListMembers(page)) => page.members.len(),
                Some(response::Payload::FetchAuditLog(page)) => page.entries.len(),
                Some(response::Payload::FetchPicture(page)) => page.parts.len(),
                _ => 0,
            };
            prop_assert!(entries <= max);
        }
    }

    #[test]
    fn joining_picture_parts_never_panics(
        hashes in 0_usize..20,
        parts in vec(
            (0_u32..4, 0_i32..4, any::<u32>(), 0_usize..3, any::<bool>()),
            0..12,
        ),
    ) {
        // Lengths around the ones the chunking rule cares about.
        let lengths = [0, 10, PICTURE_PART_LEN];
        let request = FetchPicture { sha512: vec![Bytes::new(); hashes] };
        let page = PicturePage {
            parts: parts
                .into_iter()
                .map(|(index, format, size, length, missing)| PicturePart {
                    index,
                    format,
                    size: if size % 3 == 0 { size } else { size % 70_000 },
                    data: Bytes::from(vec![0; lengths[length]]),
                    missing,
                })
                .collect(),
        };
        if let Ok(pictures) = bulk::pictures(&request, page) {
            prop_assert_eq!(pictures.len(), hashes);
            for picture in pictures.into_iter().flatten() {
                prop_assert!(!picture.data.is_empty());
                prop_assert!(picture.data.len() <= MAX_PICTURE_LEN);
            }
        }
    }

    #[test]
    fn a_picture_survives_being_cut_into_parts(
        lengths in vec(prop_oneof![1_usize..100, 32_700_usize..32_900, 65_500_usize..65_600, Just(131_072_usize)], 1..5),
        missing in vec(any::<bool>(), 5),
    ) {
        let mut parts = Vec::new();
        let mut expected = Vec::new();
        for (index, len) in lengths.iter().enumerate() {
            let place = u32::try_from(index).expect("a handful");
            if missing[index] {
                parts.push(bulk::missing_picture(place));
                expected.push(None);
            } else {
                let data: Bytes = (0..*len).map(|byte| byte.to_le_bytes()[0]).collect();
                let cut = bulk::picture_parts(place, PictureFormat::Png, &data);
                prop_assert_eq!(cut.len(), len.div_ceil(PICTURE_PART_LEN));
                parts.extend(cut);
                expected.push(Some(data));
            }
        }
        let request = FetchPicture { sha512: vec![Bytes::new(); lengths.len()] };
        let pictures = bulk::pictures(&request, PicturePage { parts }).expect("well-formed");
        let data: Vec<_> = pictures.into_iter().map(|picture| picture.map(|p| p.data)).collect();
        prop_assert_eq!(data, expected);
    }

    #[test]
    fn transfer_progress_never_passes_the_announced_size(
        size in prop_oneof![0_u64..300_000, any::<u64>()],
        offset in prop_oneof![0_u64..300_000, any::<u64>()],
        reads in vec(0_usize..200_000, 0..12),
    ) {
        let Ok(mut progress) = TransferProgress::new(size, offset) else {
            prop_assert!(offset > size);
            return Ok(());
        };
        for read in reads {
            let before = progress.transferred();
            match progress.advance(read) {
                Ok(()) => prop_assert_eq!(progress.transferred() - before, read as u64),
                Err(_) => prop_assert_eq!(progress.transferred(), before),
            }
            prop_assert!(progress.transferred() <= size);
            prop_assert!(progress.next_chunk_len() as u64 <= progress.remaining());
            prop_assert_eq!(progress.finish().is_ok(), progress.is_complete());
        }
    }

    #[test]
    fn decoding_a_transfer_frame_never_panics(bytes in vec(any::<u8>(), 0..200)) {
        decode_is_stable::<UploadHeader>(&bytes)?;
        decode_is_stable::<UploadReply>(&bytes)?;
        decode_is_stable::<DownloadHeader>(&bytes)?;
        decode_is_stable::<DownloadReply>(&bytes)?;
        decode_is_stable::<PictureUploadHeader>(&bytes)?;
        // Whatever decodes is checked without a panic too.
        if let Ok(header) = UploadHeader::decode(bytes.as_slice()) {
            let _ = transfer::upload_token(&header);
        }
        if let Ok(header) = PictureUploadHeader::decode(bytes.as_slice()) {
            let _ = transfer::check_picture_header(&header);
        }
    }

    #[test]
    fn decoding_a_damaged_chat_frame_never_panics(
        page in history_page(6),
        damage in vec((any::<Index>(), any::<u8>()), 1..6),
        cut in any::<Index>(),
    ) {
        let frame = ServerFrame::from(Response {
            request_id: 1,
            status: None,
            payload: Some(response::Payload::FetchHistory(page)),
        });
        let mut bytes = frame.encode_to_vec();
        for (position, value) in &damage {
            let position = position.index(bytes.len());
            bytes[position] = *value;
        }
        bytes.truncate(cut.index(bytes.len() + 1));
        decode_is_stable::<ServerFrame>(&bytes)?;
        decode_is_stable::<Response>(&bytes)?;
        decode_is_stable::<ClientFrame>(&bytes)?;
    }
}

// ---------------------------------------------------------------------------
// Server query
// ---------------------------------------------------------------------------

fn query_info() -> impl Strategy<Value = QueryInfo> {
    (
        any::<u8>(),
        any::<u8>(),
        any::<[u16; 2]>(),
        any::<[u32; 2]>(),
        vec(any::<char>(), 0..=64),
        any::<[u8; 32]>(),
    )
        .prop_map(
            |(flags, major, minors, counts, name, server_key)| QueryInfo {
                server_key,
                flags: QueryFlags::from_bits_truncate(flags),
                protocol_major: major,
                protocol_minor_min: minors[0],
                protocol_minor_max: minors[1],
                users: counts[0],
                capacity: counts[1],
                name: name.into_iter().collect(),
            },
        )
}

proptest! {
    #![proptest_config(config(1024, REGRESSIONS))]

    #[test]
    fn a_query_round_trips(
        token in any::<[u8; 4]>(),
        info in query_info(),
        signature in any::<[u8; 32]>(),
        extra in vec(any::<u8>(), 0..40),
    ) {
        let request = QueryRequest { token };
        let datagram = request.encode();
        prop_assert!(query::is_request(&datagram));
        prop_assert_eq!(QueryRequest::decode(&datagram), Ok(request));

        let signature: [u8; 64] = core::array::from_fn(|index| signature[index / 2]);
        let reply = info.encode_reply(token, &signature).expect("64 characters fit");
        prop_assert!(reply.len() <= query::MAX_REPLY_LEN);
        prop_assert!(reply.len() <= datagram.len(), "never longer than the request");
        let decoded = QueryReply::decode(&reply).expect("well-formed");
        prop_assert_eq!(decoded.token, token);
        prop_assert_eq!(&decoded.info, &info);
        prop_assert_eq!(decoded.signature, signature);
        let signed = info.signed_bytes(token).expect("fits");
        prop_assert_eq!(decoded.signed_bytes(), signed.clone());

        // Fields a later version appends are skipped and stay signed.
        let split = reply.len() - 64;
        let extended = [&reply[..split], &extra[..], &signature[..]].concat();
        let decoded = QueryReply::decode(&extended).expect("well-formed");
        prop_assert_eq!(&decoded.info, &info);
        prop_assert_eq!(decoded.signed_bytes(), [&signed[..], &extra[..]].concat());
    }

    #[test]
    fn decoding_a_query_never_panics(bytes in vec(any::<u8>(), 0..700), known in any::<bool>()) {
        // Random bytes rarely start with the magic or the marker; half of
        // the inputs are made to.
        let mut bytes = bytes;
        if known {
            let marker = if bytes.len() % 2 == 0 { &query::REQUEST_MAGIC[..] } else { &query::REPLY_MARKER[..] };
            for (byte, value) in bytes.iter_mut().zip(marker) {
                *byte = *value;
            }
        }
        match QueryRequest::decode(&bytes) {
            Ok(request) => {
                prop_assert!(bytes.len() >= query::MIN_REQUEST_LEN);
                prop_assert_eq!(&request.token[..], &bytes[8..12]);
            }
            Err(QueryError::NotAQuery) => prop_assert!(!query::is_request(&bytes)),
            Err(_) => prop_assert!(query::is_request(&bytes) && bytes.len() < 512),
        }
        if let Ok(reply) = QueryReply::decode(&bytes) {
            prop_assert!(reply.info.name.len() <= query::MAX_NAME_LEN);
            // What was accepted encodes to a reply that decodes to the
            // same values.
            let again = reply.info.encode_reply(reply.token, &reply.signature).expect("fits");
            let decoded = QueryReply::decode(&again).expect("well-formed");
            prop_assert_eq!(&decoded.info, &reply.info);
            prop_assert!(reply.signed_bytes().starts_with(query::SIGNATURE_LABEL));
        }
    }
}

// ---------------------------------------------------------------------------
// Text
// ---------------------------------------------------------------------------

/// Text with the characters the rules care about drawn often.
fn tricky_text() -> impl Strategy<Value = String> {
    let character = prop_oneof![
        4 => any::<char>(),
        4 => prop::char::range('a', 'z'),
        1 => prop::sample::select(vec![
            ' ', '\t', '\n', '\0', '/', '\\', '\u{301}', '\u{323}', '\u{200B}', '\u{200D}',
            '\u{202E}', '\u{FE0F}', '\u{20E3}', '\u{3000}', '\u{1F600}', '\u{E0041}', '1', '#',
        ]),
    ];
    vec(character, 0..80).prop_map(|chars| chars.into_iter().collect())
}

proptest! {
    #![proptest_config(config(1024, REGRESSIONS))]

    #[test]
    fn the_text_rules_never_panic_and_keep_their_promises(input in tricky_text()) {
        type Rule = for<'a> fn(&'a str) -> Result<std::borrow::Cow<'a, str>, TextError>;
        let rules: [(Rule, usize, usize); 9] = [
            (text::display_name, 1, 32),
            (text::channel_name, 1, 64),
            (text::role_name, 1, 64),
            (text::server_name, 1, 64),
            (text::topic, 0, 1024),
            (text::description, 0, 1024),
            (text::reason, 0, 512),
            (text::label, 0, 64),
            (text::search_query, 1, 256),
        ];
        for (rule, min, max) in rules {
            if let Ok(output) = rule(&input) {
                let chars = output.chars().count();
                prop_assert!((min..=max).contains(&chars));
                prop_assert!(!output.chars().any(text::is_forbidden_in_names));
                prop_assert_eq!(output.trim(), &*output, "trimmed");
                // The normal form is a fixed point: what was accepted is
                // accepted again, unchanged and without a copy.
                let again = rule(&output).expect("the normal form is valid");
                prop_assert_eq!(&*again, &*output);
                prop_assert!(matches!(again, std::borrow::Cow::Borrowed(_)));
            }
        }
        if let Ok(Some(nickname)) = text::nickname(&input) {
            let as_name = text::display_name(&input);
            prop_assert_eq!(as_name.as_deref(), Ok(&*nickname));
        }
        if let Ok(name) = text::file_name(&input) {
            prop_assert!((1..=255).contains(&name.chars().count()));
            prop_assert!(!name.contains(['/', '\\']));
            prop_assert!(!name.chars().any(text::is_forbidden_in_names));
            let again = text::file_name(&name);
            prop_assert_eq!(again.as_deref(), Ok(&*name));
        }
        match text::message(&input, 40, 0) {
            Ok(()) => {
                prop_assert!(!input.contains('\0'));
                prop_assert!(input.chars().count() <= 40);
                prop_assert!(!input.trim().is_empty());
            }
            Err(TextError::Empty) => prop_assert!(input.trim().is_empty()),
            Err(TextError::TooLong { chars, max }) => {
                prop_assert_eq!((chars, max), (input.chars().count(), 40));
            }
            Err(error) => prop_assert_eq!(error, TextError::Forbidden {
                character: '\0',
                index: input.chars().position(|c| c == '\0').expect("a NUL"),
            }),
        }
        if text::reaction_emoji(&input).is_ok() {
            prop_assert!(!input.is_empty() && input.len() <= 32);
            prop_assert!(!input.chars().any(|c| c.is_whitespace() || c.is_ascii_alphabetic()));
        }
        let _ = text::media_type(&input);
    }
}

// ---------------------------------------------------------------------------
// Identifiers
// ---------------------------------------------------------------------------

fn id_parts() -> impl Strategy<Value = (u64, u32)> {
    (
        0..=TimeSortableId::MAX_TIMESTAMP_MS,
        0..=TimeSortableId::MAX_SEQUENCE,
    )
        .prop_filter("0 is not an id", |parts| *parts != (0, 0))
}

proptest! {
    #![proptest_config(config(1024, REGRESSIONS))]

    #[test]
    fn an_id_keeps_its_parts((timestamp_ms, sequence) in id_parts()) {
        let id = TimeSortableId::new(timestamp_ms, sequence).expect("in range");
        prop_assert_eq!(id.timestamp_ms(), timestamp_ms);
        prop_assert_eq!(id.sequence(), sequence);
        prop_assert_eq!(TimeSortableId::from_raw(id.get()), Some(id));
        prop_assert_eq!(
            TimeSortableId::from_unix_ms(id.unix_ms(), sequence),
            Ok(id)
        );
    }

    #[test]
    fn ids_order_by_time_then_sequence(a in id_parts(), b in id_parts()) {
        let left = TimeSortableId::new(a.0, a.1).expect("in range");
        let right = TimeSortableId::new(b.0, b.1).expect("in range");
        prop_assert_eq!(left.cmp(&right), a.cmp(&b));
        prop_assert_eq!(left.get().cmp(&right.get()), a.cmp(&b));
    }

    #[test]
    fn every_non_zero_integer_is_an_id(raw in 1_u64..) {
        let id = TimeSortableId::from_raw(raw).expect("not zero");
        prop_assert_eq!(TimeSortableId::new(id.timestamp_ms(), id.sequence()), Ok(id));
    }
}
