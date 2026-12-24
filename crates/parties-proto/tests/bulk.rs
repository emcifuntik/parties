//! Bulk request streams (section 7): a realistic history page from the
//! request to the assembled result, how a stream ends, what a client holds
//! a server to, and profile pictures in parts.

mod common;

use bytes::{Bytes, BytesMut};
use common::fixtures;
use common::hex;
use parties_proto::bulk::{
    self, BulkCollector, BulkError, BulkSplitError, FetchedPicture, PictureError,
    TrackPreviewPageError,
};
use parties_proto::frame::{FrameCodec, FrameError};
use parties_proto::limits::{
    AUDIT_PAGE, HISTORY_PAGE, MAX_BULK_FRAME_LEN, MAX_BULK_STREAMS, MAX_MEMBER_LOOKUP,
    MAX_PICTURE_LEN, MAX_PICTURES_PER_FETCH, MAX_PINS_PER_CHANNEL, MAX_TRACK_PREVIEW_LEN,
    MEMBER_PAGE, PICTURE_PART_LEN, SEARCH_PAGE,
};
use parties_proto::preview::TrackPreviewError;
use parties_proto::prost::Message as _;
use parties_proto::request::RequestKind;
use parties_proto::stream::StreamType;
use parties_proto::v2::{
    AuditAction, AuditChange, AuditEntry, AuditPage, AuditTarget, AuditTargetKind, ClientFrame,
    FetchAuditLog, FetchHistory, FetchPicture, FetchPins, FetchTrackPreview, HistoryPage,
    LeaveVoice, ListMembers, MemberPage, Message, PictureFormat, PicturePage, PicturePart,
    PinsPage, Response, SearchMessages, Status, StatusCode, TrackPreviewPage, client_frame,
    fetch_history, response,
};

fn request(request_id: u32, body: client_frame::Body) -> ClientFrame {
    ClientFrame {
        request_id,
        reason: String::new(),
        body: Some(body),
    }
}

fn fetch_history(limit: u32) -> ClientFrame {
    request(
        21,
        client_frame::Body::FetchHistory(FetchHistory {
            channel_id: fixtures::general_channel(),
            anchor: None,
            limit,
        }),
    )
}

/// Collects `frames` as the answer to `request`.
fn collect(request: &ClientFrame, frames: Vec<Response>) -> Result<Response, BulkError> {
    let mut collector = BulkCollector::new(request)?;
    for frame in frames {
        collector.push(frame)?;
    }
    collector.finish()
}

// ---------------------------------------------------------------------------
// A history page, end to end
// ---------------------------------------------------------------------------

#[test]
fn a_history_page_travels_on_a_stream_of_its_own() {
    let codec = FrameCodec::BULK;

    // --- The client opens a bulk stream: its type, one request, FIN. ---
    let request = fetch_history(0);
    let mut to_server = BytesMut::new();
    StreamType::Bulk.encode(&mut to_server);
    codec.encode(&request, &mut to_server).expect("fits");

    // --- The server routes the stream by its type and reads the request. ---
    let (stream_type, len) = StreamType::decode(&to_server)
        .expect("a known type")
        .expect("the type has arrived");
    assert_eq!(stream_type, StreamType::Bulk);
    let _ = to_server.split_to(len);
    let received: ClientFrame = codec
        .decode_message(&mut to_server)
        .expect("well-formed")
        .expect("complete");
    assert!(to_server.is_empty(), "one request per stream");
    let body = received.body.as_ref().expect("a request");
    let kind = RequestKind::of(body);
    assert_eq!(kind, RequestKind::FetchHistory);
    assert_eq!(kind.stream_type(), stream_type);
    let client_frame::Body::FetchHistory(asked) = body else {
        panic!("FetchHistory");
    };
    assert_eq!(
        HISTORY_PAGE.resolve(asked.limit),
        50,
        "0 asks for the default"
    );

    // --- It answers with the page, as frames, and finishes the stream. ---
    let page = fixtures::history_page();
    let frames = bulk::split(
        received.request_id,
        response::Payload::FetchHistory(page.clone()),
    )
    .expect("every message fits a frame");
    assert_eq!(frames.len(), 1, "a small page is one frame");
    let mut to_client = BytesMut::new();
    for frame in &frames {
        codec.encode(frame, &mut to_client).expect("fits");
    }

    // --- The client collects the frames until the stream ends. ---
    let mut collector = BulkCollector::new(&request).expect("a bulk request");
    assert_eq!(collector.max_entries(), 50);
    while let Some(frame) = codec
        .decode_message::<Response>(&mut to_client)
        .expect("well-formed")
    {
        collector.push(frame).expect("the page of the request");
    }
    let result = collector.finish().expect("at least one frame");
    assert_eq!(result.request_id, request.request_id);
    assert_eq!(result.status, None, "OK");
    assert_eq!(result.payload, Some(response::Payload::FetchHistory(page)));
}

