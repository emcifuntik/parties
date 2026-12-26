//! What must not leave the window as text: a recovery phrase, a join code
//! that still admits. A PIN is in no state at all ([`TypedPin`](super::TypedPin)).

use core::fmt;
use core::ops::{Deref, DerefMut};

/// A secret in the window that lets whoever sees it be the user, or into a
/// party ([`ShellModel::secret_on_show`](crate::ShellModel::secret_on_show)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretOnShow {
    /// The words of a recovery phrase, or the field they are typed into.
    RecoveryPhrase,
    /// A join code that was just made.
    JoinCode,
}

/// A value whose `Debug` output says that there is one and nothing else.
///
/// The state, the effects and the outcomes are printed whole: by a failed
/// test, by a log line, and by the MCP tool `app_state`, which hands the
/// state of the window to whoever drives it. Everything in them that lets
/// its reader be the user, or into a party, is kept in this.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret<T>(T);

impl<T> Secret<T> {
    pub const fn new(value: T) -> Self {
        Self(value)
    }

    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Secret").finish_non_exhaustive()
    }
}

impl<T> From<T> for Secret<T> {
    fn from(value: T) -> Self {
        Self(value)
    }
}

impl<T> Deref for Secret<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> DerefMut for Secret<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T: PartialEq> PartialEq<T> for Secret<T> {
    fn eq(&self, other: &T) -> bool {
        self.0 == *other
    }
}

impl PartialEq<&str> for Secret<String> {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}
