//! What travels in the [`NativeHandle`](crate::frame::NativeHandle) of a
//! [`Surface::D3d12`](crate::frame::Surface::D3d12) frame: the contract
//! between the hardware decoders and the renderer.
//!
//! The handle of [`D3d12Texture::texture`](crate::frame::D3d12Texture::texture)
//! holds a [`D3d12Payload`]: the resources to sample, in the layout that
//! [`PixelFormat`](crate::frame::PixelFormat) names, the fence the decoder
//! signals, and the decoder's own object that keeps the textures leased.
//! The renderer
//!
//! 1. makes its queue wait for [`D3d12Payload::fence`] to reach
//!    [`D3d12Texture::fence_value`](crate::frame::D3d12Texture::fence_value),
//! 2. samples the resources, which are in the state of
//!    [`D3d12Texture::resource_state`](crate::frame::D3d12Texture::resource_state)
//!    (`D3D12_RESOURCE_STATE_COMMON` for NVDEC) and allow simultaneous
//!    access,
//! 3. keeps the frame (any clone of the handle) until the GPU work that
//!    reads them has completed: dropping the last clone hands the textures
//!    back to the decoder, which will write the next picture into them.
//!
//! The resource types are those of the `windows` crate, version 0.62, as
//! this crate depends on it.

use core::any::Any;
use core::fmt;

pub use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12Fence, ID3D12Resource};

use crate::frame::NativeHandle;

/// The resources of one decoded picture.
#[derive(Clone, Debug)]
pub enum D3d12Resources {
    /// One resource: RGBA ([`PixelFormat::Rgba8`](crate::frame::PixelFormat::Rgba8))
    /// or two-plane NV12 ([`PixelFormat::Nv12`](crate::frame::PixelFormat::Nv12)).
    Single(ID3D12Resource),
    /// NV12 in two resources ([`PixelFormat::Nv12Planes`](crate::frame::PixelFormat::Nv12Planes)):
    /// an `R8_UNORM` luma texture and an `R8G8_UNORM` chroma texture of half
    /// the size (U in red, V in green).
    Nv12 {
        /// The luma texture.
        luma: ID3D12Resource,
        /// The chroma texture.
        chroma: ID3D12Resource,
    },
}

/// The payload of a decoded Direct3D 12 frame's handle. See the
/// [module documentation](self).
pub struct D3d12Payload {
    /// The resources to sample.
    pub resources: D3d12Resources,
    /// The fence the decoder signals when the resources are complete;
    /// `None` when there is nothing to wait for.
    pub fence: Option<ID3D12Fence>,
    /// The decoder's object that keeps the textures leased: dropped last,
    /// with the payload.
    _lease: Box<dyn Any + Send + Sync>,
}

impl D3d12Payload {
    /// A payload whose textures stay leased while `lease` lives.
    #[must_use]
    pub fn new(
        resources: D3d12Resources,
        fence: Option<ID3D12Fence>,
        lease: Box<dyn Any + Send + Sync>,
    ) -> Self {
        Self {
            resources,
            fence,
            _lease: lease,
        }
    }
}

impl fmt::Debug for D3d12Payload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("D3d12Payload")
            .field("resources", &self.resources)
            .field("fence", &self.fence)
            .finish_non_exhaustive()
    }
}

/// The render device of a decoder configuration's handle, if it holds one
/// ([`DecoderConfig::device`](crate::config::DecoderConfig::device)).
#[must_use]
pub fn device_of(handle: Option<&NativeHandle>) -> Option<ID3D12Device> {
    handle?.downcast_ref::<ID3D12Device>().cloned()
}

/// The payload of a decoded frame's handle, if it holds one.
#[must_use]
pub fn payload_of(handle: &NativeHandle) -> Option<&D3d12Payload> {
    handle.downcast_ref::<D3d12Payload>()
}
