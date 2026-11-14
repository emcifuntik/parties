//! The cuvid bitstream parser.
//!
//! The parser is fed a bitstream and calls back, on the calling thread and
//! before [`Parser::parse`] returns, for three events: a sequence starts, a
//! picture can be decoded, a picture can be shown. The callbacks arrive as
//! methods of [`ParserEvents`] on a handler that is passed to each `parse`
//! call, so the handler can borrow whatever it needs for that call only.
//!
//! Two things the C interface leaves to its caller are handled here. A
//! callback that fails makes the parser stop calling back, and `parse`
//! returns that failure even though cuvid itself reports success. And a
//! panic in a handler never crosses the C frames: it is caught, the parser
//! is told the callback failed, and the panic resumes after cuvid has
//! returned.

use core::any::Any;
use core::ffi::{c_int, c_void};
use core::ptr::{self, NonNull};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use super::sequence::DisplayArea;
use super::{ChromaFormat, Cuvid};
use crate::codec::Codec;
use crate::error::{Error, Result};
use crate::sys::cuvid as sys;

/// What a sequence header says about the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoFormat {
    /// The codec, if it is one of this crate's.
    pub codec: Option<Codec>,
    /// The codec as cuvid names it (`sys::cuvid::cudaVideoCodec`).
    pub raw_codec: i32,
    /// The width of the coded picture.
    pub coded_width: u32,
    /// The height of the coded picture.
    pub coded_height: u32,
    /// The part of the coded picture that is shown.
    pub display_area: DisplayArea,
    /// The chroma format, if it is a known one.
    pub chroma: Option<ChromaFormat>,
    /// The chroma format as cuvid names it.
    pub raw_chroma: i32,
    /// Bits per luma sample.
    pub bit_depth_luma: u32,
    /// Bits per chroma sample.
    pub bit_depth_chroma: u32,
    /// The fewest decode surfaces the parser needs for this sequence.
    pub min_decode_surfaces: u32,
    /// Whether every picture is a frame (no fields).
    pub progressive: bool,
    /// The frame rate the stream declares, as numerator and denominator;
    /// zero when it declares none.
    pub frame_rate: (u32, u32),
}

impl VideoFormat {
    fn from_raw(raw: &sys::CUVIDEOFORMAT) -> Self {
        Self {
            codec: Codec::ALL
                .into_iter()
                .find(|codec| codec.cuvid() == raw.codec),
            raw_codec: raw.codec,
            coded_width: raw.coded_width,
            coded_height: raw.coded_height,
            display_area: DisplayArea {
                left: raw.display_area.left,
                top: raw.display_area.top,
                right: raw.display_area.right,
                bottom: raw.display_area.bottom,
            },
            chroma: ChromaFormat::from_raw(raw.chroma_format),
            raw_chroma: raw.chroma_format,
            bit_depth_luma: u32::from(raw.bit_depth_luma_minus8) + 8,
            bit_depth_chroma: u32::from(raw.bit_depth_chroma_minus8) + 8,
            min_decode_surfaces: u32::from(raw.min_num_decode_surfaces),
            progressive: raw.progressive_sequence != 0,
            frame_rate: (raw.frame_rate.numerator, raw.frame_rate.denominator),
        }
    }
}

/// One picture the parser has cut out of the bitstream, ready to be handed
/// to [`Decoder::decode`](super::Decoder::decode).
///
/// It points into the parser's buffers and is only valid during the
/// callback it arrives in, which is what the lifetime says.
pub struct PictureParams<'a> {
    raw: &'a mut sys::CUVIDPICPARAMS,
}

impl PictureParams<'_> {
    /// The index of the decode surface the picture goes to.
    #[must_use]
    pub fn picture_index(&self) -> i32 {
        self.raw.CurrPicIdx
    }

    /// Whether the picture is intra-coded.
    #[must_use]
    pub fn is_intra(&self) -> bool {
        self.raw.intra_pic_flag != 0
    }

    /// Whether later pictures refer to this one.
    #[must_use]
    pub fn is_reference(&self) -> bool {
        self.raw.ref_pic_flag != 0
    }

    /// The size of the picture's bitstream, in bytes.
    #[must_use]
    pub fn bitstream_len(&self) -> usize {
        self.raw.nBitstreamDataLen as usize
    }

    pub(crate) fn as_raw(&mut self) -> *mut sys::CUVIDPICPARAMS {
        self.raw
    }
}

