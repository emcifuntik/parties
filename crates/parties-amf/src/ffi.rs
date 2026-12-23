//! The AMF binary interface, declared by hand from the headers of AMF SDK
//! 1.5.0 (`core/*.h`, `components/Component.h`, `components/ComponentCaps.h`).
//!
//! AMF exposes C++ classes with virtual methods. To a caller that is not C++
//! each object is a pointer to a table of function pointers, with the object
//! itself as the first argument of every function. The tables here list the
//! slots in the order of the headers' C declarations (`AMF...Vtbl`), a derived
//! interface starting with the table of its base. `tests/layout.rs` compares
//! every table with the slot list taken from the headers.
//!
//! Two places differ from the C declarations in the headers, because the
//! runtime is compiled as C++ and that is what decides the layout. Both were
//! checked against a running driver (`tests/hardware.rs`):
//!
//! - [`AMFPropertyStorageExVtbl`]: the two overloads of `GetPropertyInfo` are
//!   adjacent virtual functions with one name, which the Microsoft C++ ABI
//!   stores in reverse order of declaration.
//! - [`AMFPropertyInfo`]: the C++ struct has a virtual destructor, so it starts
//!   with a table pointer the C declaration leaves out.
//!
//! Calling convention: `AMF_STD_CALL` is `extern "system"`, `AMF_CDECL_CALL` is
//! `extern "C"`. `wchar_t` is 16 bits wide on Windows and 32 elsewhere.
//!
//! Nothing in this module is safe to call without the invariants of the AMF
//! API; the rest of the crate wraps it. It is public so that a component this
//! crate does not wrap can still be reached.
//!
//! The declarations are derived from headers that carry this notice:
//!
//! ```text
//! MIT license
//!
//! Copyright (c) 2018 Advanced Micro Devices, Inc. All rights reserved.
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in
//! all copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
//! THE SOFTWARE.
//! ```
//!
//! The headers also say that AMD grants no licence to the codec standards
//! themselves (H.264, HEVC and others): see
//! `docs/architecture/12-decisions.md`, decision D-18.

#![allow(missing_docs, non_snake_case)]

use core::ffi::{c_char, c_long, c_void};

/// `wchar_t`: UTF-16 code units on Windows, UTF-32 elsewhere.
#[cfg(windows)]
pub type WChar = u16;
/// `wchar_t`: UTF-16 code units on Windows, UTF-32 elsewhere.
#[cfg(not(windows))]
pub type WChar = u32;

/// `AMF_RESULT`, a C enum. Typed as [`crate::AmfResult`] above this module.
pub type AmfResultRaw = i32;
/// Any other C enum of the interface (`AMF_MEMORY_TYPE`, `AMF_SURFACE_FORMAT`
/// and so on). A raw integer, because the runtime may return a value this
/// crate does not know.
pub type AmfEnum = i32;
/// `amf_bool`, the C++ `bool`: one byte, zero or one.
pub type AmfBool = u8;
/// `amf_long`.
pub type AmfLong = c_long;
/// `amf_size`.
pub type AmfSize = usize;
/// `amf_pts`: a time in units of 100 nanoseconds.
pub type AmfPts = i64;
/// `amf_handle`.
pub type AmfHandle = *mut c_void;
/// `amf_flags`.
pub type AmfFlags = u32;

/// `AMFGuid`: the identifier `QueryInterface` takes.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AMFGuid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

impl AMFGuid {
    /// Builds an identifier from the eleven numbers of `AMF_DECLARE_IID`.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        data1: u32,
        data2: u16,
        data3: u16,
        d41: u8,
        d42: u8,
        d43: u8,
        d44: u8,
        d45: u8,
        d46: u8,
        d47: u8,
        d48: u8,
    ) -> Self {
        Self {
            data1,
            data2,
            data3,
            data4: [d41, d42, d43, d44, d45, d46, d47, d48],
        }
    }
}

pub const IID_AMF_INTERFACE: AMFGuid = AMFGuid::new(
    0x9d87_2f34,
    0x90dc,
    0x4b93,
    0xb6,
    0xb2,
    0x6c,
    0xa3,
    0x7c,
    0x85,
    0x25,
    0xdb,
);
pub const IID_AMF_PROPERTY_STORAGE: AMFGuid = AMFGuid::new(
    0xc7ce_c05b,
    0xcfb9,
    0x48af,
    0xac,
    0xe3,
    0xf6,
    0x8d,
    0xf8,
    0x39,
    0x5f,
    0xe3,
);
pub const IID_AMF_PROPERTY_STORAGE_EX: AMFGuid = AMFGuid::new(
    0x16b8_958d,
    0xe943,
    0x4a33,
    0xa3,
    0x5a,
    0x88,
    0x5a,
    0xd8,
    0x28,
    0xf2,
    0x67,
);
pub const IID_AMF_DATA: AMFGuid = AMFGuid::new(
    0xa115_9bf6,
    0x9104,
    0x4107,
    0x8e,
    0xaa,
    0xc5,
    0x3d,
    0x5d,
    0xba,
    0xc5,
    0x11,
);
pub const IID_AMF_BUFFER: AMFGuid = AMFGuid::new(
    0xb04b_7248,
    0xb6f0,
    0x4321,
    0xb6,
    0x91,
    0xba,
    0xa4,
    0x74,
    0x0f,
    0x9f,
    0xcb,
);
pub const IID_AMF_SURFACE: AMFGuid = AMFGuid::new(
    0x3075_dbe3,
    0x8718,
    0x4cfa,
    0x86,
    0xfb,
    0x21,
    0x14,
    0xc0,
    0xa5,
    0xa4,
    0x51,
);
pub const IID_AMF_PLANE: AMFGuid = AMFGuid::new(
    0xbede_1aa6,
    0xd8fa,
    0x4625,
    0x94,
    0x65,
    0x6c,
    0x82,
    0xc4,
    0x37,
    0x71,
    0x2e,
);
pub const IID_AMF_CONTEXT: AMFGuid = AMFGuid::new(
    0xa76a_13f0,
    0xd80e,
    0x4fcc,
    0xb5,
    0x08,
    0x65,
    0xd0,
    0xb5,
    0x2e,
    0xd9,
    0xee,
);
pub const IID_AMF_CONTEXT1: AMFGuid = AMFGuid::new(
    0xd9e9_f868,
    0x6220,
    0x44c6,
    0xa2,
    0x2f,
    0x7c,
    0xd6,
    0xda,
    0xc6,
    0x86,
    0x46,
);
/// The C++ value. The C branch of `Context.h` repeats the identifier of
/// `AMFContext1` here, which is a mistake in the header.
pub const IID_AMF_CONTEXT2: AMFGuid = AMFGuid::new(
    0x7262_41d3,
    0xbd46,
    0x4e90,
    0x99,
    0x68,
    0x93,
    0xe0,
    0x7e,
    0xa2,
    0x98,
    0x4d,
);
pub const IID_AMF_COMPONENT: AMFGuid = AMFGuid::new(
    0x8b51_e5e4,
    0x455d,
    0x4034,
    0xa7,
    0x46,
    0xde,
    0x1b,
    0xed,
    0xc3,
    0xc4,
    0x06,
);
pub const IID_AMF_COMPONENT_EX: AMFGuid = AMFGuid::new(
    0xfda7_92af,
    0x8712,
    0x44df,
    0x8e,
    0xa0,
    0xdf,
    0xfa,
    0xad,
    0x2c,
    0x80,
    0x93,
);
pub const IID_AMF_DATA_ALLOCATOR_CB: AMFGuid = AMFGuid::new(
    0x4bf4_6198,
    0x8b7b,
    0x49d0,
    0xaa,
    0x72,
    0x48,
    0xd4,
    0x07,
    0xce,
    0x24,
    0xc5,
);

