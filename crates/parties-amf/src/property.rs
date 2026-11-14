//! Typed property access (`core/PropertyStorage.h`).
//!
//! AMF configures everything through named properties: a wide string and a
//! variant. A [`Property`] is a key that knows both the name and the Rust type
//! of the value, so `component.set(h264::TARGET_BITRATE, 2_000_000)` compiles
//! and `component.set(h264::TARGET_BITRATE, true)` does not. The tables of
//! keys are in [`properties`](crate::properties).

use core::marker::PhantomData;

use crate::anchor::Anchor;
use crate::data::{Buffer, Surface};
use crate::error::Error;
use crate::ffi;
use crate::result::AmfResult;
use crate::types::{Color, Point, Rate, Ratio, Rect, Size};
use crate::variant::{InterfaceRef, Variant};
use crate::wide::{self, WideName};

/// The longest property name [`PropertyStorage::property_at`] reads, in code
/// units including the terminator.
const MAX_PROPERTY_NAME_UNITS: usize = 256;

/// The key of a property: its AMF name and the type of its value.
///
/// Declare one with [`property!`](macro@crate::property), or take it from
/// [`properties`](crate::properties).
pub struct Property<T> {
    name: WideName,
    _value: PhantomData<fn() -> T>,
}

impl<T> Clone for Property<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Property<T> {}

impl<T> core::fmt::Debug for Property<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Property({})", self.name.as_str())
    }
}

impl<T> Property<T> {
    /// A key from a name. Use [`property!`](macro@crate::property).
    #[must_use]
    pub const fn from_name(name: WideName) -> Self {
        Self {
            name,
            _value: PhantomData,
        }
    }

    /// The name AMF gives the property.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.name.as_str()
    }

    /// The name in both forms.
    #[must_use]
    pub const fn wide_name(&self) -> WideName {
        self.name
    }
}

/// A Rust type that can be the value of a property.
pub trait PropertyValue: Sized {
    /// The variant that carries the value.
    fn into_variant(self) -> Variant;

    /// Reads the value out of a variant, or gives the variant back when it
    /// holds something else.
    ///
    /// # Errors
    ///
    /// The variant itself, when it does not hold a value of this type.
    fn from_variant(variant: Variant) -> Result<Self, Variant>;
}

impl PropertyValue for i64 {
    fn into_variant(self) -> Variant {
        Variant::Int64(self)
    }

    fn from_variant(variant: Variant) -> Result<Self, Variant> {
        match variant {
            Variant::Int64(value) => Ok(value),
            Variant::Bool(value) => Ok(Self::from(value)),
            other => Err(other),
        }
    }
}

impl PropertyValue for bool {
    fn into_variant(self) -> Variant {
        Variant::Bool(self)
    }

    fn from_variant(variant: Variant) -> Result<Self, Variant> {
        match variant {
            Variant::Bool(value) => Ok(value),
            Variant::Int64(value) => Ok(value != 0),
            other => Err(other),
        }
    }
}

impl PropertyValue for f64 {
    fn into_variant(self) -> Variant {
        Variant::Double(self)
    }

    fn from_variant(variant: Variant) -> Result<Self, Variant> {
        match variant {
            Variant::Double(value) => Ok(value),
            Variant::Float(value) => Ok(Self::from(value)),
            other => Err(other),
        }
    }
}

impl PropertyValue for String {
    fn into_variant(self) -> Variant {
        Variant::WString(self)
    }

    fn from_variant(variant: Variant) -> Result<Self, Variant> {
        match variant {
            Variant::WString(value) | Variant::String(value) => Ok(value),
            other => Err(other),
        }
    }
}

macro_rules! struct_property_value {
    ($($ty:ident,)+) => {
        $(
            impl PropertyValue for $ty {
                fn into_variant(self) -> Variant {
                    Variant::$ty(self)
                }

                fn from_variant(variant: Variant) -> Result<Self, Variant> {
                    match variant {
                        Variant::$ty(value) => Ok(value),
                        other => Err(other),
                    }
                }
            }
        )+
    };
}

