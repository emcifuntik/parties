//! Choosing what to share into a voice room: a screen or a window. A camera
//! is a stream of its own and has a menu of its own
//! ([`CameraMenu`](super::CameraMenu)).

use super::Picture;
use crate::msg;

/// The "Share your screen" dialog.
#[derive(Clone, Debug, PartialEq)]
pub struct SharePicker {
    /// The room everyone in which will see the share.
    pub room: String,
    /// The kind of source the grid lists.
    pub tab: ShareKind,
    /// Everything that can be shared, of every kind.
    pub sources: Vec<ShareSource>,
    /// The user does not let the program record the screen: nothing is
    /// listed, and the dialog says where that is changed.
    pub withheld: bool,
    /// The source that will be shared.
    pub selected: Option<u32>,
    /// "1440p", "60 fps", "Automatic (AV1)": what the lists under the grid
    /// show.
    pub resolution: String,
    pub frame_rate: String,
    pub codec: String,
    /// The sound of what is shared goes with it.
    pub share_audio: bool,
    /// Whose sound: "This window only".
    pub audio_scope: String,
    /// The scope follows from what is shared and cannot be chosen: the
    /// line says whose sound goes out, and is no list.
    pub audio_scope_fixed: bool,
}

impl SharePicker {
    /// The sources of the kind the grid lists.
    pub fn listed(&self) -> Vec<&ShareSource> {
        self.sources
            .iter()
            .filter(|source| source.kind == self.tab)
            .collect()
    }

    /// The source that will be shared, when it is one the grid lists.
    pub fn chosen(&self) -> Option<&ShareSource> {
        let id = self.selected?;
        self.sources
            .iter()
            .find(|source| source.id == id && source.kind == self.tab)
    }

    /// "6 windows open", "1 screen", "No screens"; nothing while the
    /// program may not see what there is.
    pub fn count_line(&self) -> String {
        if self.withheld {
            return String::new();
        }
        let count = self.listed().len();
        match self.tab {
            ShareKind::Screen => msg::share_screens_count(count),
            ShareKind::Window => msg::share_windows_count(count),
        }
    }
}

/// The kinds of thing that can be shared: the tabs of the dialog. A camera
/// is not among them: it is never part of sharing a screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShareKind {
    Screen,
    Window,
}

impl ShareKind {
    pub const ALL: [ShareKind; 2] = [Self::Screen, Self::Window];

    pub fn label(self) -> &'static str {
        match self {
            Self::Screen => msg::share_tab_screens(),
            Self::Window => msg::share_tab_windows(),
        }
    }

    pub const fn slug(self) -> &'static str {
        match self {
            Self::Screen => "screens",
            Self::Window => "windows",
        }
    }
}

/// One thing that can be shared.
#[derive(Clone, Debug, PartialEq)]
pub struct ShareSource {
    pub id: u32,
    pub kind: ShareKind,
    /// The application or the display: "Skyline Arena", "Screen 1". A
    /// display is named by its number, never by the name of its device.
    pub title: String,
    /// What it shows: "Full-screen game, 2560 \u{d7} 1440". For a display
    /// its size, and that it is the main one: "3840 \u{d7} 2160, main".
    pub detail: String,
    /// A recent picture of it.
    pub preview: Option<Picture>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_count_line_follows_the_tab() {
        let source = |id, kind| ShareSource {
            id,
            kind,
            title: String::new(),
            detail: String::new(),
            preview: None,
        };
        let mut picker = SharePicker {
            room: "General".to_owned(),
            tab: ShareKind::Window,
            sources: vec![
                source(1, ShareKind::Screen),
                source(2, ShareKind::Window),
                source(3, ShareKind::Window),
            ],
            withheld: false,
            selected: Some(3),
            resolution: String::new(),
            frame_rate: String::new(),
            codec: String::new(),
            share_audio: true,
            audio_scope: String::new(),
            audio_scope_fixed: false,
        };
        assert_eq!(picker.count_line(), "2 windows open");
        assert_eq!(picker.chosen().map(|source| source.id), Some(3));
        picker.tab = ShareKind::Screen;
        assert_eq!(picker.count_line(), "1 screen");
        assert_eq!(picker.chosen(), None, "the choice is of another kind");
        // There are screens; the program does not see them.
        picker.withheld = true;
        assert_eq!(picker.count_line(), "");
        picker.withheld = false;
        picker.sources.clear();
        assert_eq!(picker.count_line(), "No screens");
    }
}
