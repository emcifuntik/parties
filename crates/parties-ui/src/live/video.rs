//! The pictures of a stream on their way to the screen, and what the driver
//! remembers of a stream's statistics between two samples.
//!
//! Nothing here waits, and nothing here is state of the window: a frame is
//! not state. The driver holds one [`Surface`] per stream that is on show
//! and looks at it ([`Surface::look`]); the window draws the picture of the
//! toolkit the surface owns ([`Surface::image`]).
//!
//! # The way of a picture
//!
//! ```text
//! engine: picture slot (latest picture wins)
//!    │  Surface::look: is there a newer one? one comparison
//!    ▼
//! texture of a hardware decoder on the card that draws ─ no copy ──▶ lurq draws that texture
//! CoreVideo buffer of the decoder of a Mac ───────────── no copy ──▶ lurq draws that buffer
//! I420 planes of a software decoder, or of the capture ── one copy ──▶ NV12 buffer, reused
//! NV12 of a hardware decoder, in memory ──────────────── one copy ──▶ (the same)
//!                                                                  │ lurq uploads it; the shader converts
//!                                                                  ▼
//!                                                          the picture in the window
//! ```
//!
//! - **None for a picture on the graphics card** (Windows), counted apart
//!   ([`PictureCounters::on_card`]). The decoder hands out a texture it
//!   shares (`parties_encdec::card`); the toolkit is given the handles of
//!   its set once ([`CardOpener`]), and after that the number of the
//!   texture each picture is in, with the lease that keeps the decoder
//!   from writing it: the toolkit lets go of the lease when the card has
//!   finished drawing. The main window and a stream in a window of its own
//!   draw the same picture of the toolkit, each with its own hold.
//! - **On a Mac the same way is shorter.** There is one graphics card, and
//!   the system's decoder gives each picture in a buffer Metal draws where
//!   it is. The toolkit is given the buffer ([`CardOpener`]) and holds it
//!   for as long as it draws it, which keeps the decoder from writing it.
//! - **What the toolkit found is heeded** (`CardFrames::way`). It cannot
//!   draw the textures at all: the picture leaves the window, so that the
//!   place of the stream says it waits and is not black, and the engine is
//!   asked for the stream in memory ([`Look::Left`]). It copies them
//!   through memory because another card draws by now: they are shown, and
//!   the engine is asked once for a decoder on that card.
//! - **One copy on this side for a picture in memory**, counted
//!   ([`PictureCounters::copied`]).
//!   The toolkit takes NV12 (`lurq::images::StreamingImage`) and converts
//!   the colours in its shader, with the BT.709 limited-range matrix the
//!   decoders of Parties output. The planes of a software decoder are
//!   I420: the copy interleaves the two chroma planes on its way. A
//!   hardware decoder that is not on the card that draws hands out NV12 in
//!   memory (`parties_encdec::Surface::Nv12`): the copy is a plain one,
//!   row by row only where its rows are padded. Either goes into a buffer
//!   the toolkit hands back once it has uploaded it: no picture-sized
//!   allocation per frame. The toolkit then uploads the buffer, which a
//!   picture in memory cannot be spared.
//! - **No turn per picture.** The picture of the toolkit is given new
//!   pixels in place. The view model learns of a surface when it is made
//!   and when the size of its stream changes; a frame is counted there
//!   (`ShellModel::announce_pictures`) and changes nothing of the state.
//! - **One frame of the window per picture.** A camera preview of 30
//!   pictures a second has a window of 144 Hz draw 30 times a second, and a
//!   stream that stands still has it draw nothing. The main window is drawn
//!   by the toolkit, which each new picture wakes: no component is rendered.
//!   A stream in a window of its own is drawn because the picture there, one
//!   small component, follows that count: lurq 0.85.0 draws a second window
//!   for nothing else.
//! - **A captured texture is not drawn.** The user's own preview of a
//!   captured screen is a small copy the capture's device reads back for it
//!   (`parties_core::video::preview`, at most 1280 x 720, at the frame
//!   rate of the share, only while this surface reads it). The capture's
//!   own texture reaches this surface only when that preview was given up:
//!   it belongs to the capture and is shared with no other device. It is counted
//!   ([`Look::Undrawable`], [`PictureCounters::undrawable`]) and the
//!   stream is shown without a picture.
//! - **An odd size loses a line.** The toolkit's NV12 has even sides; a
//!   picture with an odd one is drawn without its last column or row.

use core::time::Duration;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

#[cfg(any(windows, target_vendor = "apple"))]
use lurq::images::NativeImageData;
#[cfg(windows)]
use lurq::images::{CardCrop, CardFrame, CardFramesWay};
#[cfg(target_vendor = "apple")]
use lurq::images::{CvPixelBufferFrames, cv_pixel_buffer_frames_drawn};
use lurq::images::{ImageData, StreamingImage};
use parties_core::video::Codec;
#[cfg(target_vendor = "apple")]
use parties_core::video::PixelBuffer;
#[cfg(any(windows, target_vendor = "apple"))]
use parties_core::video::{Anew, DrawingCard};
#[cfg(windows)]
use parties_core::video::{CardPicture, CardTextures};
use parties_core::{VideoDiagnostics, VideoFrames};

use super::limits::{
    FREEZE_WINDOW, MAX_FREEZE_MARKS, MAX_SURFACE_SIDE, MAX_UNDECODABLE_REMEMBERED,
    UNDECODABLE_NOTICE_AFTER,
};

