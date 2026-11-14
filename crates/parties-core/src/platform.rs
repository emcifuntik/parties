//! The seam between the engine and the platform shell
//! (`docs/rust-rewrite/08-client-design.md` section 2).
//!
//! The shell knows the operating system; the engine asks it through
//! [`PlatformServices`]. This pass needs three things of it. Notifications,
//! hotkeys, power management, file dialogs, deep links and the clipboard
//! join the trait with the passes that use them.

use std::sync::Arc;

use parties_store::{Keystore, MemoryKeystore, Timestamp};
use parties_transport::handshake::client::ClientInfo;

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
}

/// The platform of a client without a shell: the test kit's bot,
/// `partiesctl`, the tests of this crate.
pub struct HeadlessPlatform {
    keystore: Arc<dyn Keystore>,
    client: ClientInfo,
}

impl HeadlessPlatform {
    /// A platform around a keystore, which says `client` about itself.
    #[must_use]
    pub fn new(keystore: Arc<dyn Keystore>, client: ClientInfo) -> Self {
        Self { keystore, client }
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
}
