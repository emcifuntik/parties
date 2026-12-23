//! Buffers and surfaces: what goes into and comes out of a component
//! (`core/Data.h`, `core/Buffer.h`, `core/Surface.h`, `core/Plane.h`).
//!
//! The reference says that data objects "are generally not thread-safe".
//! [`Buffer`], [`Surface`] and [`Data`] are therefore unique handles: they can
//! be sent to another thread (a decoded surface travels from the decoder to
//! the renderer) but not shared or cloned. Each one also keeps the context or
//! component it came from alive (see `anchor.rs`).

use core::marker::PhantomData;
use core::ptr::NonNull;

use crate::anchor::Anchor;
use crate::error::{Error, check};
use crate::ffi;
use crate::interface::Owned;
use crate::property::PropertyStorage;
use crate::property::private::Storage;
use crate::types::{DataType, MemoryType, PlaneType, SurfaceFormat};
use crate::variant::InterfaceRef;

/// Implements what every data object has: where it lives, its timestamps and
/// its properties. `$as_data` is the path from the wrapper to its object.
macro_rules! data_object {
    ($ty:ident, $ffi:ident) => {
        impl $ty {
            fn data_ptr(&self) -> *mut ffi::AMFData {
                // `$ffi` derives from `AMFData` by single inheritance, so the
                // same pointer is a pointer to the base.
                self.object.as_ptr().cast()
            }

            fn data_vtbl(&self) -> &ffi::AMFDataVtbl {
                // SAFETY: the object is live and its table starts with
                // `AMFDataVtbl`; the table lives as long as the runtime
                // library, which is never unloaded.
                unsafe { &*(*self.data_ptr()).vtbl }
            }

            /// Where the data lives.
            #[must_use]
            pub fn memory_type(&self) -> MemoryType {
                // SAFETY: the object is live.
                MemoryType::from_ffi(unsafe { (self.data_vtbl().get_memory_type)(self.data_ptr()) })
            }

            /// The presentation time, in units of 100 nanoseconds.
            #[must_use]
            pub fn pts(&self) -> i64 {
                // SAFETY: the object is live.
                unsafe { (self.data_vtbl().get_pts)(self.data_ptr()) }
            }

            /// Sets the presentation time, in units of 100 nanoseconds. A
            /// component copies it from its input to the matching output.
            pub fn set_pts(&mut self, pts: i64) {
                // SAFETY: the object is live.
                unsafe { (self.data_vtbl().set_pts)(self.data_ptr(), pts) }
            }

            /// The duration, in units of 100 nanoseconds.
            #[must_use]
            pub fn duration(&self) -> i64 {
                // SAFETY: the object is live.
                unsafe { (self.data_vtbl().get_duration)(self.data_ptr()) }
            }

            /// Sets the duration, in units of 100 nanoseconds.
            pub fn set_duration(&mut self, duration: i64) {
                // SAFETY: the object is live.
                unsafe { (self.data_vtbl().set_duration)(self.data_ptr(), duration) }
            }

            /// A reference to the object for a property that holds it.
            #[allow(dead_code)] // Not every data type is the value of a property.
            pub(crate) fn as_interface_ref(&self) -> InterfaceRef {
                InterfaceRef {
                    object: self.object.share_as_base(),
                    _anchor: Some(self.anchor.clone()),
                }
            }
        }

        impl Storage for $ty {
            fn storage_ptr(&self) -> *mut ffi::AMFPropertyStorage {
                self.object.as_ptr().cast()
            }

            fn storage_anchor(&self) -> Anchor {
                self.anchor.clone()
            }
        }

        impl PropertyStorage for $ty {}

        impl DataObject for $ty {}

        impl private::AsData for $ty {
            fn as_data_ptr(&self) -> *mut ffi::AMFData {
                self.data_ptr()
            }
        }

        impl core::fmt::Debug for $ty {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.debug_struct(stringify!($ty))
                    .field("object", &self.object)
                    .field("memory", &self.memory_type())
                    .field("pts", &self.pts())
                    .finish()
            }
        }
    };
}

pub(crate) mod private {
    use crate::ffi;

    /// Access to the object as `AMFData`, for the component. Not nameable
    /// outside the crate, which seals [`DataObject`](super::DataObject).
    pub trait AsData {
        /// The object as `AMFData`, live for as long as `self` is borrowed.
        fn as_data_ptr(&self) -> *mut ffi::AMFData;
    }
}