/// Writes the NV12 picture of three I420 planes into `out`, which keeps its
/// allocation: the Y plane as it is, then the U and V planes interleaved.
/// The planes have no padding: `width` bytes a row of Y, half of it,
/// rounded up, a row of U and of V.
///
/// Returns the size of the picture written: `width` and `height` with an
/// odd side made even by leaving its last column or row out. `None` when
/// nothing is left of the picture then, when a side is longer than
/// [`MAX_SURFACE_SIDE`], or when a plane is shorter than its size says;
/// `out` is empty then.
pub fn nv12_from_i420(
    out: &mut Vec<u8>,
    (y, u, v): (&[u8], &[u8], &[u8]),
    width: u32,
    height: u32,
) -> Option<(u32, u32)> {
    out.clear();
    if width > MAX_SURFACE_SIDE || height > MAX_SURFACE_SIDE {
        return None;
    }
    let (source_width, source_height) = (width as usize, height as usize);
    let (even_width, even_height) = (source_width & !1, source_height & !1);
    if even_width == 0 || even_height == 0 {
        return None;
    }
    let chroma_stride = source_width.div_ceil(2);
    let chroma_rows = source_height.div_ceil(2);
    let chroma_len = chroma_stride.checked_mul(chroma_rows)?;
    if y.len() < source_width.checked_mul(source_height)?
        || u.len() < chroma_len
        || v.len() < chroma_len
    {
        return None;
    }
    let luma = even_width * even_height;
    out.reserve(luma + luma / 2);
    if even_width == source_width {
        out.extend_from_slice(&y[..luma]);
    } else {
        for row in y.chunks_exact(source_width).take(even_height) {
            out.extend_from_slice(&row[..even_width]);
        }
    }
    out.resize(luma + luma / 2, 0);
    let rows = out[luma..]
        .chunks_exact_mut(even_width)
        .zip(u.chunks_exact(chroma_stride))
        .zip(v.chunks_exact(chroma_stride));
    for ((pairs, u_row), v_row) in rows {
        for ((pair, u), v) in pairs.chunks_exact_mut(2).zip(u_row).zip(v_row) {
            pair[0] = *u;
            pair[1] = *v;
        }
    }
    // Even sides of at most `MAX_SURFACE_SIDE`: both fit.
    Some((
        u32::try_from(even_width).ok()?,
        u32::try_from(even_height).ok()?,
    ))
}

/// Writes an NV12 picture whose two planes have `stride` bytes per row (a
/// hardware decoder's picture in memory) into `out`, which keeps its
/// allocation: a plain copy of both planes, row by row only when the rows
/// are longer than the picture or a side is odd.
///
/// Returns the size written, as [`nv12_from_i420`] does: an odd side made
/// even by leaving its last column or row out. `None` when nothing is left,
/// a side is longer than [`MAX_SURFACE_SIDE`], the stride is shorter than
/// the width rounded up to even, or a plane is shorter than its size says;
/// `out` is empty then.
pub fn nv12_from_nv12(
    out: &mut Vec<u8>,
    (y, uv): (&[u8], &[u8]),
    stride: usize,
    width: u32,
    height: u32,
) -> Option<(u32, u32)> {
    out.clear();
    if width > MAX_SURFACE_SIDE || height > MAX_SURFACE_SIDE {
        return None;
    }
    let (source_width, source_height) = (width as usize, height as usize);
    let (even_width, even_height) = (source_width & !1, source_height & !1);
    if even_width == 0 || even_height == 0 || stride < (source_width + 1) & !1 {
        return None;
    }
    let chroma_rows = source_height.div_ceil(2);
    if y.len() < stride.checked_mul(source_height)? || uv.len() < stride.checked_mul(chroma_rows)? {
        return None;
    }
    let luma = even_width * even_height;
    out.reserve(luma + luma / 2);
    if stride == even_width {
        // Rows without padding: each plane is one copy.
        out.extend_from_slice(&y[..luma]);
        out.extend_from_slice(&uv[..luma / 2]);
    } else {
        for row in y.chunks(stride).take(even_height) {
            out.extend_from_slice(&row[..even_width]);
        }
        for row in uv.chunks(stride).take(even_height / 2) {
            out.extend_from_slice(&row[..even_width]);
        }
    }
    Some((
        u32::try_from(even_width).ok()?,
        u32::try_from(even_height).ok()?,
    ))
}

/// The toolkit's side of the shared textures of a decoder, for the host
/// that makes one of the other: it takes raw handles, which this crate,
/// having no `unsafe`, cannot vouch for.
#[cfg(windows)]
pub use lurq::images::{CardFrames, CardSurface};

/// The toolkit's side of a picture in a CoreVideo buffer, for the host that
/// makes one of the other: it takes a raw reference, which this crate,
/// having no `unsafe`, cannot vouch for.
#[cfg(target_vendor = "apple")]
pub use lurq::images::MacosCvPixelBuffer as DrawnBuffer;

/// The graphics card the windows draw with, once one has drawn; `None`
/// before that, and with a renderer that draws nothing from a card. It is
/// what [`VideoHost::with_drawing_card`](parties_core::video::VideoHost::with_drawing_card)
/// asks for.
#[cfg(windows)]
#[must_use]
pub fn drawing_card() -> Option<DrawingCard> {
    lurq::images::card_frames_adapter()
        .map(|luid| DrawingCard::new(luid, lurq::images::card_frames_nv12()))
}

/// The graphics card of the Mac, once a window has drawn with Metal; `None`
/// before that. There is only the one, so it has no number. It is what
/// [`VideoHost::with_drawing_card`](parties_core::video::VideoHost::with_drawing_card)
/// asks for.
#[cfg(target_vendor = "apple")]
#[must_use]
pub fn drawing_card() -> Option<DrawingCard> {
    cv_pixel_buffer_frames_drawn().then(|| DrawingCard::new((0, 0), true))
}

/// Makes the toolkit's frames of the textures a decoder shares, once for
/// each set of them; on a Mac, of each picture's buffer. The host of the
/// window gives it ([`LiveOptions::card`](super::LiveOptions::card)); the
/// default makes none, and streams are shown from memory then.
#[derive(Clone, Default)]
pub struct CardOpener {
    #[cfg(any(windows, target_vendor = "apple"))]
    open: Option<Arc<OpenTextures>>,
}

