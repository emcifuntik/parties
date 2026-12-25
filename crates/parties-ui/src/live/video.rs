//! The pictures of a stream on their way to the screen, and what the driver
//! remembers of a stream's statistics between two samples.
//!
//! Nothing here blocks, and nothing here is state of the window: a frame is
//! not state. The driver holds one [`Surface`] per stream that is on show,
//! is woken when one has a new picture ([`Surface::poll_picture`]) and looks
//! at it then ([`Surface::look`]); the window draws the picture of the
//! toolkit the surface owns ([`Surface::image`]).
//!
//! # The way of a picture
//!
//! ```text
//! engine: picture slot (latest picture wins), which wakes the driver
//!    │  Surface::look: is there a newer one? one comparison
//!    ▼
//! texture of a hardware decoder on the card that draws ─ no copy ──▶ lurq draws that texture
//! CoreVideo buffer of the decoder of a Mac ───────────── no copy ──▶ lurq draws that buffer
//! hardware buffer of the decoder of a phone (Android) ── no copy ──▶ (the same)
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
//! - **On Android the way is that of a Mac**, with the buffers of its
//!   decoders (`parties_encdec::Surface::HardwareBuffer`). The host has the
//!   toolkit's side of them ([`BufferFrames`]): it holds a buffer until the
//!   card has read it, which the decoder waits for.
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
//!   small component, follows that count: lurq 0.87.0 draws a second window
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

use core::task::{Context, Poll};
use std::sync::Arc;

#[cfg(any(windows, target_vendor = "apple"))]
use lurq::images::NativeImageData;
#[cfg(windows)]
use lurq::images::{CardCrop, CardFrame, CardFramesWay};
#[cfg(target_vendor = "apple")]
use lurq::images::{CvPixelBufferFrames, cv_pixel_buffer_frames_drawn};
use lurq::images::{ImageData, StreamingImage};
use parties_core::VideoFrames;
#[cfg(target_vendor = "apple")]
use parties_core::video::PixelBuffer;
use parties_core::video::{Anew, GpuFrame};
#[cfg(windows)]
use parties_core::video::{CardPicture, CardTextures};

mod card;
mod nv12;
mod statistics;

pub use self::card::*;
use self::nv12::{nv12_from_i420, nv12_from_nv12};
pub use self::statistics::{FreezeBook, FreezeWindow, Undecodable, UndecodableBook};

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
    /// The hardware buffers of a decoder of Android, one after the other.
    HardwareBuffers(Arc<dyn BufferFrames>),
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
    opener: CardOpener,
    /// The toolkit does not draw the textures of this stream: they are not
    /// given to it again.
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
    pub fn new(frames: VideoFrames, opener: &CardOpener) -> Self {
        Self {
            opener: opener.clone(),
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
            Shown::HardwareBuffers(frames) => frames.image(),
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
            Shown::HardwareBuffers(frames) => {
                frames.are_drawn()?.then_some(PictureSource::GraphicsCard)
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

    /// Ready when a [look](Self::look) finds a picture that is newer than
    /// the one drawn; otherwise the task of `context` is woken by the next
    /// one. A look finds more than pictures (how the toolkit draws them),
    /// and keeps the preview of the user's own stream going: a surface that
    /// is waited on is looked at from time to time as well.
    pub fn poll_picture(&self, context: &Context<'_>) -> Poll<()> {
        self.frames.poll_newer(self.seen, context)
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
        if self.heed_the_buffers() {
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
        if frame.as_hardware_buffer().is_some() {
            return self.look_at_hardware_buffer(frame);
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
                    Shown::HardwareBuffers(_) => None,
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

    /// Acts on whether the toolkit draws the hardware buffers of Android.
    /// Returns whether the picture was taken away because it does not.
    fn heed_the_buffers(&mut self) -> bool {
        let gone = matches!(
            &self.image,
            Some((Shown::HardwareBuffers(frames), _)) if frames.are_drawn() == Some(false)
        );
        if gone {
            self.image = None;
            self.refuse_card();
        }
        gone
    }

    /// No textures from now on.
    fn refuse_card(&mut self) {
        self.refused = true;
        self.ask_anew(Anew::InMemory);
    }

    fn ask_anew(&self, anew: Anew) {
        if let Some(slot) = self.frames.received() {
            slot.ask_anew(anew);
        }
    }

    /// Draws a picture that is in a hardware buffer of Android.
    fn look_at_hardware_buffer(&mut self, picture: &GpuFrame) -> Look {
        let size = (picture.width, picture.height);
        if let Some((Shown::HardwareBuffers(frames), current)) = &self.image
            && *current == size
            && frames.show(picture)
        {
            self.drawn += 1;
            return Look::Drawn;
        }
        let opened = if self.refused {
            None
        } else {
            self.opener
                .open_buffers(size)
                .filter(|frames| frames.show(picture))
        };
        let Some(frames) = opened else {
            if !self.refused {
                self.refuse_card();
            }
            // The pictures of the old decoder until the keyframe comes.
            self.undrawable += 1;
            return Look::Undrawable { news: false };
        };
        self.drawn += 1;
        self.image = Some((Shown::HardwareBuffers(frames), size));
        Look::Remade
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
