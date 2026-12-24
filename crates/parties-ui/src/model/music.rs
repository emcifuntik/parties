//! Sharing music: the menu the "Music" row of the Stream menu opens, and
//! how the user hears the music of the others. Music is what an
//! application or the whole computer plays, sent into the room as sound
//! of its own next to the voice: it has no picture.

use super::UserId;

/// The music menu, while it is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MusicMenu {
    /// The room everyone in which will hear the music.
    pub room: String,
    /// What can be shared: everything this computer plays first, then
    /// the applications that have a window, front to back.
    pub sources: Vec<MusicChoice>,
    /// The machine is still being asked what there is.
    pub looking: bool,
    /// What will be shared.
    pub selected: Option<u32>,
}

impl MusicMenu {
    /// The most sources the menu shows without scrolling.
    pub const VISIBLE_ROWS: usize = 5;

    /// What will be shared, when it is something the menu lists.
    pub fn chosen(&self) -> Option<&MusicChoice> {
        let id = self.selected?;
        self.sources.iter().find(|source| source.id == id)
    }
}

/// One thing that can be shared as music.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MusicChoice {
    pub id: u32,
    /// "Everything this computer plays", or what the application is called.
    pub name: String,
    /// Everything the computer plays, not one application.
    pub system: bool,
}

/// How the user hears the music one member shares into the room the user
/// is in. It is apart from how the user hears the member's voice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MusicHeard {
    /// Who shares it.
    pub owner: UserId,
    /// The volume, in percent: 100 is as it was sent.
    pub volume: i32,
    /// The user muted it for themselves.
    pub muted: bool,
}

impl MusicHeard {
    /// The loudest music can be made, in percent.
    pub const VOLUME_MAX: i32 = 200;

    /// Music nobody has touched: as it was sent.
    pub const fn untouched(owner: UserId) -> Self {
        Self {
            owner,
            volume: 100,
            muted: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_chosen_is_something_the_menu_lists() {
        let mut menu = MusicMenu {
            room: "General".to_owned(),
            sources: vec![MusicChoice {
                id: 1,
                name: "Everything this computer plays".to_owned(),
                system: true,
            }],
            looking: false,
            selected: Some(1),
        };
        assert!(menu.chosen().is_some_and(|chosen| chosen.system));
        menu.selected = Some(2);
        assert!(menu.chosen().is_none());
    }
}