/// The function of a [`CardOpener`]. `None` when the frames cannot be made.
#[cfg(windows)]
type OpenTextures = dyn Fn(&CardTextures) -> Option<CardFrames> + Send + Sync;

/// The function of a [`CardOpener`]. `None` when the picture is in no buffer
/// the toolkit draws.
#[cfg(target_vendor = "apple")]
type OpenTextures = dyn Fn(&PixelBuffer) -> Option<DrawnBuffer> + Send + Sync;

#[cfg(target_vendor = "apple")]
impl CardOpener {
    /// An opener that calls `open`.
    #[must_use]
    pub fn new(open: impl Fn(&PixelBuffer) -> Option<DrawnBuffer> + Send + Sync + 'static) -> Self {
        Self {
            open: Some(Arc::new(open)),
        }
    }

    fn open(&self, buffer: &PixelBuffer) -> Option<DrawnBuffer> {
        self.open.as_ref().and_then(|open| open(buffer))
    }
}

#[cfg(windows)]
impl CardOpener {
    /// An opener that calls `open`.
    #[must_use]
    pub fn new(open: impl Fn(&CardTextures) -> Option<CardFrames> + Send + Sync + 'static) -> Self {
        Self {
            open: Some(Arc::new(open)),
        }
    }

    fn open(&self, textures: &CardTextures) -> Option<CardFrames> {
        self.open.as_ref().and_then(|open| open(textures))
    }
}

impl core::fmt::Debug for CardOpener {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("CardOpener(..)")
    }
}

/// Where the pictures of a stream come to the screen from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureSource {
    /// Each is drawn from the texture its decoder left it in.
    GraphicsCard,
    /// Each passes through system memory: copied by the decoder or by the
    /// toolkit, or decoded there.
    Memory,
}

/// What became of the pictures of the streams on show, counted from the
/// start of the core ([`LiveCore::picture_counters`](super::LiveCore::picture_counters)).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PictureCounters {
    /// Pictures copied into a surface of the window: one copy each.
    pub copied: u64,
    /// Pictures handed to the toolkit as a texture of the graphics card:
    /// no copy on this side.
    pub on_card: u64,
    /// Pictures that were not drawn: a texture the toolkit does not take,
    /// or a size the window does not draw.
    pub undrawable: u64,
}

/// What a look at a surface found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// No picture newer than the one that is drawn.
    Nothing,
    /// A new picture was drawn into the picture the window has.
    Drawn,
    /// A new picture was drawn into a new picture of the toolkit: the
    /// first one of the stream, or the first of another size. The window
    /// has to be given [`Surface::image`] again.
    Remade,
    /// A new picture could not be drawn: it is a texture the toolkit does
    /// not take, or has no size the window draws. `news` for the first
    /// such picture of a surface that does not expect it.
    Undrawable { news: bool },
    /// The toolkit cannot draw the textures the stream's pictures are in.
    /// The surface has no picture any more, which the window has to be
    /// told; the pictures come in memory from the next keyframe on, which
    /// was asked for.
    Left,
}

/// The picture of the toolkit a surface owns.
enum Shown {
    /// Pixels in memory, replaced in place.
    Memory(StreamingImage),
    /// The textures of a decoder.
    #[cfg(windows)]
    Card {
        textures: CardTextures,
        frames: CardFrames,
        image: NativeImageData,
    },
    /// The buffers of a decoder, one after the other.
    #[cfg(target_vendor = "apple")]
    Buffers {
        frames: CvPixelBufferFrames,
        image: NativeImageData,
    },
}

/// Where the pictures of one stream on show are drawn.
pub struct Surface {
    frames: VideoFrames,
    /// The generation of the slot that was looked at last.
    seen: u64,
    /// The picture of the toolkit, with its size. Made with the first
    /// picture of the stream, and again when the size changes, or the
    /// textures.
    image: Option<(Shown, (u32, u32))>,
    /// Makes the toolkit's frames of a decoder's textures.
    #[cfg(any(windows, target_vendor = "apple"))]
    opener: CardOpener,
    /// The toolkit does not draw the textures of this stream: they are not
    /// given to it again.
    #[cfg(any(windows, target_vendor = "apple"))]
    refused: bool,
    /// A decoder on the card that draws was asked for: once is enough,
    /// for one that is on it already would be asked for again and again.
    #[cfg(windows)]
    followed: bool,
    /// A buffer that was filled and then not taken: kept for the next
    /// picture.
    spare: Vec<u8>,
    drawn: u64,
    undrawable: u64,
}

impl core::fmt::Debug for Surface {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Surface")
            .field("size", &self.image.as_ref().map(|(_, size)| *size))
            .field("drawn", &self.drawn)
            .field("undrawable", &self.undrawable)
            .finish_non_exhaustive()
    }
}

impl Surface {
    /// A surface for the pictures of `frames`. Nothing is drawn until the
    /// first look finds a picture. `opener` hands the toolkit the textures
    /// of a decoder that leaves its pictures on the graphics card.
    #[cfg_attr(not(any(windows, target_vendor = "apple")), allow(unused_variables))]
    pub fn new(frames: VideoFrames, opener: &CardOpener) -> Self {
        Self {
            #[cfg(any(windows, target_vendor = "apple"))]
            opener: opener.clone(),
            #[cfg(any(windows, target_vendor = "apple"))]
            refused: false,
            #[cfg(windows)]
            followed: false,
            frames,
            seen: 0,
            image: None,
            spare: Vec::new(),
            drawn: 0,
            undrawable: 0,
        }
    }

    /// The picture the window draws, once the stream has had one.
    pub fn image(&self) -> Option<ImageData> {
        self.image.as_ref().map(|(shown, _)| match shown {
            Shown::Memory(image) => image.image_data(),
            #[cfg(windows)]
            Shown::Card { image, .. } => image.image_data(),
            #[cfg(target_vendor = "apple")]
            Shown::Buffers { image, .. } => image.image_data(),
        })
    }