/// Something a component takes as input: a [`Surface`], a [`Buffer`] or a
/// [`Data`]. Sealed.
pub trait DataObject: private::AsData {}

/// An `AMFData` whose concrete kind is not known yet: what
/// [`Component::query_output`](crate::Component::query_output) returns.
pub struct Data {
    object: Owned<ffi::AMFData>,
    anchor: Anchor,
}

data_object!(Data, AMFData);

impl Data {
    pub(crate) fn from_owned(object: Owned<ffi::AMFData>, anchor: Anchor) -> Self {
        Self { object, anchor }
    }

    /// What kind of object this is. `None` for a kind this crate does not
    /// know.
    #[must_use]
    pub fn data_type(&self) -> Option<DataType> {
        // SAFETY: the object is live.
        DataType::from_raw(i64::from(unsafe {
            (self.data_vtbl().get_data_type)(self.data_ptr())
        }))
    }

    /// The object as a buffer: the output of an encoder.
    ///
    /// # Errors
    ///
    /// The object itself, when it is not a buffer.
    pub fn into_buffer(self) -> Result<Buffer, Self> {
        match self.object.query::<ffi::AMFBuffer>() {
            Ok(buffer) => Ok(Buffer::from_owned(buffer, self.anchor)),
            Err(_) => Err(self),
        }
    }

    /// The object as a surface: the output of a decoder.
    ///
    /// # Errors
    ///
    /// The object itself, when it is not a surface.
    pub fn into_surface(self) -> Result<Surface, Self> {
        match self.object.query::<ffi::AMFSurface>() {
            Ok(surface) => Ok(Surface::from_owned(surface, self.anchor)),
            Err(_) => Err(self),
        }
    }
}

/// An `AMFBuffer`: a block of bytes, such as an encoded frame.
pub struct Buffer {
    object: Owned<ffi::AMFBuffer>,
    anchor: Anchor,
}

data_object!(Buffer, AMFBuffer);

impl Buffer {
    pub(crate) fn from_owned(object: Owned<ffi::AMFBuffer>, anchor: Anchor) -> Self {
        Self { object, anchor }
    }

    fn vtbl(&self) -> &ffi::AMFBufferVtbl {
        // SAFETY: the object is a live buffer; its table lives as long as the
        // runtime library, which is never unloaded.
        unsafe { &*(*self.object.as_ptr()).vtbl }
    }

    /// The size of the buffer in bytes.
    #[must_use]
    pub fn len(&self) -> usize {
        // SAFETY: the object is live.
        unsafe { (self.vtbl().get_size)(self.object.as_ptr()) }
    }

    /// Whether the buffer holds no bytes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Changes the size the buffer reports, within what was allocated.
    ///
    /// # Errors
    ///
    /// [`Error::Call`] when the runtime refuses the size.
    pub fn set_len(&mut self, len: usize) -> Result<(), Error> {
        // SAFETY: the object is live; `&mut self` guarantees that no slice
        // into the buffer is alive while its size changes.
        check("AMFBuffer::SetSize", unsafe {
            (self.vtbl().set_size)(self.object.as_ptr(), len)
        })
    }

    /// The start of the bytes and their number, for a buffer in system
    /// memory.
    fn host_memory(&self) -> Result<(NonNull<u8>, usize), Error> {
        let found = self.memory_type();
        if found != MemoryType::Host {
            return Err(Error::WrongMemory {
                found,
                needed: MemoryType::Host,
            });
        }
        let len = self.len();
        // SAFETY: the object is live.
        let native = unsafe { (self.vtbl().get_native)(self.object.as_ptr()) };
        match NonNull::new(native.cast::<u8>()) {
            Some(start) => Ok((start, len)),
            None if len == 0 => Ok((NonNull::dangling(), 0)),
            None => Err(Error::NullObject {
                call: "AMFBuffer::GetNative",
            }),
        }
    }

    /// The bytes of a buffer in system memory.
    ///
    /// # Errors
    ///
    /// [`Error::WrongMemory`] when the buffer is not in system memory.
    pub fn as_slice(&self) -> Result<&[u8], Error> {
        let (start, len) = self.host_memory()?;
        // SAFETY: a host buffer is `GetSize` readable bytes at `GetNative`.
        // The memory lives as long as the buffer, which `&self` borrows, and
        // is only written through `&mut self` (or by a component before it
        // hands the buffer out), so it does not change under the slice.
        Ok(unsafe { core::slice::from_raw_parts(start.as_ptr(), len) })
    }

