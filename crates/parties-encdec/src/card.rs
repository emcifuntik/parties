//! A decoded picture that stays on the graphics card (Windows): the
//! contract between the hardware decoders and what draws.
//!
//! A decoder that is told which card draws
//! ([`DecoderConfig::card`](crate::config::DecoderConfig::card)) copies
//! each picture, on the card, into one of a few textures it shares
//! ([`CARD_TEXTURES`](crate::limits::CARD_TEXTURES)) and hands it out as a
//! [`CardPicture`]. Nothing passes through system memory.
//!
//! - The textures of one decoder and one picture size are a
//!   [`CardTextures`]: a renderer opens them all once, when it meets a set
//!   it does not know ([`CardTextures::same`]), and then draws the one each
//!   picture names. They are shared by NT handle, so no Direct3D object
//!   and no version of the `windows` crate is part of the contract.
//! - **The copy is complete** when the picture is handed out: whoever
//!   draws it waits for nothing and needs no fence.
//! - **A texture is not written while its picture is alive.** The picture
//!   carries a [lease](CardPicture::lease); the renderer keeps the picture,
//!   or a clone of the lease, until the card has finished reading the
//!   texture. While every texture is leased the decoder decodes on and
//!   hands nothing out.
//! - The set and the pictures outlive the decoder: a stream that ends or
//!   changes its size takes nothing from under a renderer.

use core::any::Any;
use core::fmt;
use std::os::windows::io::OwnedHandle;
use std::sync::Arc;

use crate::frame::SurfaceLayout;

/// One shared texture, or the two of one picture, by the NT handles they
/// are shared by.
#[derive(Debug)]
pub enum CardTexture {
    /// One NV12 texture.
    Nv12(OwnedHandle),
    /// NV12 in two textures: `R8_UNORM` luma, and `R8G8_UNORM` chroma of
    /// half the size with U in red and V in green.
    Planes {
        /// The luma texture.
        luma: OwnedHandle,
        /// The chroma texture.
        chroma: OwnedHandle,
    },
}

/// The shared textures of a decoder for one picture size. Cloning shares
/// them; the handles are closed with the last clone.
#[derive(Clone, Debug)]
pub struct CardTextures(Arc<Vec<CardTexture>>);

impl CardTextures {
    /// A set of textures, all of one kind and size.
    #[must_use]
    pub fn new(textures: Vec<CardTexture>) -> Self {
        Self(Arc::new(textures))
    }

    /// The textures, in the order [`CardPicture::index`] counts them.
    #[must_use]
    pub fn as_slice(&self) -> &[CardTexture] {
        &self.0
    }

    /// Whether both are the same set.
    #[must_use]
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// What keeps a texture from being written again.
pub type CardLease = Arc<dyn Any + Send + Sync>;

/// A picture in one texture of a [`CardTextures`]. See the
/// [module documentation](self).
#[derive(Clone)]
pub struct CardPicture {
    textures: CardTextures,
    index: usize,
    layout: SurfaceLayout,
    lease: CardLease,
}

impl CardPicture {
    /// The picture in texture `index` of `textures`, whose texture is not
    /// written while a clone of `lease` lives.
    #[must_use]
    pub fn new(
        textures: CardTextures,
        index: usize,
        layout: SurfaceLayout,
        lease: CardLease,
    ) -> Self {
        Self {
            textures,
            index,
            layout,
            lease,
        }
    }

    /// The set the picture's texture is in.
    #[must_use]
    pub const fn textures(&self) -> &CardTextures {
        &self.textures
    }

    /// Which texture of the set holds the picture.
    #[must_use]
    pub const fn index(&self) -> usize {
        self.index
    }

    /// The size of the texture and where the picture lies in it;
    /// [`PixelFormat::Nv12`](crate::frame::PixelFormat::Nv12) or
    /// [`PixelFormat::Nv12Planes`](crate::frame::PixelFormat::Nv12Planes).
    #[must_use]
    pub const fn layout(&self) -> SurfaceLayout {
        self.layout
    }

    /// The lease: the texture is written again once the picture and every
    /// clone of this are gone.
    #[must_use]
    pub fn lease(&self) -> CardLease {
        Arc::clone(&self.lease)
    }
}

impl fmt::Debug for CardPicture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CardPicture")
            .field("index", &self.index)
            .field("layout", &self.layout)
            .finish_non_exhaustive()
    }
}