    /// Where the pictures come to the screen from, as the toolkit found
    /// it; `None` while there is no picture, or nothing drew it yet.
    pub fn source(&self) -> Option<PictureSource> {
        match &self.image.as_ref()?.0 {
            Shown::Memory(_) => Some(PictureSource::Memory),
            #[cfg(windows)]
            Shown::Card { frames, .. } => match frames.way()? {
                CardFramesWay::Card => Some(PictureSource::GraphicsCard),
                CardFramesWay::Memory => Some(PictureSource::Memory),
                CardFramesWay::Nowhere => None,
            },
            #[cfg(target_vendor = "apple")]
            Shown::Buffers { .. } => {
                cv_pixel_buffer_frames_drawn().then_some(PictureSource::GraphicsCard)
            }
        }
    }

    /// Whether the picture drawn last was handed to the toolkit as a
    /// texture.
    pub fn on_card(&self) -> bool {
        !matches!(self.image, None | Some((Shown::Memory(_), _)))
    }

    /// How many pictures were drawn.
    pub const fn drawn(&self) -> u64 {
        self.drawn
    }

    /// Whether the surface reads the slot `frames` reads: the engine makes
    /// a new slot when a stream is given back and asked for again.
    pub fn reads(&self, frames: &VideoFrames) -> bool {
        match (self.frames.received(), frames.received()) {
            (Some(mine), Some(theirs)) => Arc::ptr_eq(mine, theirs),
            (None, None) => match (self.frames.preview(), frames.preview()) {
                (Some(mine), Some(theirs)) => Arc::ptr_eq(mine, theirs),
                _ => false,
            },
            _ => false,
        }
    }

    /// Looks for a picture that is newer than the one drawn, and draws it.
    /// Never waits: the slot hands out a pointer.
    pub fn look(&mut self) -> Look {
        // Also without a new picture: the toolkit finds out how it draws
        // the textures after it was given the first one.
        #[cfg(any(windows, target_vendor = "apple"))]
        if self.heed_the_way() {
            return Look::Left;
        }
        let Some((generation, picture)) = self.frames.newer_than(self.seen) else {
            return Look::Nothing;
        };
        self.seen = generation;
        let frame = picture.picture();
        #[cfg(windows)]
        if let Some(card) = frame.as_card() {
            return self.look_at_card(card, (frame.width, frame.height));
        }
        #[cfg(target_vendor = "apple")]
        if let Some(buffer) = frame.as_pixel_buffer() {
            return self.look_at_buffer(buffer, (frame.width, frame.height));
        }
        let size = if frame.as_i420().is_some() || frame.as_nv12().is_some() {
            // The buffer the toolkit is done with, or the one kept here.
            let mut buffer = self
                .image
                .as_ref()
                .and_then(|(shown, _)| match shown {
                    Shown::Memory(image) => image.take_nv12_buffer(),
                    #[cfg(windows)]
                    Shown::Card { .. } => None,
                    #[cfg(target_vendor = "apple")]
                    Shown::Buffers { .. } => None,
                })
                .unwrap_or_else(|| core::mem::take(&mut self.spare));
            let size = match (frame.as_i420(), frame.as_nv12()) {
                (Some(planes), _) => nv12_from_i420(
                    &mut buffer,
                    (planes.y(), planes.u(), planes.v()),
                    planes.width(),
                    planes.height(),
                ),
                (None, Some(planes)) => nv12_from_nv12(
                    &mut buffer,
                    (planes.y(), planes.uv()),
                    planes.stride(),
                    planes.width(),
                    planes.height(),
                ),
                (None, None) => None,
            };
            self.spare = buffer;
            size
        } else {
            None
        };
        let Some(size) = size else {
            self.undrawable += 1;
            return Look::Undrawable {
                news: self.undrawable == 1,
            };
        };
        let pixels = core::mem::take(&mut self.spare);
        self.drawn += 1;
        match &self.image {
            Some((Shown::Memory(image), current)) if *current == size => {
                image.set_nv12(pixels);
                Look::Drawn
            }
            _ => {
                // Drawn when a picture was copied, and not at the rate
                // of the display: see the module documentation.
                let image = StreamingImage::new_nv12(pixels, size.0, size.1);
                self.image = Some((Shown::Memory(image), size));
                Look::Remade
            }
        }
    }

    /// Acts on what the toolkit found when it opened the textures. Returns
    /// whether the picture was taken away because it cannot draw them.
    #[cfg(windows)]
    fn heed_the_way(&mut self) -> bool {
        let Some((Shown::Card { frames, .. }, _)) = &self.image else {
            return false;
        };
        match frames.way() {
            Some(CardFramesWay::Nowhere) => {
                self.image = None;
                self.refuse_card();
                true
            }
            Some(CardFramesWay::Memory) if !self.followed => {
                self.followed = true;
                self.ask_anew(Anew::OnThisCard);
                false
            }
            _ => false,
        }
    }

    /// Acts on whether the toolkit draws buffers where they are. Returns
    /// whether the picture was taken away because it does not.
    #[cfg(target_vendor = "apple")]
    fn heed_the_way(&mut self) -> bool {
        let gone = matches!(self.image, Some((Shown::Buffers { .. }, _)))
            && !cv_pixel_buffer_frames_drawn();
        if gone {
            self.image = None;
            self.refuse_card();
        }
        gone
    }

    /// No textures from now on.
    #[cfg(any(windows, target_vendor = "apple"))]
    fn refuse_card(&mut self) {
        self.refused = true;
        self.ask_anew(Anew::InMemory);
    }

    #[cfg(any(windows, target_vendor = "apple"))]
    fn ask_anew(&self, anew: Anew) {
        if let Some(slot) = self.frames.received() {
            slot.ask_anew(anew);
        }
    }

