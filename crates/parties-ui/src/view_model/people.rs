//! What the window knows of the other members besides the lists: the card
//! of one that is open and what it hangs from, how loud their voice and
//! their music are, and whose music there is to turn down.

use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
};

use lurq::core::{ElementRect, ElementRef, Signal};

use super::{ShellModel, set_if_changed};
use crate::model::{MusicHeard, ProfileCard, UserId, VoiceRoom};

/// Which part of the window a card was opened from: the side of it the
/// card stands on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CardSide {
    /// A row of the left panel: the card stands to the right of the panel.
    LeftPanel,
    /// A row of the members panel: the card stands to the left of it.
    MembersPanel,
    /// A tile of the middle panel: the card stands beside the tile.
    Tile,
}

/// What the card of `user` was asked for from, and where that was.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CardOrigin {
    pub user: UserId,
    pub side: CardSide,
    pub rect: ElementRect,
}

/// Where the window draws the user's own name so that it renames them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OwnName {
    /// The row under their room, which turns into the field.
    Row,
    /// Their tile on the stage.
    Tile,
}

/// What of the members is no state of the client.
pub(super) struct PeoplePlace {
    /// How loud the music of each member is, in percent: what their
    /// slider on the card and the one on the tile of their music hold,
    /// which are two views of one value. There is one for each member who
    /// shares music into a room of the party, and none for others
    /// ([`ShellModel::set_music_heard`]).
    music_volumes: Mutex<HashMap<UserId, Signal<i32>>>,
    /// Where the card that was asked for last is to stand.
    card_origin: Mutex<Option<CardOrigin>>,
    /// Whose card the press that is on its way to the root of the window
    /// opens and closes.
    card_toggle: Mutex<Option<UserId>>,
    /// Where a key began the rename that is on, to give the keyboard back
    /// to; `None` for one that the mouse began, or a command by itself.
    rename_by_key: Mutex<Option<OwnName>>,
    /// The user's own name on their tile.
    own_tile_name: ElementRef,
}

impl PeoplePlace {
    pub(super) fn new() -> Self {
        Self {
            music_volumes: Mutex::new(HashMap::new()),
            card_origin: Mutex::new(None),
            card_toggle: Mutex::new(None),
            rename_by_key: Mutex::new(None),
            own_tile_name: ElementRef::new(),
        }
    }
}

/// The stored card with the volume its slider holds.
pub(super) fn card_now(stored: Option<ProfileCard>, volume: i32) -> Option<ProfileCard> {
    stored.map(|card| ProfileCard { volume, ..card })
}

/// How the music of `owner` is heard: what was set, or music nobody has
/// touched.
fn heard_of(heard: &[MusicHeard], owner: UserId) -> MusicHeard {
    let set = heard.iter().find(|row| row.owner == owner);
    set.copied().unwrap_or(MusicHeard::untouched(owner))
}

impl ShellModel {
    /// The open card of a member, with the volume its slider holds.
    pub fn profile_card(&self) -> Option<ProfileCard> {
        let signals = &self.inner.signals;
        card_now(signals.profile_card.get(), signals.card_volume.get())
    }

    /// The member whose card is open. Cheaper to follow than the card,
    /// which changes while its slider moves.
    pub fn profile_card_user(&self) -> Option<UserId> {
        self.inner
            .signals
            .profile_card
            .with(|card: &Option<ProfileCard>| card.as_ref().map(|card| card.user))
    }

    /// Whether the open list hangs from the card of a member.
    pub(crate) fn list_is_of_card(&self) -> bool {
        self.list_shown() && !self.dialog_open() && self.profile_card_user().is_some()
    }

    /// The volume of the member of the open card, in percent. The slider
    /// edits it in place.
    pub fn card_volume_signal(&self) -> Signal<i32> {
        self.inner.signals.card_volume.clone()
    }

    /// Notes what the card of a member is about to be opened from.
    pub(crate) fn note_card_origin(&self, origin: CardOrigin) {
        *self.card_origin() = Some(origin);
    }

    /// What the card of `user` was opened from. A card a command opened by
    /// itself comes from nowhere.
    pub(crate) fn take_card_origin(&self, user: UserId) -> Option<CardOrigin> {
        self.card_origin()
            .take()
            .filter(|origin| origin.user == user)
    }

    /// Notes a press on what opens the card of `user` and closes it again:
    /// the press closes no card of theirs beforehand, or its click would
    /// open it anew.
    pub(crate) fn note_card_toggle(&self, user: UserId) {
        *self.card_toggle() = Some(user);
    }