#[test]
fn a_long_page_is_spread_over_frames_and_comes_back_in_order() {
    // A hundred long messages: more than one frame of 64 KiB.
    let messages: Vec<Message> = (0..100)
        .map(|index| Message {
            id: fixtures::message_id(200 - index, 0),
            channel_id: fixtures::general_channel(),
            author_id: fixtures::member_id(1 + index % 5),
            text: format!("message {index}: {}", "lorem ipsum ".repeat(120)),
            ..Message::default()
        })
        .collect();
    let page = HistoryPage {
        messages,
        reached_end: true,
        ..HistoryPage::default()
    };
    let request = fetch_history(100);
    let frames = bulk::split(21, response::Payload::FetchHistory(page.clone())).expect("splits");
    assert!(frames.len() > 2, "{} frames", frames.len());

    let codec = FrameCodec::BULK;
    let mut wire = BytesMut::new();
    for frame in &frames {
        assert!(frame.encoded_len() <= MAX_BULK_FRAME_LEN);
        // Nearly full: a frame is not sent half empty.
        codec.encode(frame, &mut wire).expect("within the limit");
    }
    for frame in &frames[..frames.len() - 1] {
        assert!(frame.encoded_len() > MAX_BULK_FRAME_LEN - 2048);
    }
    // The fields that are sent once are in the first frame only.
    let flags = |frame: &Response| match &frame.payload {
        Some(response::Payload::FetchHistory(page)) => (page.reached_start, page.reached_end),
        other => panic!("not a history page: {other:?}"),
    };
    assert_eq!(flags(&frames[0]), (false, true));
    assert!(
        frames[1..]
            .iter()
            .all(|frame| flags(frame) == (false, false))
    );

    let result = collect(&request, frames).expect("collects");
    assert_eq!(result.payload, Some(response::Payload::FetchHistory(page)));
}

#[test]
fn collecting_agrees_with_merging_the_encoded_frames() {
    // Protobuf defines what decoding several encodings of one message in a
    // row means: repeated fields are appended. The collector gives the same
    // result.
    let page = HistoryPage {
        messages: fixtures::messages(),
        reached_start: true,
        ..HistoryPage::default()
    };
    let frames = bulk::split_with(21, response::Payload::FetchHistory(page), 320).expect("splits");
    assert!(frames.len() > 3, "{} frames", frames.len());
    let mut merged = Response::default();
    for frame in &frames {
        merged
            .merge(frame.encode_to_vec().as_slice())
            .expect("decodes");
    }
    assert_eq!(collect(&fetch_history(0), frames), Ok(merged));
}

#[test]
fn an_empty_page_is_one_frame() {
    let empty = HistoryPage {
        reached_start: true,
        reached_end: true,
        ..HistoryPage::default()
    };
    let frames = bulk::split(21, response::Payload::FetchHistory(empty.clone())).expect("splits");
    assert_eq!(frames.len(), 1);
    assert_eq!(
        collect(&fetch_history(10), frames)
            .expect("collects")
            .payload,
        Some(response::Payload::FetchHistory(empty))
    );

    // A page with nothing to say at all still names its request: the frame
    // is the request id and an empty page.
    let pins = bulk::split(1, response::Payload::FetchPins(PinsPage::default())).expect("splits");
    assert_eq!(pins.len(), 1);
    // fetch_pins = 226: key 92 0e.
    assert_eq!(pins[0].encode_to_vec(), hex("08 01 92 0e 00"));
}