    /// Draws a picture that is in a buffer of the system's.
    #[cfg(target_vendor = "apple")]
    fn look_at_buffer(&mut self, buffer: &PixelBuffer, size: (u32, u32)) -> Look {
        let opened = if self.refused {
            None
        } else {
            self.opener.open(buffer)
        };
        let Some(buffer) = opened else {
            if !self.refused {
                self.refuse_card();
            }
            // The pictures of the old decoder until the keyframe comes.
            self.undrawable += 1;
            return Look::Undrawable { news: false };
        };
        self.drawn += 1;
        if let Some((Shown::Buffers { frames, .. }, current)) = &self.image
            && *current == size
        {
            frames.show(buffer);
            return Look::Drawn;
        }
        let frames = CvPixelBufferFrames::new();
        frames.show(buffer);
        self.image = Some((
            Shown::Buffers {
                image: NativeImageData::from_cv_pixel_buffer_frames(size.0, size.1, frames.clone()),
                frames,
            },
            size,
        ));
        Look::Remade
    }

    /// Draws a picture that is on the graphics card.
    #[cfg(windows)]
    fn look_at_card(&mut self, card: &CardPicture, size: (u32, u32)) -> Look {
        let layout = card.layout();
        let frame = CardFrame::of(card.index())
            .crop(CardCrop {
                left: layout.crop_x,
                top: layout.crop_y,
                width: size.0,
                height: size.1,
            })
            .lease(card.lease());
        if let Some((
            Shown::Card {
                textures, frames, ..
            },
            current,
        )) = &self.image
            && *current == size
            && textures.same(card.textures())
        {
            frames.show(frame);
            self.drawn += 1;
            return Look::Drawn;
        }
        let opened = if self.refused {
            None
        } else {
            self.opener.open(card.textures())
        };
        let Some(frames) = opened else {
            if !self.refused {
                self.refuse_card();
            }
            // The pictures of the old decoder until the keyframe comes.
            self.undrawable += 1;
            return Look::Undrawable { news: false };
        };
        frames.show(frame);
        self.drawn += 1;
        self.image = Some((
            Shown::Card {
                textures: card.textures().clone(),
                image: NativeImageData::from_card_frames(size.0, size.1, frames.clone()),
                frames,
            },
            size,
        ));
        Look::Remade
    }
}

/// When the count of freezes of one watched stream moved. The engine counts
/// the freezes of a stream from its start; the window says how many there
/// were lately.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FreezeWindow {
    /// The count at the moments it changed, oldest first: at most
    /// [`MAX_FREEZE_MARKS`], of which at most one is older than the
    /// window.
    marks: VecDeque<(Duration, u64)>,
}

impl FreezeWindow {
    /// Takes a sample: `total` freezes since the stream started, at `at`
    /// on a clock that only goes forward.
    pub fn record(&mut self, at: Duration, total: u64) {
        match self.marks.back() {
            Some((_, last)) if *last == total => {}
            // A count that went back is another pipeline's: it starts over.
            Some((_, last)) if *last > total => {
                self.marks.clear();
                self.marks.push_back((at, total));
            }
            _ => self.marks.push_back((at, total)),
        }
        // Of what is older than the window, the newest mark says what the
        // count was when the window began.
        let start = at.saturating_sub(FREEZE_WINDOW);
        while self.marks.len() >= 2 && self.marks[1].0 <= start {
            self.marks.pop_front();
        }
        while self.marks.len() > MAX_FREEZE_MARKS {
            self.marks.pop_front();
        }
    }

    /// How many freezes there were in the window that ends at `at`.
    pub fn recent(&self, at: Duration) -> u64 {
        let start = at.saturating_sub(FREEZE_WINDOW);
        let Some((_, latest)) = self.marks.back() else {
            return 0;
        };
        // The count when the window began: that of the newest mark at or
        // before it, or of the first sample there was.
        let base = self
            .marks
            .iter()
            .take_while(|(marked, _)| *marked <= start)
            .last()
            .or_else(|| self.marks.front())
            .map_or(0, |(_, total)| *total);
        latest.saturating_sub(base)
    }
}

/// The freezes of every stream the sessions watch, by session and track.
/// It holds a window for a stream only while its session's statistics list
/// it: at most as many as the engine has sessions times the streams one
/// watches.
#[derive(Clone, Debug, Default)]
pub struct FreezeBook {
    windows: BTreeMap<(u32, u32), FreezeWindow>,
}

impl FreezeBook {
    /// Takes the statistics a session published at `at`.
    pub fn sample(&mut self, session: u32, diagnostics: &VideoDiagnostics, at: Duration) {
        self.windows
            .retain(|(of, track), _| *of != session || diagnostics.watched(*track).is_some());
        for stream in &diagnostics.watched {
            self.windows
                .entry((session, stream.track_id))
                .or_default()
                .record(at, stream.stats.freezes);
        }
    }

    /// Forgets the sessions that are gone.
    pub fn keep_sessions(&mut self, alive: impl Fn(u32) -> bool) {
        self.windows.retain(|(session, _), _| alive(*session));
    }

    /// How often each watched stream of a session froze lately, by track.
    pub fn recent(&self, session: u32, at: Duration) -> BTreeMap<u32, u32> {
        self.windows
            .range((session, u32::MIN)..=(session, u32::MAX))
            .map(|((_, track), window)| {
                (*track, u32::try_from(window.recent(at)).unwrap_or(u32::MAX))
            })
            .collect()
    }
}

/// What a sample of a session's statistics changed about the watched
/// streams this device cannot decode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Undecodable {
    /// A stream lost its decoder, got one again, or is of another codec
    /// now: the line in place of its picture is another one. Worth a turn
    /// whether or not the statistics are on show.
    pub changed: bool,
    /// The streams that have been without a decoder for
    /// [`UNDECODABLE_NOTICE_AFTER`] and were not told so yet, by track,
    /// with the codec nothing decodes: each gets one notice.
    pub overdue: Vec<(u32, Codec)>,
}

