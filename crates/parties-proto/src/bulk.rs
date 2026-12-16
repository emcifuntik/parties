//! Bulk request streams (`docs/rust-rewrite/03-protocol-v2.md` section 7).
//!
//! A bulk stream has the type [`StreamType::Bulk`](crate::stream::StreamType)
//! and carries frames with the limit [`FrameCodec::BULK`](crate::frame::FrameCodec):
//!
//! 1. The client writes one [`ClientFrame`] whose body is a request of the
//!    area Bulk, and finishes its side.
//! 2. The server writes one or more [`Response`] frames and finishes the
//!    stream. A frame with a status other than OK refuses the request or
//!    reports a failure: it has no page, nothing follows it, and what came
//!    before it is discarded. Otherwise every frame carries a part of the
//!    request's page. The receiver appends the repeated field of the page
//!    in the order received; every other field is sent in one frame only.
//! 3. The end of the stream is the end of the result. A stream that is
//!    reset has no result, whatever frames arrived; either side resets with
//!    [`StreamResetCode::Cancelled`](crate::codes::StreamResetCode).
//!
//! [`split`] is the server's side: it spreads a page over frames.
//! [`BulkCollector`] is the client's side: it puts the frames back together
//! and holds the server to the number of entries the request allows, so a
//! server cannot make a client buffer without bound.
//!
//! The preview picture of a video track is larger than a frame too:
//! [`track_preview_page`] cuts one into the parts of its page, and
//! [`track_preview`] puts it together and checks it
//! (`docs/rust-rewrite/03-protocol-v2.md` section 6.6).
//!
//! Profile pictures are larger than a frame. `FetchPicture` therefore
//! returns [`PicturePart`]s: [`picture_parts`] cuts a picture, [`pictures`]
//! joins the parts and checks their order and sizes. Checking the bytes
//! against the hash is the caller's: this crate does not hash.
//!
//! # Example
//!
//! ```
//! use parties_proto::bulk::{self, BulkCollector};
//! use parties_proto::v2::{
//!     ClientFrame, FetchHistory, HistoryPage, Message, client_frame, response,
//! };
//!
//! let request = ClientFrame {
//!     request_id: 3,
//!     reason: String::new(),
//!     body: Some(client_frame::Body::FetchHistory(FetchHistory {
//!         channel_id: 9,
//!         limit: 2,
//!         ..FetchHistory::default()
//!     })),
//! };
//!
//! // The server: one page, as the frames of the stream.
//! let page = HistoryPage {
//!     messages: vec![
//!         Message { id: 1, channel_id: 9, text: "hello".into(), ..Message::default() },
//!         Message { id: 2, channel_id: 9, text: "there".into(), ..Message::default() },
//!     ],
//!     reached_start: true,
//!     reached_end: true,
//! };
//! let frames = bulk::split(3, response::Payload::FetchHistory(page.clone()))?;
//!
//! // The client: every frame, then the end of the stream.
//! let mut collector = BulkCollector::new(&request)?;
//! for frame in frames {
//!     collector.push(frame)?;
//! }
//! let result = collector.finish()?;
//! assert_eq!(result.payload, Some(response::Payload::FetchHistory(page)));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use bytes::{Bytes, BytesMut};
use thiserror::Error;

use crate::limits::{
    AUDIT_PAGE, BAN_PAGE, HISTORY_PAGE, JOIN_CODE_PAGE, MAX_BULK_FRAME_LEN, MAX_MEMBER_LOOKUP,
    MAX_PICTURE_LEN, MAX_PICTURES_PER_FETCH, MAX_PINS_PER_CHANNEL, MAX_TRACK_PREVIEW_LEN,
    MEMBER_PAGE, PICTURE_PART_LEN, SEARCH_PAGE,
};
use crate::pack::{Packer, PartTooLarge};
use crate::request::RequestKind;
use crate::v2::client_frame::Body;
use crate::v2::response::Payload;
use crate::v2::{
    AuditPage, BanPage, ClientFrame, FetchPicture, HistoryPage, JoinCodePage, MemberPage,
    PictureFormat, PicturePage, PicturePart, PinsPage, Response, SearchPage, Status, StatusCode,
    TrackPreviewPage,
};

/// How many parts the largest picture takes.
const MAX_PARTS_PER_PICTURE: usize = MAX_PICTURE_LEN.div_ceil(PICTURE_PART_LEN);