#[test]
fn bulk_requests_golden_bytes() {
    let history = request(
        3,
        client_frame::Body::FetchHistory(FetchHistory {
            channel_id: 9,
            anchor: Some(fetch_history::Anchor::BeforeId(300)),
            limit: 50,
        }),
    );
    // fetch_history = 224: key 82 0e. channel_id = 1, before_id = 2,
    // limit = 5.
    assert_eq!(
        history.encode_to_vec(),
        hex("08 03 82 0e 07 08 09 10 ac 02 28 32")
    );

    let search = request(
        4,
        client_frame::Body::SearchMessages(SearchMessages {
            query: "boss".to_owned(),
            ..SearchMessages::default()
        }),
    );
    // search_messages = 225: key 8a 0e.
    assert_eq!(
        search.encode_to_vec(),
        [&hex("08 04 8a 0e 06 0a 04")[..], b"boss"].concat()
    );

    let picture = request(
        5,
        client_frame::Body::FetchPicture(FetchPicture {
            sha512: vec![Bytes::from_static(&[0xAB; 2])],
        }),
    );
    // fetch_picture = 231: key ba 0e.
    assert_eq!(picture.encode_to_vec(), hex("08 05 ba 0e 04 0a 02 ab ab"));

    let preview = request(
        6,
        client_frame::Body::FetchTrackPreview(FetchTrackPreview { track_id: 9 }),
    );
    // fetch_track_preview = 232: key c2 0e.
    assert_eq!(preview.encode_to_vec(), hex("08 06 c2 0e 02 08 09"));
}

// ---------------------------------------------------------------------------
// How a stream ends, and what a client holds the server to
// ---------------------------------------------------------------------------

fn denied() -> Status {
    Status {
        code: StatusCode::PermissionDenied.into(),
        // ReadMessageHistory, bit 17.
        missing_permissions: 1 << 17,
        ..Status::default()
    }
}

#[test]
fn a_refusal_is_the_only_frame() {
    let request = fetch_history(0);
    let refusal = bulk::failure(21, denied());
    assert_eq!(refusal.payload, None);
    let result = collect(&request, vec![refusal.clone()]).expect("a refusal is a result");
    assert_eq!(result, refusal);
    assert_eq!(
        result.status.expect("a status").code(),
        StatusCode::PermissionDenied
    );
}

#[test]
fn a_failure_after_frames_discards_them_and_ends_the_result() {
    let request = fetch_history(0);
    let mut frames = bulk::split_with(
        21,
        response::Payload::FetchHistory(fixtures::history_page()),
        600,
    )
    .expect("splits");
    frames.truncate(2);
    let failure = bulk::failure(
        21,
        Status {
            code: StatusCode::Internal.into(),
            ..Status::default()
        },
    );
    frames.push(failure.clone());
    let mut collector = BulkCollector::new(&request).expect("a bulk request");
    for frame in frames {
        assert!(!collector.has_failed());
        collector.push(frame).expect("accepted");
    }
    assert!(collector.has_failed());
    // Nothing may follow the failure.
    assert_eq!(
        collector.push(bulk::failure(21, denied())),
        Err(BulkError::AfterFailure)
    );
    assert_eq!(collector.finish(), Ok(failure));
}

#[test]
fn an_explicit_ok_status_is_not_a_failure() {
    let mut frames = bulk::split(
        21,
        response::Payload::FetchHistory(fixtures::history_page()),
    )
    .expect("splits");
    frames[0].status = Some(Status::default());
    let result = collect(&fetch_history(0), frames).expect("collects");
    assert!(matches!(
        result.payload,
        Some(response::Payload::FetchHistory(_))
    ));
}

#[test]
fn a_stream_without_a_frame_has_no_result() {
    assert_eq!(
        collect(&fetch_history(0), Vec::new()),
        Err(BulkError::Empty)
    );
}

#[test]
fn a_server_cannot_send_more_than_was_asked_for() {
    let page = |count: usize| {
        response::Payload::FetchHistory(HistoryPage {
            messages: vec![Message::default(); count],
            ..HistoryPage::default()
        })
    };
    // Exactly the limit is fine; one more is not, in one frame or spread
    // over several.
    let asked = fetch_history(3);
    assert!(collect(&asked, bulk::split(21, page(3)).expect("splits")).is_ok());
    assert_eq!(
        collect(&asked, bulk::split(21, page(4)).expect("splits")),
        Err(BulkError::TooManyEntries { max: 3 })
    );
    let mut frames = bulk::split(21, page(2)).expect("splits");
    frames.extend(bulk::split(21, page(2)).expect("splits"));
    assert_eq!(
        collect(&asked, frames),
        Err(BulkError::TooManyEntries { max: 3 })
    );

    // An entry can be two bytes on the wire: a frame of 64 KiB holds tens
    // of thousands. The limit of the request is what bounds the client.
    let cheap = Response {
        request_id: 21,
        status: None,
        payload: Some(page(30_000)),
    };
    assert!(cheap.encoded_len() <= MAX_BULK_FRAME_LEN);
    assert_eq!(
        collect(&fetch_history(1_000_000), vec![cheap]),
        Err(BulkError::TooManyEntries { max: 100 })
    );
}