impl core::fmt::Debug for PictureParams<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PictureParams")
            .field("picture_index", &self.picture_index())
            .field("is_intra", &self.is_intra())
            .finish_non_exhaustive()
    }
}

/// A decoded picture that is due for display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayInfo {
    /// The index of the decode surface that holds the picture.
    pub picture_index: i32,
    /// Whether the picture is a progressive frame.
    pub progressive_frame: bool,
    /// For interlaced pictures, whether the top field comes first.
    pub top_field_first: bool,
    /// The timestamp of the packet the picture came in.
    pub timestamp: i64,
}

/// What the parser reports while it is fed.
///
/// An error returned from a method stops the parser's callbacks for the
/// rest of the call and is what [`Parser::parse`] returns.
pub trait ParserEvents {
    /// A sequence starts, or its header is repeated. Returns the number of
    /// decode surfaces the parser may cycle through, which is the number
    /// the decoder was created with; at least one.
    fn sequence(&mut self, format: &VideoFormat) -> Result<u32>;

    /// A picture is ready to be decoded.
    fn decode(&mut self, picture: &mut PictureParams<'_>) -> Result<()>;

    /// A decoded picture is due for display.
    fn display(&mut self, info: &DisplayInfo) -> Result<()>;
}

/// How a parser is set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParserOptions {
    /// How many decode surfaces the parser assumes until the first
    /// sequence callback says otherwise.
    pub max_decode_surfaces: u32,
    /// How many pictures the parser may hold back to put them in display
    /// order. Zero shows every picture as soon as it is decoded, which is
    /// right for streams without B-frames.
    pub max_display_delay: u32,
}

impl Default for ParserOptions {
    /// What the C++ decoder uses: ten surfaces to start with, no delay.
    fn default() -> Self {
        Self {
            max_decode_surfaces: 10,
            max_display_delay: 0,
        }
    }
}

/// What goes with a packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PacketFlags {
    /// The packet ends a picture. Set it when every packet is one whole
    /// access unit: the parser then emits the picture at once instead of
    /// waiting for the next packet to prove it complete, which saves a
    /// frame of latency.
    pub end_of_picture: bool,
    /// The packet does not continue the previous one (a seek, a loss).
    pub discontinuity: bool,
}

/// What the callbacks share with the `parse` call that is running.
struct Slot {
    handler: Option<NonNull<dyn ParserEvents>>,
    failure: Option<Error>,
    panic: Option<Box<dyn Any + Send>>,
}

/// A cuvid video parser.
pub struct Parser {
    cuvid: Cuvid,
    raw: NonNull<c_void>,
    /// Owned; the parser's user-data pointer. It is a raw pointer and not a
    /// `Box` because the callbacks reach it through cuvid while `parse`
    /// holds `&mut self`.
    slot: NonNull<Slot>,
}

// SAFETY: the parser handle is not tied to a thread, the slot is owned by
// this value, and its handler pointer is only set for the duration of a
// `parse` call, which borrows the parser exclusively.
unsafe impl Send for Parser {}