struct_property_value! { Rate, Ratio, Size, Rect, Point, Color, }

pub(crate) mod private {
    use crate::anchor::Anchor;
    use crate::ffi;

    /// The link between a wrapper type and the property storage inside its
    /// AMF object. Not nameable outside the crate, which seals
    /// [`PropertyStorage`](super::PropertyStorage).
    pub trait Storage {
        /// The object as `AMFPropertyStorage`. The pointer is live for as
        /// long as `self` is borrowed.
        fn storage_ptr(&self) -> *mut ffi::AMFPropertyStorage;

        /// What an object read out of this storage must keep alive.
        fn storage_anchor(&self) -> Anchor;
    }
}

fn vtbl<'a>(storage: *mut ffi::AMFPropertyStorage) -> &'a ffi::AMFPropertyStorageVtbl {
    // SAFETY: `storage` comes from `Storage::storage_ptr`, so it points to a
    // live object whose table starts with `AMFPropertyStorageVtbl`. The table
    // lives as long as the runtime library, which is never unloaded.
    unsafe { &*(*storage).vtbl }
}

fn set_raw(storage: *mut ffi::AMFPropertyStorage, name: WideName, value: &Variant) -> AmfResult {
    let raw = value.to_raw();
    // SAFETY: the object is live, the name is a terminated wide string with
    // static lifetime, and the variant is valid for the call; `SetProperty`
    // copies it, acquiring its own reference to an interface inside it.
    AmfResult::from_raw(unsafe { (vtbl(storage).set_property)(storage, name.as_ptr(), raw.get()) })
}

fn get_raw(
    storage: *mut ffi::AMFPropertyStorage,
    name: WideName,
    anchor: &Anchor,
) -> Result<Variant, AmfResult> {
    let mut raw = ffi::AMFVariantStruct::empty();
    // SAFETY: the object is live, the name is a terminated wide string and the
    // output variant is valid and empty.
    let result = AmfResult::from_raw(unsafe {
        (vtbl(storage).get_property)(storage, name.as_ptr(), &mut raw)
    });
    if !result.is_ok() {
        return Err(result);
    }
    // SAFETY: the runtime filled `raw` and its content now belongs to this
    // function, which hands it over exactly once.
    Ok(unsafe { Variant::from_raw_owned(raw, Some(anchor)) })
}

/// An AMF object with properties: a component, a surface, a buffer, a
/// capability set.
///
/// The trait is sealed: only the types of this crate implement it.
pub trait PropertyStorage: private::Storage {
    /// Sets a property.
    ///
    /// # Errors
    ///
    /// [`Error::Property`] with what the runtime returned: the object does
    /// not have the property, the value is out of range, or the property
    /// cannot change in the current state.
    fn set<T: PropertyValue>(&self, property: Property<T>, value: T) -> Result<(), Error> {
        self.set_variant(property.wide_name(), &value.into_variant())
    }

    /// Reads a property.
    ///
    /// # Errors
    ///
    /// [`Error::Property`] when the runtime fails, for example with
    /// `AMF_NOT_FOUND`; [`Error::PropertyType`] when the value is not of the
    /// type of the key.
    fn get<T: PropertyValue>(&self, property: Property<T>) -> Result<T, Error> {
        let variant = self.get_variant(property.wide_name())?;
        T::from_variant(variant).map_err(|found| Error::PropertyType {
            property: property.name(),
            found: found.variant_type(),
        })
    }