#[test]
fn the_bound_of_a_result_follows_the_request() {
    let max = |body| {
        BulkCollector::new(&request(1, body))
            .expect("a bulk request")
            .max_entries()
    };
    assert_eq!(
        max(client_frame::Body::FetchHistory(FetchHistory::default())),
        50
    );
    assert_eq!(
        max(client_frame::Body::FetchHistory(FetchHistory {
            limit: 7,
            ..FetchHistory::default()
        })),
        7
    );
    assert_eq!(
        max(client_frame::Body::SearchMessages(SearchMessages {
            limit: 500,
            ..SearchMessages::default()
        })),
        usize::try_from(SEARCH_PAGE.max).expect("fits")
    );
    assert_eq!(
        max(client_frame::Body::FetchPins(FetchPins { channel_id: 1 })),
        MAX_PINS_PER_CHANNEL
    );
    assert_eq!(
        max(client_frame::Body::ListMembers(ListMembers::default())),
        usize::try_from(MEMBER_PAGE.default).expect("fits")
    );
    // A lookup by id returns at most the members named.
    assert_eq!(
        max(client_frame::Body::ListMembers(ListMembers {
            user_ids: vec![4, 5, 6],
            limit: 200,
            ..ListMembers::default()
        })),
        3
    );
    assert_eq!(
        max(client_frame::Body::FetchAuditLog(FetchAuditLog::default())),
        usize::try_from(AUDIT_PAGE.default).expect("fits")
    );
    // Four parts for each picture of 128 KiB.
    assert_eq!(
        max(client_frame::Body::FetchPicture(FetchPicture {
            sha512: vec![fixtures::picture_hash(1), fixtures::picture_hash(2)],
        })),
        8
    );
    // Twelve parts for a preview of 384 KiB.
    assert_eq!(
        max(client_frame::Body::FetchTrackPreview(FetchTrackPreview {
            track_id: 9
        })),
        12
    );
    assert_eq!(MAX_TRACK_PREVIEW_LEN.div_ceil(PICTURE_PART_LEN), 12);
}

#[test]
fn a_request_that_asks_for_too_much_is_not_sent() {
    let new = |body| BulkCollector::new(&request(1, body)).map(|_| ());
    assert_eq!(
        new(client_frame::Body::ListMembers(ListMembers {
            user_ids: vec![1; MAX_MEMBER_LOOKUP + 1],
            ..ListMembers::default()
        })),
        Err(BulkError::BadRequest {
            found: 101,
            max: 100
        })
    );
    assert_eq!(
        new(client_frame::Body::FetchPicture(FetchPicture::default())),
        Err(BulkError::BadRequest { found: 0, max: 16 })
    );
    assert_eq!(
        new(client_frame::Body::FetchPicture(FetchPicture {
            sha512: vec![Bytes::new(); MAX_PICTURES_PER_FETCH + 1],
        })),
        Err(BulkError::BadRequest { found: 17, max: 16 })
    );
}

#[test]
fn only_bulk_requests_travel_on_bulk_streams() {
    // A request of the control stream has no collector, and no frame at
    // all has none either.
    let leave = request(1, client_frame::Body::LeaveVoice(LeaveVoice {}));
    assert_eq!(
        BulkCollector::new(&leave).map(|_| ()),
        Err(BulkError::NotABulkRequest)
    );
    assert_eq!(
        BulkCollector::new(&ClientFrame::default()).map(|_| ()),
        Err(BulkError::NotABulkRequest)
    );
    // The result of a control request is not a page.
    assert_eq!(
        bulk::split(
            1,
            response::Payload::SendMessage(parties_proto::v2::MessageResult::default())
        ),
        Err(BulkSplitError::NotAPage)
    );
    // Four bulk streams at most are open per connection.
    assert_eq!(MAX_BULK_STREAMS, 4);
}

#[test]
fn a_frame_of_another_request_is_refused() {
    let asked = fetch_history(0);
    let other_id = bulk::split(
        22,
        response::Payload::FetchHistory(fixtures::history_page()),
    )
    .expect("splits");
    assert_eq!(
        collect(&asked, other_id),
        Err(BulkError::WrongRequest {
            expected: 21,
            found: 22
        })
    );
    let other_page =
        bulk::split(21, response::Payload::FetchPins(PinsPage::default())).expect("splits");
    assert_eq!(collect(&asked, other_page), Err(BulkError::WrongPage));
    // No page at all: a result this version does not know, for example.
    let no_page = Response {
        request_id: 21,
        status: None,
        payload: None,
    };
    assert_eq!(collect(&asked, vec![no_page]), Err(BulkError::WrongPage));
}