/// The watched streams no decoder can be made for
/// (`WatchedStream::cannot_be_shown`), by session and track: which codec,
/// and since when. Like [`FreezeBook`] it is fed every sample of the
/// statistics, on show or not, and holds a row only while a session's
/// statistics list the stream as undecodable.
#[derive(Clone, Debug, Default)]
pub struct UndecodableBook {
    /// The codec that cannot be decoded, and when that was first seen.
    since: BTreeMap<(u32, u32), (Codec, Duration)>,
    /// The streams that were given the notice, oldest first: at most
    /// [`MAX_UNDECODABLE_REMEMBERED`].
    told: VecDeque<(u32, u32)>,
}

impl UndecodableBook {
    /// Takes the statistics a session published at `at`, on a clock that
    /// only goes forward.
    pub fn sample(
        &mut self,
        session: u32,
        diagnostics: &VideoDiagnostics,
        at: Duration,
    ) -> Undecodable {
        let mut found = Undecodable::default();
        let before = self.since.len();
        // A stream that decodes again, or is not watched any more, leaves.
        self.since.retain(|(of, track), _| {
            *of != session
                || diagnostics
                    .watched(*track)
                    .is_some_and(|stream| stream.cannot_be_shown().is_some())
        });
        found.changed = self.since.len() != before;
        for stream in &diagnostics.watched {
            let Some(codec) = stream.cannot_be_shown() else {
                continue;
            };
            let key = (session, stream.track_id);
            let since = match self.since.get(&key) {
                Some((known, since)) if *known == codec => *since,
                // New, or another codec than before: the wait starts over.
                _ => {
                    self.since.insert(key, (codec, at));
                    found.changed = true;
                    at
                }
            };
            if at.saturating_sub(since) >= UNDECODABLE_NOTICE_AFTER && !self.told.contains(&key) {
                self.told.push_back(key);
                if self.told.len() > MAX_UNDECODABLE_REMEMBERED {
                    self.told.pop_front();
                }
                found.overdue.push((stream.track_id, codec));
            }
        }
        found
    }

    /// Forgets the sessions that are gone.
    pub fn keep_sessions(&mut self, alive: impl Fn(u32) -> bool) {
        self.since.retain(|(session, _), _| alive(*session));
        self.told.retain(|(session, _)| alive(*session));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture whose Y samples count up, with U all `u` and V all `v`.
    fn planes(width: usize, height: usize, u: u8, v: u8) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let chroma = width.div_ceil(2) * height.div_ceil(2);
        (
            (0..width * height).map(|at| (at % 251) as u8).collect(),
            vec![u; chroma],
            vec![v; chroma],
        )
    }

    #[test]
    fn an_even_picture_keeps_its_luma_and_interleaves_its_chroma() {
        let (y, mut u, mut v) = planes(4, 2, 0, 0);
        u.copy_from_slice(&[10, 11]);
        v.copy_from_slice(&[20, 21]);
        let mut out = vec![0xff; 3];
        let size = nv12_from_i420(&mut out, (&y, &u, &v), 4, 2);
        assert_eq!(size, Some((4, 2)));
        assert_eq!(out[..8], y[..]);
        assert_eq!(out[8..], [10, 20, 11, 21]);
    }

    #[test]
    fn an_odd_picture_loses_its_last_column_and_row() {
        // 5 by 3: three chroma samples a row, two chroma rows.
        let (y, u, v) = planes(5, 3, 7, 9);
        let mut out = Vec::new();
        assert_eq!(nv12_from_i420(&mut out, (&y, &u, &v), 5, 3), Some((4, 2)));
        assert_eq!(out.len(), 4 * 2 + 4);
        assert_eq!(out[..4], y[..4]);
        assert_eq!(out[4..8], y[5..9]);
        assert_eq!(out[8..], [7, 9, 7, 9]);
    }

    #[test]
    fn what_is_no_picture_is_refused() {
        let (y, u, v) = planes(4, 4, 1, 2);
        let mut out = vec![1, 2, 3];
        // A side of one pixel leaves nothing.
        assert_eq!(nv12_from_i420(&mut out, (&y, &u, &v), 1, 4), None);
        assert!(out.is_empty());
        assert_eq!(nv12_from_i420(&mut out, (&y, &u, &v), 4, 0), None);
        // Planes shorter than the size says.
        assert_eq!(nv12_from_i420(&mut out, (&y[..15], &u, &v), 4, 4), None);
        assert_eq!(nv12_from_i420(&mut out, (&y, &u[..3], &v), 4, 4), None);
        assert_eq!(nv12_from_i420(&mut out, (&y, &u, &v[..3]), 4, 4), None);
        // A size no codec makes.
        assert_eq!(
            nv12_from_i420(&mut out, (&y, &u, &v), MAX_SURFACE_SIDE + 2, 2),
            None
        );
        assert_eq!(
            nv12_from_i420(&mut out, (&y, &u, &v), u32::MAX, u32::MAX),
            None
        );
        assert!(out.is_empty());
    }

    #[test]
    fn the_buffer_is_reused() {
        let (y, u, v) = planes(64, 36, 3, 4);
        let mut out = Vec::new();
        nv12_from_i420(&mut out, (&y, &u, &v), 64, 36).expect("a picture");
        let (pointer, capacity) = (out.as_ptr(), out.capacity());
        nv12_from_i420(&mut out, (&y, &u, &v), 64, 36).expect("a picture");
        assert_eq!((out.as_ptr(), out.capacity()), (pointer, capacity));
    }

    /// An NV12 picture with `stride` bytes per row: luma samples that
    /// count up, chroma pairs `(u, v)`, and 0xEE in the padding.
    fn nv12(width: usize, height: usize, stride: usize, u: u8, v: u8) -> (Vec<u8>, Vec<u8>) {
        let mut y = vec![0xEE; stride * height];
        for row in 0..height {
            for col in 0..width {
                y[row * stride + col] = ((row * width + col) % 251) as u8;
            }
        }
        let mut uv = vec![0xEE; stride * height.div_ceil(2)];
        for row in 0..height.div_ceil(2) {
            for pair in 0..width.div_ceil(2) {
                uv[row * stride + 2 * pair] = u;
                uv[row * stride + 2 * pair + 1] = v;
            }
        }
        (y, uv)
    }

