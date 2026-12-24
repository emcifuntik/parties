//! Whether the system lets the program hear the microphone.
//!
//! macOS asks the user once, and until they agree a microphone opens like
//! any other and gives silence: nothing in the stream tells a refusal from
//! a quiet room. So the system is asked before the stream is opened.
//! Elsewhere a microphone the program may not use does not open. On Android
//! the application asks ([`super::call::CallAudio::microphone`]). On iOS the
//! session of the call does, with the question of macOS (`access`).

#[cfg(not(target_os = "ios"))]
use super::DeviceError;

/// Fails while the program may not hear the microphone. The first call
/// that finds the user was never asked makes the system ask them; the
/// calls after it fail with [`DeviceError::NotAnswered`] until they have.
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
#[allow(clippy::unnecessary_wraps)]
pub(super) const fn microphone() -> Result<(), DeviceError> {
    Ok(())
}

/// Fails while the program may not hear the microphone, and asks as above.
#[cfg(target_os = "macos")]
pub(super) fn microphone() -> Result<(), DeviceError> {
    use super::call::MicrophoneAccess;

    // The class came with macOS 14. Before it the stream itself makes the
    // system ask, and a refusal is silence.
    if objc2::runtime::AnyClass::get(c"AVAudioApplication").is_none() {
        return Ok(());
    }
    match access() {
        MicrophoneAccess::Granted => Ok(()),
        MicrophoneAccess::Refused => Err(DeviceError::NotAllowed),
        MicrophoneAccess::BeingAsked => Err(DeviceError::NotAnswered),
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(super) use apple::access;

#[cfg(any(target_os = "macos", target_os = "ios"))]
#[allow(unsafe_code)]
mod apple {
    use std::sync::atomic::{AtomicBool, Ordering};

    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_avf_audio::{AVAudioApplication, AVAudioApplicationRecordPermission as Permission};

    use crate::device::call::MicrophoneAccess;

    /// The question of the system is on the screen, or was answered.
    static ASKED: AtomicBool = AtomicBool::new(false);

    /// Whether the program may hear the microphone. The first call that
    /// finds the user was never asked makes the system ask them. Needs
    /// macOS 14 or iOS 17, where the class came.
    pub(crate) fn access() -> MicrophoneAccess {
        // SAFETY: the class is there, as the caller made sure; both calls
        // take nothing and may come from any thread.
        let permission = unsafe { AVAudioApplication::sharedInstance().recordPermission() };
        if permission == Permission::Granted {
            return MicrophoneAccess::Granted;
        }
        if permission == Permission::Denied {
            return MicrophoneAccess::Refused;
        }
        if !ASKED.swap(true, Ordering::Relaxed) {
            // The answer is read with the permission the next time.
            let answered = RcBlock::new(|_: Bool| {});
            // SAFETY: the block takes the one argument the method gives it
            // and holds nothing; the system keeps its own reference to it
            // until it has called it.
            unsafe {
                AVAudioApplication::requestRecordPermissionWithCompletionHandler(&answered);
            }
        }
        MicrophoneAccess::BeingAsked
    }
}
