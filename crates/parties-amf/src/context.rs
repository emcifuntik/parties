//! `AMFContext`: the tie between AMF and a graphics device
//! (`core/Context.h`).

use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::anchor::Anchor;
use crate::codec::ComponentId;
use crate::component::Component;
use crate::data::{Buffer, Surface};
use crate::error::{Error, check};
use crate::ffi;
use crate::interface::Owned;
use crate::runtime::Runtime;
use crate::types::{MemoryType, SurfaceFormat};

/// The state all handles to one context share.
pub(crate) struct ContextShared {
    runtime: Runtime,
    pub(crate) object: Owned<ffi::AMFContext>,
    /// Set once an `init_*` call has succeeded: only then is there something
    /// for `Terminate` to undo.
    pub(crate) initialized: AtomicBool,
    /// Set by [`Context::abandon`]: skip `Terminate`.
    abandoned: AtomicBool,
}

// SAFETY: a context is shared by everything that works on it. The reference
// says "All AMF components are thread-safe" and that input and output of a
// component may be driven from different threads; components allocate from
// their context on whichever thread drives them, and the context offers
// `LockDX11` and `UnlockDX11` for exclusive use of the device. A context is
// therefore built to be called from several threads. The one part of it the
// reference calls not thread-safe, its property storage, is not exposed by
// this crate.
unsafe impl Send for ContextShared {}
// SAFETY: see above.
unsafe impl Sync for ContextShared {}

impl ContextShared {
    pub(crate) fn vtbl(&self) -> &ffi::AMFContextVtbl {
        // SAFETY: `object` is a live context; its table lives as long as the
        // runtime library, which is never unloaded.
        unsafe { &*(*self.object.as_ptr()).vtbl }
    }
}

impl Drop for ContextShared {
    fn drop(&mut self) {
        if self.initialized.load(Ordering::Acquire) && !self.abandoned.load(Ordering::Acquire) {
            // SAFETY: the context is live. This is the last handle to it, and
            // every surface, buffer and component made from it held a handle
            // too, so nothing of this crate still uses what `Terminate` frees.
            unsafe { (self.vtbl().terminate)(self.object.as_ptr()) };
        }
        // `object` is released when the field is dropped.
    }
}

/// An AMF context.
///
/// A context is created empty by [`Runtime::create_context`] and then given a
/// device with one of the `init_*` methods (on Windows:
/// `init_dx11` and `init_dx12`). Components, surfaces and buffers are made
/// from it.
///
/// `Context` is a handle: cloning shares the same AMF context. The context is
/// terminated and released when the last handle is gone, and every component,
/// surface and buffer made from it counts as a handle, so a decoded surface
/// that is still on its way to the screen keeps its context alive.
#[derive(Clone)]
pub struct Context {
    pub(crate) shared: Arc<ContextShared>,
}

impl core::fmt::Debug for Context {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Context")
            .field("object", &self.shared.object)
            .finish()
    }
}

impl Context {
    pub(crate) fn from_owned(runtime: Runtime, object: Owned<ffi::AMFContext>) -> Self {
        Self {
            shared: Arc::new(ContextShared {
                runtime,
                object,
                initialized: AtomicBool::new(false),
                abandoned: AtomicBool::new(false),
            }),
        }
    }

    pub(crate) fn anchor(&self) -> Anchor {
        Anchor::context(Arc::clone(&self.shared))
    }

    /// The runtime this context belongs to.
    #[must_use]
    pub fn runtime(&self) -> &Runtime {
        &self.shared.runtime
    }

    /// Gives up on the device: the context will be released without
    /// `Terminate`.
    ///
    /// Use it when the graphics device is lost. `Terminate` then has nothing
    /// useful to do and can block or fail inside the driver.
    pub fn abandon(&self) {
        self.shared.abandoned.store(true, Ordering::Release);
    }

    /// Allocates a buffer.
    ///
    /// # Errors
    ///
    /// [`Error::Call`]: `AMF_NO_DEVICE` when the context has no device for
    /// that kind of memory, `AMF_INVALID_ARG` for a size or kind it cannot
    /// allocate.
    pub fn alloc_buffer(&self, memory: MemoryType, size: usize) -> Result<Buffer, Error> {
        let mut buffer: *mut ffi::AMFBuffer = core::ptr::null_mut();
        // SAFETY: the context is live and the output pointer is valid.
        let raw = unsafe {
            (self.shared.vtbl().alloc_buffer)(
                self.shared.object.as_ptr(),
                memory.to_ffi(),
                size,
                &mut buffer,
            )
        };
        check("AMFContext::AllocBuffer", raw)?;
        // SAFETY: on success the context returns a buffer with one reference
        // for the caller.
        let buffer = unsafe { Owned::from_raw(buffer) }.ok_or(Error::NullObject {
            call: "AMFContext::AllocBuffer",
        })?;
        Ok(Buffer::from_owned(buffer, self.anchor()))
    }

    /// Allocates a surface.
    ///
    /// With [`MemoryType::Host`] the surface is in system memory and its
    /// planes can be written through [`Surface::plane_mut`]: the path for a
    /// picture that is not on the GPU.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when a dimension does not fit AMF's signed
    /// 32-bit parameters; [`Error::Call`] with what the runtime returned.
    pub fn alloc_surface(
        &self,
        memory: MemoryType,
        format: SurfaceFormat,
        width: u32,
        height: u32,
    ) -> Result<Surface, Error> {
        let (width, height) = dimensions(width, height)?;
        let mut surface: *mut ffi::AMFSurface = core::ptr::null_mut();
        // SAFETY: the context is live and the output pointer is valid.
        let raw = unsafe {
            (self.shared.vtbl().alloc_surface)(
                self.shared.object.as_ptr(),
                memory.to_ffi(),
                format.to_ffi(),
                width,
                height,
                &mut surface,
            )
        };
        check("AMFContext::AllocSurface", raw)?;
        // SAFETY: on success the context returns a surface with one reference
        // for the caller.
        let surface = unsafe { Owned::from_raw(surface) }.ok_or(Error::NullObject {
            call: "AMFContext::AllocSurface",
        })?;
        Ok(Surface::from_owned(surface, self.anchor()))
    }

    /// Creates a component on this context: an encoder, a decoder, or any
    /// other the runtime knows by name.
    ///
    /// # Errors
    ///
    /// [`Error::Call`] with what the factory returned; a codec the hardware
    /// lacks typically shows as `AMF_NOT_SUPPORTED`, `AMF_ENCODER_NOT_PRESENT`
    /// or `AMF_DECODER_NOT_PRESENT`, here or at
    /// [`Component::init`].
    pub fn create_component(&self, id: ComponentId) -> Result<Component, Error> {
        let object = self
            .shared
            .runtime
            .create_component(self.shared.object.as_ptr(), id)?;
        Ok(Component::from_owned(Arc::clone(&self.shared), object, id))
    }
}

/// Checks a width and a height against AMF's signed 32-bit parameters.
pub(crate) fn dimensions(width: u32, height: u32) -> Result<(i32, i32), Error> {
    match (i32::try_from(width), i32::try_from(height)) {
        (Ok(width), Ok(height)) => Ok((width, height)),
        _ => Err(Error::InvalidArgument(
            "a dimension does not fit in 31 bits",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dimensions_beyond_31_bits_are_refused() {
        assert_eq!(dimensions(1280, 720), Ok((1280, 720)));
        assert_eq!(dimensions(0, 0), Ok((0, 0)));
        assert!(dimensions(u32::MAX, 1).is_err());
        assert!(dimensions(1, 1 << 31).is_err());
    }
}
