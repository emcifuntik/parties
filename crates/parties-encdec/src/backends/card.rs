//! The shared textures of the decoders that work on a Direct3D 11 device
//! (AMF, and Media Foundation with DXVA): where a decoded texture is copied
//! to, on the card, so that a renderer on the same card draws it
//! ([`crate::card`]).
//!
//! The decoders' own textures cannot be handed out: they are slices of an
//! array that is not shared, and the decoder predicts from them.
//!
//! NVDEC does not use this: its pictures are in CUDA memory, and
//! `parties-nvcodec` has the textures they are copied to.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{E_FAIL, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_FENCE_FLAG_NONE, D3D11_RESOURCE_MISC_SHARED,
    D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Device,
    ID3D11Device5, ID3D11DeviceContext4, ID3D11Fence, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{DXGI_SHARED_RESOURCE_READ, IDXGIResource1};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Interface, PCWSTR, Result};

use super::d3d11;
use crate::card::{CardPicture, CardTexture, CardTextures};
use crate::config::DrawingCard;
use crate::frame::{PixelFormat, SurfaceLayout};
use crate::limits::CARD_TEXTURES;

/// How long a copy may take, with the decoding it waits for, before the
/// card counts as stuck.
const COPIED_WITHIN_MS: u32 = 1000;

/// The textures for one picture size.
struct Made {
    textures: Vec<ID3D11Texture2D>,
    shared: CardTextures,
    in_use: Arc<Vec<AtomicBool>>,
    width: u32,
    height: u32,
}

/// A texture that is out; free again when dropped.
struct Lease {
    in_use: Arc<Vec<AtomicBool>>,
    index: usize,
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.in_use[self.index].store(false, Ordering::Release);
    }
}

/// The shared textures of one decoder. See the [module documentation](self).
pub(crate) struct CardPool {
    device: ID3D11Device,
    context: ID3D11DeviceContext4,
    /// Signalled behind each copy; `event` is set when it is reached.
    fence: ID3D11Fence,
    event: OwnedHandle,
    copies: u64,
    made: Option<Made>,
}

impl CardPool {
    /// A pool on `device`, the decoder's, when `card` is what draws, the
    /// device is on that card, and an NV12 texture is drawn there. `None`
    /// otherwise, and when the system has no Direct3D 11 fences: the
    /// decoder hands its pictures out in memory then.
    pub(crate) fn new(device: &ID3D11Device, card: Option<DrawingCard>) -> Option<Self> {
        let card = card.filter(|card| card.nv12)?;
        if d3d11::adapter_of(device).ok()? != card.adapter {
            return None;
        }
        Self::on(device).ok()
    }

    fn on(device: &ID3D11Device) -> Result<Self> {
        let context = d3d11::immediate_context(device)?;
        // SAFETY: plain calls on a live device and context; the fence is
        // written through a valid out pointer. The event is a new handle
        // that nothing else owns.
        #[allow(unsafe_code)]
        unsafe {
            // The decoder uses the context from threads of its own.
            let _ = context
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
            let mut fence: Option<ID3D11Fence> = None;
            device.cast::<ID3D11Device5>()?.CreateFence(
                0,
                D3D11_FENCE_FLAG_NONE,
                &raw mut fence,
            )?;
            let event = CreateEventW(None, false, false, PCWSTR::null())?;
            Ok(Self {
                device: device.clone(),
                context: context.cast()?,
                fence: fence.ok_or_else(windows::core::Error::empty)?,
                event: OwnedHandle::from_raw_handle(event.0),
                copies: 0,
                made: None,
            })
        }
    }

    /// Copies the `width` by `height` picture at the top left corner of an
    /// NV12 texture of the decoder into a free texture, and waits until it
    /// is there. `None` when every texture is out.
    ///
    /// # Errors
    ///
    /// The failed call: the textures cannot be made, or the device is lost.
    pub(crate) fn copy(
        &mut self,
        source: &ID3D11Texture2D,
        subresource: u32,
        width: u32,
        height: u32,
    ) -> Result<Option<CardPicture>> {
        // An NV12 texture has even sides; the odd last column or row is
        // cropped when the picture is drawn.
        let (wide, high) = (width.next_multiple_of(2), height.next_multiple_of(2));
        if self
            .made
            .as_ref()
            .is_none_or(|made| (made.width, made.height) != (wide, high))
        {
            // The old textures live on in the pictures that are out.
            self.made = None;
            self.made = Some(self.make(wide, high)?);
        }
        let Some(made) = &self.made else {
            return Ok(None);
        };
        let Some(index) = made
            .in_use
            .iter()
            .position(|in_use| !in_use.swap(true, Ordering::AcqRel))
        else {
            return Ok(None);
        };
        let lease = Lease {
            in_use: Arc::clone(&made.in_use),
            index,
        };
        let part = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: wide,
            bottom: high,
            back: 1,
        };
        self.copies += 1;
        // SAFETY: both textures are live NV12 textures of the context's
        // device, and the box is even and within the target; one that does
        // not lie within the source makes the copy a no-op, not memory
        // unsafety. The event outlives the wait.
        #[allow(unsafe_code)]
        let waited = unsafe {
            self.context.CopySubresourceRegion(
                &made.textures[index],
                0,
                0,
                0,
                0,
                source,
                subresource,
                Some(&raw const part),
            );
            self.context.Signal(&self.fence, self.copies)?;
            self.context.Flush();
            let event = HANDLE(self.event.as_raw_handle());
            self.fence.SetEventOnCompletion(self.copies, event)?;
            WaitForSingleObject(event, COPIED_WITHIN_MS)
        };
        if waited != WAIT_OBJECT_0 {
            return Err(E_FAIL.into());
        }
        // A copy on a removed device does nothing and says nothing.
        if let Some(reason) = d3d11::removed_reason(&self.device) {
            return Err(windows::core::HRESULT(reason).into());
        }
        Ok(Some(CardPicture::new(
            made.shared.clone(),
            index,
            SurfaceLayout::uncropped(wide, high, PixelFormat::Nv12),
            Arc::new(lease),
        )))
    }

    fn make(&self, width: u32, height: u32) -> Result<Made> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0 | D3D11_RESOURCE_MISC_SHARED.0)
                as u32,
        };
        let mut textures = Vec::with_capacity(CARD_TEXTURES);
        let mut shared = Vec::with_capacity(CARD_TEXTURES);
        for _ in 0..CARD_TEXTURES {
            let mut texture: Option<ID3D11Texture2D> = None;
            // SAFETY: a complete description and a valid out pointer; the
            // shared handle is new and owned by nothing else.
            #[allow(unsafe_code)]
            unsafe {
                self.device
                    .CreateTexture2D(&raw const desc, None, Some(&raw mut texture))?;
                let texture = texture.ok_or_else(windows::core::Error::empty)?;
                let handle = texture.cast::<IDXGIResource1>()?.CreateSharedHandle(
                    None,
                    DXGI_SHARED_RESOURCE_READ.0,
                    PCWSTR::null(),
                )?;
                shared.push(CardTexture::Nv12(OwnedHandle::from_raw_handle(handle.0)));
                textures.push(texture);
            }
        }
        Ok(Made {
            textures,
            shared: CardTextures::new(shared),
            in_use: Arc::new((0..CARD_TEXTURES).map(|_| AtomicBool::new(false)).collect()),
            width,
            height,
        })
    }
}