impl Parser {
    /// Creates a parser for `codec`.
    pub fn new(cuvid: &Cuvid, codec: Codec, options: ParserOptions) -> Result<Self> {
        if options.max_decode_surfaces == 0 {
            return Err(Error::InvalidArgument(
                "a parser needs at least one decode surface",
            ));
        }
        let slot = Box::new(Slot {
            handler: None,
            failure: None,
            panic: None,
        });
        let slot = NonNull::from(Box::leak(slot));
        let mut params = sys::CUVIDPARSERPARAMS {
            CodecType: codec.cuvid(),
            ulMaxNumDecodeSurfaces: options.max_decode_surfaces,
            ulMaxDisplayDelay: options.max_display_delay,
            pUserData: slot.as_ptr().cast(),
            pfnSequenceCallback: Some(on_sequence),
            pfnDecodePicture: Some(on_decode),
            pfnDisplayPicture: Some(on_display),
            ..Default::default()
        };
        let mut raw: *mut c_void = ptr::null_mut();
        // SAFETY: `params` is initialised, its callbacks have the types the
        // header declares, and its user data lives as long as the parser.
        let code = unsafe { (cuvid.fns().create_video_parser)(&mut raw, &mut params) };
        let created = cuvid.check("cuvidCreateVideoParser", code).and_then(|()| {
            NonNull::new(raw).ok_or(Error::InvalidArgument("cuvid returned no parser"))
        });
        match created {
            Ok(raw) => Ok(Self {
                cuvid: cuvid.clone(),
                raw,
                slot,
            }),
            Err(error) => {
                // SAFETY: the slot came from `Box::leak` above and no parser
                // exists that could still reach it.
                drop(unsafe { Box::from_raw(slot.as_ptr()) });
                Err(error)
            }
        }
    }

    /// Feeds one packet of bitstream. `handler` receives the events it
    /// causes before the call returns.
    ///
    /// The decoder objects the handler drives need their CUDA context; the
    /// types of this crate make it current themselves.
    ///
    /// # Errors
    ///
    /// The error of the first handler method that failed, or cuvid's own.
    /// After an error the pictures up to the next keyframe cannot be
    /// trusted.
    pub fn parse(
        &mut self,
        data: &[u8],
        timestamp: i64,
        flags: PacketFlags,
        handler: &mut dyn ParserEvents,
    ) -> Result<()> {
        let payload_size =
            u32::try_from(data.len()).map_err(|_| Error::InvalidArgument("packet too large"))?;
        let mut raw_flags = sys::CUVID_PKT_TIMESTAMP;
        if flags.end_of_picture {
            raw_flags |= sys::CUVID_PKT_ENDOFPICTURE;
        }
        if flags.discontinuity {
            raw_flags |= sys::CUVID_PKT_DISCONTINUITY;
        }
        let mut packet = sys::CUVIDSOURCEDATAPACKET {
            flags: raw_flags as u32,
            payload_size,
            payload: data.as_ptr(),
            timestamp,
        };
        self.run(&mut packet, handler)
    }

    /// Tells the parser the stream has ended, so that it emits the pictures
    /// it still holds.
    pub fn flush(&mut self, handler: &mut dyn ParserEvents) -> Result<()> {
        let mut packet = sys::CUVIDSOURCEDATAPACKET {
            flags: sys::CUVID_PKT_ENDOFSTREAM as u32,
            payload_size: 0,
            payload: ptr::null(),
            timestamp: 0,
        };
        self.run(&mut packet, handler)
    }

    fn run(
        &mut self,
        packet: &mut sys::CUVIDSOURCEDATAPACKET,
        handler: &mut dyn ParserEvents,
    ) -> Result<()> {
        let handler: NonNull<dyn ParserEvents + '_> = NonNull::from(handler);
        // SAFETY: only the lifetime of the trait object changes. The
        // pointer is stored in the slot for the duration of the cuvid call
        // below and removed before this function returns, so it is never
        // used after `handler`'s borrow ends.
        let handler: NonNull<dyn ParserEvents + 'static> = unsafe { core::mem::transmute(handler) };
        // SAFETY: the slot is owned by `self` and nothing else refers to it
        // outside a cuvid call.
        unsafe {
            let slot = self.slot.as_ptr();
            (*slot).handler = Some(handler);
            (*slot).failure = None;
            (*slot).panic = None;
        }
        // SAFETY: the parser is live, the packet is initialised and its
        // payload outlives the call. No reference to the slot is held here
        // while the callbacks use it.
        let code = unsafe { (self.cuvid.fns().parse_video_data)(self.raw.as_ptr(), packet) };
        // SAFETY: cuvid has returned, so no callback is running.
        let (failure, panic) = unsafe {
            let slot = self.slot.as_ptr();
            (*slot).handler = None;
            ((*slot).failure.take(), (*slot).panic.take())
        };
        if let Some(panic) = panic {
            resume_unwind(panic);
        }
        if let Some(failure) = failure {
            return Err(failure);
        }
        self.cuvid.check("cuvidParseVideoData", code)
    }
}