    #[test]
    fn a_tight_nv12_picture_is_copied_as_it_is() {
        let (y, uv) = nv12(6, 4, 6, 10, 20);
        let mut out = Vec::new();
        assert_eq!(nv12_from_nv12(&mut out, (&y, &uv), 6, 6, 4), Some((6, 4)));
        assert_eq!(out[..24], y[..]);
        assert_eq!(out[24..], uv[..]);
    }

    #[test]
    fn a_padded_nv12_picture_loses_its_padding() {
        // 1920 wide in rows of 2048, as a decoder's surface may have.
        let (y, uv) = nv12(8, 4, 16, 3, 4);
        let mut out = Vec::new();
        assert_eq!(nv12_from_nv12(&mut out, (&y, &uv), 16, 8, 4), Some((8, 4)));
        assert_eq!(out.len(), 8 * 4 * 3 / 2);
        assert!(!out.contains(&0xEE), "no padding byte is copied");
        assert_eq!(out[8..16], y[16..24]);
        assert_eq!(out[32..], [3, 4, 3, 4, 3, 4, 3, 4, 3, 4, 3, 4, 3, 4, 3, 4]);
    }

    #[test]
    fn an_odd_nv12_picture_loses_its_last_column_and_row() {
        // 5 by 3: rows of 6 bytes, the sixth luma byte padding.
        let (y, uv) = nv12(5, 3, 6, 7, 9);
        let mut out = Vec::new();
        assert_eq!(nv12_from_nv12(&mut out, (&y, &uv), 6, 5, 3), Some((4, 2)));
        assert_eq!(out.len(), 4 * 2 + 4);
        assert_eq!(out[..4], y[..4]);
        assert_eq!(out[4..8], y[6..10]);
        assert_eq!(out[8..], [7, 9, 7, 9]);
    }

    #[test]
    fn an_nv12_picture_that_does_not_fit_its_size_is_refused() {
        let (y, uv) = nv12(4, 4, 4, 1, 2);
        let mut out = vec![1, 2, 3];
        // A stride shorter than the even width.
        assert_eq!(nv12_from_nv12(&mut out, (&y, &uv), 3, 4, 4), None);
        assert!(out.is_empty());
        // Planes shorter than the size says.
        assert_eq!(nv12_from_nv12(&mut out, (&y[..15], &uv), 4, 4, 4), None);
        assert_eq!(nv12_from_nv12(&mut out, (&y, &uv[..7]), 4, 4, 4), None);
        // Nothing left of a side of one pixel; a side no codec makes.
        assert_eq!(nv12_from_nv12(&mut out, (&y, &uv), 4, 1, 4), None);
        assert_eq!(
            nv12_from_nv12(&mut out, (&y, &uv), 4, MAX_SURFACE_SIDE + 2, 2),
            None
        );
        assert!(out.is_empty());
    }

    #[test]
    fn the_nv12_buffer_is_reused() {
        let (y, uv) = nv12(64, 36, 80, 3, 4);
        let mut out = Vec::new();
        nv12_from_nv12(&mut out, (&y, &uv), 80, 64, 36).expect("a picture");
        let (pointer, capacity) = (out.as_ptr(), out.capacity());
        nv12_from_nv12(&mut out, (&y, &uv), 80, 64, 36).expect("a picture");
        assert_eq!((out.as_ptr(), out.capacity()), (pointer, capacity));
    }

    const fn minutes(minutes: u64) -> Duration {
        Duration::from_secs(minutes * 60)
    }

    #[test]
    fn freezes_are_counted_over_the_last_five_minutes() {
        let mut window = FreezeWindow::default();
        assert_eq!(window.recent(minutes(1)), 0);
        // The stream had frozen twice before the window looked.
        window.record(minutes(10), 2);
        assert_eq!(
            window.recent(minutes(10)),
            0,
            "what was before is not lately"
        );
        window.record(minutes(11), 3);
        window.record(minutes(12), 3);
        window.record(minutes(13), 5);
        assert_eq!(window.recent(minutes(13)), 3);
        // Five minutes on, the freeze of minute 11 is not lately any more.
        assert_eq!(window.recent(minutes(16) + Duration::from_secs(1)), 2);
        window.record(minutes(19), 5);
        assert_eq!(window.recent(minutes(19)), 0);
        // What is older than the window is one mark.
        assert!(window.marks.len() <= 2, "{:?}", window.marks);
    }

    #[test]
    fn a_count_that_starts_over_is_another_stream() {
        let mut window = FreezeWindow::default();
        window.record(minutes(1), 9);
        window.record(minutes(2), 1);
        assert_eq!(window.recent(minutes(2)), 0);
        window.record(minutes(3), 2);
        assert_eq!(window.recent(minutes(3)), 1);
    }

    #[test]
    fn the_marks_are_bounded() {
        let mut window = FreezeWindow::default();
        for step in 0..1000_u64 {
            window.record(Duration::from_millis(step * 100), step);
        }
        assert_eq!(window.marks.len(), MAX_FREEZE_MARKS);
        // Fewer than there were: the oldest marks are gone.
        assert_eq!(
            window.recent(Duration::from_secs(100)),
            (MAX_FREEZE_MARKS - 1) as u64
        );
    }