/// How many parts the largest preview of a track takes.
const MAX_PARTS_PER_TRACK_PREVIEW: usize = MAX_TRACK_PREVIEW_LEN.div_ceil(PICTURE_PART_LEN);

// ---------------------------------------------------------------------------
// Pages
// ---------------------------------------------------------------------------

/// What the pages of the bulk requests have in common: one repeated field
/// and fields that are sent once.
trait Page: prost::Message + Default {
    /// An entry of the repeated field.
    type Entry: prost::Message;

    /// The repeated field.
    fn entries(&mut self) -> &mut Vec<Self::Entry>;

    /// Merges the fields of `part` that are sent once.
    fn absorb_head(&mut self, part: &Self);

    /// The page as the payload of a response.
    fn wrap(self) -> Payload;
}

macro_rules! page {
    ($page:ident, $variant:ident, $entries:ident: $entry:ty $(, $flag:ident)*) => {
        impl Page for $page {
            type Entry = $entry;

            fn entries(&mut self) -> &mut Vec<$entry> {
                &mut self.$entries
            }

            fn absorb_head(&mut self, part: &Self) {
                // The pattern names every field, so a field added to the
                // page does not compile until it is merged here.
                let Self { $entries: _ $(, $flag)* } = part;
                $( self.$flag |= *$flag; )*
            }

            fn wrap(self) -> Payload {
                Payload::$variant(self)
            }
        }
    };
}

page!(HistoryPage, FetchHistory, messages: crate::v2::Message, reached_start, reached_end);
page!(SearchPage, SearchMessages, messages: crate::v2::Message, reached_end);
page!(PinsPage, FetchPins, messages: crate::v2::Message);
page!(MemberPage, ListMembers, members: crate::v2::Member, reached_end);
page!(BanPage, ListBans, bans: crate::v2::Ban, reached_end);
page!(JoinCodePage, ListJoinCodes, join_codes: crate::v2::JoinCode, reached_end);
page!(AuditPage, FetchAuditLog, entries: crate::v2::AuditEntry, reached_end);
page!(PicturePage, FetchPicture, parts: PicturePart);

impl Page for TrackPreviewPage {
    type Entry = Bytes;

    fn entries(&mut self) -> &mut Vec<Bytes> {
        &mut self.parts
    }

    fn absorb_head(&mut self, part: &Self) {
        // The pattern names every field, so a field added to the page does
        // not compile until it is merged here. The fields that are sent
        // once are 0 in every frame but the first.
        let Self {
            version,
            width,
            height,
            size,
            parts: _,
        } = part;
        self.version = self.version.max(*version);
        self.width = self.width.max(*width);
        self.height = self.height.max(*height);
        self.size = self.size.max(*size);
    }

    fn wrap(self) -> Payload {
        Payload::FetchTrackPreview(self)
    }
}

/// Runs `$body` with `$page` bound to the page of a bulk payload; gives
/// `$otherwise` for the payload of any other request.
macro_rules! with_page {
    ($payload:expr, $page:ident => $body:expr, _ => $otherwise:expr) => {
        match $payload {
            Payload::FetchHistory($page) => $body,
            Payload::SearchMessages($page) => $body,
            Payload::FetchPins($page) => $body,
            Payload::ListMembers($page) => $body,
            Payload::ListBans($page) => $body,
            Payload::ListJoinCodes($page) => $body,
            Payload::FetchAuditLog($page) => $body,
            Payload::FetchPicture($page) => $body,
            Payload::FetchTrackPreview($page) => $body,
            _ => $otherwise,
        }
    };
}

