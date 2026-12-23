//! Ownership of AMF interface pointers.
//!
//! An AMF object is reference counted through `AMFInterface::Acquire` and
//! `Release`. [`Owned`] is the only place in the crate that calls them: it
//! holds one reference and gives it back on drop, so an interface pointer
//! never lives outside a type that releases it.

use core::ffi::c_void;
use core::ptr::NonNull;

use crate::ffi;
use crate::result::AmfResult;

/// A `repr(C)` AMF object type that derives from `AMFInterface`.
///
/// # Safety
///
/// The implementer starts with a pointer to a table of function pointers whose
/// first three slots are those of [`ffi::AMFInterfaceVtbl`].
pub(crate) unsafe trait Interface {}

/// An interface `QueryInterface` can be asked for.
///
/// # Safety
///
/// `IID` is the identifier with which `QueryInterface` returns a pointer of
/// this type.
pub(crate) unsafe trait Queryable: Interface {
    /// The identifier `QueryInterface` takes for this type.
    const IID: ffi::AMFGuid;
}

macro_rules! impl_interface {
    ($($ty:ident => $iid:ident,)+) => {
        $(
            // SAFETY: the type is declared with `interface!` in `ffi` on a
            // table that starts with `AMFInterfaceVtbl`.
            unsafe impl Interface for ffi::$ty {}
            // SAFETY: the identifier is the one the C++ class of the type
            // declares with `AMF_DECLARE_IID`.
            unsafe impl Queryable for ffi::$ty {
                const IID: ffi::AMFGuid = ffi::$iid;
            }
        )+
    };
}

// SAFETY: both are declared with `interface!` in `ffi` on tables that start
// with `AMFInterfaceVtbl`. Their classes declare no identifier: the objects
// are handed out by `GetCaps`, `GetInputCaps` and `GetOutputCaps`.
unsafe impl Interface for ffi::AMFCaps {}
// SAFETY: see above.
unsafe impl Interface for ffi::AMFIOCaps {}

impl_interface! {
    AMFInterface => IID_AMF_INTERFACE,
    AMFPropertyStorage => IID_AMF_PROPERTY_STORAGE,
    AMFPropertyStorageEx => IID_AMF_PROPERTY_STORAGE_EX,
    AMFData => IID_AMF_DATA,
    AMFBuffer => IID_AMF_BUFFER,
    AMFSurface => IID_AMF_SURFACE,
    AMFContext => IID_AMF_CONTEXT,
    AMFContext1 => IID_AMF_CONTEXT1,
    AMFContext2 => IID_AMF_CONTEXT2,
    AMFComponent => IID_AMF_COMPONENT,
}

/// One owned reference to an AMF object.
pub(crate) struct Owned<T: Interface> {
    ptr: NonNull<T>,
}

// SAFETY: an AMF object is not bound to the thread that created it, and its
// reference count is atomic: the runtime itself releases objects on its worker
// threads. Moving the one reference this value holds to another thread is
// therefore sound. Whether an object may be *used* from two threads at once is
// a different question; the wrapper types answer it one by one (`Owned` is not
// `Sync`).
unsafe impl<T: Interface> Send for Owned<T> {}

impl<T: Interface> Owned<T> {
    /// Takes over one reference.
    ///
    /// Returns `None` for a null pointer.
    ///
    /// # Safety
    ///
    /// `ptr` is null, or points to a live AMF object of type `T` and the
    /// caller hands over one reference to it: the caller must not release that
    /// reference itself.
    pub(crate) unsafe fn from_raw(ptr: *mut T) -> Option<Self> {
        NonNull::new(ptr).map(|ptr| Self { ptr })
    }

    /// The pointer, for a call into the runtime. The reference stays here.
    pub(crate) fn as_ptr(&self) -> *mut T {
        self.ptr.as_ptr()
    }

    /// The same object seen as its base interface.
    fn as_base(&self) -> *mut ffi::AMFInterface {
        self.ptr.as_ptr().cast()
    }

    /// The table of the base interface.
    fn base_vtbl(&self) -> &ffi::AMFInterfaceVtbl {
        // SAFETY: `ptr` points to a live object (invariant of `Owned`) that
        // starts with a pointer to a table beginning with `AMFInterfaceVtbl`
        // (contract of `Interface`). The table lives as long as the runtime
        // library, which is never unloaded.
        unsafe { &*(*self.as_base()).vtbl }
    }

    /// Asks the object for another of its interfaces. The result holds a
    /// reference of its own.
    pub(crate) fn query<U: Queryable>(&self) -> Result<Owned<U>, AmfResult> {
        let mut out: *mut c_void = core::ptr::null_mut();
        // SAFETY: the object is live, the identifier and the output pointer
        // are valid for the call.
        let raw = unsafe { (self.base_vtbl().query_interface)(self.as_base(), &U::IID, &mut out) };
        let result = AmfResult::from_raw(raw);
        if !result.is_ok() {
            return Err(result);
        }
        // SAFETY: on success `QueryInterface` returns a pointer of the type
        // that goes with the identifier (contract of `Queryable`) and has
        // acquired a reference for the caller.
        unsafe { Owned::from_raw(out.cast::<U>()) }.ok_or(AmfResult::NoInterface)
    }

    /// Acquires a second reference to the same object.
    pub(crate) fn share(&self) -> Self {
        // SAFETY: the object is live; `Acquire` only increments its counter.
        unsafe { (self.base_vtbl().acquire)(self.as_base()) };
        Self { ptr: self.ptr }
    }

    /// Acquires a second reference to the same object, typed as the base
    /// interface.
    pub(crate) fn share_as_base(&self) -> Owned<ffi::AMFInterface> {
        // SAFETY: the object is live; `Acquire` only increments its counter.
        unsafe { (self.base_vtbl().acquire)(self.as_base()) };
        // `T` derives from `AMFInterface` by single inheritance (contract of
        // `Interface`), so the same address is a pointer to the base, and the
        // reference just acquired is the one the new value owns.
        Owned {
            ptr: self.ptr.cast(),
        }
    }

    /// Whether two references point to the same object.
    pub(crate) fn same_object(&self, other: &Self) -> bool {
        self.ptr == other.ptr
    }
}

impl<T: Interface> Drop for Owned<T> {
    fn drop(&mut self) {
        // SAFETY: the object is live and this value owns one reference to it,
        // which is given back exactly once, here.
        unsafe { (self.base_vtbl().release)(self.as_base()) };
    }
}

impl<T: Interface> core::fmt::Debug for Owned<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Owned({:p})", self.ptr)
    }
}