#[test]
fn an_entry_that_does_not_fit_a_frame_is_not_sent() {
    let page = HistoryPage {
        messages: vec![Message {
            text: "x".repeat(70_000),
            ..Message::default()
        }],
        ..HistoryPage::default()
    };
    assert!(matches!(
        bulk::split(1, response::Payload::FetchHistory(page)),
        Err(BulkSplitError::PartTooLarge { len }) if len > 70_000
    ));
    // And a frame over the limit is a protocol violation on the receiving
    // side, like on the control stream.
    let oversized = Response {
        request_id: 1,
        status: Some(Status {
            message: "m".repeat(70_000),
            ..Status::default()
        }),
        payload: None,
    };
    assert!(matches!(
        FrameCodec::BULK.encode(&oversized, &mut BytesMut::new()),
        Err(FrameError::TooLong { max: 65_536, .. })
    ));
}

// ---------------------------------------------------------------------------
// Other pages
// ---------------------------------------------------------------------------

#[test]
fn a_member_page_and_an_audit_page_round_trip() {
    let members = MemberPage {
        members: fixtures::member_directory(180),
        reached_end: false,
    };
    let asked = request(
        30,
        client_frame::Body::ListMembers(ListMembers {
            after_id: 0,
            limit: 180,
            ..ListMembers::default()
        }),
    );
    let frames = bulk::split(30, response::Payload::ListMembers(members.clone())).expect("splits");
    assert_eq!(
        collect(&asked, frames).expect("collects").payload,
        Some(response::Payload::ListMembers(members))
    );

    let entry = AuditEntry {
        id: fixtures::message_id(5, 1),
        actor_id: fixtures::member_id(fixtures::ME),
        action: AuditAction::MemberTimedOut.into(),
        target: Some(AuditTarget {
            kind: AuditTargetKind::Member.into(),
            id: fixtures::member_id(6),
            name: "loud_guest".to_owned(),
        }),
        changes: vec![AuditChange {
            field: "timeout_until_ms".to_owned(),
            before: String::new(),
            after: (fixtures::NOW_UNIX_MS + 600_000).to_string(),
            secret: false,
        }],
        reason: "shouting in the lobby".to_owned(),
    };
    let expired = AuditEntry {
        id: fixtures::message_id(0, 2),
        // The server itself: the timeout ran out.
        actor_id: 0,
        action: AuditAction::MemberTimeoutEnded.into(),
        target: entry.target.clone(),
        changes: Vec::new(),
        reason: String::new(),
    };
    let password = AuditEntry {
        id: fixtures::message_id(0, 3),
        actor_id: fixtures::member_id(fixtures::OWNER),
        action: AuditAction::ServerUpdated.into(),
        target: Some(AuditTarget {
            kind: AuditTargetKind::Server.into(),
            id: 0,
            name: "Friday Night".to_owned(),
        }),
        // A secret is recorded as changed, never by value.
        changes: vec![AuditChange {
            field: "join_password".to_owned(),
            secret: true,
            ..AuditChange::default()
        }],
        reason: String::new(),
    };
    let log = AuditPage {
        entries: vec![password, expired, entry],
        reached_end: true,
        former_members: Vec::new(),
    };
    let asked = request(
        31,
        client_frame::Body::FetchAuditLog(FetchAuditLog::default()),
    );
    let frames = bulk::split(31, response::Payload::FetchAuditLog(log.clone())).expect("splits");
    let result = collect(&asked, frames).expect("collects");
    let Some(response::Payload::FetchAuditLog(received)) = result.payload else {
        panic!("an audit page");
    };
    assert_eq!(received, log);
    assert_eq!(received.entries[1].actor_id, 0, "the server acted");
    assert!(received.entries[0].changes[0].secret);
    // Newest first.
    assert!(
        received
            .entries
            .windows(2)
            .all(|pair| pair[0].id > pair[1].id)
    );
}

// ---------------------------------------------------------------------------
// Pictures
// ---------------------------------------------------------------------------

fn picture(len: usize, seed: u8) -> Bytes {
    (0..len)
        .map(|index| index.to_le_bytes()[0] ^ seed)
        .collect()
}

