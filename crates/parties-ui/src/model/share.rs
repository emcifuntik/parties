//! Choosing what to share into a voice room: a screen, a window or a camera.

use super::Picture;

/// The "Share your screen" dialog.
#[derive(Clone, Debug, PartialEq)]
pub struct SharePicker {
    /// The room everyone in which will see the share.
    pub room: String,
    /// The kind of source the grid lists.
    pub tab: ShareKind,
    /// Everything that can be shared, of every kind.
    pub sources: Vec<ShareSource>,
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

    /// "6 windows open", "1 screen", "No cameras".
    pub fn count_line(&self) -> String {
        let count = self.listed().len();
        let (one, many, tail) = match self.tab {
            ShareKind::Screen => ("screen", "screens", ""),
            ShareKind::Window => ("window", "windows", " open"),
            ShareKind::Camera => ("camera", "cameras", ""),
        };
        match count {
            0 => format!("No {many}"),
            1 => format!("1 {one}{tail}"),
            count => format!("{count} {many}{tail}"),
        }
    }
}

/// The kinds of thing that can be shared: the tabs of the dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShareKind {
    Screen,
    Window,
    Camera,
}

impl ShareKind {
    pub const ALL: [ShareKind; 3] = [Self::Screen, Self::Window, Self::Camera];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Screen => "Screens",
            Self::Window => "Windows",
            Self::Camera => "Camera",
        }
    }

    pub const fn slug(self) -> &'static str {
        match self {
            Self::Screen => "screens",
            Self::Window => "windows",
            Self::Camera => "camera",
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
        picker.tab = ShareKind::Camera;
        assert_eq!(picker.count_line(), "No cameras");
    }
}