    /// Whose card the press that just came through toggles by itself.
    pub(super) fn take_card_toggle(&self) -> Option<UserId> {
        self.card_toggle().take()
    }

    fn card_toggle(&self) -> std::sync::MutexGuard<'_, Option<UserId>> {
        let toggle = &self.inner.people.card_toggle;
        toggle.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn card_origin(&self) -> std::sync::MutexGuard<'_, Option<CardOrigin>> {
        self.inner
            .people
            .card_origin
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes what a rename of the user is about to be begun with: a key on
    /// `by_key`, or the mouse.
    pub(crate) fn note_rename(&self, by_key: Option<OwnName>) {
        *self.rename_by_key() = by_key;
    }

    /// Where the keyboard goes as the rename that was on ends.
    pub(crate) fn take_rename_by_key(&self) -> Option<OwnName> {
        self.rename_by_key().take()
    }

    fn rename_by_key(&self) -> std::sync::MutexGuard<'_, Option<OwnName>> {
        self.inner
            .people
            .rename_by_key
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The user's own name on their tile, for the element that draws it.
    pub(crate) fn own_tile_name(&self) -> ElementRef {
        self.inner.people.own_tile_name.clone()
    }

    /// Whether `user` shares music the user of this window hears: into the
    /// room they are in, and not their own, which is not played back to
    /// them.
    pub fn hears_music_of(&self, user: UserId) -> bool {
        let me = self.me();
        let Some(here) = me.room_here().filter(|_| me.user != user) else {
            return false;
        };
        self.inner
            .signals
            .voice_rooms
            .with(|rooms: &Vec<VoiceRoom>| {
                rooms
                    .iter()
                    .any(|room| room.id == here.id && room.shares_music(user))
            })
    }

    /// How the user hears the music `owner` shares into the room, with the
    /// volume its slider holds.
    pub fn music_heard(&self, owner: UserId) -> MusicHeard {
        let signals = &self.inner.signals;
        MusicHeard {
            volume: self.music_volume_signal(owner).get(),
            ..signals
                .music_heard
                .with(|heard: &Vec<MusicHeard>| heard_of(heard, owner))
        }
    }

    /// The volume of the music of `owner`, in percent. The sliders edit it
    /// in place, and send what they made of it as a command.
    pub fn music_volume_signal(&self, owner: UserId) -> Signal<i32> {
        let stored = &self.inner.signals.music_heard;
        let mut volumes = self.music_volumes();
        let volume = volumes.entry(owner).or_insert_with(|| {
            Signal::new(stored.with_untracked(|heard| heard_of(heard, owner).volume))
        });
        volume.clone()
    }

    fn music_volumes(&self) -> std::sync::MutexGuard<'_, HashMap<UserId, Signal<i32>>> {
        self.inner
            .people
            .music_volumes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The stored music with the volumes the sliders hold.
    pub(super) fn music_heard_now(&self) -> Vec<MusicHeard> {
        let mut heard = self.inner.signals.music_heard.get_untracked();
        let volumes = self.music_volumes();
        for row in &mut heard {
            if let Some(volume) = volumes.get(&row.owner) {
                row.volume = volume.get_untracked();
            }
        }
        heard
    }

    /// Takes how the music of the others is heard. A volume that is in
    /// `base` as it is in `heard` was not changed by the owner of the
    /// state: its slider may have moved on since, and keeps what it holds.
    pub(super) fn set_music_heard(&self, heard: Vec<MusicHeard>, base: Option<&[MusicHeard]>) {
        let signals = &self.inner.signals;
        let volumes: Vec<(UserId, Signal<i32>)> = {
            let mut volumes = self.music_volumes();
            // Whoever stopped has no slider any more.
            volumes.retain(|owner, _| {
                heard.iter().any(|row| row.owner == *owner)
                    || signals
                        .voice_rooms
                        .with_untracked(|rooms| rooms.iter().any(|room| room.shares_music(*owner)))
            });
            volumes
                .iter()
                .map(|(owner, volume)| (*owner, volume.clone()))
                .collect()
        };
        for (owner, volume) in volumes {
            let now = heard_of(&heard, owner).volume;
            if base.is_none_or(|base| heard_of(base, owner).volume != now) {
                set_if_changed(&volume, now);
            }
        }
        set_if_changed(&signals.music_heard, heard);
    }
}