fn fetch(count: u8) -> FetchPicture {
    FetchPicture {
        sha512: (0..count).map(fixtures::picture_hash).collect(),
    }
}

#[test]
fn pictures_are_cut_into_parts_and_joined_again() {
    let small = picture(9_000, 1);
    let exact = picture(PICTURE_PART_LEN, 2);
    let largest = picture(MAX_PICTURE_LEN, 3);
    let odd = picture(2 * PICTURE_PART_LEN + 1, 4);

    let mut parts = bulk::picture_parts(0, PictureFormat::Jpeg, &small);
    assert_eq!(parts.len(), 1);
    parts.push(bulk::missing_picture(1));
    parts.extend(bulk::picture_parts(2, PictureFormat::Png, &exact));
    let of_largest = bulk::picture_parts(3, PictureFormat::Jpeg, &largest);
    assert_eq!(of_largest.len(), 4);
    assert!(
        of_largest
            .iter()
            .all(|part| part.data.len() == PICTURE_PART_LEN)
    );
    // Only the first part of a picture says what it is.
    assert_eq!(of_largest[0].size, 131_072);
    assert_eq!(of_largest[0].format(), PictureFormat::Jpeg);
    assert!(
        of_largest[1..]
            .iter()
            .all(|part| part.size == 0 && part.format == 0)
    );
    // The parts are slices of the picture, not copies.
    assert_eq!(
        of_largest[1].data.as_ptr(),
        largest[PICTURE_PART_LEN..].as_ptr()
    );
    parts.extend(of_largest);
    let of_odd = bulk::picture_parts(4, PictureFormat::Png, &odd);
    assert_eq!(of_odd.len(), 3);
    assert_eq!(of_odd[2].data.len(), 1);
    parts.extend(of_odd);

    // Through the stream: every frame holds the parts that fit, and a part
    // never crosses a frame.
    let asked = request(40, client_frame::Body::FetchPicture(fetch(5)));
    let page = PicturePage { parts };
    let frames = bulk::split(40, response::Payload::FetchPicture(page.clone())).expect("splits");
    assert!(frames.len() >= 5, "{} frames", frames.len());
    let mut wire = BytesMut::new();
    for frame in &frames {
        FrameCodec::BULK.encode(frame, &mut wire).expect("fits");
    }
    let mut collector = BulkCollector::new(&asked).expect("a bulk request");
    assert_eq!(collector.max_entries(), 20);
    while let Some(frame) = FrameCodec::BULK
        .decode_message::<Response>(&mut wire)
        .expect("well-formed")
    {
        collector.push(frame).expect("accepted");
    }
    let Some(response::Payload::FetchPicture(received)) =
        collector.finish().expect("a result").payload
    else {
        panic!("a picture page");
    };
    assert_eq!(received, page);

    let pictures = bulk::pictures(&fetch(5), received).expect("well-formed");
    let jpeg = |data: &Bytes| {
        Some(FetchedPicture {
            format: PictureFormat::Jpeg,
            data: data.clone(),
        })
    };
    let png = |data: &Bytes| {
        Some(FetchedPicture {
            format: PictureFormat::Png,
            data: data.clone(),
        })
    };
    assert_eq!(
        pictures,
        [jpeg(&small), None, png(&exact), jpeg(&largest), png(&odd)]
    );
}

#[test]
fn a_picture_the_server_would_never_store_has_no_parts() {
    assert!(bulk::picture_parts(0, PictureFormat::Png, &Bytes::new()).is_empty());
    let too_large = picture(MAX_PICTURE_LEN + 1, 0);
    assert!(bulk::picture_parts(0, PictureFormat::Png, &too_large).is_empty());
}

