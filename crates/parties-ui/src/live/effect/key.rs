//! What a passkey or a security key is asked for, and what comes back.
//!
//! Every request has an id, and everything that is said of it carries that
//! id: an answer, a step or a failure may be on its way while the user ends
//! the request and begins another, and must not be taken for the other's.

use crate::live::authenticator::KeyFailure;
use crate::model::{KeyKind, KeyStep, PartyLinkLine, Secret};

/// One request to a key, from the press that began it to its end. A later
/// request has a higher id, and there is one at a time: what was said of a
/// request says that every one before it is over too.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct KeyRequestId(u64);

impl KeyRequestId {
    /// Before the first request.
    pub const NONE: Self = Self(0);

    /// After every request: to end whichever there is.
    pub const LAST: Self = Self(u64::MAX);

    /// The id of the request after this one.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

/// What a key is asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyAsk {
    /// Make a passkey, or set up a hardware key, and make the identity
    /// whose key it gives: the first run with a key that is not kept on
    /// this device.
    Create { name: String, kind: KeyKind },
    /// The identity a passkey or a hardware key holds, on a device that has
    /// none: "I already have a key". The user chooses the credential.
    Restore { kind: KeyKind },
    /// The key of the identity, from the passkey or the hardware key on
    /// record: the passkey gives it back to this device's keystore, the
    /// hardware key to this run. A key of another identity is refused.
    Unlock { kind: KeyKind },
    /// One more key of the identity in a passkey or on a hardware key,
    /// linked to the parties that are connected.
    Add { kind: KeyKind },
    /// The recovery phrase of an identity whose key is in a passkey.
    Reveal,
}

/// What came of a request, or how far it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyOutcome {
    /// What the key waits for, where the window says so.
    Step(KeyStep),
    /// The identity was made, and its key is in a passkey or on a hardware
    /// key. `words`: the recovery phrase of a key in a passkey, which the
    /// passkey just gave and the user writes down next; `None` for a
    /// hardware key, whose key has no phrase (doc 13, 6.7).
    Created { words: Option<Secret<Vec<String>>> },
    /// The identity is back, or unlocked.
    Restored,
    /// One more key of the identity is stored: its id, and the parties it
    /// is about to be linked to.
    Added { key: u32, links: Vec<PartyLinkLine> },
    /// The words of the recovery phrase.
    Words(Secret<Vec<String>>),
    /// The key did not do what it was asked for.
    Failed(KeyFailure),
}
