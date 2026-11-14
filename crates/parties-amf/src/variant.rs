//! `AMFVariantStruct` as a Rust value (`core/Variant.h`).
//!
//! AMF stores every property as a variant: a tag and a value. [`Variant`] owns
//! what it holds. The conversions to and from the binary form are the only
//! code that touches the union, and they follow the ownership rules of
//! `Variant.h`: a string inside a variant the runtime hands out belongs to the
//! receiver and is freed with the variant allocator; an interface inside it
//! carries a reference.

use core::ffi::CStr;
use core::marker::PhantomData;

use crate::anchor::Anchor;
use crate::ffi;
use crate::interface::Owned;
use crate::types::{Color, Point, Rate, Ratio, Rect, Size};
use crate::wide;

/// `AMF_VARIANT_TYPE`: the tag of a variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum VariantType {
    /// `AMF_VARIANT_EMPTY`.
    Empty,
    /// `AMF_VARIANT_BOOL`.
    Bool,
    /// `AMF_VARIANT_INT64`.
    Int64,
    /// `AMF_VARIANT_DOUBLE`.
    Double,
    /// `AMF_VARIANT_RECT`.
    Rect,
    /// `AMF_VARIANT_SIZE`.
    Size,
    /// `AMF_VARIANT_POINT`.
    Point,
    /// `AMF_VARIANT_RATE`.
    Rate,
    /// `AMF_VARIANT_RATIO`.
    Ratio,
    /// `AMF_VARIANT_COLOR`.
    Color,
    /// `AMF_VARIANT_STRING`.
    String,
    /// `AMF_VARIANT_WSTRING`.
    WString,
    /// `AMF_VARIANT_INTERFACE`.
    Interface,
    /// `AMF_VARIANT_FLOAT`.
    Float,
    /// `AMF_VARIANT_FLOAT_SIZE`.
    FloatSize,
    /// `AMF_VARIANT_FLOAT_POINT2D`.
    FloatPoint2D,
    /// `AMF_VARIANT_FLOAT_POINT3D`.
    FloatPoint3D,
    /// `AMF_VARIANT_FLOAT_VECTOR4D`.
    FloatVector4D,
    /// A tag this crate does not know.
    Unknown(i32),
}

/// A reference to an AMF object held by a property, for example the buffer
/// with the stream headers of an encoder.
///
/// It keeps the object alive. To use the object, read the property with the
/// accessor of its type, such as
/// [`PropertyStorage::get_buffer`](crate::PropertyStorage::get_buffer).
#[derive(Clone)]
pub struct InterfaceRef {
    pub(crate) object: Owned<ffi::AMFInterface>,
    /// Keeps the context the object belongs to from being terminated.
    pub(crate) _anchor: Option<Anchor>,
}

impl Clone for Owned<ffi::AMFInterface> {
    fn clone(&self) -> Self {
        self.share()
    }
}

impl PartialEq for InterfaceRef {
    /// Two references are equal when they point to the same object.
    fn eq(&self, other: &Self) -> bool {
        self.object.same_object(&other.object)
    }
}

impl core::fmt::Debug for InterfaceRef {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "InterfaceRef({:p})", self.object.as_ptr())
    }
}

/// The value of a property.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Variant {
    /// No value.
    Empty,
    /// A boolean.
    Bool(bool),
    /// A 64-bit integer. Enumerations travel as this.
    Int64(i64),
    /// A double.
    Double(f64),
    /// A rectangle.
    Rect(Rect),
    /// A size.
    Size(Size),
    /// A point.
    Point(Point),
    /// A frame rate.
    Rate(Rate),
    /// A ratio.
    Ratio(Ratio),
    /// A colour.
    Color(Color),
    /// A narrow string.
    String(String),
    /// A wide string.
    WString(String),
    /// An AMF object, or none.
    Interface(Option<InterfaceRef>),
    /// A float.
    Float(f32),
    /// `AMFFloatSize`: width, height.
    FloatSize([f32; 2]),
    /// `AMFFloatPoint2D`: x, y.
    FloatPoint2D([f32; 2]),
    /// `AMFFloatPoint3D`: x, y, z.
    FloatPoint3D([f32; 3]),
    /// `AMFFloatVector4D`: x, y, z, w.
    FloatVector4D([f32; 4]),
}

