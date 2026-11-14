//! `AMFComponent`: an encoder, a decoder or another processing block
//! (`components/Component.h`, `components/ComponentCaps.h`,
//! `core/PropertyStorageEx.h`).

use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::anchor::Anchor;
use crate::codec::ComponentId;
use crate::context::{Context, ContextShared, dimensions};
use crate::data::{Data, DataObject};
use crate::error::{Error, check};
use crate::ffi;
use crate::interface::Owned;
use crate::property::PropertyStorage;
use crate::property::private::Storage;
use crate::result::AmfResult;
use crate::types::{AccelerationType, MemoryType, SurfaceFormat};
use crate::variant::{Variant, VariantType};
use crate::wide::{self, WideName};

/// The most formats or memory types read from one capability object.
const MAX_CAPS_ENTRIES: i32 = 64;

/// The state all handles to one component share.
pub(crate) struct ComponentShared {
    /// Keeps the context alive, and unterminated, as long as the component.
    context: Arc<ContextShared>,
    object: Owned<ffi::AMFComponent>,
    id: ComponentId,
    /// Set once `Init` has succeeded: only then is there something for
    /// `Terminate` to undo.
    initialized: AtomicBool,
    /// Set by [`Component::abandon`]: skip `Terminate`.
    abandoned: AtomicBool,
}

// SAFETY: the reference says "All AMF components are thread-safe" and that
// input may be submitted and output retrieved "either from a single thread,
// or multiple threads". A component is not bound to the thread that created
// it.
unsafe impl Send for ComponentShared {}
// SAFETY: see above.
unsafe impl Sync for ComponentShared {}

impl ComponentShared {
    fn vtbl(&self) -> &ffi::AMFComponentVtbl {
        // SAFETY: `object` is a live component; its table lives as long as
        // the runtime library, which is never unloaded.
        unsafe { &*(*self.object.as_ptr()).vtbl }
    }
}

impl Drop for ComponentShared {
    fn drop(&mut self) {
        if self.initialized.load(Ordering::Acquire) && !self.abandoned.load(Ordering::Acquire) {
            // `Terminate` and not `Drain`: draining is an end-of-stream
            // operation that can block in the driver, and nobody is left to
            // take the output. This is the last handle, and every buffer and
            // surface the component handed out held a handle too.
            //
            // SAFETY: the component is live.
            unsafe { (self.vtbl().terminate)(self.object.as_ptr()) };
        }
        // `object` is released when the field is dropped, then `context`.
    }
}

/// An AMF component.
///
/// This is the thin layer: one method per method of `AMFComponent`, with the
/// result codes that steer the submit and query loop returned as they are.
/// [`Encoder`](crate::Encoder) and [`Decoder`](crate::Decoder) are built on it
/// and run that loop.
///
/// `Component` is a handle: cloning shares the same AMF component, which the
/// reference documents as thread-safe. The component is terminated and
/// released when the last handle is gone, and every buffer and surface it
/// produced counts as a handle.
#[derive(Clone)]
pub struct Component {
    shared: Arc<ComponentShared>,
}

impl core::fmt::Debug for Component {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Component")
            .field("id", &self.shared.id.name().as_str())
            .field("object", &self.shared.object)
            .finish()
    }
}

impl Component {
    pub(crate) fn from_owned(
        context: Arc<ContextShared>,
        object: Owned<ffi::AMFComponent>,
        id: ComponentId,
    ) -> Self {
        Self {
            shared: Arc::new(ComponentShared {
                context,
                object,
                id,
                initialized: AtomicBool::new(false),
                abandoned: AtomicBool::new(false),
            }),
        }
    }

    fn anchor(&self) -> Anchor {
        Anchor::component(Arc::clone(&self.shared))
    }

    fn ptr(&self) -> *mut ffi::AMFComponent {
        self.shared.object.as_ptr()
    }

    /// The name the component was created with.
    #[must_use]
    pub fn id(&self) -> ComponentId {
        self.shared.id
    }

    /// The context the component works on.
    #[must_use]
    pub fn context(&self) -> Context {
        Context {
            shared: Arc::clone(&self.shared.context),
        }
    }