    /// The bytes of a buffer in system memory, for writing: this is how a
    /// compressed frame is put into a buffer a decoder takes, without a copy
    /// in between if the frame is received straight into it.
    ///
    /// # Errors
    ///
    /// [`Error::WrongMemory`] when the buffer is not in system memory.
    pub fn as_mut_slice(&mut self) -> Result<&mut [u8], Error> {
        let (start, len) = self.host_memory()?;
        // SAFETY: as in `as_slice`; `&mut self` makes this the only access.
        Ok(unsafe { core::slice::from_raw_parts_mut(start.as_ptr(), len) })
    }
}

/// An `AMFSurface`: a picture, in system memory or on the GPU.
pub struct Surface {
    object: Owned<ffi::AMFSurface>,
    anchor: Anchor,
}

data_object!(Surface, AMFSurface);

impl Surface {
    pub(crate) fn from_owned(object: Owned<ffi::AMFSurface>, anchor: Anchor) -> Self {
        Self { object, anchor }
    }

    fn vtbl(&self) -> &ffi::AMFSurfaceVtbl {
        // SAFETY: the object is a live surface; its table lives as long as
        // the runtime library, which is never unloaded.
        unsafe { &*(*self.object.as_ptr()).vtbl }
    }

    /// The pixel layout.
    #[must_use]
    pub fn format(&self) -> SurfaceFormat {
        // SAFETY: the object is live.
        SurfaceFormat::from_ffi(unsafe { (self.vtbl().get_format)(self.object.as_ptr()) })
    }

    /// How many planes the surface has.
    #[must_use]
    pub fn planes_count(&self) -> usize {
        // SAFETY: the object is live.
        unsafe { (self.vtbl().get_planes_count)(self.object.as_ptr()) }
    }

    fn plane_view(&self, plane: *mut ffi::AMFPlane) -> Option<Plane<'_>> {
        let plane = NonNull::new(plane)?;
        Some(Plane {
            plane,
            memory: self.memory_type(),
            _surface: PhantomData,
        })
    }

    /// The plane of the given kind, if the surface has one.
    ///
    /// For a surface on the GPU the plane holds the texture rather than
    /// pixels; see `Surface::dx11_texture` on Windows.
    #[must_use]
    pub fn plane(&self, kind: PlaneType) -> Option<Plane<'_>> {
        // SAFETY: the object is live. `GetPlane` returns null or a plane that
        // the surface owns; the reference says it does not add a reference,
        // so the view borrows the surface instead.
        self.plane_view(unsafe { (self.vtbl().get_plane)(self.object.as_ptr(), kind.to_ffi()) })
    }

    /// The plane at `index`, from 0 to [`Surface::planes_count`].
    #[must_use]
    pub fn plane_at(&self, index: usize) -> Option<Plane<'_>> {
        // SAFETY: as in `plane`.
        self.plane_view(unsafe { (self.vtbl().get_plane_at)(self.object.as_ptr(), index) })
    }

    /// The plane of the given kind, for writing pixels into a surface in
    /// system memory.
    #[must_use]
    pub fn plane_mut(&mut self, kind: PlaneType) -> Option<PlaneMut<'_>> {
        self.plane(kind).map(|plane| PlaneMut { plane })
    }

    /// Moves the surface to another kind of memory, copying through system
    /// memory when there is no direct path (`AMFData::Convert`).
    ///
    /// Converting a decoded surface to [`MemoryType::Host`] is the way to
    /// read its pixels; it costs a copy from the GPU.
    ///
    /// # Errors
    ///
    /// [`Error::Call`] with what the runtime returned.
    pub fn convert(&mut self, memory: MemoryType) -> Result<(), Error> {
        // SAFETY: the object is live; `&mut self` guarantees that no plane
        // view is alive while the memory behind the planes is replaced.
        check("AMFData::Convert", unsafe {
            (self.data_vtbl().convert)(self.data_ptr(), memory.to_ffi())
        })
    }

    /// Makes the surface usable from another kind of memory without a copy
    /// through system memory, when the runtime has such a path
    /// (`AMFData::Interop`).
    ///
    /// # Errors
    ///
    /// [`Error::Call`] with what the runtime returned.
    pub fn interop(&mut self, memory: MemoryType) -> Result<(), Error> {
        // SAFETY: as in `convert`.
        check("AMFData::Interop", unsafe {
            (self.data_vtbl().interop)(self.data_ptr(), memory.to_ffi())
        })
    }

    /// A copy of the surface in the given kind of memory
    /// (`AMFData::Duplicate`).
    ///
    /// # Errors
    ///
    /// [`Error::Call`] with what the runtime returned.
    pub fn duplicate(&self, memory: MemoryType) -> Result<Self, Error> {
        let mut copy: *mut ffi::AMFData = core::ptr::null_mut();
        // SAFETY: the object is live and the output pointer is valid.
        let raw =
            unsafe { (self.data_vtbl().duplicate)(self.data_ptr(), memory.to_ffi(), &mut copy) };
        check("AMFData::Duplicate", raw)?;
        // SAFETY: on success the runtime returns an object with one reference
        // for the caller.
        let copy = unsafe { Owned::from_raw(copy) }.ok_or(Error::NullObject {
            call: "AMFData::Duplicate",
        })?;
        let surface = copy
            .query::<ffi::AMFSurface>()
            .map_err(|result| Error::call("AMFData::Duplicate", result))?;
        Ok(Self::from_owned(surface, self.anchor.clone()))
    }

    /// Sets the region of the surface that counts as the picture. Pixels
    /// outside it are ignored by components.
    ///
    /// # Errors
    ///
    /// [`Error::Call`] when the region is not inside the surface.
    pub fn set_crop(&mut self, x: i32, y: i32, width: i32, height: i32) -> Result<(), Error> {
        // SAFETY: the object is live; `&mut self` guarantees that no plane
        // view computed for the old region is alive.
        check("AMFSurface::SetCrop", unsafe {
            (self.vtbl().set_crop)(self.object.as_ptr(), x, y, width, height)
        })
    }

    /// The native object of the first plane when the surface lives in
    /// `memory`: the texture of a Direct3D surface.
    #[cfg_attr(not(all(windows, not(parties_amf_stub))), allow(dead_code))]
    pub(crate) fn native_object(&self, memory: MemoryType) -> Option<NonNull<core::ffi::c_void>> {
        if self.memory_type() != memory {
            return None;
        }
        let plane = self.plane_at(0)?;
        // SAFETY: the plane is live while the surface is borrowed.
        NonNull::new(unsafe { (plane.vtbl().get_native)(plane.plane.as_ptr()) })
    }
}