// ---------------------------------------------------------------------------
// Plain data (core/Platform.h)
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AMFRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AMFSize {
    pub width: i32,
    pub height: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AMFPoint {
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AMFRate {
    pub num: u32,
    pub den: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AMFRatio {
    pub num: u32,
    pub den: u32,
}

/// `AMFColor`. The header packs it to one byte, which four `u8` fields already
/// are.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AMFColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AMFFloatSize {
    pub width: f32,
    pub height: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AMFFloatPoint2D {
    pub x: f32,
    pub y: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AMFFloatPoint3D {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AMFFloatVector4D {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

// ---------------------------------------------------------------------------
// Variant (core/Variant.h)
// ---------------------------------------------------------------------------

pub const AMF_VARIANT_EMPTY: AmfEnum = 0;
pub const AMF_VARIANT_BOOL: AmfEnum = 1;
pub const AMF_VARIANT_INT64: AmfEnum = 2;
pub const AMF_VARIANT_DOUBLE: AmfEnum = 3;
pub const AMF_VARIANT_RECT: AmfEnum = 4;
pub const AMF_VARIANT_SIZE: AmfEnum = 5;
pub const AMF_VARIANT_POINT: AmfEnum = 6;
pub const AMF_VARIANT_RATE: AmfEnum = 7;
pub const AMF_VARIANT_RATIO: AmfEnum = 8;
pub const AMF_VARIANT_COLOR: AmfEnum = 9;
pub const AMF_VARIANT_STRING: AmfEnum = 10;
pub const AMF_VARIANT_WSTRING: AmfEnum = 11;
pub const AMF_VARIANT_INTERFACE: AmfEnum = 12;
pub const AMF_VARIANT_FLOAT: AmfEnum = 13;
pub const AMF_VARIANT_FLOAT_SIZE: AmfEnum = 14;
pub const AMF_VARIANT_FLOAT_POINT2D: AmfEnum = 15;
pub const AMF_VARIANT_FLOAT_POINT3D: AmfEnum = 16;
pub const AMF_VARIANT_FLOAT_VECTOR4D: AmfEnum = 17;

/// The anonymous union of `AMFVariantStruct`.
#[repr(C)]
#[derive(Clone, Copy)]
pub union AMFVariantValue {
    pub bool_value: AmfBool,
    pub int64_value: i64,
    pub double_value: f64,
    pub string_value: *mut c_char,
    pub wstring_value: *mut WChar,
    pub interface: *mut AMFInterface,
    pub rect_value: AMFRect,
    pub size_value: AMFSize,
    pub point_value: AMFPoint,
    pub rate_value: AMFRate,
    pub ratio_value: AMFRatio,
    pub color_value: AMFColor,
    pub float_value: f32,
    pub float_size_value: AMFFloatSize,
    pub float_point2d_value: AMFFloatPoint2D,
    pub float_point3d_value: AMFFloatPoint3D,
    pub float_vector4d_value: AMFFloatVector4D,
    /// Not in the header: lets a variant be created with every byte of the
    /// union defined.
    pub zeroed: [u64; 2],
}

/// `AMFVariantStruct`: a tag and a value. Passed by value to `SetProperty`.
///
/// A string or an interface inside it is owned: strings are allocated with
/// the variant allocator of the platform (`CoTaskMemAlloc` on Windows), an
/// interface holds a reference.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct AMFVariantStruct {
    pub type_: AmfEnum,
    pub value: AMFVariantValue,
}

impl AMFVariantStruct {
    /// `AMFVariantInit`: an empty variant, every byte zero.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            type_: AMF_VARIANT_EMPTY,
            value: AMFVariantValue { zeroed: [0; 2] },
        }
    }
}

// ---------------------------------------------------------------------------
// Tables of function pointers
// ---------------------------------------------------------------------------

/// Declares one table. Each slot carries the name it has in the C declaration
/// of the header, so that a test can compare the two.
macro_rules! vtable {
    (
        $(#[$meta:meta])*
        pub struct $name:ident $(: $base:ident)? {
            $( $(#[$slot_meta:meta])* $c_name:literal $field:ident : $ty:ty, )*
        }
    ) => {
        $(#[$meta])*
        #[repr(C)]
        pub struct $name {
            $(
                /// The slots of the base interface.
                pub base: $base,
            )?
            $( $(#[$slot_meta])* pub $field: $ty, )*
        }

        impl $name {
            /// The slots this table adds to its base: the name in the C
            /// declaration of the header, and the offset in bytes from the
            /// start of the whole table.
            pub const OWN_SLOTS: &'static [(&'static str, usize)] =
                &[$( ($c_name, ::core::mem::offset_of!($name, $field)) ),*];
        }
    };
}

/// Declares the object type that goes with a table: one pointer to it.
macro_rules! interface {
    ($(#[$meta:meta])* $name:ident, $vtbl:ident) => {
        $(#[$meta])*
        #[repr(C)]
        pub struct $name {
            pub vtbl: *const $vtbl,
        }
    };
}

/// A slot whose function is never called from Rust (it is variadic, or takes
/// a `va_list`). It keeps the size of a function pointer.
pub type OpaqueSlot = *const c_void;

interface!(
    /// `AMFInterface`: the base of every reference-counted AMF object.
    AMFInterface,
    AMFInterfaceVtbl
);
vtable! {
    pub struct AMFInterfaceVtbl {
        "Acquire" acquire: unsafe extern "system" fn(this: *mut AMFInterface) -> AmfLong,
        "Release" release: unsafe extern "system" fn(this: *mut AMFInterface) -> AmfLong,
        "QueryInterface" query_interface: unsafe extern "system" fn(
            this: *mut AMFInterface,
            interface_id: *const AMFGuid,
            out: *mut *mut c_void,
        ) -> AmfResultRaw,
    }
}

interface!(AMFPropertyStorageObserver, AMFPropertyStorageObserverVtbl);
vtable! {
    pub struct AMFPropertyStorageObserverVtbl {
        "OnPropertyChanged" on_property_changed:
            unsafe extern "system" fn(this: *mut AMFPropertyStorageObserver, name: *const WChar),
    }
}

interface!(AMFPropertyStorage, AMFPropertyStorageVtbl);
vtable! {
    pub struct AMFPropertyStorageVtbl: AMFInterfaceVtbl {
        "SetProperty" set_property: unsafe extern "system" fn(
            this: *mut AMFPropertyStorage,
            name: *const WChar,
            value: AMFVariantStruct,
        ) -> AmfResultRaw,
        "GetProperty" get_property: unsafe extern "system" fn(
            this: *mut AMFPropertyStorage,
            name: *const WChar,
            value: *mut AMFVariantStruct,
        ) -> AmfResultRaw,
        "HasProperty" has_property:
            unsafe extern "system" fn(this: *mut AMFPropertyStorage, name: *const WChar) -> AmfBool,
        "GetPropertyCount" get_property_count:
            unsafe extern "system" fn(this: *mut AMFPropertyStorage) -> AmfSize,
        "GetPropertyAt" get_property_at: unsafe extern "system" fn(
            this: *mut AMFPropertyStorage,
            index: AmfSize,
            name: *mut WChar,
            name_size: AmfSize,
            value: *mut AMFVariantStruct,
        ) -> AmfResultRaw,
        "Clear" clear: unsafe extern "system" fn(this: *mut AMFPropertyStorage) -> AmfResultRaw,
        "AddTo" add_to: unsafe extern "system" fn(
            this: *mut AMFPropertyStorage,
            dest: *mut AMFPropertyStorage,
            overwrite: AmfBool,
            deep: AmfBool,
        ) -> AmfResultRaw,
        "CopyTo" copy_to: unsafe extern "system" fn(
            this: *mut AMFPropertyStorage,
            dest: *mut AMFPropertyStorage,
            deep: AmfBool,
        ) -> AmfResultRaw,
        "AddObserver" add_observer: unsafe extern "system" fn(
            this: *mut AMFPropertyStorage,
            observer: *mut AMFPropertyStorageObserver,
        ),
        "RemoveObserver" remove_observer: unsafe extern "system" fn(
            this: *mut AMFPropertyStorage,
            observer: *mut AMFPropertyStorageObserver,
        ),
    }
}

/// `AMFEnumDescriptionEntry`: one named value of an enumerated property.
#[repr(C)]
pub struct AMFEnumDescriptionEntry {
    pub value: i32,
    pub name: *const WChar,
}

/// `AMFPropertyInfo`: what a component says about one of its properties.
///
/// The C++ struct has a virtual destructor, so the object starts with a table
/// pointer that the C declaration in `PropertyStorageEx.h` does not show.
#[repr(C)]
pub struct AMFPropertyInfo {
    /// The C++ table pointer (virtual destructor). Never called.
    pub cxx_vtbl: *const c_void,
    pub name: *const WChar,
    pub desc: *const WChar,
    pub type_: AmfEnum,
    pub content_type: u32,
    pub default_value: AMFVariantStruct,
    pub min_value: AMFVariantStruct,
    pub max_value: AMFVariantStruct,
    pub access_type: AmfEnum,
    pub enum_description: *const AMFEnumDescriptionEntry,
}

pub const AMF_PROPERTY_ACCESS_READ: AmfEnum = 0x1;
pub const AMF_PROPERTY_ACCESS_WRITE: AmfEnum = 0x2;
pub const AMF_PROPERTY_ACCESS_WRITE_RUNTIME: AmfEnum = 0x4;

interface!(AMFPropertyStorageEx, AMFPropertyStorageExVtbl);
vtable! {
    /// The two `GetPropertyInfo` slots are in the order of the runtime, not of
    /// the C declaration: see the module documentation.
    pub struct AMFPropertyStorageExVtbl: AMFPropertyStorageVtbl {
        "GetPropertiesInfoCount" get_properties_info_count:
            unsafe extern "system" fn(this: *mut AMFPropertyStorageEx) -> AmfSize,
        "GetPropertyInfo" get_property_info: unsafe extern "system" fn(
            this: *mut AMFPropertyStorageEx,
            name: *const WChar,
            info: *mut *const AMFPropertyInfo,
        ) -> AmfResultRaw,
        "GetPropertyInfoAt" get_property_info_at: unsafe extern "system" fn(
            this: *mut AMFPropertyStorageEx,
            index: AmfSize,
            info: *mut *const AMFPropertyInfo,
        ) -> AmfResultRaw,
        "ValidateProperty" validate_property: unsafe extern "system" fn(
            this: *mut AMFPropertyStorageEx,
            name: *const WChar,
            value: AMFVariantStruct,
            validated: *mut AMFVariantStruct,
        ) -> AmfResultRaw,
    }
}

interface!(AMFData, AMFDataVtbl);
vtable! {
    pub struct AMFDataVtbl: AMFPropertyStorageVtbl {
        "GetMemoryType" get_memory_type: unsafe extern "system" fn(this: *mut AMFData) -> AmfEnum,
        "Duplicate" duplicate: unsafe extern "system" fn(
            this: *mut AMFData,
            memory_type: AmfEnum,
            data: *mut *mut AMFData,
        ) -> AmfResultRaw,
        "Convert" convert:
            unsafe extern "system" fn(this: *mut AMFData, memory_type: AmfEnum) -> AmfResultRaw,
        "Interop" interop:
            unsafe extern "system" fn(this: *mut AMFData, memory_type: AmfEnum) -> AmfResultRaw,
        "GetDataType" get_data_type: unsafe extern "system" fn(this: *mut AMFData) -> AmfEnum,
        "IsReusable" is_reusable: unsafe extern "system" fn(this: *mut AMFData) -> AmfBool,
        "SetPts" set_pts: unsafe extern "system" fn(this: *mut AMFData, pts: AmfPts),
        "GetPts" get_pts: unsafe extern "system" fn(this: *mut AMFData) -> AmfPts,
        "SetDuration" set_duration: unsafe extern "system" fn(this: *mut AMFData, duration: AmfPts),
        "GetDuration" get_duration: unsafe extern "system" fn(this: *mut AMFData) -> AmfPts,
    }
}

interface!(AMFBufferObserver, AMFBufferObserverVtbl);
vtable! {
    pub struct AMFBufferObserverVtbl {
        "OnBufferDataRelease" on_buffer_data_release:
            unsafe extern "system" fn(this: *mut AMFBufferObserver, buffer: *mut AMFBuffer),
    }
}

interface!(AMFBuffer, AMFBufferVtbl);
vtable! {
    pub struct AMFBufferVtbl: AMFDataVtbl {
        "SetSize" set_size:
            unsafe extern "system" fn(this: *mut AMFBuffer, new_size: AmfSize) -> AmfResultRaw,
        "GetSize" get_size: unsafe extern "system" fn(this: *mut AMFBuffer) -> AmfSize,
        "GetNative" get_native: unsafe extern "system" fn(this: *mut AMFBuffer) -> *mut c_void,
        "AddObserver_Buffer" add_observer_buffer:
            unsafe extern "system" fn(this: *mut AMFBuffer, observer: *mut AMFBufferObserver),
        "RemoveObserver_Buffer" remove_observer_buffer:
            unsafe extern "system" fn(this: *mut AMFBuffer, observer: *mut AMFBufferObserver),
    }
}

interface!(AMFPlane, AMFPlaneVtbl);
vtable! {
    pub struct AMFPlaneVtbl: AMFInterfaceVtbl {
        "GetType" get_type: unsafe extern "system" fn(this: *mut AMFPlane) -> AmfEnum,
        "GetNative" get_native: unsafe extern "system" fn(this: *mut AMFPlane) -> *mut c_void,
        "GetPixelSizeInBytes" get_pixel_size_in_bytes:
            unsafe extern "system" fn(this: *mut AMFPlane) -> i32,
        "GetOffsetX" get_offset_x: unsafe extern "system" fn(this: *mut AMFPlane) -> i32,
        "GetOffsetY" get_offset_y: unsafe extern "system" fn(this: *mut AMFPlane) -> i32,
        "GetWidth" get_width: unsafe extern "system" fn(this: *mut AMFPlane) -> i32,
        "GetHeight" get_height: unsafe extern "system" fn(this: *mut AMFPlane) -> i32,
        "GetHPitch" get_h_pitch: unsafe extern "system" fn(this: *mut AMFPlane) -> i32,
        "GetVPitch" get_v_pitch: unsafe extern "system" fn(this: *mut AMFPlane) -> i32,
        "IsTiled" is_tiled: unsafe extern "system" fn(this: *mut AMFPlane) -> AmfBool,
    }
}

interface!(AMFSurfaceObserver, AMFSurfaceObserverVtbl);
vtable! {
    pub struct AMFSurfaceObserverVtbl {
        "OnSurfaceDataRelease" on_surface_data_release:
            unsafe extern "system" fn(this: *mut AMFSurfaceObserver, surface: *mut AMFSurface),
    }
}

interface!(AMFSurface, AMFSurfaceVtbl);
vtable! {
    pub struct AMFSurfaceVtbl: AMFDataVtbl {
        "GetFormat" get_format: unsafe extern "system" fn(this: *mut AMFSurface) -> AmfEnum,
        "GetPlanesCount" get_planes_count:
            unsafe extern "system" fn(this: *mut AMFSurface) -> AmfSize,
        "GetPlaneAt" get_plane_at:
            unsafe extern "system" fn(this: *mut AMFSurface, index: AmfSize) -> *mut AMFPlane,
        "GetPlane" get_plane:
            unsafe extern "system" fn(this: *mut AMFSurface, plane_type: AmfEnum) -> *mut AMFPlane,
        "GetFrameType" get_frame_type: unsafe extern "system" fn(this: *mut AMFSurface) -> AmfEnum,
        "SetFrameType" set_frame_type:
            unsafe extern "system" fn(this: *mut AMFSurface, frame_type: AmfEnum),
        "SetCrop" set_crop: unsafe extern "system" fn(
            this: *mut AMFSurface,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
        ) -> AmfResultRaw,
        "CopySurfaceRegion" copy_surface_region: unsafe extern "system" fn(
            this: *mut AMFSurface,
            dest: *mut AMFSurface,
            dst_x: i32,
            dst_y: i32,
            src_x: i32,
            src_y: i32,
            width: i32,
            height: i32,
        ) -> AmfResultRaw,
        "AddObserver_Surface" add_observer_surface:
            unsafe extern "system" fn(this: *mut AMFSurface, observer: *mut AMFSurfaceObserver),
        "RemoveObserver_Surface" remove_observer_surface:
            unsafe extern "system" fn(this: *mut AMFSurface, observer: *mut AMFSurfaceObserver),
    }
}

/// Interfaces this crate passes through without looking inside.
#[repr(C)]
pub struct AMFComputeFactory {
    _opaque: [u8; 0],
}
#[repr(C)]
pub struct AMFComputeDevice {
    _opaque: [u8; 0],
}
#[repr(C)]
pub struct AMFCompute {
    _opaque: [u8; 0],
}
#[repr(C)]
pub struct AMFAudioBuffer {
    _opaque: [u8; 0],
}
#[repr(C)]
pub struct AMFPrograms {
    _opaque: [u8; 0],
}

interface!(AMFContext, AMFContextVtbl);
vtable! {
    pub struct AMFContextVtbl: AMFPropertyStorageVtbl {
        "Terminate" terminate: unsafe extern "system" fn(this: *mut AMFContext) -> AmfResultRaw,

        "InitDX9" init_dx9:
            unsafe extern "system" fn(this: *mut AMFContext, device: *mut c_void) -> AmfResultRaw,
        "GetDX9Device" get_dx9_device:
            unsafe extern "system" fn(this: *mut AMFContext, dx_version: AmfEnum) -> *mut c_void,
        "LockDX9" lock_dx9: unsafe extern "system" fn(this: *mut AMFContext) -> AmfResultRaw,
        "UnlockDX9" unlock_dx9: unsafe extern "system" fn(this: *mut AMFContext) -> AmfResultRaw,

        "InitDX11" init_dx11: unsafe extern "system" fn(
            this: *mut AMFContext,
            device: *mut c_void,
            dx_version: AmfEnum,
        ) -> AmfResultRaw,
        "GetDX11Device" get_dx11_device:
            unsafe extern "system" fn(this: *mut AMFContext, dx_version: AmfEnum) -> *mut c_void,
        "LockDX11" lock_dx11: unsafe extern "system" fn(this: *mut AMFContext) -> AmfResultRaw,
        "UnlockDX11" unlock_dx11: unsafe extern "system" fn(this: *mut AMFContext) -> AmfResultRaw,

        "InitOpenCL" init_opencl: unsafe extern "system" fn(
            this: *mut AMFContext,
            command_queue: *mut c_void,
        ) -> AmfResultRaw,
        "GetOpenCLContext" get_opencl_context:
            unsafe extern "system" fn(this: *mut AMFContext) -> *mut c_void,
        "GetOpenCLCommandQueue" get_opencl_command_queue:
            unsafe extern "system" fn(this: *mut AMFContext) -> *mut c_void,
        "GetOpenCLDeviceID" get_opencl_device_id:
            unsafe extern "system" fn(this: *mut AMFContext) -> *mut c_void,
        "GetOpenCLComputeFactory" get_opencl_compute_factory: unsafe extern "system" fn(
            this: *mut AMFContext,
            factory: *mut *mut AMFComputeFactory,
        ) -> AmfResultRaw,
        "InitOpenCLEx" init_opencl_ex: unsafe extern "system" fn(
            this: *mut AMFContext,
            device: *mut AMFComputeDevice,
        ) -> AmfResultRaw,
        "LockOpenCL" lock_opencl: unsafe extern "system" fn(this: *mut AMFContext) -> AmfResultRaw,
        "UnlockOpenCL" unlock_opencl:
            unsafe extern "system" fn(this: *mut AMFContext) -> AmfResultRaw,

        "InitOpenGL" init_opengl: unsafe extern "system" fn(
            this: *mut AMFContext,
            opengl_context: AmfHandle,
            window: AmfHandle,
            dc: AmfHandle,
        ) -> AmfResultRaw,
        "GetOpenGLContext" get_opengl_context:
            unsafe extern "system" fn(this: *mut AMFContext) -> AmfHandle,
        "GetOpenGLDrawable" get_opengl_drawable:
            unsafe extern "system" fn(this: *mut AMFContext) -> AmfHandle,
        "LockOpenGL" lock_opengl: unsafe extern "system" fn(this: *mut AMFContext) -> AmfResultRaw,
        "UnlockOpenGL" unlock_opengl:
            unsafe extern "system" fn(this: *mut AMFContext) -> AmfResultRaw,

        "InitXV" init_xv:
            unsafe extern "system" fn(this: *mut AMFContext, device: *mut c_void) -> AmfResultRaw,
        "GetXVDevice" get_xv_device:
            unsafe extern "system" fn(this: *mut AMFContext) -> *mut c_void,
        "LockXV" lock_xv: unsafe extern "system" fn(this: *mut AMFContext) -> AmfResultRaw,
        "UnlockXV" unlock_xv: unsafe extern "system" fn(this: *mut AMFContext) -> AmfResultRaw,

        "InitGralloc" init_gralloc:
            unsafe extern "system" fn(this: *mut AMFContext, device: *mut c_void) -> AmfResultRaw,
        "GetGrallocDevice" get_gralloc_device:
            unsafe extern "system" fn(this: *mut AMFContext) -> *mut c_void,
        "LockGralloc" lock_gralloc:
            unsafe extern "system" fn(this: *mut AMFContext) -> AmfResultRaw,
        "UnlockGralloc" unlock_gralloc:
            unsafe extern "system" fn(this: *mut AMFContext) -> AmfResultRaw,

        "AllocBuffer" alloc_buffer: unsafe extern "system" fn(
            this: *mut AMFContext,
            memory_type: AmfEnum,
            size: AmfSize,
            buffer: *mut *mut AMFBuffer,
        ) -> AmfResultRaw,
        "AllocSurface" alloc_surface: unsafe extern "system" fn(
            this: *mut AMFContext,
            memory_type: AmfEnum,
            format: AmfEnum,
            width: i32,
            height: i32,
            surface: *mut *mut AMFSurface,
        ) -> AmfResultRaw,
        "AllocAudioBuffer" alloc_audio_buffer: unsafe extern "system" fn(
            this: *mut AMFContext,
            memory_type: AmfEnum,
            format: AmfEnum,
            samples: i32,
            sample_rate: i32,
            channels: i32,
            audio_buffer: *mut *mut AMFAudioBuffer,
        ) -> AmfResultRaw,

        "CreateBufferFromHostNative" create_buffer_from_host_native: unsafe extern "system" fn(
            this: *mut AMFContext,
            host_buffer: *mut c_void,
            size: AmfSize,
            buffer: *mut *mut AMFBuffer,
            observer: *mut AMFBufferObserver,
        ) -> AmfResultRaw,
        "CreateSurfaceFromHostNative" create_surface_from_host_native: unsafe extern "system" fn(
            this: *mut AMFContext,
            format: AmfEnum,
            width: i32,
            height: i32,
            h_pitch: i32,
            v_pitch: i32,
            data: *mut c_void,
            surface: *mut *mut AMFSurface,
            observer: *mut AMFSurfaceObserver,
        ) -> AmfResultRaw,
        "CreateSurfaceFromDX9Native" create_surface_from_dx9_native: unsafe extern "system" fn(
            this: *mut AMFContext,
            dx9_surface: *mut c_void,
            surface: *mut *mut AMFSurface,
            observer: *mut AMFSurfaceObserver,
        ) -> AmfResultRaw,
        "CreateSurfaceFromDX11Native" create_surface_from_dx11_native: unsafe extern "system" fn(
            this: *mut AMFContext,
            dx11_surface: *mut c_void,
            surface: *mut *mut AMFSurface,
            observer: *mut AMFSurfaceObserver,
        ) -> AmfResultRaw,
        "CreateSurfaceFromOpenGLNative" create_surface_from_opengl_native:
            unsafe extern "system" fn(
                this: *mut AMFContext,
                format: AmfEnum,
                texture_id: AmfHandle,
                surface: *mut *mut AMFSurface,
                observer: *mut AMFSurfaceObserver,
            ) -> AmfResultRaw,
        "CreateSurfaceFromGrallocNative" create_surface_from_gralloc_native:
            unsafe extern "system" fn(
                this: *mut AMFContext,
                gralloc_surface: AmfHandle,
                surface: *mut *mut AMFSurface,
                observer: *mut AMFSurfaceObserver,
            ) -> AmfResultRaw,
        "CreateSurfaceFromOpenCLNative" create_surface_from_opencl_native:
            unsafe extern "system" fn(
                this: *mut AMFContext,
                format: AmfEnum,
                width: i32,
                height: i32,
                cl_planes: *mut *mut c_void,
                surface: *mut *mut AMFSurface,
                observer: *mut AMFSurfaceObserver,
            ) -> AmfResultRaw,
        "CreateBufferFromOpenCLNative" create_buffer_from_opencl_native:
            unsafe extern "system" fn(
                this: *mut AMFContext,
                cl_buffer: *mut c_void,
                size: AmfSize,
                buffer: *mut *mut AMFBuffer,
            ) -> AmfResultRaw,

        "GetCompute" get_compute: unsafe extern "system" fn(
            this: *mut AMFContext,
            memory_type: AmfEnum,
            compute: *mut *mut AMFCompute,
        ) -> AmfResultRaw,
    }
}

interface!(AMFContext1, AMFContext1Vtbl);
vtable! {
    pub struct AMFContext1Vtbl: AMFContextVtbl {
        "CreateBufferFromDX11Native" create_buffer_from_dx11_native: unsafe extern "system" fn(
            this: *mut AMFContext1,
            host_buffer: *mut c_void,
            buffer: *mut *mut AMFBuffer,
            observer: *mut AMFBufferObserver,
        ) -> AmfResultRaw,
        "AllocBufferEx" alloc_buffer_ex: unsafe extern "system" fn(
            this: *mut AMFContext1,
            memory_type: AmfEnum,
            size: AmfSize,
            usage: AmfFlags,
            access: AmfFlags,
            buffer: *mut *mut AMFBuffer,
        ) -> AmfResultRaw,
        "AllocSurfaceEx" alloc_surface_ex: unsafe extern "system" fn(
            this: *mut AMFContext1,
            memory_type: AmfEnum,
            format: AmfEnum,
            width: i32,
            height: i32,
            usage: AmfFlags,
            access: AmfFlags,
            surface: *mut *mut AMFSurface,
        ) -> AmfResultRaw,

        "InitVulkan" init_vulkan:
            unsafe extern "system" fn(this: *mut AMFContext1, device: *mut c_void) -> AmfResultRaw,
        "GetVulkanDevice" get_vulkan_device:
            unsafe extern "system" fn(this: *mut AMFContext1) -> *mut c_void,
        "LockVulkan" lock_vulkan:
            unsafe extern "system" fn(this: *mut AMFContext1) -> AmfResultRaw,
        "UnlockVulkan" unlock_vulkan:
            unsafe extern "system" fn(this: *mut AMFContext1) -> AmfResultRaw,

        "CreateSurfaceFromVulkanNative" create_surface_from_vulkan_native:
            unsafe extern "system" fn(
                this: *mut AMFContext1,
                vulkan_image: *mut c_void,
                surface: *mut *mut AMFSurface,
                observer: *mut AMFSurfaceObserver,
            ) -> AmfResultRaw,
        "CreateBufferFromVulkanNative" create_buffer_from_vulkan_native:
            unsafe extern "system" fn(
                this: *mut AMFContext1,
                vulkan_buffer: *mut c_void,
                buffer: *mut *mut AMFBuffer,
                observer: *mut AMFBufferObserver,
            ) -> AmfResultRaw,
        "GetVulkanDeviceExtensions" get_vulkan_device_extensions: unsafe extern "system" fn(
            this: *mut AMFContext1,
            count: *mut AmfSize,
            extensions: *mut *const c_char,
        ) -> AmfResultRaw,
    }
}

interface!(AMFContext2, AMFContext2Vtbl);
vtable! {
    pub struct AMFContext2Vtbl: AMFContext1Vtbl {
        "InitDX12" init_dx12: unsafe extern "system" fn(
            this: *mut AMFContext2,
            device: *mut c_void,
            dx_version: AmfEnum,
        ) -> AmfResultRaw,
        "GetDX12Device" get_dx12_device:
            unsafe extern "system" fn(this: *mut AMFContext2, dx_version: AmfEnum) -> *mut c_void,
        "LockDX12" lock_dx12: unsafe extern "system" fn(this: *mut AMFContext2) -> AmfResultRaw,
        "UnlockDX12" unlock_dx12: unsafe extern "system" fn(this: *mut AMFContext2) -> AmfResultRaw,
        "CreateSurfaceFromDX12Native" create_surface_from_dx12_native: unsafe extern "system" fn(
            this: *mut AMFContext2,
            resource_texture: *mut c_void,
            surface: *mut *mut AMFSurface,
            observer: *mut AMFSurfaceObserver,
        ) -> AmfResultRaw,
        "CreateBufferFromDX12Native" create_buffer_from_dx12_native: unsafe extern "system" fn(
            this: *mut AMFContext2,
            resource_buffer: *mut c_void,
            buffer: *mut *mut AMFBuffer,
            observer: *mut AMFBufferObserver,
        ) -> AmfResultRaw,
    }
}

interface!(AMFIOCaps, AMFIOCapsVtbl);
vtable! {
    pub struct AMFIOCapsVtbl: AMFInterfaceVtbl {
        "GetWidthRange" get_width_range:
            unsafe extern "system" fn(this: *mut AMFIOCaps, min: *mut i32, max: *mut i32),
        "GetHeightRange" get_height_range:
            unsafe extern "system" fn(this: *mut AMFIOCaps, min: *mut i32, max: *mut i32),
        "GetVertAlign" get_vert_align: unsafe extern "system" fn(this: *mut AMFIOCaps) -> i32,
        "GetNumOfFormats" get_num_of_formats: unsafe extern "system" fn(this: *mut AMFIOCaps) -> i32,
        "GetFormatAt" get_format_at: unsafe extern "system" fn(
            this: *mut AMFIOCaps,
            index: i32,
            format: *mut AmfEnum,
            native: *mut AmfBool,
        ) -> AmfResultRaw,
        "GetNumOfMemoryTypes" get_num_of_memory_types:
            unsafe extern "system" fn(this: *mut AMFIOCaps) -> i32,
        "GetMemoryTypeAt" get_memory_type_at: unsafe extern "system" fn(
            this: *mut AMFIOCaps,
            index: i32,
            memory_type: *mut AmfEnum,
            native: *mut AmfBool,
        ) -> AmfResultRaw,
        "IsInterlacedSupported" is_interlaced_supported:
            unsafe extern "system" fn(this: *mut AMFIOCaps) -> AmfBool,
    }
}

interface!(AMFCaps, AMFCapsVtbl);
vtable! {
    pub struct AMFCapsVtbl: AMFPropertyStorageVtbl {
        "GetAccelerationType" get_acceleration_type:
            unsafe extern "system" fn(this: *mut AMFCaps) -> AmfEnum,
        "GetInputCaps" get_input_caps:
            unsafe extern "system" fn(this: *mut AMFCaps, input: *mut *mut AMFIOCaps) -> AmfResultRaw,
        "GetOutputCaps" get_output_caps: unsafe extern "system" fn(
            this: *mut AMFCaps,
            output: *mut *mut AMFIOCaps,
        ) -> AmfResultRaw,
    }
}

interface!(AMFDataAllocatorCB, AMFDataAllocatorCBVtbl);
vtable! {
    pub struct AMFDataAllocatorCBVtbl: AMFInterfaceVtbl {
        "AllocBuffer" alloc_buffer: unsafe extern "system" fn(
            this: *mut AMFDataAllocatorCB,
            memory_type: AmfEnum,
            size: AmfSize,
            buffer: *mut *mut AMFBuffer,
        ) -> AmfResultRaw,
        "AllocSurface" alloc_surface: unsafe extern "system" fn(
            this: *mut AMFDataAllocatorCB,
            memory_type: AmfEnum,
            format: AmfEnum,
            width: i32,
            height: i32,
            h_pitch: i32,
            v_pitch: i32,
            surface: *mut *mut AMFSurface,
        ) -> AmfResultRaw,
    }
}

interface!(
    AMFComponentOptimizationCallback,
    AMFComponentOptimizationCallbackVtbl
);
vtable! {
    pub struct AMFComponentOptimizationCallbackVtbl {
        "OnComponentOptimizationProgress" on_component_optimization_progress:
            unsafe extern "system" fn(
                this: *mut AMFComponentOptimizationCallback,
                percent: u32,
            ) -> AmfResultRaw,
    }
}

interface!(AMFComponent, AMFComponentVtbl);
vtable! {
    pub struct AMFComponentVtbl: AMFPropertyStorageExVtbl {
        "Init" init: unsafe extern "system" fn(
            this: *mut AMFComponent,
            format: AmfEnum,
            width: i32,
            height: i32,
        ) -> AmfResultRaw,
        "ReInit" re_init:
            unsafe extern "system" fn(this: *mut AMFComponent, width: i32, height: i32) -> AmfResultRaw,
        "Terminate" terminate: unsafe extern "system" fn(this: *mut AMFComponent) -> AmfResultRaw,
        "Drain" drain: unsafe extern "system" fn(this: *mut AMFComponent) -> AmfResultRaw,
        "Flush" flush: unsafe extern "system" fn(this: *mut AMFComponent) -> AmfResultRaw,
        "SubmitInput" submit_input:
            unsafe extern "system" fn(this: *mut AMFComponent, data: *mut AMFData) -> AmfResultRaw,
        "QueryOutput" query_output: unsafe extern "system" fn(
            this: *mut AMFComponent,
            data: *mut *mut AMFData,
        ) -> AmfResultRaw,
        "GetContext" get_context:
            unsafe extern "system" fn(this: *mut AMFComponent) -> *mut AMFContext,
        "SetOutputDataAllocatorCB" set_output_data_allocator_cb: unsafe extern "system" fn(
            this: *mut AMFComponent,
            callback: *mut AMFDataAllocatorCB,
        ) -> AmfResultRaw,
        "GetCaps" get_caps:
            unsafe extern "system" fn(this: *mut AMFComponent, caps: *mut *mut AMFCaps) -> AmfResultRaw,
        "Optimize" optimize: unsafe extern "system" fn(
            this: *mut AMFComponent,
            callback: *mut AMFComponentOptimizationCallback,
        ) -> AmfResultRaw,
    }
}

interface!(
    /// `AMFTraceWriter`: implemented by the application, called by the
    /// runtime. Its functions are `AMF_CDECL_CALL`.
    AMFTraceWriter,
    AMFTraceWriterVtbl
);
vtable! {
    pub struct AMFTraceWriterVtbl {
        "Write" write: unsafe extern "C" fn(
            this: *mut AMFTraceWriter,
            scope: *const WChar,
            message: *const WChar,
        ),
        "Flush" flush: unsafe extern "C" fn(this: *mut AMFTraceWriter),
    }
}

interface!(
    /// `AMFTrace`: a singleton owned by the runtime, not reference counted.
    AMFTrace,
    AMFTraceVtbl
);
vtable! {
    pub struct AMFTraceVtbl {
        /// Variadic: never called from Rust.
        "TraceW" trace_w: OpaqueSlot,
        /// Takes a `va_list`: never called from Rust.
        "Trace" trace: OpaqueSlot,
        "SetGlobalLevel" set_global_level:
            unsafe extern "system" fn(this: *mut AMFTrace, level: i32) -> i32,
        "GetGlobalLevel" get_global_level: unsafe extern "system" fn(this: *mut AMFTrace) -> i32,
        "EnableWriter" enable_writer: unsafe extern "system" fn(
            this: *mut AMFTrace,
            writer_id: *const WChar,
            enable: AmfBool,
        ) -> AmfBool,
        "WriterEnabled" writer_enabled:
            unsafe extern "system" fn(this: *mut AMFTrace, writer_id: *const WChar) -> AmfBool,
        "TraceEnableAsync" trace_enable_async:
            unsafe extern "system" fn(this: *mut AMFTrace, enable: AmfBool) -> AmfResultRaw,
        "TraceFlush" trace_flush: unsafe extern "system" fn(this: *mut AMFTrace) -> AmfResultRaw,
        "SetPath" set_path:
            unsafe extern "system" fn(this: *mut AMFTrace, path: *const WChar) -> AmfResultRaw,
        "GetPath" get_path: unsafe extern "system" fn(
            this: *mut AMFTrace,
            path: *mut WChar,
            size: *mut AmfSize,
        ) -> AmfResultRaw,
        "SetWriterLevel" set_writer_level: unsafe extern "system" fn(
            this: *mut AMFTrace,
            writer_id: *const WChar,
            level: i32,
        ) -> i32,
        "GetWriterLevel" get_writer_level:
            unsafe extern "system" fn(this: *mut AMFTrace, writer_id: *const WChar) -> i32,
        "SetWriterLevelForScope" set_writer_level_for_scope: unsafe extern "system" fn(
            this: *mut AMFTrace,
            writer_id: *const WChar,
            scope: *const WChar,
            level: i32,
        ) -> i32,
        "GetWriterLevelForScope" get_writer_level_for_scope: unsafe extern "system" fn(
            this: *mut AMFTrace,
            writer_id: *const WChar,
            scope: *const WChar,
        ) -> i32,
        "GetIndentation" get_indentation: unsafe extern "system" fn(this: *mut AMFTrace) -> i32,
        "Indent" indent: unsafe extern "system" fn(this: *mut AMFTrace, add_indent: i32),
        "RegisterWriter" register_writer: unsafe extern "system" fn(
            this: *mut AMFTrace,
            writer_id: *const WChar,
            writer: *mut AMFTraceWriter,
            enable: AmfBool,
        ),
        "UnregisterWriter" unregister_writer:
            unsafe extern "system" fn(this: *mut AMFTrace, writer_id: *const WChar),
        "GetResultText" get_result_text:
            unsafe extern "system" fn(this: *mut AMFTrace, result: AmfResultRaw) -> *const WChar,
        "SurfaceGetFormatName" surface_get_format_name:
            unsafe extern "system" fn(this: *mut AMFTrace, format: AmfEnum) -> *const WChar,
        "SurfaceGetFormatByName" surface_get_format_by_name:
            unsafe extern "system" fn(this: *mut AMFTrace, name: *const WChar) -> AmfEnum,
        "GetMemoryTypeName" get_memory_type_name:
            unsafe extern "system" fn(this: *mut AMFTrace, memory_type: AmfEnum) -> *const WChar,
        "GetMemoryTypeByName" get_memory_type_by_name:
            unsafe extern "system" fn(this: *mut AMFTrace, name: *const WChar) -> AmfEnum,
        "GetSampleFormatName" get_sample_format_name:
            unsafe extern "system" fn(this: *mut AMFTrace, format: AmfEnum) -> *const WChar,
        "GetSampleFormatByName" get_sample_format_by_name:
            unsafe extern "system" fn(this: *mut AMFTrace, name: *const WChar) -> AmfEnum,
    }
}

interface!(
    /// `AMFDebug`: a singleton owned by the runtime, not reference counted.
    AMFDebug,
    AMFDebugVtbl
);
vtable! {
    pub struct AMFDebugVtbl {
        "EnablePerformanceMonitor" enable_performance_monitor:
            unsafe extern "system" fn(this: *mut AMFDebug, enable: AmfBool),
        "PerformanceMonitorEnabled" performance_monitor_enabled:
            unsafe extern "system" fn(this: *mut AMFDebug) -> AmfBool,
        "AssertsEnable" asserts_enable:
            unsafe extern "system" fn(this: *mut AMFDebug, enable: AmfBool),
        "AssertsEnabled" asserts_enabled: unsafe extern "system" fn(this: *mut AMFDebug) -> AmfBool,
    }
}

interface!(
    /// `AMFFactory`: a singleton owned by the runtime, not reference counted.
    AMFFactory,
    AMFFactoryVtbl
);
vtable! {
    pub struct AMFFactoryVtbl {
        "CreateContext" create_context: unsafe extern "system" fn(
            this: *mut AMFFactory,
            context: *mut *mut AMFContext,
        ) -> AmfResultRaw,
        "CreateComponent" create_component: unsafe extern "system" fn(
            this: *mut AMFFactory,
            context: *mut AMFContext,
            id: *const WChar,
            component: *mut *mut AMFComponent,
        ) -> AmfResultRaw,
        "SetCacheFolder" set_cache_folder:
            unsafe extern "system" fn(this: *mut AMFFactory, path: *const WChar) -> AmfResultRaw,
        "GetCacheFolder" get_cache_folder:
            unsafe extern "system" fn(this: *mut AMFFactory) -> *const WChar,
        "GetDebug" get_debug:
            unsafe extern "system" fn(this: *mut AMFFactory, debug: *mut *mut AMFDebug) -> AmfResultRaw,
        "GetTrace" get_trace:
            unsafe extern "system" fn(this: *mut AMFFactory, trace: *mut *mut AMFTrace) -> AmfResultRaw,
        "GetPrograms" get_programs: unsafe extern "system" fn(
            this: *mut AMFFactory,
            programs: *mut *mut AMFPrograms,
        ) -> AmfResultRaw,
    }
}

// ---------------------------------------------------------------------------
// Entry points of the runtime library (core/Factory.h)
// ---------------------------------------------------------------------------

/// `AMFInit_Fn`, exported as `AMFInit`.
pub type AMFInitFn =
    unsafe extern "C" fn(version: u64, factory: *mut *mut AMFFactory) -> AmfResultRaw;
/// `AMFQueryVersion_Fn`, exported as `AMFQueryVersion`.
pub type AMFQueryVersionFn = unsafe extern "C" fn(version: *mut u64) -> AmfResultRaw;

/// `AMF_INIT_FUNCTION_NAME`, with its terminator.
pub const AMF_INIT_FUNCTION_NAME: &core::ffi::CStr = c"AMFInit";
/// `AMF_QUERY_VERSION_FUNCTION_NAME`, with its terminator.
pub const AMF_QUERY_VERSION_FUNCTION_NAME: &core::ffi::CStr = c"AMFQueryVersion";

/// `AMF_DX11_0`: the default `dxVersionRequired` of `InitDX11`.
pub const AMF_DX11_0: AmfEnum = 110;
/// `AMF_DX11_1`.
pub const AMF_DX11_1: AmfEnum = 111;
/// `AMF_DX12`: the default `dxVersionRequired` of `InitDX12`.
pub const AMF_DX12: AmfEnum = 120;