impl Variant {
    /// The tag of the value.
    #[must_use]
    pub const fn variant_type(&self) -> VariantType {
        match self {
            Self::Empty => VariantType::Empty,
            Self::Bool(_) => VariantType::Bool,
            Self::Int64(_) => VariantType::Int64,
            Self::Double(_) => VariantType::Double,
            Self::Rect(_) => VariantType::Rect,
            Self::Size(_) => VariantType::Size,
            Self::Point(_) => VariantType::Point,
            Self::Rate(_) => VariantType::Rate,
            Self::Ratio(_) => VariantType::Ratio,
            Self::Color(_) => VariantType::Color,
            Self::String(_) => VariantType::String,
            Self::WString(_) => VariantType::WString,
            Self::Interface(_) => VariantType::Interface,
            Self::Float(_) => VariantType::Float,
            Self::FloatSize(_) => VariantType::FloatSize,
            Self::FloatPoint2D(_) => VariantType::FloatPoint2D,
            Self::FloatPoint3D(_) => VariantType::FloatPoint3D,
            Self::FloatVector4D(_) => VariantType::FloatVector4D,
        }
    }

    /// The binary form of the value, for a call that takes a variant by value
    /// and copies it (`SetProperty`). The result borrows from `self` and is
    /// only valid as long as it is alive.
    pub(crate) fn to_raw(&self) -> RawVariant<'_> {
        let mut raw = ffi::AMFVariantStruct::empty();
        let mut narrow = None;
        let mut wide_text = None;
        match self {
            Self::Empty => {}
            Self::Bool(value) => {
                raw.type_ = ffi::AMF_VARIANT_BOOL;
                raw.value.bool_value = u8::from(*value);
            }
            Self::Int64(value) => {
                raw.type_ = ffi::AMF_VARIANT_INT64;
                raw.value.int64_value = *value;
            }
            Self::Double(value) => {
                raw.type_ = ffi::AMF_VARIANT_DOUBLE;
                raw.value.double_value = *value;
            }
            Self::Rect(value) => {
                raw.type_ = ffi::AMF_VARIANT_RECT;
                raw.value.rect_value = (*value).into();
            }
            Self::Size(value) => {
                raw.type_ = ffi::AMF_VARIANT_SIZE;
                raw.value.size_value = (*value).into();
            }
            Self::Point(value) => {
                raw.type_ = ffi::AMF_VARIANT_POINT;
                raw.value.point_value = (*value).into();
            }
            Self::Rate(value) => {
                raw.type_ = ffi::AMF_VARIANT_RATE;
                raw.value.rate_value = (*value).into();
            }
            Self::Ratio(value) => {
                raw.type_ = ffi::AMF_VARIANT_RATIO;
                raw.value.ratio_value = (*value).into();
            }
            Self::Color(value) => {
                raw.type_ = ffi::AMF_VARIANT_COLOR;
                raw.value.color_value = (*value).into();
            }
            Self::String(value) => {
                // A NUL inside the text ends it there, as it would in C.
                let mut bytes: Vec<u8> = value.bytes().take_while(|&byte| byte != 0).collect();
                bytes.push(0);
                raw.type_ = ffi::AMF_VARIANT_STRING;
                raw.value.string_value = narrow.insert(bytes).as_mut_ptr().cast();
            }
            Self::WString(value) => {
                raw.type_ = ffi::AMF_VARIANT_WSTRING;
                raw.value.wstring_value = wide_text.insert(wide::to_wide(value)).as_mut_ptr();
            }
            Self::Interface(value) => {
                raw.type_ = ffi::AMF_VARIANT_INTERFACE;
                raw.value.interface = value
                    .as_ref()
                    .map_or(core::ptr::null_mut(), |object| object.object.as_ptr());
            }
            Self::Float(value) => {
                raw.type_ = ffi::AMF_VARIANT_FLOAT;
                raw.value.float_value = *value;
            }
            Self::FloatSize([width, height]) => {
                raw.type_ = ffi::AMF_VARIANT_FLOAT_SIZE;
                raw.value.float_size_value = ffi::AMFFloatSize {
                    width: *width,
                    height: *height,
                };
            }
            Self::FloatPoint2D([x, y]) => {
                raw.type_ = ffi::AMF_VARIANT_FLOAT_POINT2D;
                raw.value.float_point2d_value = ffi::AMFFloatPoint2D { x: *x, y: *y };
            }
            Self::FloatPoint3D([x, y, z]) => {
                raw.type_ = ffi::AMF_VARIANT_FLOAT_POINT3D;
                raw.value.float_point3d_value = ffi::AMFFloatPoint3D {
                    x: *x,
                    y: *y,
                    z: *z,
                };
            }
            Self::FloatVector4D([x, y, z, w]) => {
                raw.type_ = ffi::AMF_VARIANT_FLOAT_VECTOR4D;
                raw.value.float_vector4d_value = ffi::AMFFloatVector4D {
                    x: *x,
                    y: *y,
                    z: *z,
                    w: *w,
                };
            }
        }
        RawVariant {
            raw,
            _narrow: narrow,
            _wide: wide_text,
            _source: PhantomData,
        }
    }

    /// Takes over a variant the runtime filled in (`GetProperty`): copies its
    /// value, frees a string it owns and keeps the reference of an interface.
    ///
    /// `anchor` is what the returned interface, if any, must keep alive.
    ///
    /// # Safety
    ///
    /// `raw` was written by the AMF runtime (or is
    /// [`ffi::AMFVariantStruct::empty`]) and the caller hands over what it
    /// owns: the caller must not use or free it afterwards.
    pub(crate) unsafe fn from_raw_owned(
        raw: ffi::AMFVariantStruct,
        anchor: Option<&Anchor>,
    ) -> Self {
        let value = &raw.value;
        // Values that own nothing.
        //
        // SAFETY: the tag says which field of the union the runtime wrote,
        // and each arm reads only the field of its tag.
        let plain = unsafe {
            match raw.type_ {
                ffi::AMF_VARIANT_EMPTY => Some(Self::Empty),
                ffi::AMF_VARIANT_BOOL => Some(Self::Bool(value.bool_value != 0)),
                ffi::AMF_VARIANT_INT64 => Some(Self::Int64(value.int64_value)),
                ffi::AMF_VARIANT_DOUBLE => Some(Self::Double(value.double_value)),
                ffi::AMF_VARIANT_RECT => Some(Self::Rect(value.rect_value.into())),
                ffi::AMF_VARIANT_SIZE => Some(Self::Size(value.size_value.into())),
                ffi::AMF_VARIANT_POINT => Some(Self::Point(value.point_value.into())),
                ffi::AMF_VARIANT_RATE => Some(Self::Rate(value.rate_value.into())),
                ffi::AMF_VARIANT_RATIO => Some(Self::Ratio(value.ratio_value.into())),
                ffi::AMF_VARIANT_COLOR => Some(Self::Color(value.color_value.into())),
                ffi::AMF_VARIANT_FLOAT => Some(Self::Float(value.float_value)),
                ffi::AMF_VARIANT_FLOAT_SIZE => {
                    let size = value.float_size_value;
                    Some(Self::FloatSize([size.width, size.height]))
                }
                ffi::AMF_VARIANT_FLOAT_POINT2D => {
                    let point = value.float_point2d_value;
                    Some(Self::FloatPoint2D([point.x, point.y]))
                }
                ffi::AMF_VARIANT_FLOAT_POINT3D => {
                    let point = value.float_point3d_value;
                    Some(Self::FloatPoint3D([point.x, point.y, point.z]))
                }
                ffi::AMF_VARIANT_FLOAT_VECTOR4D => {
                    let vector = value.float_vector4d_value;
                    Some(Self::FloatVector4D([
                        vector.x, vector.y, vector.z, vector.w,
                    ]))
                }
                _ => None,
            }
        };
        if let Some(plain) = plain {
            return plain;
        }

        // Values that own memory or a reference.
        match raw.type_ {
            ffi::AMF_VARIANT_STRING => {
                // SAFETY: the tag says that the string field was written.
                let text = unsafe { value.string_value };
                if text.is_null() {
                    return Self::String(String::new());
                }
                // SAFETY: a string variant from the runtime points to a
                // terminated string that this function now owns.
                let string = unsafe { CStr::from_ptr(text) }
                    .to_string_lossy()
                    .into_owned();
                // SAFETY: the string was allocated by the variant allocator of
                // the runtime and is not used after this line.
                unsafe { crate::sys::variant_free(text.cast()) };
                Self::String(string)
            }
            ffi::AMF_VARIANT_WSTRING => {
                // SAFETY: the tag says that the wide string field was written.
                let text = unsafe { value.wstring_value };
                // SAFETY: null, or a terminated wide string this function owns.
                let string = unsafe { wide::from_wide_ptr(text) };
                if !text.is_null() {
                    // SAFETY: as for the narrow string above.
                    unsafe { crate::sys::variant_free(text.cast()) };
                }
                Self::WString(string)
            }
            ffi::AMF_VARIANT_INTERFACE => {
                // SAFETY: the tag says that the interface field was written.
                let object = unsafe { value.interface };
                // SAFETY: null, or an AMF object with a reference the variant
                // held for its owner, which is now this value.
                let object = unsafe { Owned::from_raw(object) };
                Self::Interface(object.map(|object| InterfaceRef {
                    object,
                    _anchor: anchor.cloned(),
                }))
            }
            // A tag from a newer runtime: nothing is known about what it
            // owns, so nothing is freed and the value is reported as absent.
            _ => Self::Empty,
        }
    }

    /// The tag of a binary variant.
    pub(crate) const fn raw_type(raw: &ffi::AMFVariantStruct) -> VariantType {
        match raw.type_ {
            ffi::AMF_VARIANT_EMPTY => VariantType::Empty,
            ffi::AMF_VARIANT_BOOL => VariantType::Bool,
            ffi::AMF_VARIANT_INT64 => VariantType::Int64,
            ffi::AMF_VARIANT_DOUBLE => VariantType::Double,
            ffi::AMF_VARIANT_RECT => VariantType::Rect,
            ffi::AMF_VARIANT_SIZE => VariantType::Size,
            ffi::AMF_VARIANT_POINT => VariantType::Point,
            ffi::AMF_VARIANT_RATE => VariantType::Rate,
            ffi::AMF_VARIANT_RATIO => VariantType::Ratio,
            ffi::AMF_VARIANT_COLOR => VariantType::Color,
            ffi::AMF_VARIANT_STRING => VariantType::String,
            ffi::AMF_VARIANT_WSTRING => VariantType::WString,
            ffi::AMF_VARIANT_INTERFACE => VariantType::Interface,
            ffi::AMF_VARIANT_FLOAT => VariantType::Float,
            ffi::AMF_VARIANT_FLOAT_SIZE => VariantType::FloatSize,
            ffi::AMF_VARIANT_FLOAT_POINT2D => VariantType::FloatPoint2D,
            ffi::AMF_VARIANT_FLOAT_POINT3D => VariantType::FloatPoint3D,
            ffi::AMF_VARIANT_FLOAT_VECTOR4D => VariantType::FloatVector4D,
            other => VariantType::Unknown(other),
        }
    }
}