/// The request whose result `payload` is, when it is a bulk request.
fn kind_of(payload: &Payload) -> Option<RequestKind> {
    Some(match payload {
        Payload::FetchHistory(_) => RequestKind::FetchHistory,
        Payload::SearchMessages(_) => RequestKind::SearchMessages,
        Payload::FetchPins(_) => RequestKind::FetchPins,
        Payload::ListMembers(_) => RequestKind::ListMembers,
        Payload::ListBans(_) => RequestKind::ListBans,
        Payload::ListJoinCodes(_) => RequestKind::ListJoinCodes,
        Payload::FetchAuditLog(_) => RequestKind::FetchAuditLog,
        Payload::FetchPicture(_) => RequestKind::FetchPicture,
        Payload::FetchTrackPreview(_) => RequestKind::FetchTrackPreview,
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// The server's side
// ---------------------------------------------------------------------------

/// Why a page cannot be sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum BulkSplitError {
    /// The payload is not the page of a bulk request.
    #[error("the payload is not the page of a bulk request")]
    NotAPage,
    /// One entry of the page, or its fields that are sent once, do not fit
    /// a frame by themselves.
    #[error("a part of the page of {len} bytes does not fit one frame")]
    PartTooLarge {
        /// The encoded length of the part, in bytes.
        len: usize,
    },
}

impl From<PartTooLarge> for BulkSplitError {
    fn from(part: PartTooLarge) -> Self {
        Self::PartTooLarge { len: part.0 }
    }
}

/// Splits the page of a bulk request into the frames of its stream, each
/// within the limit of a bulk frame. There is at least one frame: an empty
/// page is one frame with an empty page.
///
/// The frames carry no status, which means OK. The entries keep their
/// order, and the fields that are sent once are in the first frame.
///
/// # Errors
///
/// [`BulkSplitError::NotAPage`] when `page` is the result of a request that
/// is not a bulk request, and [`BulkSplitError::PartTooLarge`] when an entry
/// does not fit a frame.
pub fn split(request_id: u32, page: Payload) -> Result<Vec<Response>, BulkSplitError> {
    split_with(request_id, page, MAX_BULK_FRAME_LEN)
}

/// As [`split`], with frames of at most `max_frame_len` bytes of message. A
/// limit above the bulk stream's is lowered to it.
///
/// # Errors
///
/// As [`split`].
pub fn split_with(
    request_id: u32,
    page: Payload,
    max_frame_len: usize,
) -> Result<Vec<Response>, BulkSplitError> {
    let max_frame_len = max_frame_len.min(MAX_BULK_FRAME_LEN);
    // A frame is a `Response`: the request id (a key and at most five
    // bytes), then the page with a key of two bytes and its length.
    let budget = max_frame_len
        .saturating_sub(1 + 5)
        .saturating_sub(2 + prost::length_delimiter_len(max_frame_len));
    with_page!(page, page => split_page(request_id, page, budget), _ => Err(BulkSplitError::NotAPage))
}

fn split_page<P: Page>(
    request_id: u32,
    mut page: P,
    budget: usize,
) -> Result<Vec<Response>, BulkSplitError> {
    let entries = core::mem::take(page.entries());
    let mut packer = Packer::new(page, budget)?;
    for entry in entries {
        packer.push(entry, P::entries)?;
    }
    Ok(packer
        .finish()
        .into_iter()
        .map(|part| Response {
            request_id,
            status: None,
            payload: Some(part.wrap()),
        })
        .collect())
}

/// The one frame that refuses a bulk request or reports its failure. On a
/// stream that already carried frames it is the last one, and the client
/// discards what came before it.
#[must_use]
pub fn failure(request_id: u32, status: Status) -> Response {
    Response {
        request_id,
        status: Some(status),
        payload: None,
    }
}

/// Cuts one picture into the parts `FetchPicture` returns for it: every
/// part but the last carries [`PICTURE_PART_LEN`] bytes. The parts are
/// slices of `data`, not copies.
///
/// `index` is the place of the picture's hash in the request. A picture
/// longer than [`MAX_PICTURE_LEN`] gives no parts: the server never stores
/// one.
#[must_use]
pub fn picture_parts(index: u32, format: PictureFormat, data: &Bytes) -> Vec<PicturePart> {
    let Ok(size) = u32::try_from(data.len()) else {
        return Vec::new();
    };
    if data.is_empty() || data.len() > MAX_PICTURE_LEN {
        return Vec::new();
    }
    (0..data.len())
        .step_by(PICTURE_PART_LEN)
        .map(|start| {
            let end = data.len().min(start + PICTURE_PART_LEN);
            let first = start == 0;
            PicturePart {
                index,
                format: if first { format.into() } else { 0 },
                size: if first { size } else { 0 },
                data: data.slice(start..end),
                missing: false,
            }
        })
        .collect()
}

/// The part that says the server holds no picture with the hash at `index`
/// of the request.
#[must_use]
pub fn missing_picture(index: u32) -> PicturePart {
    PicturePart {
        index,
        missing: true,
        ..PicturePart::default()
    }
}

// ---------------------------------------------------------------------------
// The client's side
// ---------------------------------------------------------------------------

/// Why the frames of a bulk stream are not a result. The client resets the
/// stream and treats the request as failed; the connection stays open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum BulkError {
    /// The frame holds no request, or one that does not travel on a bulk
    /// stream.
    #[error("the request is not a bulk request")]
    NotABulkRequest,
    /// The request asks for more than it may: too many pictures or members
    /// by id, or none at all where at least one is needed.
    #[error("the bulk request names {found} entries; it may name 1 to {max}")]
    BadRequest {
        /// How many entries the request names.
        found: usize,
        /// How many it may name.
        max: usize,
    },
    /// The stream finished without a single frame.
    #[error("the bulk stream finished without a frame")]
    Empty,
    /// A frame answers another request id than the one sent.
    #[error("a bulk frame answers request {found}, not request {expected}")]
    WrongRequest {
        /// The id of the request that was sent.
        expected: u32,
        /// The id the frame carries.
        found: u32,
    },
    /// A frame without a failure status carries no page, or the page of
    /// another request.
    #[error("a bulk frame does not carry the page of its request")]
    WrongPage,
    /// A frame follows the frame that reported a failure.
    #[error("a bulk frame follows the frame that ended the result")]
    AfterFailure,
    /// The frames hold more entries than the request allows.
    #[error("the bulk result has more than {max} entries")]
    TooManyEntries {
        /// How many entries the request allows.
        max: usize,
    },
}

/// Collects the [`Response`] frames of one bulk stream.
///
/// Feed it every frame with [`BulkCollector::push`] and call
/// [`BulkCollector::finish`] when the server finishes the stream. Drop it
/// when the stream is reset: a reset stream has no result.
#[derive(Clone, Debug)]
pub struct BulkCollector {
    kind: RequestKind,
    request_id: u32,
    max_entries: usize,
    entries: usize,
    /// The frames merged so far, or the frame that reported a failure.
    result: Option<Response>,
    failed: bool,
}

impl BulkCollector {
    /// A collector for the answer to `request`.
    ///
    /// # Errors
    ///
    /// [`BulkError::NotABulkRequest`] when `request` does not belong on a
    /// bulk stream, and [`BulkError::BadRequest`] when it names more
    /// pictures or members than a request may.
    pub fn new(request: &ClientFrame) -> Result<Self, BulkError> {
        let body = request.body.as_ref().ok_or(BulkError::NotABulkRequest)?;
        let max_entries = max_entries(body)?;
        Ok(Self {
            kind: RequestKind::of(body),
            request_id: request.request_id,
            max_entries,
            entries: 0,
            result: None,
            failed: false,
        })
    }

    /// How many entries the result may hold: what the request asked for,
    /// within the default and the maximum of its kind.
    #[must_use]
    pub const fn max_entries(&self) -> usize {
        self.max_entries
    }

    /// Whether a frame reported a failure. Nothing may follow it.
    #[must_use]
    pub const fn has_failed(&self) -> bool {
        self.failed
    }

    /// Adds the next frame of the stream.
    ///
    /// # Errors
    ///
    /// A [`BulkError`] when the frame does not belong to the result. The
    /// collector is then of no further use.
    pub fn push(&mut self, frame: Response) -> Result<(), BulkError> {
        if self.failed {
            return Err(BulkError::AfterFailure);
        }
        if frame.request_id != self.request_id {
            return Err(BulkError::WrongRequest {
                expected: self.request_id,
                found: frame.request_id,
            });
        }
        if frame
            .status
            .as_ref()
            .is_some_and(|status| status.code != StatusCode::Ok as i32)
        {
            // The failure replaces whatever arrived before it.
            self.failed = true;
            self.entries = 0;
            self.result = Some(Response {
                payload: None,
                ..frame
            });
            return Ok(());
        }
        let mut payload = frame.payload.ok_or(BulkError::WrongPage)?;
        if kind_of(&payload) != Some(self.kind) {
            return Err(BulkError::WrongPage);
        }
        let added = with_page!(&mut payload, page => page.entries().len(), _ => 0);
        self.entries = self.entries.saturating_add(added);
        if self.entries > self.max_entries {
            return Err(BulkError::TooManyEntries {
                max: self.max_entries,
            });
        }
        match &mut self.result {
            Some(result) => merge(result, payload),
            None => {
                self.result = Some(Response {
                    request_id: self.request_id,
                    status: None,
                    payload: Some(payload),
                });
            }
        }
        Ok(())
    }

    /// The server finished the stream: the whole result. Either a response
    /// with a failure status and no page, or a response with the page put
    /// together.
    ///
    /// # Errors
    ///
    /// [`BulkError::Empty`] when no frame arrived.
    pub fn finish(self) -> Result<Response, BulkError> {
        self.result.ok_or(BulkError::Empty)
    }
}

/// How many entries the answer to a bulk request may hold.
fn max_entries(body: &Body) -> Result<usize, BulkError> {
    let page = |limit: crate::limits::PageLimit, asked: u32| {
        usize::try_from(limit.resolve(asked)).unwrap_or(usize::MAX)
    };
    Ok(match body {
        Body::FetchHistory(request) => page(HISTORY_PAGE, request.limit),
        Body::SearchMessages(request) => page(SEARCH_PAGE, request.limit),
        Body::FetchPins(_) => MAX_PINS_PER_CHANNEL,
        Body::ListMembers(request) if !request.user_ids.is_empty() => {
            let found = request.user_ids.len();
            if found > MAX_MEMBER_LOOKUP {
                return Err(BulkError::BadRequest {
                    found,
                    max: MAX_MEMBER_LOOKUP,
                });
            }
            found
        }
        Body::ListMembers(request) => page(MEMBER_PAGE, request.limit),
        Body::ListBans(request) => page(BAN_PAGE, request.limit),
        Body::ListJoinCodes(request) => page(JOIN_CODE_PAGE, request.limit),
        Body::FetchAuditLog(request) => page(AUDIT_PAGE, request.limit),
        Body::FetchPicture(request) => {
            let found = request.sha512.len();
            if found == 0 || found > MAX_PICTURES_PER_FETCH {
                return Err(BulkError::BadRequest {
                    found,
                    max: MAX_PICTURES_PER_FETCH,
                });
            }
            found * MAX_PARTS_PER_PICTURE
        }
        Body::FetchTrackPreview(_) => MAX_PARTS_PER_TRACK_PREVIEW,
        _ => return Err(BulkError::NotABulkRequest),
    })
}

/// Merges the page of the next frame into the result so far. Both are
/// pages of the same request: the caller checked.
fn merge(result: &mut Response, part: Payload) {
    fn absorb<P: Page>(into: &mut P, mut part: P) {
        into.absorb_head(&part);
        into.entries().append(part.entries());
    }
    match (&mut result.payload, part) {
        (Some(Payload::FetchHistory(into)), Payload::FetchHistory(part)) => absorb(into, part),
        (Some(Payload::SearchMessages(into)), Payload::SearchMessages(part)) => absorb(into, part),
        (Some(Payload::FetchPins(into)), Payload::FetchPins(part)) => absorb(into, part),
        (Some(Payload::ListMembers(into)), Payload::ListMembers(part)) => absorb(into, part),
        (Some(Payload::ListBans(into)), Payload::ListBans(part)) => absorb(into, part),
        (Some(Payload::ListJoinCodes(into)), Payload::ListJoinCodes(part)) => absorb(into, part),
        (Some(Payload::FetchAuditLog(into)), Payload::FetchAuditLog(part)) => absorb(into, part),
        (Some(Payload::FetchPicture(into)), Payload::FetchPicture(part)) => absorb(into, part),
        (Some(Payload::FetchTrackPreview(into)), Payload::FetchTrackPreview(part)) => {
            absorb(into, part);
        }
        // Not reached: `push` lets only pages of the collector's request
        // through. A page of another kind would replace nothing.
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Pictures
// ---------------------------------------------------------------------------

/// Why the parts of a `FetchPicture` result are not the pictures asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PictureError {
    /// A part names a picture the request did not ask for, or the parts
    /// are not in the order of the request.
    #[error("part {part} is out of order or names no picture of the request")]
    OutOfOrder {
        /// The place of the part in the page.
        part: usize,
    },
    /// The first part of a picture announces no size, or one above
    /// [`MAX_PICTURE_LEN`].
    #[error("picture {index} announces {size} bytes; a picture has 1 to 131072")]
    BadSize {
        /// The place of the picture in the request.
        index: usize,
        /// The size announced.
        size: u32,
    },
    /// The first part of a picture names no format this version knows.
    #[error("picture {index} has the unknown format {format}")]
    UnknownFormat {
        /// The place of the picture in the request.
        index: usize,
        /// The number of the format.
        format: i32,
    },
    /// A part is not of the length the chunking rule gives it: every part
    /// but the last of a picture carries [`PICTURE_PART_LEN`] bytes, and
    /// the parts together carry the size announced.
    #[error("picture {index} has a part of the wrong length")]
    BadPart {
        /// The place of the picture in the request.
        index: usize,
    },
    /// The page ends before every picture of the request is complete.
    #[error("the page ends before picture {index} is complete")]
    Incomplete {
        /// The place of the first picture that is not complete.
        index: usize,
    },
}

/// One picture of a `FetchPicture` result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedPicture {
    /// The file format.
    pub format: PictureFormat,
    /// The bytes of the picture. The caller checks them against the hash
    /// it asked for before it uses them.
    pub data: Bytes,
}

/// Joins the parts of a `FetchPicture` result into pictures: one entry for
/// every hash of the request, in its order, `None` where the server holds
/// no such picture.
///
/// A picture that came in one part is a slice of the frame that carried
/// it; a longer one is copied once into a buffer of its announced size.
///
/// # Errors
///
/// A [`PictureError`] when the parts break the rules of
/// [`PicturePart`]: the result is then not to be used.
pub fn pictures(
    request: &FetchPicture,
    page: PicturePage,
) -> Result<Vec<Option<FetchedPicture>>, PictureError> {
    /// A picture whose parts are still arriving.
    struct Open {
        format: PictureFormat,
        size: usize,
        data: BytesMut,
    }

    let wanted = request.sha512.len();
    let mut done: Vec<Option<FetchedPicture>> =
        Vec::with_capacity(wanted.min(MAX_PICTURES_PER_FETCH));
    let mut open: Option<Open> = None;

    for (place, part) in page.parts.into_iter().enumerate() {
        let index = done.len();
        let names_current = usize::try_from(part.index).is_ok_and(|named| named == index);
        if !names_current || index >= wanted {
            return Err(PictureError::OutOfOrder { part: place });
        }
        let Some(picture) = &mut open else {
            // The first part of the picture at `index`.
            if part.missing {
                if !part.data.is_empty() {
                    return Err(PictureError::BadPart { index });
                }
                done.push(None);
                continue;
            }
            let size = usize::try_from(part.size).unwrap_or(usize::MAX);
            if size == 0 || size > MAX_PICTURE_LEN {
                return Err(PictureError::BadSize {
                    index,
                    size: part.size,
                });
            }
            let format = match PictureFormat::try_from(part.format) {
                Ok(PictureFormat::Unspecified) | Err(_) => {
                    return Err(PictureError::UnknownFormat {
                        index,
                        format: part.format,
                    });
                }
                Ok(format) => format,
            };
            if size <= PICTURE_PART_LEN && part.data.len() == size {
                done.push(Some(FetchedPicture {
                    format,
                    data: part.data,
                }));
            } else if size > PICTURE_PART_LEN && part.data.len() == PICTURE_PART_LEN {
                let mut data = BytesMut::with_capacity(size);
                data.extend_from_slice(&part.data);
                open = Some(Open { format, size, data });
            } else {
                return Err(PictureError::BadPart { index });
            }
            continue;
        };
        // A further part of the picture at `index`.
        let left = picture.size - picture.data.len();
        let last = part.data.len() == left;
        let full = part.data.len() == PICTURE_PART_LEN && left > PICTURE_PART_LEN;
        if part.missing || !(last || full) {
            return Err(PictureError::BadPart { index });
        }
        picture.data.extend_from_slice(&part.data);
        if last {
            let Some(picture) = open.take() else {
                continue;
            };
            done.push(Some(FetchedPicture {
                format: picture.format,
                data: picture.data.freeze(),
            }));
        }
    }

    if open.is_some() || done.len() != wanted {
        return Err(PictureError::Incomplete { index: done.len() });
    }
    Ok(done)
}

// ---------------------------------------------------------------------------
// Preview pictures of video tracks
// ---------------------------------------------------------------------------

/// The page that carries the preview of a track: the PNG `data` cut into
/// parts of [`PICTURE_PART_LEN`] bytes, slices of `data` and not copies.
/// `width` and `height` are what the header of the PNG states
/// ([`crate::preview::check`]).
///
/// A picture that is empty or longer than [`MAX_TRACK_PREVIEW_LEN`] gives
/// the page that says there is none: the server never holds one.
#[must_use]
pub fn track_preview_page(version: u32, width: u32, height: u32, data: &Bytes) -> TrackPreviewPage {
    let Ok(size) = u32::try_from(data.len()) else {
        return no_track_preview();
    };
    if version == 0 || data.is_empty() || data.len() > MAX_TRACK_PREVIEW_LEN {
        return no_track_preview();
    }
    TrackPreviewPage {
        version,
        width,
        height,
        size,
        parts: (0..data.len())
            .step_by(PICTURE_PART_LEN)
            .map(|start| data.slice(start..data.len().min(start + PICTURE_PART_LEN)))
            .collect(),
    }
}

/// The page that says the server holds no preview of the track.
#[must_use]
pub fn no_track_preview() -> TrackPreviewPage {
    TrackPreviewPage::default()
}

/// Why the page of a `FetchTrackPreview` result is not a preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum TrackPreviewPageError {
    /// The page says there is no preview and carries one all the same.
    #[error("a page without a version carries a picture")]
    Unversioned,
    /// The parts are not of the lengths the chunking rule gives them: every
    /// part but the last carries [`PICTURE_PART_LEN`] bytes, and the parts
    /// together carry the size announced.
    #[error("the preview has a part of the wrong length")]
    BadPart,
    /// The bytes are not a preview, or not the one the page describes.
    #[error(transparent)]
    Picture(#[from] crate::preview::TrackPreviewError),
    /// The page states another size in pixels than the header of its PNG.
    #[error("the page states another size than its picture")]
    SizeMismatch,
}

/// The preview of a track as it was fetched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedTrackPreview {
    /// Which preview of the track this is.
    pub version: u32,
    /// The width in pixels the header of the PNG states.
    pub width: u32,
    /// The height in pixels the header of the PNG states.
    pub height: u32,
    /// The PNG.
    pub data: Bytes,
}