/// The numbers that describe where the pixels of a plane are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlaneGeometry {
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) h_pitch: i32,
    pub(crate) v_pitch: i32,
    pub(crate) pixel_size: i32,
    pub(crate) offset_x: i32,
    pub(crate) offset_y: i32,
}

impl PlaneGeometry {
    /// Where row `y` of the picture is inside the memory of the plane: the
    /// offset of its first byte and its length in bytes. `None` when the row
    /// does not exist or the numbers do not describe a region inside
    /// `h_pitch * v_pitch` bytes.
    ///
    /// The reference defines the horizontal pitch as the bytes one scan line
    /// occupies including padding, the vertical pitch as the number of scan
    /// lines including padding, and the offsets as the position of the crop
    /// region in pixels.
    pub(crate) fn row(&self, y: u32) -> Option<(usize, usize)> {
        let width = usize::try_from(self.width).ok()?;
        let height = usize::try_from(self.height).ok()?;
        let h_pitch = usize::try_from(self.h_pitch).ok()?;
        let v_pitch = usize::try_from(self.v_pitch).ok()?;
        let pixel_size = usize::try_from(self.pixel_size).ok()?;
        let offset_x = usize::try_from(self.offset_x).ok()?;
        let offset_y = usize::try_from(self.offset_y).ok()?;
        let y = usize::try_from(y).ok()?;

        if y >= height || pixel_size == 0 {
            return None;
        }
        let line = offset_y.checked_add(y)?;
        let start_in_line = offset_x.checked_mul(pixel_size)?;
        let len = width.checked_mul(pixel_size)?;
        if line >= v_pitch || start_in_line.checked_add(len)? > h_pitch {
            return None;
        }
        Some((line.checked_mul(h_pitch)?.checked_add(start_in_line)?, len))
    }
}

/// One plane of a [`Surface`], borrowed from it.
#[derive(Clone, Copy)]
pub struct Plane<'s> {
    plane: NonNull<ffi::AMFPlane>,
    /// Where the surface lives: pixels can be read only from system memory.
    memory: MemoryType,
    _surface: PhantomData<&'s Surface>,
}

