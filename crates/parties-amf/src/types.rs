//! Plain values of the AMF interface: where data lives, how pixels are laid
//! out, and the small structs properties are made of.

use crate::ffi;

amf_enum! {
    /// `AMF_MEMORY_TYPE`: where a buffer or a surface lives.
    pub enum MemoryType {
        /// `AMF_MEMORY_UNKNOWN`. Also what this crate reports for a value it
        /// does not know.
        Unknown = 0,
        /// `AMF_MEMORY_HOST`: system memory.
        Host = 1,
        /// `AMF_MEMORY_DX9`.
        Dx9 = 2,
        /// `AMF_MEMORY_DX11`: a Direct3D 11 texture or buffer.
        Dx11 = 3,
        /// `AMF_MEMORY_OPENCL`.
        OpenCl = 4,
        /// `AMF_MEMORY_OPENGL`.
        OpenGl = 5,
        /// `AMF_MEMORY_XV`.
        Xv = 6,
        /// `AMF_MEMORY_GRALLOC`.
        Gralloc = 7,
        /// `AMF_MEMORY_COMPUTE_FOR_DX9`: deprecated, the same as OpenCL.
        ComputeForDx9 = 8,
        /// `AMF_MEMORY_COMPUTE_FOR_DX11`: deprecated, the same as OpenCL.
        ComputeForDx11 = 9,
        /// `AMF_MEMORY_VULKAN`.
        Vulkan = 10,
        /// `AMF_MEMORY_DX12`: a Direct3D 12 resource.
        Dx12 = 11,
    }
}

amf_enum! {
    /// `AMF_SURFACE_FORMAT`: the pixel layout of a surface.
    pub enum SurfaceFormat {
        /// `AMF_SURFACE_UNKNOWN`. Also what this crate reports for a value it
        /// does not know.
        Unknown = 0,
        /// `AMF_SURFACE_NV12`: planar 4:2:0, a Y plane and a plane of
        /// interleaved U and V at half resolution, 8 bits per component.
        Nv12 = 1,
        /// `AMF_SURFACE_YV12`: planar 4:2:0, Y then V then U, 8 bits.
        Yv12 = 2,
        /// `AMF_SURFACE_BGRA`: packed 4:4:4, 8 bits per component.
        Bgra = 3,
        /// `AMF_SURFACE_ARGB`: packed 4:4:4, 8 bits per component.
        Argb = 4,
        /// `AMF_SURFACE_RGBA`: packed 4:4:4, 8 bits per component.
        Rgba = 5,
        /// `AMF_SURFACE_GRAY8`: one component, 8 bits.
        Gray8 = 6,
        /// `AMF_SURFACE_YUV420P`: planar 4:2:0, Y then U then V, 8 bits.
        Yuv420p = 7,
        /// `AMF_SURFACE_U8V8`: packed, two components of 8 bits.
        U8v8 = 8,
        /// `AMF_SURFACE_YUY2`: packed 4:2:2, Y0 Cb Y1 Cr.
        Yuy2 = 9,
        /// `AMF_SURFACE_P010`: as NV12 with 10 bits per component in 16.
        P010 = 10,
        /// `AMF_SURFACE_RGBA_F16`: packed 4:4:4, 16-bit float per component.
        RgbaF16 = 11,
        /// `AMF_SURFACE_UYVY`: packed 4:2:2, Cb Y0 Cr Y1.
        Uyvy = 12,
        /// `AMF_SURFACE_R10G10B10A2`: packed 4:4:4 in 4 bytes, 10 bits per
        /// colour component.
        R10g10b10a2 = 13,
        /// `AMF_SURFACE_Y210`: packed 4:2:2, 10 bits per component.
        Y210 = 14,
        /// `AMF_SURFACE_AYUV`: packed 4:4:4, 8 bits per component.
        Ayuv = 15,
        /// `AMF_SURFACE_Y410`: packed 4:4:4, 10 bits per component.
        Y410 = 16,
        /// `AMF_SURFACE_Y416`: packed 4:4:4, 16 bits per component.
        Y416 = 17,
        /// `AMF_SURFACE_GRAY32`: one component, 32 bits.
        Gray32 = 18,
        /// `AMF_SURFACE_P012`: as NV12 with 12 bits per component in 16.
        P012 = 19,
        /// `AMF_SURFACE_P016`: as NV12 with 16 bits per component.
        P016 = 20,
        /// `AMF_SURFACE_Y216`: packed 4:2:2, 16 bits per component.
        Y216 = 21,
        /// `AMF_SURFACE_R16G16`: packed, two components of 16 bits.
        R16g16 = 22,
        /// `AMF_SURFACE_R24G8`: packed, 24 and 8 bits.
        R24g8 = 23,
        /// `AMF_SURFACE_R32`: one float component, 32 bits.
        R32 = 24,
        /// `AMF_SURFACE_R16`: one float component, 16 bits.
        R16 = 25,
    }
}