#[test]
fn parts_that_break_the_rules_are_not_pictures() {
    let data = picture(PICTURE_PART_LEN + 10, 7);
    let good = bulk::picture_parts(0, PictureFormat::Png, &data);
    let check =
        |parts: Vec<PicturePart>, count: u8| bulk::pictures(&fetch(count), PicturePage { parts });
    assert!(check(good.clone(), 1).is_ok());

    // The page ends early: a part is missing, or a whole picture.
    assert_eq!(
        check(good[..1].to_vec(), 1),
        Err(PictureError::Incomplete { index: 0 })
    );
    assert_eq!(
        check(good.clone(), 2),
        Err(PictureError::Incomplete { index: 1 })
    );
    assert_eq!(
        check(Vec::new(), 1),
        Err(PictureError::Incomplete { index: 0 })
    );

    // A picture nobody asked for, and pictures out of order.
    assert_eq!(
        check(vec![bulk::missing_picture(1)], 2),
        Err(PictureError::OutOfOrder { part: 0 })
    );
    let mut extra = good.clone();
    extra.push(bulk::missing_picture(1));
    assert_eq!(check(extra, 1), Err(PictureError::OutOfOrder { part: 2 }));
    let mut interleaved = good.clone();
    interleaved.insert(1, bulk::missing_picture(1));
    assert_eq!(
        check(interleaved, 2),
        Err(PictureError::OutOfOrder { part: 1 })
    );

    // Sizes: none, too large, or not what the parts add up to.
    let with_size = |size: u32| {
        let mut parts = good.clone();
        parts[0].size = size;
        parts
    };
    assert_eq!(
        check(with_size(0), 1),
        Err(PictureError::BadSize { index: 0, size: 0 })
    );
    assert_eq!(
        check(with_size(131_073), 1),
        Err(PictureError::BadSize {
            index: 0,
            size: 131_073
        })
    );
    assert_eq!(
        check(with_size(u32::MAX), 1),
        Err(PictureError::BadSize {
            index: 0,
            size: u32::MAX
        })
    );
    // One byte more announced than sent: the last part is too short.
    assert_eq!(
        check(with_size(32_779), 1),
        Err(PictureError::BadPart { index: 0 })
    );

    // A first part that is not full, a part that is empty, data on a
    // missing picture.
    let mut short_first = good.clone();
    short_first[0].data = short_first[0].data.slice(..100);
    assert_eq!(
        check(short_first, 1),
        Err(PictureError::BadPart { index: 0 })
    );
    let mut empty_part = good.clone();
    empty_part[1].data = Bytes::new();
    assert_eq!(
        check(empty_part, 1),
        Err(PictureError::BadPart { index: 0 })
    );
    let mut missing_with_data = bulk::missing_picture(0);
    missing_with_data.data = Bytes::from_static(b"x");
    assert_eq!(
        check(vec![missing_with_data], 1),
        Err(PictureError::BadPart { index: 0 })
    );
    // A picture that says it is missing halfway through.
    let mut vanishing = good.clone();
    vanishing[1].missing = true;
    assert_eq!(check(vanishing, 1), Err(PictureError::BadPart { index: 0 }));
    // A whole picture in one part that is larger than a part may be.
    let whole = PicturePart {
        index: 0,
        format: PictureFormat::Png.into(),
        size: 40_000,
        data: picture(40_000, 1),
        missing: false,
    };
    assert_eq!(
        check(vec![whole], 1),
        Err(PictureError::BadPart { index: 0 })
    );

    // A format this version does not know.
    let mut unknown = good;
    unknown[0].format = 9;
    assert_eq!(
        check(unknown, 1),
        Err(PictureError::UnknownFormat {
            index: 0,
            format: 9
        })
    );
}

// ---------------------------------------------------------------------------
// Preview pictures of video tracks (section 6.6)
// ---------------------------------------------------------------------------

/// A PNG as far as its header goes, `len` bytes long: the server and the
/// client read the header and nothing else.
fn preview_png(width: u32, height: u32, len: usize) -> Bytes {
    let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
    data.extend_from_slice(&13_u32.to_be_bytes());
    data.extend_from_slice(b"IHDR");
    data.extend_from_slice(&width.to_be_bytes());
    data.extend_from_slice(&height.to_be_bytes());
    data.extend((data.len()..len).map(|index| index.to_le_bytes()[0]));
    data.truncate(len);
    Bytes::from(data)
}

/// The page of a preview as the frames of a bulk stream carry it, and as a
/// client puts it together again.
fn through_the_stream(page: TrackPreviewPage) -> TrackPreviewPage {
    let asked = request(
        50,
        client_frame::Body::FetchTrackPreview(FetchTrackPreview { track_id: 9 }),
    );
    let frames = bulk::split(50, response::Payload::FetchTrackPreview(page)).expect("splits");
    let mut collector = BulkCollector::new(&asked).expect("a bulk request");
    for frame in frames {
        assert!(frame.encoded_len() <= MAX_BULK_FRAME_LEN);
        collector.push(frame).expect("a frame of the result");
    }
    let Some(response::Payload::FetchTrackPreview(received)) =
        collector.finish().expect("a result").payload
    else {
        panic!("the result is the page of a preview");
    };
    received
}