    /// Initializes the component for a format and a size (`Init`). Static
    /// properties must be set before this call.
    ///
    /// For an encoder the format is that of its input; for a decoder, of its
    /// output.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when a dimension does not fit AMF's signed
    /// 32-bit parameters; [`Error::Call`] with what the runtime returned.
    pub fn init(&self, format: SurfaceFormat, width: u32, height: u32) -> Result<(), Error> {
        let (width, height) = dimensions(width, height)?;
        // SAFETY: the component is live.
        let raw = unsafe { (self.shared.vtbl().init)(self.ptr(), format.to_ffi(), width, height) };
        check("AMFComponent::Init", raw)?;
        self.shared.initialized.store(true, Ordering::Release);
        Ok(())
    }

    /// Changes the size of an initialized component (`ReInit`). `flush` or
    /// `drain` first.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when a dimension does not fit AMF's signed
    /// 32-bit parameters; [`Error::Call`] with what the runtime returned.
    pub fn reinit(&self, width: u32, height: u32) -> Result<(), Error> {
        let (width, height) = dimensions(width, height)?;
        // SAFETY: the component is live.
        check("AMFComponent::ReInit", unsafe {
            (self.shared.vtbl().re_init)(self.ptr(), width, height)
        })
    }

    /// Tells the component that no more input follows (`Drain`). Keep
    /// calling [`Component::query_output`] until it returns
    /// [`AmfResult::Eof`].
    ///
    /// # Errors
    ///
    /// [`Error::Call`] with what the runtime returned.
    pub fn drain(&self) -> Result<(), Error> {
        // SAFETY: the component is live.
        check("AMFComponent::Drain", unsafe {
            (self.shared.vtbl().drain)(self.ptr())
        })
    }

    /// Discards everything submitted and not yet returned (`Flush`). The
    /// configuration stays.
    ///
    /// # Errors
    ///
    /// [`Error::Call`] with what the runtime returned.
    pub fn flush(&self) -> Result<(), Error> {
        // SAFETY: the component is live.
        check("AMFComponent::Flush", unsafe {
            (self.shared.vtbl().flush)(self.ptr())
        })
    }

    /// Submits one input (`SubmitInput`) and returns the result code as it
    /// is, because several codes are not failures:
    ///
    /// - [`AmfResult::Ok`], [`AmfResult::NeedMoreInput`]: the component took
    ///   the input and holds its own reference to it.
    /// - [`AmfResult::InputFull`], [`AmfResult::DecoderNoFreeSurfaces`]: the
    ///   component did **not** take the input. Collect output, then submit
    ///   the same object again.
    /// - [`AmfResult::Repeat`] (decoders): the input was taken and holds
    ///   more than one frame; call [`Component::continue_input`].
    ///
    /// [`decode_state`](crate::decode_state) classifies the codes.
    pub fn submit_input<D: DataObject + ?Sized>(&self, data: &D) -> AmfResult {
        // SAFETY: the component is live, and `data` is a live data object
        // for the duration of the call; the component acquires its own
        // reference if it keeps the object.
        AmfResult::from_raw(unsafe {
            (self.shared.vtbl().submit_input)(self.ptr(), data.as_data_ptr())
        })
    }

    /// Lets the component continue with input it already holds
    /// (`SubmitInput` with no data): the answer to [`AmfResult::Repeat`].
    pub fn continue_input(&self) -> AmfResult {
        // SAFETY: the component is live; a null input is what the runtime
        // defines for this case.
        AmfResult::from_raw(unsafe {
            (self.shared.vtbl().submit_input)(self.ptr(), core::ptr::null_mut())
        })
    }

    /// Asks for one output (`QueryOutput`). The result code is returned as
    /// it is: [`AmfResult::Ok`] with data, [`AmfResult::Repeat`] or
    /// [`AmfResult::Ok`] without data when nothing is ready,
    /// [`AmfResult::Eof`] at the end of a drain, anything else on failure.
    ///
    /// The data keeps the component alive until it is dropped.
    pub fn query_output(&self) -> (AmfResult, Option<Data>) {
        let mut data: *mut ffi::AMFData = core::ptr::null_mut();
        // SAFETY: the component is live and the output pointer is valid.
        let result = AmfResult::from_raw(unsafe {
            (self.shared.vtbl().query_output)(self.ptr(), &mut data)
        });
        // SAFETY: whatever the result code, a non-null output carries one
        // reference for the caller, which must not be lost.
        let data =
            unsafe { Owned::from_raw(data) }.map(|data| Data::from_owned(data, self.anchor()));
        (result, data)
    }

