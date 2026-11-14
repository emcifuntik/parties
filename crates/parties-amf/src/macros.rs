//! Macros shared by the modules of the crate.

/// Declares a Rust enum for a C enum of AMF whose values travel as 64-bit
/// integers in property variants.
///
/// Every variant names the number AMF uses for it. The enum gets `raw`,
/// `from_raw` and `ALL`, and can be the value type of a
/// [`Property`](crate::Property).
macro_rules! amf_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $( $(#[$variant_meta:meta])* $variant:ident = $value:expr, )+
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum $name {
            $( $(#[$variant_meta])* $variant, )+
        }

        impl $name {
            /// Every value, in the order of the header.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The number AMF uses for this value.
            #[must_use]
            pub const fn raw(self) -> i64 {
                match self {
                    $( Self::$variant => $value, )+
                }
            }

            /// Reads the number AMF uses. `None` for a number this crate does
            /// not know, for example one a newer runtime introduced.
            #[must_use]
            pub const fn from_raw(raw: i64) -> Option<Self> {
                $( if raw == $value { return Some(Self::$variant); } )+
                None
            }
        }

        impl $crate::property::PropertyValue for $name {
            fn into_variant(self) -> $crate::Variant {
                $crate::Variant::Int64(self.raw())
            }

            fn from_variant(variant: $crate::Variant) -> Result<Self, $crate::Variant> {
                match variant {
                    $crate::Variant::Int64(raw) => {
                        Self::from_raw(raw).ok_or($crate::Variant::Int64(raw))
                    }
                    other => Err(other),
                }
            }
        }
    };
}

/// Declares a [`Property`](crate::Property) key from the ASCII name AMF gives
/// the property. The value type comes from the type of the constant.
///
/// ```
/// use parties_amf::{Property, property};
///
/// // A property of a runtime newer than the tables of this crate.
/// const NEW_KNOB: Property<i64> = property!("NewKnob");
/// assert_eq!(NEW_KNOB.name(), "NewKnob");
/// ```
#[macro_export]
macro_rules! property {
    ($name:literal) => {
        $crate::Property::from_name($crate::wide_name!($name))
    };
}
