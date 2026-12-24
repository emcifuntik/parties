//! What the platform under the window can do, as its owner says it once at the
//! start. No part of the state: nothing the user does changes it.

use lurq::core::Signal;

use super::{ShellModel, set_if_changed};

/// What a view may offer, because the platform can do it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Abilities {
    /// A command that copies a text puts it on a clipboard.
    pub copies_texts: bool,
    /// The user can choose a file of the device: to send it, or as a
    /// picture.
    pub picks_files: bool,
    /// What happens in a party can be shown as a notification of the system.
    pub notifies: bool,
}

impl Abilities {
    /// A platform that can do all of it, as that of a computer.
    pub const ALL: Self = Self {
        copies_texts: true,
        picks_files: true,
        notifies: true,
    };
}

/// Where a model keeps them. One is made without any.
pub(super) type Platform = Signal<Abilities>;

impl ShellModel {
    /// Whether a command that copies a text puts it on a clipboard. Where it
    /// does not, a view offers nothing that is only of use once copied.
    pub fn copies_texts(&self) -> bool {
        self.inner.platform.with(|platform| platform.copies_texts)
    }

    /// Whether the user can choose a file of the device. Where they cannot,
    /// a view offers nothing that begins with it.
    pub fn picks_files(&self) -> bool {
        self.inner.platform.with(|platform| platform.picks_files)
    }

    /// Whether anything can be shown as a notification of the system. Where
    /// it cannot, a view asks nothing about them.
    pub fn notifies(&self) -> bool {
        self.inner.platform.with(|platform| platform.notifies)
    }

    /// Says what the platform can do.
    pub fn set_abilities(&self, abilities: Abilities) {
        set_if_changed(&self.inner.platform, abilities);
    }
}