    /// What the hardware behind the component can do (`GetCaps`). Works
    /// before `init`, which makes it the way to ask whether the machine has
    /// an encoder or a decoder for a codec.
    ///
    /// # Errors
    ///
    /// [`Error::Call`] with what the runtime returned.
    pub fn caps(&self) -> Result<Caps, Error> {
        let mut caps: *mut ffi::AMFCaps = core::ptr::null_mut();
        // SAFETY: the component is live and the output pointer is valid.
        check("AMFComponent::GetCaps", unsafe {
            (self.shared.vtbl().get_caps)(self.ptr(), &mut caps)
        })?;
        // SAFETY: on success the component returns a capability object with
        // one reference for the caller.
        let object = unsafe { Owned::from_raw(caps) }.ok_or(Error::NullObject {
            call: "AMFComponent::GetCaps",
        })?;
        Ok(Caps {
            object,
            anchor: self.anchor(),
        })
    }

    /// Gives up on the component: it will be released without `Terminate`.
    ///
    /// Use it after a fatal error or when the graphics device is lost, when
    /// `Terminate` has nothing useful to do and can block or fail inside the
    /// driver. Pair it with [`Context::abandon`] when the device is gone.
    pub fn abandon(&self) {
        self.shared.abandoned.store(true, Ordering::Release);
    }

    fn storage_ex(
        &self,
    ) -> (
        *mut ffi::AMFPropertyStorageEx,
        &ffi::AMFPropertyStorageExVtbl,
    ) {
        // `AMFComponent` derives from `AMFPropertyStorageEx` by single
        // inheritance, so the same pointer and table serve.
        (self.ptr().cast(), &self.shared.vtbl().base)
    }

    /// How many properties the component describes.
    #[must_use]
    pub fn property_info_count(&self) -> usize {
        let (storage, vtbl) = self.storage_ex();
        // SAFETY: the component is live.
        unsafe { (vtbl.get_properties_info_count)(storage) }
    }

    /// The description of the property at `index`, from 0 to
    /// [`Component::property_info_count`].
    ///
    /// # Errors
    ///
    /// [`Error::Call`] with what the runtime returned.
    pub fn property_info_at(&self, index: usize) -> Result<PropertyInfo, Error> {
        let (storage, vtbl) = self.storage_ex();
        let mut info: *const ffi::AMFPropertyInfo = core::ptr::null();
        // SAFETY: the component is live and the output pointer is valid.
        let raw = unsafe { (vtbl.get_property_info_at)(storage, index, &mut info) };
        check("AMFPropertyStorageEx::GetPropertyInfo", raw)?;
        // SAFETY: on success the component returns null or a description it
        // owns, which stays valid while the component is borrowed.
        unsafe { PropertyInfo::read(info) }.ok_or(Error::NullObject {
            call: "AMFPropertyStorageEx::GetPropertyInfo",
        })
    }

    /// The description of a property: its type, its range, and whether it
    /// can change after `init`. This is how to ask a runtime whether it
    /// knows a property at all.
    ///
    /// # Errors
    ///
    /// [`Error::Property`] with what the runtime returned, `AMF_NOT_FOUND`
    /// for a property the component does not have.
    pub fn property_info(&self, name: WideName) -> Result<PropertyInfo, Error> {
        let (storage, vtbl) = self.storage_ex();
        let mut info: *const ffi::AMFPropertyInfo = core::ptr::null();
        // SAFETY: the component is live, the name is a terminated wide string
        // with static lifetime, and the output pointer is valid.
        let result = AmfResult::from_raw(unsafe {
            (vtbl.get_property_info)(storage, name.as_ptr(), &mut info)
        });
        if !result.is_ok() {
            return Err(Error::Property {
                property: name.as_str(),
                result,
            });
        }
        // SAFETY: as in `property_info_at`.
        unsafe { PropertyInfo::read(info) }.ok_or(Error::NullObject {
            call: "AMFPropertyStorageEx::GetPropertyInfo",
        })
    }
}

impl Storage for Component {
    fn storage_ptr(&self) -> *mut ffi::AMFPropertyStorage {
        self.ptr().cast()
    }

    fn storage_anchor(&self) -> Anchor {
        self.anchor()
    }
}

impl PropertyStorage for Component {}

