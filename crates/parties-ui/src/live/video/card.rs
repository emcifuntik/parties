//! Where the window draws the pictures of a decoder that leaves them on the
//! graphics card: the card itself, and what the host of the window makes the
//! toolkit's side of such pictures with.

use std::sync::Arc;

use lurq::images::ImageData;
#[cfg(target_vendor = "apple")]
use lurq::images::cv_pixel_buffer_frames_drawn;
#[cfg(windows)]
use parties_core::video::CardTextures;
#[cfg(any(windows, target_vendor = "apple"))]
use parties_core::video::DrawingCard;
use parties_core::video::GpuFrame;
#[cfg(target_vendor = "apple")]
use parties_core::video::PixelBuffer;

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

/// The toolkit's side of the pictures of one stream that are in hardware
/// buffers of Android, one after the other. The host of the window has it: it
/// hands the toolkit raw references.
pub trait BufferFrames: Send + Sync {
    /// Has `picture` drawn from now on, and keeps its buffer from being
    /// written for as long as the card reads it. `false` when it is in no
    /// buffer the toolkit takes.
    fn show(&self, picture: &GpuFrame) -> bool;

    /// The picture of the toolkit, which draws the newest one shown.
    fn image(&self) -> ImageData;

    /// Whether the toolkit draws them, once it has tried.
    fn are_drawn(&self) -> Option<bool>;
}

/// Makes the toolkit's frames of the textures a decoder shares, once for
/// each set of them; on a Mac, of each picture's buffer; on Android, the
/// [`BufferFrames`] of a stream. The host of the window gives it
/// ([`LiveOptions::card`](crate::live::LiveOptions::card)); the default makes
/// none, and streams are shown from memory then.
#[derive(Clone, Default)]
pub struct CardOpener {
    #[cfg(any(windows, target_vendor = "apple"))]
    open: Option<Arc<OpenTextures>>,
    open_buffers: Option<Arc<OpenBuffers>>,
}

/// Makes the [`BufferFrames`] of a stream with pictures of this size.
type OpenBuffers = dyn Fn((u32, u32)) -> Arc<dyn BufferFrames> + Send + Sync;

impl CardOpener {
    /// An opener for the pictures of Android's decoders, which calls `open`
    /// for each stream and each size of its pictures.
    #[must_use]
    pub fn of_buffers(
        open: impl Fn((u32, u32)) -> Arc<dyn BufferFrames> + Send + Sync + 'static,
    ) -> Self {
        Self {
            #[cfg(any(windows, target_vendor = "apple"))]
            open: None,
            open_buffers: Some(Arc::new(open)),
        }
    }

    pub(super) fn open_buffers(&self, size: (u32, u32)) -> Option<Arc<dyn BufferFrames>> {
        self.open_buffers.as_ref().map(|open| open(size))
    }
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
            open_buffers: None,
        }
    }

    pub(super) fn open(&self, buffer: &PixelBuffer) -> Option<DrawnBuffer> {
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
            open_buffers: None,
        }
    }

    pub(super) fn open(&self, textures: &CardTextures) -> Option<CardFrames> {
        self.open.as_ref().and_then(|open| open(textures))
    }
}

impl core::fmt::Debug for CardOpener {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("CardOpener(..)")
    }
}