#[test]
fn the_preview_of_a_track_is_cut_into_parts_and_joined_again() {
    for len in [
        24,
        9_000,
        PICTURE_PART_LEN,
        PICTURE_PART_LEN + 1,
        3 * PICTURE_PART_LEN,
        MAX_TRACK_PREVIEW_LEN - 1,
        MAX_TRACK_PREVIEW_LEN,
    ] {
        let data = preview_png(640, 360, len);
        let page = bulk::track_preview_page(7, 640, 360, &data);
        assert_eq!(page.parts.len(), len.div_ceil(PICTURE_PART_LEN), "{len}");
        let received = through_the_stream(page.clone());
        assert_eq!(received, page, "{len}");
        let preview = bulk::track_preview(received)
            .expect("well-formed")
            .expect("there is one");
        assert_eq!(
            (preview.version, preview.width, preview.height),
            (7, 640, 360)
        );
        assert_eq!(preview.data, data, "{len}");
    }
}

#[test]
fn a_track_without_a_preview_has_an_empty_page() {
    let none = bulk::no_track_preview();
    assert_eq!(through_the_stream(none.clone()), none);
    assert_eq!(bulk::track_preview(none), Ok(None));
    // What the server never holds gives the same page.
    let too_long = preview_png(640, 360, MAX_TRACK_PREVIEW_LEN + 1);
    assert_eq!(
        bulk::track_preview_page(1, 640, 360, &too_long),
        bulk::no_track_preview()
    );
    assert_eq!(
        bulk::track_preview_page(1, 640, 360, &Bytes::new()),
        bulk::no_track_preview()
    );
    assert_eq!(
        bulk::track_preview_page(0, 640, 360, &preview_png(640, 360, 100)),
        bulk::no_track_preview()
    );
}

#[test]
fn a_client_holds_the_server_to_the_rules_of_a_preview() {
    let data = preview_png(640, 360, 2 * PICTURE_PART_LEN + 5);
    let good = bulk::track_preview_page(3, 640, 360, &data);
    assert!(bulk::track_preview(good.clone()).is_ok());
    let with = |change: fn(&mut TrackPreviewPage)| {
        let mut page = good.clone();
        change(&mut page);
        bulk::track_preview(page)
    };

    // A page that names no preview and carries one.
    assert_eq!(
        with(|page| page.version = 0),
        Err(TrackPreviewPageError::Unversioned)
    );
    // A size no preview has.
    assert!(matches!(
        with(|page| page.size = 0),
        Err(TrackPreviewPageError::Picture(
            TrackPreviewError::BadLength { len: 0, .. }
        ))
    ));
    assert!(matches!(
        with(|page| page.size = u32::MAX),
        Err(TrackPreviewPageError::Picture(
            TrackPreviewError::BadLength { .. }
        ))
    ));
    // Parts that are not the announced bytes: one too few, one too many,
    // one cut short, the split in another place.
    assert_eq!(
        with(|page| {
            page.parts.pop();
        }),
        Err(TrackPreviewPageError::BadPart)
    );
    assert_eq!(
        with(|page| page.parts.push(Bytes::from_static(b"more"))),
        Err(TrackPreviewPageError::BadPart)
    );
    assert_eq!(
        with(|page| page.parts[0].truncate(10)),
        Err(TrackPreviewPageError::BadPart)
    );
    assert_eq!(
        with(|page| {
            let moved = page.parts[0].split_off(PICTURE_PART_LEN - 5);
            page.parts[2] = [&moved[..], &page.parts[2][..]].concat().into();
        }),
        Err(TrackPreviewPageError::BadPart)
    );
    // Another size in pixels than the picture states itself.
    assert_eq!(
        with(|page| page.width = 320),
        Err(TrackPreviewPageError::SizeMismatch)
    );
    // Bytes that are no PNG, and a PNG larger than a preview may be.
    let not_png = Bytes::from(vec![7_u8; 500]);
    assert_eq!(
        bulk::track_preview(bulk::track_preview_page(3, 640, 360, &not_png)),
        Err(TrackPreviewPageError::Picture(TrackPreviewError::NotPng))
    );
    let huge = preview_png(4000, 3000, 500);
    assert!(matches!(
        bulk::track_preview(bulk::track_preview_page(3, 4000, 3000, &huge)),
        Err(TrackPreviewPageError::Picture(
            TrackPreviewError::BadDimensions { .. }
        ))
    ));
}
