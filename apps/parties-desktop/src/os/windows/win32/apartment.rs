//! An apartment of COM for the time of a call.

use core::marker::PhantomData;
use core::ptr;

use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};

/// This thread in a single-threaded apartment, until it is dropped.
///
/// `ShellExecute` may hand what it opens to an extension of the shell, which
/// may need COM on the thread that called, and not every thread has it: one
/// that waits for the system on behalf of the runtime has none.
pub struct Apartment {
    /// Only the thread that entered may leave.
    of_this_thread: PhantomData<*const ()>,
}

impl Apartment {
    /// Enters it. `None` where the thread is in an apartment of the other
    /// kind already, or COM is not to be had: the call is then made as the
    /// thread is.
    #[must_use]
    pub fn enter() -> Option<Self> {
        let kind = COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE;
        // SAFETY: the reserved argument is null, as it has to be. Success,
        // also on a thread that was in one before, is paired with the
        // `CoUninitialize` of the drop.
        let entered = unsafe { CoInitializeEx(ptr::null(), kind as u32) };
        (entered >= 0).then_some(Self {
            of_this_thread: PhantomData,
        })
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: there is one successful `CoInitializeEx` per value, on this
        // thread: the value cannot be sent to another.
        unsafe { CoUninitialize() };
    }
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::System::Com::{
        APTTYPE, APTTYPE_MAINSTA, APTTYPE_STA, APTTYPEQUALIFIER, CoGetApartmentType,
    };

    use super::*;

    /// Whether this thread is in a single-threaded apartment. The first one
    /// of a process has a name of its own.
    fn is_in_one() -> bool {
        let (mut kind, mut qualifier): (APTTYPE, APTTYPEQUALIFIER) = (0, 0);
        // SAFETY: both places are valid for the call to write to.
        let answer = unsafe { CoGetApartmentType(&raw mut kind, &raw mut qualifier) };
        answer >= 0 && matches!(kind, APTTYPE_STA | APTTYPE_MAINSTA)
    }

    #[test]
    fn a_thread_is_in_the_apartment_while_it_is_held() {
        std::thread::spawn(|| {
            assert!(!is_in_one());
            let apartment = Apartment::enter().expect("a thread of its own");
            assert!(is_in_one());
            drop(Apartment::enter().expect("once more"));
            assert!(is_in_one());
            drop(apartment);
            assert!(!is_in_one());
        })
        .join()
        .expect("the thread");
    }
}
