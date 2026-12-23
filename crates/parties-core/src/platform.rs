//! The seam between the engine and the platform shell
//! (`docs/architecture/08-client-design.md` section 2).
//!
//! The shell knows the operating system; the engine asks it through
//! [`PlatformServices`]. So far it needs five things of it: the keystore,
//! what the client says about itself, the wall clock, the audio devices,
//! and what can be captured as video. Notifications, hotkeys (the push-to-talk key among them),
//! power management, file dialogs, deep links and the clipboard join the
//! trait with the passes that use them.

use std::sync::Arc;

use parties_audio::device::virtual_device::VirtualBackend;
use parties_store::{Keystore, MemoryKeystore, Timestamp};
use parties_transport::handshake::client::ClientInfo;

use crate::audio::{AudioHost, AudioHostFactory};
use crate::video::VideoHost;

/// What the engine needs from the platform it runs on.
pub trait PlatformServices: Send + Sync + 'static {
    /// The credential store that holds the identity key: the operating
    /// system's, or one in memory for a client without a user.
    fn keystore(&self) -> &dyn Keystore;

    /// What the client says about itself in `Hello`: the name of the
    /// software, its version, the platform. A server uses it for its logs
    /// and never trusts it.
    fn client_info(&self) -> ClientInfo;

    /// The wall clock, for the times the client database records (when a
    /// key was pinned, when the client last signed in). Protocol logic
    /// never reads it: it runs on the monotonic clock of the runtime.
    fn now(&self) -> Timestamp {
        Timestamp::now()
    }

    /// The audio devices of the platform, as a way to make them: the
    /// engine calls the factory once, on the thread that owns the devices
    /// from then on. A shell returns the backend of the operating system
    /// ([`AudioHost::devices`] around
    /// `parties_audio::device::cpal_backend::CpalBackend`).
    ///
    /// The default is a client without a sound card: a microphone that
    /// hears nothing and speakers nobody listens to
    /// ([`AudioHost::silent`]). Such a client can sit in a voice room; it
    /// says nothing and nothing it hears is played anywhere.
    fn audio_host(&self) -> AudioHostFactory {
        Box::new(AudioHost::silent)
    }

    /// The video of the platform: what can be shared and the codecs to
    /// share and watch with. The engine asks once, when it is made; making
    /// a host opens nothing. A Windows shell returns
    /// [`VideoHost::system`]: Windows Graphics Capture, the cameras of
    /// Media Foundation and the hardware codecs.
    ///
    /// The default is a client without capture devices and without a GPU:
    /// test patterns and the software codecs ([`VideoHost::synthetic`]).
    /// Such a client shares a pattern and watches every stream it can
    /// decode on the CPU.
    fn video_host(&self) -> VideoHost {
        VideoHost::synthetic()
    }

    /// The memory the process holds right now, in bytes: what the
    /// operating system counts as its own (the private working set on
    /// Windows). For the diagnostics overlay, which asks at most once a
    /// second and only while it is on show.
    ///
    /// The default is a platform that does not say: the engine has no
    /// portable way to measure it, and the overlay then shows a dash.
    fn process_memory(&self) -> Option<u64> {
        None
    }
}

/// The platform of a client without a shell: the test kit's bot,
/// `partiesctl`, the tests of this crate.
pub struct HeadlessPlatform {
    keystore: Arc<dyn Keystore>,
    client: ClientInfo,
    audio: Option<VirtualBackend>,
    video: Option<VideoHost>,
}

impl HeadlessPlatform {
    /// A platform around a keystore, which says `client` about itself.
    #[must_use]
    pub fn new(keystore: Arc<dyn Keystore>, client: ClientInfo) -> Self {
        Self {
            keystore,
            client,
            audio: None,
            video: None,
        }
    }

    /// Gives the platform synthetic audio devices. The caller keeps a
    /// clone of `backend`: what it feeds the virtual microphone is what
    /// the client says in a voice room, and what the virtual speakers
    /// record is what it hears. No hardware is opened.
    #[must_use]
    pub fn with_audio(mut self, backend: VirtualBackend) -> Self {
        self.audio = Some(backend);
        self
    }

    /// Gives the platform a video host of the caller's: other sources
    /// than the test patterns, other codecs, or a capture of the sound of
    /// a share. Without it the platform has the default,
    /// [`VideoHost::synthetic`].
    #[must_use]
    pub fn with_video(mut self, host: VideoHost) -> Self {
        self.video = Some(host);
        self
    }

    /// A platform whose keystore lives in memory and is gone with it.
    #[must_use]
    pub fn in_memory(client: ClientInfo) -> Self {
        Self::new(Arc::new(MemoryKeystore::new()), client)
    }
}

impl core::fmt::Debug for HeadlessPlatform {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("HeadlessPlatform")
            .field("client", &self.client)
            .finish_non_exhaustive()
    }
}

impl PlatformServices for HeadlessPlatform {
    fn keystore(&self) -> &dyn Keystore {
        &*self.keystore
    }

    fn client_info(&self) -> ClientInfo {
        self.client.clone()
    }

    fn audio_host(&self) -> AudioHostFactory {
        match &self.audio {
            Some(backend) => {
                let backend = backend.clone();
                Box::new(move || AudioHost::synthetic(backend))
            }
            None => Box::new(AudioHost::silent),
        }
    }

    fn video_host(&self) -> VideoHost {
        self.video.clone().unwrap_or_else(VideoHost::synthetic)
    }
}
