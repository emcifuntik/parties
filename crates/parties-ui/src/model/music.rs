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
    /// What one press of a volume button changes, in percent.
    pub const VOLUME_STEP: i32 = 10;

    /// Music nobody has touched: as it was sent.
    pub const fn untouched(owner: UserId) -> Self {
        Self {
            owner,
            volume: 100,
            muted: false,
        }
    }

    /// The volume one step down, or up.
    #[must_use]
    pub fn stepped(&self, up: bool) -> i32 {
        let step = if up {
            Self::VOLUME_STEP
        } else {
            -Self::VOLUME_STEP
        };
        (self.volume + step).clamp(0, Self::VOLUME_MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_volume_moves_in_steps_and_stays_in_its_range() {
        let mut heard = MusicHeard::untouched(UserId(7));
        assert_eq!(heard.stepped(true), 110);
        assert_eq!(heard.stepped(false), 90);
        heard.volume = 195;
        assert_eq!(heard.stepped(true), MusicHeard::VOLUME_MAX);
        heard.volume = 5;
        assert_eq!(heard.stepped(false), 0);
    }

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