/// The binary form of a [`Variant`], with the storage its pointers refer to.
pub(crate) struct RawVariant<'a> {
    raw: ffi::AMFVariantStruct,
    _narrow: Option<Vec<u8>>,
    _wide: Option<Vec<ffi::WChar>>,
    _source: PhantomData<&'a Variant>,
}

impl RawVariant<'_> {
    /// The variant to pass by value. Its pointers are valid while `self` is
    /// alive; the callee copies what it keeps.
    pub(crate) const fn get(&self) -> ffi::AMFVariantStruct {
        self.raw
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Round trip through the binary form for values that own nothing.
    fn round_trip(value: &Variant) -> Variant {
        let raw = value.to_raw();
        // SAFETY: the variant holds a plain value: nothing is owned or freed.
        unsafe { Variant::from_raw_owned(raw.get(), None) }
    }

    #[test]
    fn plain_values_round_trip_through_the_binary_form() {
        let values = [
            Variant::Empty,
            Variant::Bool(true),
            Variant::Bool(false),
            Variant::Int64(-5_000_000_000),
            Variant::Double(29.97),
            Variant::Rect(Rect::new(1, 2, 3, 4)),
            Variant::Size(Size::new(1280, 720)),
            Variant::Point(Point::new(-1, 9)),
            Variant::Rate(Rate::new(60_000, 1001)),
            Variant::Ratio(Ratio::new(16, 9)),
            Variant::Color(Color::new(1, 2, 3, 4)),
            Variant::Float(0.5),
            Variant::FloatSize([1.0, 2.0]),
            Variant::FloatPoint2D([3.0, 4.0]),
            Variant::FloatPoint3D([5.0, 6.0, 7.0]),
            Variant::FloatVector4D([8.0, 9.0, 10.0, 11.0]),
            Variant::Interface(None),
        ];
        for value in &values {
            assert_eq!(&round_trip(value), value);
            assert_eq!(
                Variant::raw_type(&value.to_raw().get()),
                value.variant_type()
            );
        }
    }

    #[test]
    fn the_binary_form_has_the_tags_of_the_header() {
        assert_eq!(Variant::Bool(true).to_raw().get().type_, 1);
        assert_eq!(Variant::Int64(1).to_raw().get().type_, 2);
        assert_eq!(Variant::Rate(Rate::new(1, 1)).to_raw().get().type_, 7);
        assert_eq!(Variant::WString(String::new()).to_raw().get().type_, 11);
        assert_eq!(Variant::Interface(None).to_raw().get().type_, 12);
        assert_eq!(Variant::FloatVector4D([0.0; 4]).to_raw().get().type_, 17);
    }

    #[test]
    fn strings_are_passed_terminated_and_cut_at_a_nul() {
        let value = Variant::WString("ab\0cd".to_owned());
        let raw = value.to_raw();
        // SAFETY: the tag is WSTRING and `raw` keeps the storage alive.
        let text = unsafe { wide::from_wide_ptr(raw.get().value.wstring_value) };
        assert_eq!(text, "ab");

        let value = Variant::String("xy\0z".to_owned());
        let raw = value.to_raw();
        // SAFETY: the tag is STRING and `raw` keeps the terminated storage alive.
        let text = unsafe { CStr::from_ptr(raw.get().value.string_value) };
        assert_eq!(text.to_bytes(), b"xy");
    }

    #[test]
    fn an_unknown_tag_is_reported_and_read_as_empty() {
        let mut raw = ffi::AMFVariantStruct::empty();
        raw.type_ = 99;
        assert_eq!(Variant::raw_type(&raw), VariantType::Unknown(99));
        // SAFETY: nothing is known to be owned by an unknown tag, and nothing
        // is touched.
        let value = unsafe { Variant::from_raw_owned(raw, None) };
        assert_eq!(value, Variant::Empty);
    }
}