/// What a component says about one of its properties (`AMFPropertyInfo`).
#[derive(Clone, Debug, PartialEq)]
pub struct PropertyInfo {
    /// The AMF name of the property.
    pub name: String,
    /// The description the runtime gives.
    pub description: String,
    /// The type of the value.
    pub value_type: VariantType,
    /// The default value, when it is a plain value.
    pub default: Variant,
    /// The smallest value, when it is a plain value.
    pub min: Variant,
    /// The largest value, when it is a plain value.
    pub max: Variant,
    /// The property can be read.
    pub readable: bool,
    /// The property can be written before `init`.
    pub writable: bool,
    /// The property can be written after `init`.
    pub writable_at_runtime: bool,
}

impl PropertyInfo {
    /// Copies a description out of the component.
    ///
    /// # Safety
    ///
    /// `info` is null or points to an `AMFPropertyInfo` of the runtime that
    /// is valid for the duration of the call.
    unsafe fn read(info: *const ffi::AMFPropertyInfo) -> Option<Self> {
        // SAFETY: guaranteed by the caller.
        let info = unsafe { info.as_ref() }?;
        // The variants belong to the component: only plain values are
        // copied, and nothing is freed or released.
        let plain = |raw: &ffi::AMFVariantStruct| match raw.type_ {
            ffi::AMF_VARIANT_STRING | ffi::AMF_VARIANT_WSTRING | ffi::AMF_VARIANT_INTERFACE => {
                Variant::Empty
            }
            // SAFETY: the variant was written by the runtime and holds a
            // plain value, so reading it takes nothing over.
            _ => unsafe { Variant::from_raw_owned(*raw, None) },
        };
        // SAFETY: the two strings are null or terminated wide strings owned
        // by the component and valid for the call.
        let (name, description) = unsafe {
            (
                wide::from_wide_ptr(info.name),
                wide::from_wide_ptr(info.desc),
            )
        };
        let mut value_type = ffi::AMFVariantStruct::empty();
        value_type.type_ = info.type_;
        Some(Self {
            name,
            description,
            value_type: Variant::raw_type(&value_type),
            default: plain(&info.default_value),
            min: plain(&info.min_value),
            max: plain(&info.max_value),
            readable: info.access_type & ffi::AMF_PROPERTY_ACCESS_READ != 0,
            writable: info.access_type & ffi::AMF_PROPERTY_ACCESS_WRITE != 0,
            writable_at_runtime: info.access_type & ffi::AMF_PROPERTY_ACCESS_WRITE_RUNTIME != 0,
        })
    }
}

/// The capabilities of a component (`AMFCaps`): how it is accelerated, what
/// it takes and gives, and codec-specific limits as properties (the `CAP_*`
/// keys in [`properties`](crate::properties)).
pub struct Caps {
    object: Owned<ffi::AMFCaps>,
    anchor: Anchor,
}

impl core::fmt::Debug for Caps {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Caps")
            .field("acceleration", &self.acceleration_type())
            .finish()
    }
}

impl Caps {
    fn vtbl(&self) -> &ffi::AMFCapsVtbl {
        // SAFETY: `object` is a live capability object; its table lives as
        // long as the runtime library, which is never unloaded.
        unsafe { &*(*self.object.as_ptr()).vtbl }
    }

    /// How the component does its work. `None` for a value this crate does
    /// not know.
    #[must_use]
    pub fn acceleration_type(&self) -> Option<AccelerationType> {
        // SAFETY: the object is live.
        let raw = unsafe { (self.vtbl().get_acceleration_type)(self.object.as_ptr()) };
        AccelerationType::from_raw(i64::from(raw))
    }

    fn io(
        &self,
        call: &'static str,
        get: unsafe extern "system" fn(
            *mut ffi::AMFCaps,
            *mut *mut ffi::AMFIOCaps,
        ) -> ffi::AmfResultRaw,
    ) -> Result<IoCaps, Error> {
        let mut io: *mut ffi::AMFIOCaps = core::ptr::null_mut();
        // SAFETY: the object is live, `get` is a slot of its own table, and
        // the output pointer is valid.
        check(call, unsafe { get(self.object.as_ptr(), &mut io) })?;
        // SAFETY: on success the object returns input or output capabilities
        // with one reference for the caller.
        let object = unsafe { Owned::from_raw(io) }.ok_or(Error::NullObject { call })?;
        Ok(IoCaps {
            object,
            _anchor: self.anchor.clone(),
        })
    }

    /// What the component accepts as input.
    ///
    /// # Errors
    ///
    /// [`Error::Call`] with what the runtime returned.
    pub fn input(&self) -> Result<IoCaps, Error> {
        self.io("AMFCaps::GetInputCaps", self.vtbl().get_input_caps)
    }