amf_enum! {
    /// `AMF_PLANE_TYPE`: which plane of a surface.
    pub enum PlaneType {
        /// `AMF_PLANE_UNKNOWN`. Also what this crate reports for a value it
        /// does not know.
        Unknown = 0,
        /// `AMF_PLANE_PACKED`: the only plane of a packed format such as BGRA.
        /// For a Direct3D surface it is also the plane that holds the texture.
        Packed = 1,
        /// `AMF_PLANE_Y`.
        Y = 2,
        /// `AMF_PLANE_UV`: interleaved U and V, as in NV12.
        Uv = 3,
        /// `AMF_PLANE_U`.
        U = 4,
        /// `AMF_PLANE_V`.
        V = 5,
    }
}

amf_enum! {
    /// `AMF_DATA_TYPE`: what kind of object an [`AMFData`](crate::Data) is.
    pub enum DataType {
        /// `AMF_DATA_BUFFER`.
        Buffer = 0,
        /// `AMF_DATA_SURFACE`.
        Surface = 1,
        /// `AMF_DATA_AUDIO_BUFFER`.
        AudioBuffer = 2,
        /// `AMF_DATA_USER`: the first value of extensions.
        User = 1000,
    }
}

amf_enum! {
    /// `AMF_ACCELERATION_TYPE`: how a component does its work.
    pub enum AccelerationType {
        /// `AMF_ACCEL_NOT_SUPPORTED`.
        NotSupported = -1,
        /// `AMF_ACCEL_HARDWARE`: a dedicated hardware block.
        Hardware = 0,
        /// `AMF_ACCEL_GPU`: shaders or compute on the GPU.
        Gpu = 1,
        /// `AMF_ACCEL_SOFTWARE`.
        Software = 2,
    }
}

amf_enum! {
    /// `AMF_DX_VERSION`: the Direct3D version a context is asked for.
    pub enum DxVersion {
        /// `AMF_DX9`.
        Dx9 = 90,
        /// `AMF_DX9_EX`.
        Dx9Ex = 91,
        /// `AMF_DX11_0`.
        Dx11_0 = 110,
        /// `AMF_DX11_1`.
        Dx11_1 = 111,
        /// `AMF_DX12`.
        Dx12 = 120,
    }
}

impl MemoryType {
    pub(crate) const fn to_ffi(self) -> ffi::AmfEnum {
        self.raw() as ffi::AmfEnum
    }

    pub(crate) const fn from_ffi(raw: ffi::AmfEnum) -> Self {
        match Self::from_raw(raw as i64) {
            Some(value) => value,
            None => Self::Unknown,
        }
    }
}

impl SurfaceFormat {
    pub(crate) const fn to_ffi(self) -> ffi::AmfEnum {
        self.raw() as ffi::AmfEnum
    }

    pub(crate) const fn from_ffi(raw: ffi::AmfEnum) -> Self {
        match Self::from_raw(raw as i64) {
            Some(value) => value,
            None => Self::Unknown,
        }
    }
}

impl PlaneType {
    pub(crate) const fn to_ffi(self) -> ffi::AmfEnum {
        self.raw() as ffi::AmfEnum
    }

    pub(crate) const fn from_ffi(raw: ffi::AmfEnum) -> Self {
        match Self::from_raw(raw as i64) {
            Some(value) => value,
            None => Self::Unknown,
        }
    }
}

impl DxVersion {
    // Only the Direct3D methods of Context, which exist on Windows, pass a
    // version to the runtime.
    #[cfg_attr(not(all(windows, not(parties_amf_stub))), allow(dead_code))]
    pub(crate) const fn to_ffi(self) -> ffi::AmfEnum {
        self.raw() as ffi::AmfEnum
    }
}