impl Drop for Parser {
    fn drop(&mut self) {
        // SAFETY: the parser is live and destroyed once. No handler is set,
        // so a callback made during destruction does nothing.
        unsafe { (self.cuvid.fns().destroy_video_parser)(self.raw.as_ptr()) };
        // SAFETY: the slot came from `Box::leak` in `new`, and the parser
        // that could reach it is gone.
        drop(unsafe { Box::from_raw(self.slot.as_ptr()) });
    }
}

impl core::fmt::Debug for Parser {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Parser").finish_non_exhaustive()
    }
}

/// Runs one handler method for a callback and turns its outcome into the
/// integer cuvid expects: `failed` when a callback has already failed in
/// this call, when the method fails, or when it panics.
///
/// # Safety
///
/// `user` must be the user-data pointer of a parser created by
/// [`Parser::new`].
unsafe fn dispatch(
    user: *mut c_void,
    failed: c_int,
    call: impl FnOnce(&mut dyn ParserEvents) -> Result<c_int>,
) -> c_int {
    // SAFETY: `user` is the slot of a live parser (the caller's contract).
    // Callbacks run inside a cuvid call made by `Parser::run` or
    // `Parser::drop`, neither of which holds a reference to the slot
    // meanwhile, and cuvid makes them one at a time.
    let slot = unsafe { &mut *user.cast::<Slot>() };
    if slot.failure.is_some() || slot.panic.is_some() {
        return failed;
    }
    let Some(mut handler) = slot.handler else {
        // No `parse` call is running (the parser is being destroyed).
        return failed;
    };
    // SAFETY: the pointer was made from the exclusive borrow `run` holds
    // for the whole cuvid call, and nothing else uses the handler until
    // that call returns.
    let handler = unsafe { handler.as_mut() };
    match catch_unwind(AssertUnwindSafe(|| call(handler))) {
        Ok(Ok(value)) => value,
        Ok(Err(error)) => {
            slot.failure = Some(error);
            failed
        }
        Err(panic) => {
            slot.panic = Some(panic);
            failed
        }
    }
}

unsafe extern "C" fn on_sequence(user: *mut c_void, format: *mut sys::CUVIDEOFORMAT) -> c_int {
    if format.is_null() {
        return 0;
    }
    // SAFETY: cuvid passes a valid format for the duration of the callback.
    let format = VideoFormat::from_raw(unsafe { &*format });
    // SAFETY: `user` is the user data the parser was created with.
    unsafe {
        dispatch(user, 0, |handler| {
            let surfaces = handler.sequence(&format)?;
            // Zero would tell cuvid the callback failed.
            Ok(c_int::try_from(surfaces.max(1)).unwrap_or(c_int::MAX))
        })
    }
}

unsafe extern "C" fn on_decode(user: *mut c_void, picture: *mut sys::CUVIDPICPARAMS) -> c_int {
    if picture.is_null() {
        return 0;
    }
    // SAFETY: cuvid passes valid picture parameters that nothing else
    // touches for the duration of the callback.
    let raw = unsafe { &mut *picture };
    let mut picture = PictureParams { raw };
    // SAFETY: `user` is the user data the parser was created with.
    unsafe { dispatch(user, 0, |handler| handler.decode(&mut picture).map(|()| 1)) }
}

unsafe extern "C" fn on_display(user: *mut c_void, info: *mut sys::CUVIDPARSERDISPINFO) -> c_int {
    if info.is_null() {
        // The end-of-stream notification: nothing to show.
        return 1;
    }
    // SAFETY: cuvid passes valid display information for the duration of
    // the callback.
    let raw = unsafe { &*info };
    let info = DisplayInfo {
        picture_index: raw.picture_index,
        progressive_frame: raw.progressive_frame != 0,
        top_field_first: raw.top_field_first != 0,
        timestamp: raw.timestamp,
    };
    // SAFETY: `user` is the user data the parser was created with.
    unsafe { dispatch(user, 0, |handler| handler.display(&info).map(|()| 1)) }
}