    /// Reads a property that may be absent: `None` when the object does not
    /// have it.
    ///
    /// # Errors
    ///
    /// As [`PropertyStorage::get`], except that `AMF_NOT_FOUND` is not an
    /// error.
    fn try_get<T: PropertyValue>(&self, property: Property<T>) -> Result<Option<T>, Error> {
        match self.get(property) {
            Ok(value) => Ok(Some(value)),
            Err(Error::Property {
                result: AmfResult::NotFound,
                ..
            }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Whether the object has a value for the property.
    fn has<T>(&self, property: Property<T>) -> bool {
        let storage = self.storage_ptr();
        // SAFETY: the object is live and the name is a terminated wide string
        // with static lifetime.
        unsafe { (vtbl(storage).has_property)(storage, property.wide_name().as_ptr()) != 0 }
    }

    /// Sets a property by name, with an untyped value.
    ///
    /// # Errors
    ///
    /// [`Error::Property`] with what the runtime returned.
    fn set_variant(&self, name: WideName, value: &Variant) -> Result<(), Error> {
        match set_raw(self.storage_ptr(), name, value) {
            AmfResult::Ok => Ok(()),
            result => Err(Error::Property {
                property: name.as_str(),
                result,
            }),
        }
    }

    /// Reads a property by name, as an untyped value.
    ///
    /// # Errors
    ///
    /// [`Error::Property`] with what the runtime returned.
    fn get_variant(&self, name: WideName) -> Result<Variant, Error> {
        get_raw(self.storage_ptr(), name, &self.storage_anchor()).map_err(|result| {
            Error::Property {
                property: name.as_str(),
                result,
            }
        })
    }

    /// How many properties the object holds a value for.
    fn property_count(&self) -> usize {
        let storage = self.storage_ptr();
        // SAFETY: the object is live.
        unsafe { (vtbl(storage).get_property_count)(storage) }
    }

    /// The name and the value of the property at `index`, in the order of the
    /// object. Indexes run from 0 to [`PropertyStorage::property_count`].
    ///
    /// # Errors
    ///
    /// [`Error::Call`] when the index is out of range or the runtime fails.
    fn property_at(&self, index: usize) -> Result<(String, Variant), Error> {
        let storage = self.storage_ptr();
        let mut name = [0 as ffi::WChar; MAX_PROPERTY_NAME_UNITS];
        let mut raw = ffi::AMFVariantStruct::empty();
        // SAFETY: the object is live; the name buffer is valid for the number
        // of units passed with it, and the output variant is valid and empty.
        let result = AmfResult::from_raw(unsafe {
            (vtbl(storage).get_property_at)(storage, index, name.as_mut_ptr(), name.len(), &mut raw)
        });
        if !result.is_ok() {
            return Err(Error::call("AMFPropertyStorage::GetPropertyAt", result));
        }
        // SAFETY: the runtime filled `raw`, whose content is handed over once.
        let value = unsafe { Variant::from_raw_owned(raw, Some(&self.storage_anchor())) };
        // The last unit stays a terminator whatever the runtime wrote.
        name[MAX_PROPERTY_NAME_UNITS - 1] = 0;
        // SAFETY: `name` is a terminated wide string on the stack.
        let name = unsafe { wide::from_wide_ptr(name.as_ptr()) };
        Ok((name, value))
    }

    /// Sets a property whose value is a buffer, for example the stream
    /// headers a decoder is given out of band. The object keeps its own
    /// reference to the buffer.
    ///
    /// # Errors
    ///
    /// [`Error::Property`] with what the runtime returned.
    fn set_buffer(&self, property: Property<Buffer>, buffer: &Buffer) -> Result<(), Error> {
        let value = Variant::Interface(Some(buffer.as_interface_ref()));
        self.set_variant(property.wide_name(), &value)
    }

    /// Reads a property whose value is a buffer, for example the stream
    /// headers of an encoder. `None` when the property is empty.
    ///
    /// # Errors
    ///
    /// [`Error::Property`] when the runtime fails; [`Error::PropertyType`]
    /// when the value is not a buffer.
    fn get_buffer(&self, property: Property<Buffer>) -> Result<Option<Buffer>, Error> {
        let Some(object) = interface_property(self, property.wide_name())? else {
            return Ok(None);
        };
        let buffer = object
            .object
            .query::<ffi::AMFBuffer>()
            .map_err(|_| Error::PropertyType {
                property: property.name(),
                found: crate::VariantType::Interface,
            })?;
        Ok(Some(Buffer::from_owned(buffer, self.storage_anchor())))
    }

    /// Sets a property whose value is a surface, for example a map of
    /// regions of interest. The object keeps its own reference to the
    /// surface.
    ///
    /// # Errors
    ///
    /// [`Error::Property`] with what the runtime returned.
    fn set_surface(&self, property: Property<Surface>, surface: &Surface) -> Result<(), Error> {
        let value = Variant::Interface(Some(surface.as_interface_ref()));
        self.set_variant(property.wide_name(), &value)
    }

    /// Reads a property whose value is a surface. `None` when the property is
    /// empty.
    ///
    /// # Errors
    ///
    /// [`Error::Property`] when the runtime fails; [`Error::PropertyType`]
    /// when the value is not a surface.
    fn get_surface(&self, property: Property<Surface>) -> Result<Option<Surface>, Error> {
        let Some(object) = interface_property(self, property.wide_name())? else {
            return Ok(None);
        };
        let surface =
            object
                .object
                .query::<ffi::AMFSurface>()
                .map_err(|_| Error::PropertyType {
                    property: property.name(),
                    found: crate::VariantType::Interface,
                })?;
        Ok(Some(Surface::from_owned(surface, self.storage_anchor())))
    }
}

/// Reads a property that holds an AMF object.
fn interface_property<S: PropertyStorage + ?Sized>(
    storage: &S,
    name: WideName,
) -> Result<Option<InterfaceRef>, Error> {
    match storage.get_variant(name)? {
        Variant::Interface(object) => Ok(object),
        Variant::Empty => Ok(None),
        other => Err(Error::PropertyType {
            property: name.as_str(),
            found: other.variant_type(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_keeps_its_amf_name() {
        const KEY: Property<i64> = crate::property!("TargetBitrate");
        assert_eq!(KEY.name(), "TargetBitrate");
        assert_eq!(format!("{KEY:?}"), "Property(TargetBitrate)");
        assert_eq!(KEY.wide_name().as_wide().len(), "TargetBitrate".len() + 1);
    }

    #[test]
    fn scalar_values_travel_in_the_variant_of_their_type() {
        assert_eq!(5_i64.into_variant(), Variant::Int64(5));
        assert_eq!(true.into_variant(), Variant::Bool(true));
        assert_eq!(1.5_f64.into_variant(), Variant::Double(1.5));
        assert_eq!(
            Rate::new(30, 1).into_variant(),
            Variant::Rate(Rate::new(30, 1))
        );
        assert_eq!(
            Size::new(4, 2).into_variant(),
            Variant::Size(Size::new(4, 2))
        );
        assert_eq!(
            "x".to_owned().into_variant(),
            Variant::WString("x".to_owned())
        );
    }

    #[test]
    fn numbers_and_booleans_are_read_from_either_form() {
        // The runtime stores some boolean properties as integers and the
        // reverse; the C++ variant class converts between them too.
        assert_eq!(i64::from_variant(Variant::Bool(true)), Ok(1));
        assert_eq!(bool::from_variant(Variant::Int64(0)), Ok(false));
        assert_eq!(bool::from_variant(Variant::Int64(7)), Ok(true));
        assert_eq!(f64::from_variant(Variant::Float(0.5)), Ok(0.5));
    }

    #[test]
    fn a_value_of_another_type_is_given_back() {
        assert_eq!(
            i64::from_variant(Variant::Double(1.0)),
            Err(Variant::Double(1.0))
        );
        assert_eq!(
            Rate::from_variant(Variant::Ratio(Ratio::new(1, 1))),
            Err(Variant::Ratio(Ratio::new(1, 1)))
        );
        assert_eq!(bool::from_variant(Variant::Empty), Err(Variant::Empty));
    }

    #[test]
    fn an_enumeration_reads_only_its_own_numbers() {
        use crate::types::MemoryType;
        assert_eq!(MemoryType::Dx11.into_variant(), Variant::Int64(3));
        assert_eq!(
            MemoryType::from_variant(Variant::Int64(11)),
            Ok(MemoryType::Dx12)
        );
        assert_eq!(
            MemoryType::from_variant(Variant::Int64(999)),
            Err(Variant::Int64(999))
        );
        assert_eq!(
            MemoryType::from_variant(Variant::Bool(true)),
            Err(Variant::Bool(true))
        );
    }
}