    /// What the component produces as output.
    ///
    /// # Errors
    ///
    /// [`Error::Call`] with what the runtime returned.
    pub fn output(&self) -> Result<IoCaps, Error> {
        self.io("AMFCaps::GetOutputCaps", self.vtbl().get_output_caps)
    }
}

impl Storage for Caps {
    fn storage_ptr(&self) -> *mut ffi::AMFPropertyStorage {
        self.object.as_ptr().cast()
    }

    fn storage_anchor(&self) -> Anchor {
        self.anchor.clone()
    }
}

impl PropertyStorage for Caps {}

/// The input or output side of [`Caps`] (`AMFIOCaps`).
pub struct IoCaps {
    object: Owned<ffi::AMFIOCaps>,
    _anchor: Anchor,
}

impl core::fmt::Debug for IoCaps {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("IoCaps")
            .field("width", &self.width_range())
            .field("height", &self.height_range())
            .finish()
    }
}

impl IoCaps {
    fn vtbl(&self) -> &ffi::AMFIOCapsVtbl {
        // SAFETY: `object` is live; its table lives as long as the runtime
        // library, which is never unloaded.
        unsafe { &*(*self.object.as_ptr()).vtbl }
    }

    /// The smallest and the largest width, in pixels.
    #[must_use]
    pub fn width_range(&self) -> (i32, i32) {
        let (mut min, mut max) = (0, 0);
        // SAFETY: the object is live and both output pointers are valid.
        unsafe { (self.vtbl().get_width_range)(self.object.as_ptr(), &mut min, &mut max) };
        (min, max)
    }

    /// The smallest and the largest height, in rows.
    #[must_use]
    pub fn height_range(&self) -> (i32, i32) {
        let (mut min, mut max) = (0, 0);
        // SAFETY: the object is live and both output pointers are valid.
        unsafe { (self.vtbl().get_height_range)(self.object.as_ptr(), &mut min, &mut max) };
        (min, max)
    }

    /// The number of rows the height of surface memory must be a multiple
    /// of.
    #[must_use]
    pub fn vertical_alignment(&self) -> i32 {
        // SAFETY: the object is live.
        unsafe { (self.vtbl().get_vert_align)(self.object.as_ptr()) }
    }

    /// The surface formats, each with whether the hardware takes it without
    /// a conversion.
    #[must_use]
    pub fn formats(&self) -> Vec<(SurfaceFormat, bool)> {
        // SAFETY: the object is live.
        let count = unsafe { (self.vtbl().get_num_of_formats)(self.object.as_ptr()) };
        (0..count.clamp(0, MAX_CAPS_ENTRIES))
            .filter_map(|index| {
                let (mut format, mut native) = (0, 0);
                // SAFETY: the object is live and both output pointers are
                // valid.
                let raw = unsafe {
                    (self.vtbl().get_format_at)(
                        self.object.as_ptr(),
                        index,
                        &mut format,
                        &mut native,
                    )
                };
                AmfResult::from_raw(raw)
                    .is_ok()
                    .then(|| (SurfaceFormat::from_ffi(format), native != 0))
            })
            .collect()
    }

    /// The kinds of memory, each with whether the hardware takes it without
    /// a copy.
    #[must_use]
    pub fn memory_types(&self) -> Vec<(MemoryType, bool)> {
        // SAFETY: the object is live.
        let count = unsafe { (self.vtbl().get_num_of_memory_types)(self.object.as_ptr()) };
        (0..count.clamp(0, MAX_CAPS_ENTRIES))
            .filter_map(|index| {
                let (mut memory, mut native) = (0, 0);
                // SAFETY: the object is live and both output pointers are
                // valid.
                let raw = unsafe {
                    (self.vtbl().get_memory_type_at)(
                        self.object.as_ptr(),
                        index,
                        &mut memory,
                        &mut native,
                    )
                };
                AmfResult::from_raw(raw)
                    .is_ok()
                    .then(|| (MemoryType::from_ffi(memory), native != 0))
            })
            .collect()
    }

    /// Whether interlaced pictures are supported.
    #[must_use]
    pub fn interlaced_supported(&self) -> bool {
        // SAFETY: the object is live.
        unsafe { (self.vtbl().is_interlaced_supported)(self.object.as_ptr()) != 0 }
    }
}
