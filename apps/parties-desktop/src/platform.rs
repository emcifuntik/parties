//! The platform services of the engine (`parties_core::PlatformServices`):
//! the keystore, what the client says about itself, the audio devices, and
//! what can be captured and encoded as video.
//!
//! This is the engine's side of the shell. What the *window* asks of the
//! system is in [`crate::services`].

use std::path::Path;
use std::sync::Arc;

use parties_audio::device::cpal_backend::CpalBackend;
use parties_audio::device::virtual_device::VirtualBackend;
use parties_audio::device::{
    AudioBackend, CaptureStream, DeviceChoice, DeviceError, DeviceList, Direction, PlaybackStream,
};
use parties_core::audio::{AudioHost, AudioHostFactory};
use parties_core::{PlatformServices, VideoHost};
use parties_store::{KEYSTORE_SERVICE, Keystore, KeystoreError, OsKeystore};
use parties_transport::handshake::client::ClientInfo;

use crate::keystore_file::FileKeystore;
use crate::share_sound::SystemStreamAudio;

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
    /// The speakers of the machine and no microphone (`--audio speakers`):
    /// what others say and share is played, and no input device is listed
    /// or opened.
    Speakers,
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
            Self::Speakers => "Speakers",
            Self::Silent => "Silent",
            Self::Synthetic(_) => "Synthetic",
        })
    }
}

/// The audio of the machine without its microphones: playback goes to the
/// devices cpal lists, and there is no capture device to list or to open,
/// as on a machine that has none.
struct SpeakersOnly(CpalBackend);

impl AudioBackend for SpeakersOnly {
    fn devices(&self, direction: Direction) -> Result<DeviceList, DeviceError> {
        match direction {
            Direction::Capture => Ok(DeviceList {
                devices: Vec::new(),
                default: None,
            }),
            Direction::Playback => self.0.devices(direction),
        }
    }

    fn open_capture(&mut self, _choice: &DeviceChoice) -> Result<CaptureStream, DeviceError> {
        Err(DeviceError::NoDevice(Direction::Capture))
    }

    fn open_playback(&mut self, choice: &DeviceChoice) -> Result<PlaybackStream, DeviceError> {
        self.0.open_playback(choice)
    }
}

/// Which video the engine runs on: what can be shared, and the codecs.
#[derive(Clone)]
pub enum VideoChoice {
    /// The screens, windows and cameras of the machine, and its codecs,
    /// hardware first. A Mac has no cameras here yet, and on a system this
    /// shell has no capture for it is the same as
    /// [`VideoChoice::Patterns`].
    System,
    /// Test patterns on the codecs of the machine (`--video patterns`):
    /// nothing is captured, and what is watched is decoded and drawn as in
    /// the normal run.
    Patterns,
    /// Test patterns and the software codecs (`--video none`): no screen,
    /// no window and no camera is captured, and no graphics card is
    /// opened.
    Synthetic,
    /// A host the caller brings: the tests' own patterns.
    Custom(VideoHost),
}

impl core::fmt::Debug for VideoChoice {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::System => "System",
            Self::Patterns => "Patterns",
            Self::Synthetic => "Synthetic",
            Self::Custom(_) => "Custom",
        })
    }
}

impl VideoChoice {
    /// The video host of the choice. Making it touches nothing: no device
    /// is listed, opened or asked for before something is shared.
    #[must_use]
    pub fn host(&self) -> VideoHost {
        match self {
            Self::System => system_video(),
            Self::Patterns => on_the_card(VideoHost::patterns()),
            Self::Synthetic => VideoHost::synthetic(),
            Self::Custom(host) => host.clone(),
        }
    }
}

/// The video of the machine: what its system captures and the built-in
/// codecs, hardware first, whose decoders leave their pictures on the card
/// the window draws with.
#[cfg(any(windows, target_os = "macos"))]
fn system_video() -> VideoHost {
    on_the_card(VideoHost::system())
}

/// The video of the machine, where this shell has no capture yet: test
/// patterns, and the codecs of the machine.
#[cfg(not(any(windows, target_os = "macos")))]
fn system_video() -> VideoHost {
    on_the_card(VideoHost::patterns())
}

/// `host`, whose hardware decoders leave their pictures on the card the
/// window draws with, where the toolkit draws them there.
fn on_the_card(host: VideoHost) -> VideoHost {
    #[cfg(any(windows, target_os = "macos"))]
    let host = host.with_drawing_card(parties_ui::live::video::drawing_card);
    host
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
    video: VideoChoice,
}

impl DesktopPlatform {
    /// A platform around an open keystore, a choice of audio devices and a
    /// choice of video.
    #[must_use]
    pub fn new(keystore: Arc<dyn Keystore>, audio: AudioChoice, video: VideoChoice) -> Self {
        Self {
            keystore,
            audio,
            video,
        }
    }
}

