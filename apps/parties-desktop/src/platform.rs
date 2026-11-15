//! The platform services of the engine (`parties_core::PlatformServices`):
//! the keystore, what the client says about itself, and the audio devices.
//!
//! This is the engine's side of the shell. What the *window* asks of the
//! system is in [`crate::services`].

use std::path::Path;
use std::sync::Arc;

use parties_audio::device::cpal_backend::CpalBackend;
use parties_audio::device::virtual_device::VirtualBackend;
use parties_core::PlatformServices;
use parties_core::audio::{AudioHost, AudioHostFactory};
use parties_store::{KEYSTORE_SERVICE, Keystore, KeystoreError, OsKeystore};
use parties_transport::handshake::client::ClientInfo;

use crate::keystore_file::FileKeystore;

/// The name the client gives itself in the handshake.
pub const CLIENT_NAME: &str = "Parties";

/// Where identity keys are kept.
#[derive(Clone)]
pub enum KeystoreChoice {
    /// The credential store of the operating system.
    Os,
    /// Files of the data directory, unencrypted: a trial.
    File,
    /// A keystore the caller brings: the tests' own.
    Custom(Arc<dyn Keystore>),
}

impl core::fmt::Debug for KeystoreChoice {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Os => "Os",
            Self::File => "File",
            Self::Custom(_) => "Custom",
        })
    }
}

impl KeystoreChoice {
    /// Opens the keystore. `folder` is where a file keystore lives.
    ///
    /// # Errors
    ///
    /// A [`KeystoreError`]: the credential store of the system is locked
    /// or missing, or the folder cannot be made.
    pub fn open(&self, folder: &Path) -> Result<Arc<dyn Keystore>, KeystoreError> {
        Ok(match self {
            Self::Os => Arc::new(OsKeystore::open(KEYSTORE_SERVICE)?),
            Self::File => Arc::new(FileKeystore::open(folder)?),
            Self::Custom(keystore) => Arc::clone(keystore),
        })
    }
}

/// Which audio devices the engine runs on.
#[derive(Clone)]
pub enum AudioChoice {
    /// The devices of the machine, through cpal.
    System,
    /// A microphone that hears nothing and speakers nobody hears
    /// (`--audio none`): no device of the machine is opened.
    Silent,
    /// Synthetic devices a test feeds and reads.
    Synthetic(VirtualBackend),
}

impl core::fmt::Debug for AudioChoice {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::System => "System",
            Self::Silent => "Silent",
            Self::Synthetic(_) => "Synthetic",
        })
    }
}

/// What the client says about itself in `Hello`: its name, its version and
/// the operating system it runs on, as Rust names it ("windows", "macos").
/// A server logs it and never trusts it.
#[must_use]
pub fn client_info() -> ClientInfo {
    ClientInfo {
        name: CLIENT_NAME.to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        platform: std::env::consts::OS.to_owned(),
    }
}

/// The platform of the desktop client.
pub struct DesktopPlatform {
    keystore: Arc<dyn Keystore>,
    audio: AudioChoice,
}

impl DesktopPlatform {
    /// A platform around an open keystore and a choice of audio devices.
    #[must_use]
    pub fn new(keystore: Arc<dyn Keystore>, audio: AudioChoice) -> Self {
        Self { keystore, audio }
    }
}

impl core::fmt::Debug for DesktopPlatform {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DesktopPlatform")
            .field("audio", &self.audio)
            .finish_non_exhaustive()
    }
}

impl PlatformServices for DesktopPlatform {
    fn keystore(&self) -> &dyn Keystore {
        &*self.keystore
    }

    fn client_info(&self) -> ClientInfo {
        client_info()
    }

    fn audio_host(&self) -> AudioHostFactory {
        match &self.audio {
            // Made on the engine's audio thread, which owns it from then
            // on. Making it opens no device.
            AudioChoice::System => Box::new(|| AudioHost::devices(CpalBackend::new())),
            AudioChoice::Silent => Box::new(AudioHost::silent),
            AudioChoice::Synthetic(backend) => {
                let backend = backend.clone();
                Box::new(move || AudioHost::synthetic(backend))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use parties_store::MemoryKeystore;

    use super::*;

    #[test]
    fn the_client_names_itself_its_version_and_its_system() {
        let info = client_info();
        assert_eq!(info.name, "Parties");
        assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(info.platform, std::env::consts::OS);
        if cfg!(windows) {
            assert_eq!(info.platform, "windows");
        }
    }

    #[test]
    fn a_file_keystore_lives_in_its_folder_and_a_custom_one_is_passed_on() {
        let temp = tempfile::tempdir().expect("a directory");
        let folder = temp.path().join("keystore");
        let file = KeystoreChoice::File.open(&folder).expect("opened");
        file.put("entry", b"secret").expect("stored");
        assert!(folder.join("entry.secret").is_file());

        let memory: Arc<dyn Keystore> = Arc::new(MemoryKeystore::new());
        memory.put("entry", b"other").expect("stored");
        let custom = KeystoreChoice::Custom(Arc::clone(&memory))
            .open(&folder)
            .expect("opened");
        assert_eq!(
            custom
                .get("entry")
                .expect("readable")
                .expect("an entry")
                .as_slice(),
            b"other"
        );
    }

    #[test]
    fn the_platform_hands_the_engine_its_keystore() {
        let keystore: Arc<dyn Keystore> = Arc::new(MemoryKeystore::new());
        keystore.put("entry", b"x").expect("stored");
        let platform = DesktopPlatform::new(keystore, AudioChoice::Silent);
        assert!(
            platform
                .keystore()
                .get("entry")
                .expect("readable")
                .is_some()
        );
        assert_eq!(platform.client_info(), client_info());
        // The factory of silent devices can be made without a sound card.
        let _host = platform.audio_host()();
    }
}