impl<'s> Plane<'s> {
    fn vtbl(&self) -> &ffi::AMFPlaneVtbl {
        // SAFETY: the plane belongs to a surface that is borrowed for `'s`;
        // its table lives as long as the runtime library.
        unsafe { &*(*self.plane.as_ptr()).vtbl }
    }

    fn geometry(&self) -> PlaneGeometry {
        let plane = self.plane.as_ptr();
        let vtbl = self.vtbl();
        // SAFETY: the plane is live; the calls only read its description.
        unsafe {
            PlaneGeometry {
                width: (vtbl.get_width)(plane),
                height: (vtbl.get_height)(plane),
                h_pitch: (vtbl.get_h_pitch)(plane),
                v_pitch: (vtbl.get_v_pitch)(plane),
                pixel_size: (vtbl.get_pixel_size_in_bytes)(plane),
                offset_x: (vtbl.get_offset_x)(plane),
                offset_y: (vtbl.get_offset_y)(plane),
            }
        }
    }

    /// Which plane this is.
    #[must_use]
    pub fn kind(&self) -> PlaneType {
        // SAFETY: the plane is live.
        PlaneType::from_ffi(unsafe { (self.vtbl().get_type)(self.plane.as_ptr()) })
    }

    /// The width of the picture in this plane, in pixels of the plane (half
    /// the picture width for the UV plane of NV12).
    #[must_use]
    pub fn width(&self) -> u32 {
        u32::try_from(self.geometry().width).unwrap_or(0)
    }

    /// The height of the picture in this plane, in rows.
    #[must_use]
    pub fn height(&self) -> u32 {
        u32::try_from(self.geometry().height).unwrap_or(0)
    }

    /// The bytes one row occupies in memory, padding included.
    #[must_use]
    pub fn h_pitch(&self) -> u32 {
        u32::try_from(self.geometry().h_pitch).unwrap_or(0)
    }

    /// The rows the plane occupies in memory, padding included.
    #[must_use]
    pub fn v_pitch(&self) -> u32 {
        u32::try_from(self.geometry().v_pitch).unwrap_or(0)
    }

    /// The bytes of one pixel of the plane (2 for the UV plane of NV12, 4 for
    /// BGRA).
    #[must_use]
    pub fn pixel_size(&self) -> u32 {
        u32::try_from(self.geometry().pixel_size).unwrap_or(0)
    }

    /// The position of the picture inside the plane, in pixels: not zero
    /// only when a crop region is set.
    #[must_use]
    pub fn offset(&self) -> (u32, u32) {
        let geometry = self.geometry();
        (
            u32::try_from(geometry.offset_x).unwrap_or(0),
            u32::try_from(geometry.offset_y).unwrap_or(0),
        )
    }

    /// Whether the memory of the plane is tiled rather than contiguous.
    #[must_use]
    pub fn is_tiled(&self) -> bool {
        // SAFETY: the plane is live.
        unsafe { (self.vtbl().is_tiled)(self.plane.as_ptr()) != 0 }
    }

    /// The location of row `y` in system memory.
    fn row_memory(&self, y: u32) -> Option<(NonNull<u8>, usize)> {
        if self.memory != MemoryType::Host {
            return None;
        }
        let (offset, len) = self.geometry().row(y)?;
        // SAFETY: the plane is live.
        let native = unsafe { (self.vtbl().get_native)(self.plane.as_ptr()) };
        let start = NonNull::new(native.cast::<u8>())?;
        // SAFETY: for a surface in system memory `GetNative` is the start of
        // `h_pitch * v_pitch` bytes, and `PlaneGeometry::row` only returns an
        // offset whose row lies inside them.
        Some((unsafe { start.add(offset) }, len))
    }

    /// The bytes of row `y` of the picture: `width * pixel_size` of them.
    ///
    /// `None` when the surface is not in system memory, the row does not
    /// exist, or the plane describes itself inconsistently.
    #[must_use]
    pub fn row(&self, y: u32) -> Option<&'s [u8]> {
        let (start, len) = self.row_memory(y)?;
        // SAFETY: `row_memory` returned `len` readable bytes inside the plane.
        // They live as long as the surface, which is borrowed for `'s`, and
        // are written only through `&mut Surface`.
        Some(unsafe { core::slice::from_raw_parts(start.as_ptr(), len) })
    }
}

impl core::fmt::Debug for Plane<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Plane")
            .field("kind", &self.kind())
            .field("geometry", &self.geometry())
            .finish()
    }
}