impl core::fmt::Debug for DesktopPlatform {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DesktopPlatform")
            .field("audio", &self.audio)
            .field("video", &self.video)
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
            AudioChoice::Speakers => {
                Box::new(|| AudioHost::devices(SpeakersOnly(CpalBackend::new())))
            }
            AudioChoice::Silent => Box::new(AudioHost::silent),
            AudioChoice::Synthetic(backend) => {
                let backend = backend.clone();
                Box::new(move || AudioHost::synthetic(backend))
            }
        }
    }

    fn video_host(&self) -> VideoHost {
        let host = self.video.host();
        // The sound of a share is the sound of the machine: only a client
        // that runs on the machine's screens and on its audio devices
        // captures it. With `--audio none` or `--video none` nothing of
        // the system's sound is read.
        if matches!(self.video, VideoChoice::System)
            && matches!(self.audio, AudioChoice::System | AudioChoice::Speakers)
        {
            host.with_stream_audio(Arc::new(SystemStreamAudio))
        } else {
            host
        }
    }

    fn process_memory(&self) -> Option<u64> {
        process_memory()
    }
}

/// The memory the process holds right now, in bytes, for the diagnostics
/// overlay: its private working set, which is what the task manager shows
/// for a program (see
/// [`private_working_set`](crate::os::windows::win32::private_working_set)
/// for why this figure and not the working set or the private bytes).
#[cfg(windows)]
#[must_use]
pub fn process_memory() -> Option<u64> {
    crate::os::windows::win32::private_working_set()
}

/// The memory the process holds right now, in bytes, for the diagnostics
/// overlay: its physical footprint, which is what the Activity Monitor
/// shows for a program.
#[cfg(target_os = "macos")]
#[must_use]
pub fn process_memory() -> Option<u64> {
    crate::os::macos::native::memory_footprint()
}

/// The memory the process holds, where this shell does not measure it
/// yet: not said, and the overlay shows a dash.
#[cfg(not(any(windows, target_os = "macos")))]
#[must_use]
pub fn process_memory() -> Option<u64> {
    None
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

    /// The diagnostics overlay asks the platform for the memory of the
    /// process: on Windows and macOS it gets a figure a process can have,
    /// elsewhere nothing, which the overlay shows as a dash.
    #[test]
    fn the_platform_says_how_much_memory_the_process_holds_where_it_can() {
        let keystore: Arc<dyn Keystore> = Arc::new(MemoryKeystore::new());
        let platform = DesktopPlatform::new(keystore, AudioChoice::Silent, VideoChoice::Synthetic);
        let memory = platform.process_memory();
        if cfg!(any(windows, target_os = "macos")) {
            let bytes = memory.expect("the system reports it");
            // More than a megabyte, less than a terabyte.
            assert!((1 << 20..1 << 40).contains(&bytes), "{bytes} bytes");
        } else {
            assert_eq!(memory, None);
        }
    }

    #[test]
    fn the_platform_hands_the_engine_its_keystore() {
        let keystore: Arc<dyn Keystore> = Arc::new(MemoryKeystore::new());
        keystore.put("entry", b"x").expect("stored");
        let platform = DesktopPlatform::new(keystore, AudioChoice::Silent, VideoChoice::Synthetic);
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

    #[test]
    fn a_trial_shares_test_patterns_and_the_machine_is_the_normal_run() {
        use parties_core::video::Codec;

        // What `--video none` and the tests run on: test patterns and the
        // software codecs. The host says so before anything is opened:
        // only the software decoders are announced, and H.265 has none.
        let trial = VideoChoice::Synthetic.host();
        let shown = format!("{trial:?}");
        assert!(shown.contains("H264") && shown.contains("Av1"), "{shown}");
        assert!(!shown.contains(&format!("{:?}", Codec::H265)), "{shown}");

        // A host of the caller's is passed on as it is.
        let keystore: Arc<dyn Keystore> = Arc::new(MemoryKeystore::new());
        let platform = DesktopPlatform::new(
            keystore,
            AudioChoice::Silent,
            VideoChoice::Custom(VideoHost::synthetic()),
        );
        assert_eq!(format!("{:?}", platform.video_host()), shown);

        // The machine's host is made without touching the machine: no
        // device is listed or opened before something is shared. It is
        // only made here, never used.
        let _machine = VideoChoice::System.host();
        assert_eq!(format!("{:?}", VideoChoice::System), "System");
        // Nor does the one between the two.
        let _patterns = VideoChoice::Patterns.host();
        assert_eq!(format!("{:?}", VideoChoice::Patterns), "Patterns");
    }
}
