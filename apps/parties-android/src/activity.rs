//! The part that only Android runs: from the activity to the window.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parties_audio::device::DeviceError;
use parties_audio::device::aaudio_backend::AaudioBackend;
use parties_core::audio::AudioHost;
use parties_store::{KEYSTORE_SERVICE, KeystoreError, OsKeystore};
use parties_ui::window::{self, AndroidApp, StartOptions};

use crate::call_audio::PhoneCallAudio;
use crate::client::{Client, StartError};
use crate::logging;

/// Whether this process had its window. winit makes one event loop in a
/// process, and lurq panics on its refusal of a second; Android keeps the
/// process after the activity is finished and may start another in it.
static WINDOW_OPENED: AtomicBool = AtomicBool::new(false);

/// Why there is no window.
#[derive(Debug, thiserror::Error)]
enum ActivityError {
    /// See [`WINDOW_OPENED`].
    #[error("this process had its window, and there is no second one in it")]
    SecondWindow,
    /// The system named no directory for the data of the application.
    #[error("the system names no directory for the application's data")]
    NoDataDirectory,
    /// The keystore of the system could not be opened.
    #[error("the keystore could not be opened: {0}")]
    Keystore(#[from] KeystoreError),
    /// Java did not hand over the sound of the phone.
    #[error("the sound of the phone could not be reached: {0}")]
    Sound(#[from] DeviceError),
    /// The client did not start.
    #[error(transparent)]
    Start(#[from] StartError),
}

/// What the activity runs, on a thread of its own. When it returns, the
/// activity is finished.
#[expect(
    unsafe_code,
    reason = "the activity finds it by this name, which no other library of the package exports"
)]
#[unsafe(no_mangle)]
fn android_main(activity: AndroidApp) {
    logging::init();
    if let Err(error) = run(activity) {
        tracing::error!(%error, "the client could not start");
    }
}

/// Starts the client, shows its window until the loop of it ends, and stops
/// the client.
fn run(activity: AndroidApp) -> Result<(), ActivityError> {
    if WINDOW_OPENED.load(Ordering::Acquire) {
        return Err(ActivityError::SecondWindow);
    }
    let data = activity
        .internal_data_path()
        .ok_or(ActivityError::NoDataDirectory)?;
    let keystore = Arc::new(OsKeystore::open(KEYSTORE_SERVICE)?);
    let call = PhoneCallAudio::of(&activity)?;
    let sound = Arc::new(move || AudioHost::devices(AaudioBackend::new(call.clone())));
    let client = Client::start(&data, keystore, sound)?;
    WINDOW_OPENED.store(true, Ordering::Release);
    window::run_in(activity, client.model(), StartOptions::default());
    client.stop();
    Ok(())
}