/// Declares a public value struct that mirrors one of the `repr(C)` structs
/// of [`ffi`], with conversions both ways.
macro_rules! value_struct {
    (
        $(#[$meta:meta])*
        pub struct $name:ident => $raw:ident {
            $( $(#[$field_meta:meta])* pub $field:ident: $ty:ty, )+
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        pub struct $name {
            $( $(#[$field_meta])* pub $field: $ty, )+
        }

        impl $name {
            /// A value from its parts, in the order of the fields.
            #[must_use]
            pub const fn new($($field: $ty),+) -> Self {
                Self { $($field),+ }
            }
        }

        impl From<$name> for ffi::$raw {
            fn from(value: $name) -> Self {
                Self { $($field: value.$field),+ }
            }
        }

        impl From<ffi::$raw> for $name {
            fn from(value: ffi::$raw) -> Self {
                Self { $($field: value.$field),+ }
            }
        }
    };
}

value_struct! {
    /// `AMFRate`: a frame rate as a fraction, for example 60/1.
    pub struct Rate => AMFRate {
        /// Numerator: frames.
        pub num: u32,
        /// Denominator: seconds.
        pub den: u32,
    }
}

value_struct! {
    /// `AMFRatio`: a ratio, for example a pixel aspect ratio.
    pub struct Ratio => AMFRatio {
        /// Numerator.
        pub num: u32,
        /// Denominator.
        pub den: u32,
    }
}

value_struct! {
    /// `AMFSize`: a width and a height in pixels.
    pub struct Size => AMFSize {
        /// Width.
        pub width: i32,
        /// Height.
        pub height: i32,
    }
}

value_struct! {
    /// `AMFRect`: a rectangle by its edges.
    pub struct Rect => AMFRect {
        /// Left edge.
        pub left: i32,
        /// Top edge.
        pub top: i32,
        /// Right edge, exclusive.
        pub right: i32,
        /// Bottom edge, exclusive.
        pub bottom: i32,
    }
}

value_struct! {
    /// `AMFPoint`.
    pub struct Point => AMFPoint {
        /// Horizontal position.
        pub x: i32,
        /// Vertical position.
        pub y: i32,
    }
}

value_struct! {
    /// `AMFColor`: 8 bits per component.
    pub struct Color => AMFColor {
        /// Red.
        pub r: u8,
        /// Green.
        pub g: u8,
        /// Blue.
        pub b: u8,
        /// Alpha.
        pub a: u8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enums_round_trip_through_their_numbers() {
        for &value in MemoryType::ALL {
            assert_eq!(MemoryType::from_raw(value.raw()), Some(value));
        }
        for &value in SurfaceFormat::ALL {
            assert_eq!(SurfaceFormat::from_raw(value.raw()), Some(value));
        }
        for &value in PlaneType::ALL {
            assert_eq!(PlaneType::from_raw(value.raw()), Some(value));
        }
    }

    #[test]
    fn header_numbers_are_kept() {
        // Spot checks against Data.h, Surface.h and Plane.h.
        assert_eq!(MemoryType::Dx11.raw(), 3);
        assert_eq!(MemoryType::Dx12.raw(), 11);
        assert_eq!(SurfaceFormat::Nv12.raw(), 1);
        assert_eq!(SurfaceFormat::Bgra.raw(), 3);
        assert_eq!(SurfaceFormat::P010.raw(), 10);
        assert_eq!(SurfaceFormat::R16.raw(), 25);
        assert_eq!(SurfaceFormat::ALL.len(), 26);
        assert_eq!(PlaneType::Uv.raw(), 3);
        assert_eq!(DxVersion::Dx11_0.raw(), 110);
    }

    #[test]
    fn a_value_the_crate_does_not_know_reads_as_unknown() {
        assert_eq!(MemoryType::from_ffi(77), MemoryType::Unknown);
        assert_eq!(SurfaceFormat::from_ffi(-3), SurfaceFormat::Unknown);
        assert_eq!(PlaneType::from_ffi(9), PlaneType::Unknown);
        assert_eq!(AccelerationType::from_raw(5), None);
    }

    #[test]
    fn value_structs_convert_to_the_binary_layout() {
        let rate: ffi::AMFRate = Rate::new(60, 1).into();
        assert_eq!((rate.num, rate.den), (60, 1));
        assert_eq!(
            Rect::from(ffi::AMFRect {
                left: 1,
                top: 2,
                right: 3,
                bottom: 4
            }),
            Rect::new(1, 2, 3, 4)
        );
    }
}