/// Joins the parts of a `FetchTrackPreview` result into the picture, and
/// checks it as the server did ([`crate::preview::check`]): `None` when
/// the server holds no preview of the track.
///
/// A picture that came in one part is a slice of the frame that carried
/// it; a longer one is copied once into a buffer of its announced size.
///
/// # Errors
///
/// A [`TrackPreviewPageError`] when the page breaks the rules of
/// [`TrackPreviewPage`]: the result is then not to be used.
pub fn track_preview(
    page: TrackPreviewPage,
) -> Result<Option<FetchedTrackPreview>, TrackPreviewPageError> {
    let TrackPreviewPage {
        version,
        width,
        height,
        size,
        mut parts,
    } = page;
    if version == 0 {
        let empty = width == 0 && height == 0 && size == 0 && parts.is_empty();
        return if empty {
            Ok(None)
        } else {
            Err(TrackPreviewPageError::Unversioned)
        };
    }
    let size = usize::try_from(size).unwrap_or(usize::MAX);
    if size == 0 || size > MAX_TRACK_PREVIEW_LEN {
        return Err(crate::preview::TrackPreviewError::BadLength {
            len: size,
            max: MAX_TRACK_PREVIEW_LEN,
        }
        .into());
    }
    let chunked = parts.len() == size.div_ceil(PICTURE_PART_LEN)
        && parts.iter().enumerate().all(|(place, part)| {
            let start = place * PICTURE_PART_LEN;
            part.len() == size.saturating_sub(start).min(PICTURE_PART_LEN)
        });
    if !chunked {
        return Err(TrackPreviewPageError::BadPart);
    }
    let data = if parts.len() == 1 {
        parts.pop().unwrap_or_default()
    } else {
        let mut whole = BytesMut::with_capacity(size);
        for part in &parts {
            whole.extend_from_slice(part);
        }
        whole.freeze()
    };
    if crate::preview::check(&data)? != (width, height) {
        return Err(TrackPreviewPageError::SizeMismatch);
    }
    Ok(Some(FetchedTrackPreview {
        version,
        width,
        height,
        data,
    }))
}
