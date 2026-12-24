//! The music menu while it is open.

use parties_core::MusicSource;

/// One thing the music menu lists: everything the computer plays, or an
/// application. An application's name is what the system calls its
/// program: shown, never interpreted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MusicTarget {
    /// The number the window knows it by. A source that is listed again
    /// while the menu is open keeps its number, so that the choice stays
    /// on it.
    pub id: u32,
    /// The name of the application; empty for the system, which the
    /// window names itself.
    pub name: String,
    /// What the engine is asked to share.
    pub source: MusicSource,
}

/// The music menu while it is open: what the engine listed, and what
/// will be shared.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MusicPick {
    /// The engine has answered. Until then the menu says that it is
    /// looking.
    pub listed: bool,
    /// What can be shared, as the engine last listed it: at most
    /// [`MAX_SHARE_TARGETS`](super::super::limits::MAX_SHARE_TARGETS).
    pub targets: Vec<MusicTarget>,
    /// The number of the last source that was given one.
    pub last_id: u32,
    /// What will be shared.
    pub selected: Option<u32>,
}

impl MusicPick {
    /// What will be shared, when it is something the menu lists.
    pub fn chosen(&self) -> Option<&MusicTarget> {
        let id = self.selected?;
        self.targets.iter().find(|target| target.id == id)
    }
}