    #[test]
    fn the_book_holds_what_the_statistics_list() {
        use parties_core::video::ReceiveStats;
        use parties_core::{ShareKind, WatchedStream};

        let watched = |track_id: u32, freezes: u64| WatchedStream {
            track_id,
            kind: ShareKind::Screen,
            user_id: 8,
            stats: ReceiveStats {
                freezes,
                ..ReceiveStats::default()
            },
        };
        let sample = |streams: Vec<WatchedStream>| VideoDiagnostics {
            watched: streams,
            ..VideoDiagnostics::default()
        };
        let mut book = FreezeBook::default();
        book.sample(1, &sample(vec![watched(5, 0), watched(6, 4)]), minutes(1));
        book.sample(2, &sample(vec![watched(5, 1)]), minutes(1));
        book.sample(1, &sample(vec![watched(5, 2), watched(6, 4)]), minutes(2));
        assert_eq!(book.recent(1, minutes(2)), BTreeMap::from([(5, 2), (6, 0)]));
        assert_eq!(book.recent(2, minutes(2)), BTreeMap::from([(5, 0)]));
        // A stream that is not watched any more leaves; the other session
        // keeps its own.
        book.sample(1, &sample(vec![watched(6, 4)]), minutes(3));
        assert_eq!(book.recent(1, minutes(3)), BTreeMap::from([(6, 0)]));
        assert_eq!(book.recent(2, minutes(3)).len(), 1);
        book.keep_sessions(|session| session == 1);
        assert!(book.recent(2, minutes(3)).is_empty());
    }

    /// A sample of a session that watches the tracks of `streams`, each
    /// with the codec no decoder can be made for, or none.
    fn decoding(streams: &[(u32, Option<Codec>)]) -> VideoDiagnostics {
        use parties_core::video::ReceiveStats;
        use parties_core::{ShareKind, WatchedStream};

        VideoDiagnostics {
            watched: streams
                .iter()
                .map(|(track_id, undecodable)| WatchedStream {
                    track_id: *track_id,
                    kind: ShareKind::Screen,
                    user_id: 8,
                    stats: ReceiveStats {
                        undecodable: *undecodable,
                        ..ReceiveStats::default()
                    },
                })
                .collect(),
            ..VideoDiagnostics::default()
        }
    }

    const fn seconds(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn a_stream_without_a_decoder_is_a_change_at_once_and_a_notice_only_when_it_lasts() {
        let mut book = UndecodableBook::default();
        let lost = decoding(&[(5, Some(Codec::H265))]);
        let fine = decoding(&[(5, None)]);
        let nothing = Undecodable::default();

        // A stream that decodes is nothing to follow.
        assert_eq!(book.sample(1, &fine, seconds(0)), nothing);
        // The decoder is lost: the line in place of the picture is due,
        // and no notice.
        assert_eq!(
            book.sample(1, &lost, seconds(1)),
            Undecodable {
                changed: true,
                overdue: Vec::new()
            }
        );
        // The samples that follow change nothing while it lasts.
        assert_eq!(book.sample(1, &lost, seconds(2)), nothing);
        // The one who shares switched: the line leaves, and nothing was
        // said.
        assert_eq!(
            book.sample(1, &fine, seconds(3)),
            Undecodable {
                changed: true,
                overdue: Vec::new()
            }
        );

        // Lost again, and this time no switch comes: one notice, when the
        // bound is reached, counted from when it was lost this time.
        assert!(book.sample(1, &lost, seconds(10)).changed);
        let last_before = seconds(10) + UNDECODABLE_NOTICE_AFTER - Duration::from_millis(1);
        assert_eq!(book.sample(1, &lost, last_before), nothing);
        assert_eq!(
            book.sample(1, &lost, seconds(10) + UNDECODABLE_NOTICE_AFTER),
            Undecodable {
                changed: false,
                overdue: vec![(5, Codec::H265)]
            }
        );
        // Once: not with the next sample, and not when it is lost again.
        assert_eq!(book.sample(1, &lost, seconds(60)), nothing);
        assert!(book.sample(1, &fine, seconds(61)).changed);
        assert!(book.sample(1, &lost, seconds(62)).changed);
        assert_eq!(book.sample(1, &lost, seconds(120)), nothing);
    }

    #[test]
    fn the_undecodable_streams_are_kept_by_session_and_track() {
        let mut book = UndecodableBook::default();
        let lost = decoding(&[(5, Some(Codec::H265)), (6, None)]);
        assert!(book.sample(1, &lost, seconds(0)).changed);
        // Another session with the same track is another stream.
        assert!(book.sample(2, &lost, seconds(0)).changed);
        // A sample of one session leaves the rows of the other alone.
        assert!(!book.sample(1, &lost, seconds(1)).changed);
        // A stream that is not watched any more leaves with its row.
        assert!(book.sample(1, &decoding(&[]), seconds(2)).changed);
        assert!(!book.sample(2, &lost, seconds(2)).changed);
        // Another codec than before is a change, and its wait starts over.
        let other = decoding(&[(5, Some(Codec::Av1))]);
        assert!(book.sample(2, &other, seconds(4)).changed);
        assert!(
            book.sample(2, &other, seconds(6)).overdue.is_empty(),
            "two seconds of AV1, not six of something"
        );
        assert_eq!(
            book.sample(2, &other, seconds(4) + UNDECODABLE_NOTICE_AFTER)
                .overdue,
            [(5, Codec::Av1)]
        );
        // A session that is gone is forgotten, with what it was told.
        book.keep_sessions(|session| session == 1);
        assert!(book.sample(2, &other, seconds(100)).changed);
    }

    #[test]
    fn the_streams_that_were_told_are_bounded() {
        let mut book = UndecodableBook::default();
        let count = u32::try_from(MAX_UNDECODABLE_REMEMBERED).expect("a small bound") + 8;
        for track in 0..count {
            let lost = decoding(&[(track, Some(Codec::H265))]);
            book.sample(1, &lost, seconds(0));
            assert_eq!(
                book.sample(1, &lost, UNDECODABLE_NOTICE_AFTER)
                    .overdue
                    .len(),
                1
            );
        }
        assert_eq!(book.told.len(), MAX_UNDECODABLE_REMEMBERED);
        assert_eq!(book.since.len(), 1, "only what the last sample lists");
    }
}
