//! Whether the system lets the program hear the microphone.
//!
//! macOS asks the user once, and until they agree a microphone opens like
//! any other and gives silence: nothing in the stream tells a refusal from
//! a quiet room. So the system is asked before the stream is opened.
//! Elsewhere a microphone the program may not use does not open. On Android
//! the application asks ([`super::call::CallAudio::microphone`]).

use super::DeviceError;

/// Fails while the program may not hear the microphone. The first call
/// that finds the user was never asked makes the system ask them; the
/// calls after it fail with [`DeviceError::NotAnswered`] until they have.
#[cfg(not(target_os = "macos"))]
#[allow(clippy::unnecessary_wraps)]
pub(super) const fn microphone() -> Result<(), DeviceError> {
    Ok(())
}

#[cfg(target_os = "macos")]
pub(super) use macos::microphone;

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod macos {
    use std::sync::atomic::{AtomicBool, Ordering};

    use block2::RcBlock;
    use objc2::runtime::{AnyClass, Bool};
    use objc2_avf_audio::{AVAudioApplication, AVAudioApplicationRecordPermission as Permission};

    use super::DeviceError;

    /// The question of the system is on the screen, or was answered.
    static ASKED: AtomicBool = AtomicBool::new(false);

    pub(crate) fn microphone() -> Result<(), DeviceError> {
        // The class came with macOS 14. Before it the stream itself makes
        // the system ask, and a refusal is silence.
        if AnyClass::get(c"AVAudioApplication").is_none() {
            return Ok(());
        }
        // SAFETY: the class is there; both calls take nothing and may come
        // from any thread.
        let permission = unsafe { AVAudioApplication::sharedInstance().recordPermission() };
        if permission == Permission::Granted {
            return Ok(());
        }
        if permission == Permission::Denied {
            return Err(DeviceError::NotAllowed);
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
        Err(DeviceError::NotAnswered)
    }
}