/// One plane of a [`Surface`] in system memory, borrowed for writing.
#[derive(Debug)]
pub struct PlaneMut<'s> {
    plane: Plane<'s>,
}

impl<'s> PlaneMut<'s> {
    /// The plane, for reading its description and its rows.
    #[must_use]
    pub fn as_plane(&self) -> Plane<'_> {
        self.plane
    }

    /// The bytes of row `y` of the picture, for writing.
    ///
    /// `None` when the surface is not in system memory, the row does not
    /// exist, or the plane describes itself inconsistently.
    pub fn row_mut(&mut self, y: u32) -> Option<&mut [u8]> {
        let (start, len) = self.plane.row_memory(y)?;
        // SAFETY: as in `Plane::row`. The view was made from `&mut Surface`
        // and this method takes `&mut self`, so the slice is the only access
        // to the row while it lives.
        Some(unsafe { core::slice::from_raw_parts_mut(start.as_ptr(), len) })
    }
}

#[cfg(test)]
mod tests {
    use super::PlaneGeometry;

    const NV12_Y_720P: PlaneGeometry = PlaneGeometry {
        width: 1280,
        height: 720,
        h_pitch: 1280,
        v_pitch: 720,
        pixel_size: 1,
        offset_x: 0,
        offset_y: 0,
    };

    #[test]
    fn rows_of_a_tight_plane() {
        assert_eq!(NV12_Y_720P.row(0), Some((0, 1280)));
        assert_eq!(NV12_Y_720P.row(719), Some((719 * 1280, 1280)));
        assert_eq!(NV12_Y_720P.row(720), None);
    }

    #[test]
    fn rows_of_a_padded_plane_skip_the_padding() {
        // A decoder surface: 1080 visible rows in 1088, rows padded to 2048.
        let plane = PlaneGeometry {
            width: 1920,
            height: 1080,
            h_pitch: 2048,
            v_pitch: 1088,
            ..NV12_Y_720P
        };
        assert_eq!(plane.row(1), Some((2048, 1920)));
        assert_eq!(plane.row(1079), Some((1079 * 2048, 1920)));
        assert_eq!(plane.row(1080), None);
    }

    #[test]
    fn rows_of_an_interleaved_plane_count_bytes_not_pixels() {
        // The UV plane of NV12: 640 pixels of two bytes.
        let plane = PlaneGeometry {
            width: 640,
            height: 360,
            v_pitch: 360,
            pixel_size: 2,
            ..NV12_Y_720P
        };
        assert_eq!(plane.row(359), Some((359 * 1280, 1280)));
    }

    #[test]
    fn a_crop_region_moves_the_rows() {
        let plane = PlaneGeometry {
            width: 100,
            height: 50,
            offset_x: 8,
            offset_y: 4,
            pixel_size: 4,
            h_pitch: 512,
            v_pitch: 64,
        };
        assert_eq!(plane.row(0), Some((4 * 512 + 32, 400)));
        assert_eq!(plane.row(49), Some((53 * 512 + 32, 400)));
    }

    #[test]
    fn a_plane_that_describes_more_than_its_memory_gives_no_rows() {
        // Wider than a line.
        assert_eq!(
            PlaneGeometry {
                h_pitch: 1000,
                ..NV12_Y_720P
            }
            .row(0),
            None
        );
        // More rows than lines.
        let short = PlaneGeometry {
            v_pitch: 700,
            ..NV12_Y_720P
        };
        assert_eq!(short.row(699), Some((699 * 1280, 1280)));
        assert_eq!(short.row(700), None);
        // A crop region that reaches past the end.
        assert_eq!(
            PlaneGeometry {
                offset_x: 1,
                ..NV12_Y_720P
            }
            .row(0),
            None
        );
        assert_eq!(
            PlaneGeometry {
                offset_y: 1,
                ..NV12_Y_720P
            }
            .row(719),
            None
        );
        // Nonsense from a driver.
        assert_eq!(
            PlaneGeometry {
                width: -1,
                ..NV12_Y_720P
            }
            .row(0),
            None
        );
        assert_eq!(
            PlaneGeometry {
                h_pitch: -1280,
                ..NV12_Y_720P
            }
            .row(0),
            None
        );
        assert_eq!(
            PlaneGeometry {
                pixel_size: 0,
                ..NV12_Y_720P
            }
            .row(0),
            None
        );
        assert_eq!(
            PlaneGeometry {
                offset_y: i32::MAX,
                ..NV12_Y_720P
            }
            .row(0),
            None
        );
    }
}
