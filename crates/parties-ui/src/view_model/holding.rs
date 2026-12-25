//! A member who is held with the left button and taken over the voice rooms.
//!
//! Whether somebody is held, over what the pointer is and whether the hold
//! has ended before the button did are this module's. None of it is state of
//! the client. What a let go does is asked of [`Movable::taken_by`], which is
//! also what lights a room up.
//!
//! It is no drag of the toolkit. That makes a press the start of a selection
//! when text that can be selected lies level with it, wherever in the window
//! that is, and starts no drag then: next to every row there is a chat. So
//! the row keeps its press from the toolkit (`components::member_hold`), the
//! root of the view hears the pointer until it is far enough from it, and
//! from then on a layer over the view does. Neither hears that the button
//! goes up beyond the view, so a hold ends as the pointer leaves it. The list
//! of the rooms says where it draws them ([`RoomsPlace`]).

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use lurq::{
    app::events::MouseEvent,
    core::{ElementRef, Signal},
    layout::layout_kind::ScrollState,
};

use super::{ShellModel, set_if_changed};
use crate::{
    commands::{AdminCommand, Command},
    model::{
        Avatar, MemberMoves, Movable, MoveRefusal, RoomId, StreamView, UserId, View, VoiceRoom,
    },
};

/// How far the pointer goes from where the button went down before the press
/// is a hold: as far as two presses may lie apart and be a double click.
const BEGINS_AFTER: f32 = 4.0;
/// How far inside the upper and the lower edge of the visible list the band
/// starts in which the pointer scrolls it.
const SCROLL_BAND: f32 = 24.0;
/// How far into the band the list still stands: the bands of the toolkit
/// have the same.
const SCROLL_REST: f32 = 12.0;
/// The longest time one step of the scrolling covers, in seconds: after a
/// stall the list does not jump by the whole of it.
const LONGEST_STEP: f32 = 0.05;
/// How long after a change of the rooms what is under the pointer is worked
/// out anew, in seconds: rows that leave give their place back for less.
const ROOMS_SETTLE: f32 = 0.5;

/// What the window shows, as far as a hold is about it: the view, and what
/// may take the place of the rooms in it or cover them.
#[derive(Clone, Copy, PartialEq)]
struct PlaceShown {
    view: View,
    party_settings: bool,
    /// The watched stream is all the window draws.
    stream_fullscreen: bool,
    /// A picture of a message is looked at, over the view.
    picture_viewer: bool,
}

/// Somebody the pointer holds.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Held {
    pub user: UserId,
    pub name: String,
    pub avatar: Avatar,
    /// The rooms they were in as the hold began. It ends when they are in
    /// others.
    rooms: Vec<RoomId>,
}

/// What of the left panel is under the pointer that holds somebody.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Over {
    Room(RoomId),
    /// The text channels and their header, which take nobody.
    TextChannels,
}

/// How a room looks while somebody is held or on the way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RoomLook {
    /// Nobody is held.
    Usual,
    /// It takes them, or somebody is on the way here.
    Takes,
    /// It takes them, and is under the pointer.
    Chosen,
    Refuses,
}

/// Where the left panel draws the rooms: a target is where its block is and
/// only as far as the list shows it.
pub(crate) struct RoomsPlace {
    /// The visible part of the list.
    pub list: ElementRef,
    pub scroll: ScrollState,
    pub text_channels: ElementRef,
    rooms: Mutex<HashMap<RoomId, ElementRef>>,
}

impl RoomsPlace {
    pub fn new() -> Self {
        Self {
            list: ElementRef::new(),
            scroll: ScrollState::new(),
            text_channels: ElementRef::new(),
            rooms: Mutex::new(HashMap::new()),
        }
    }

    /// The block of a room, for the element that draws it.
    pub fn room(&self, room: RoomId) -> ElementRef {
        lock(&self.rooms).entry(room).or_default().clone()
    }

    /// Forgets the rooms that are drawn no more.
    pub fn draws(&self, rooms: &[VoiceRoom]) {
        lock(&self.rooms).retain(|room, _| rooms.iter().any(|drawn| drawn.id == *room));
    }

    fn under(&self, pointer: (f32, f32)) -> Option<Over> {
        if !holds(&self.list, pointer) {
            return None;
        }
        let rooms = lock(&self.rooms);
        let room = rooms.iter().find(|(_, block)| holds(block, pointer));
        room.map(|(room, _)| Over::Room(*room))
            .or_else(|| holds(&self.text_channels, pointer).then_some(Over::TextChannels))
    }

    /// The speed the list scrolls at under `pointer`, in logical pixels a
    /// second: none beside the list, and at the end it goes to.
    fn speed(&self, pointer: (f32, f32)) -> f32 {
        let list = self.list.bounds();
        if !self.list.is_attached() || pointer.0 < list.x || pointer.0 > list.x + list.width {
            return 0.0;
        }
        let speed = band_speed(pointer.1, list.y, list.height);
        let at = self.scroll.scroll_y();
        let still = (speed < 0.0 && at <= 0.0) || (speed > 0.0 && at >= self.end());
        if still { 0.0 } else { speed }
    }

    fn end(&self) -> f32 {
        (self.scroll.content_height() - self.scroll.viewport_height()).max(0.0)
    }
}

/// The speed the list scrolls at for a pointer at `at` over a list from
/// `start` on: none between the bands at its ends, and more the farther the
/// pointer is in one, or past it.
fn band_speed(at: f32, start: f32, size: f32) -> f32 {
    let band = SCROLL_BAND.min(size / 2.0);
    let into = if at < start + band {
        at - (start + band)
    } else if at > start + size - band {
        at - (start + size - band)
    } else {
        0.0
    };
    let past = (into.abs() - SCROLL_REST).max(0.0);
    (past * 8.0 + past * past * 0.04).copysign(into)
}

fn holds(element: &ElementRef, (x, y): (f32, f32)) -> bool {
    let bounds = element.bounds();
    element.is_attached()
        && (bounds.x..bounds.x + bounds.width).contains(&x)
        && (bounds.y..bounds.y + bounds.height).contains(&y)
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A press on the row of somebody who can be held, while the button is down
/// and nobody is held yet.
struct Press {
    user: UserId,
    name: String,
    avatar: Avatar,
    /// Where the button went down.
    at: (f32, f32),
}

/// What the window knows of a hold.
pub(super) struct Holding {
    press: Mutex<Option<Press>>,
    held: Signal<Option<Held>>,
    /// Apart from who is held: it changes from room to room.
    over: Signal<Option<Over>>,
    /// Only the layer that follows the pointer reads it.
    pointer: Signal<(f32, f32)>,
    /// What the window showed as the press began.
    shown: Mutex<Option<PlaceShown>>,
    /// The last press on a row began a hold, which may have ended since: it
    /// is no click any more.
    spent: AtomicBool,
    /// The press on a row before the last one did.
    spent_before: AtomicBool,
    /// For how many seconds yet the rooms may move under the pointer.
    settling: Mutex<f32>,
    rooms: Mutex<Option<Arc<RoomsPlace>>>,
}

impl Holding {
    pub(super) fn new() -> Self {
        Self {
            press: Mutex::new(None),
            held: Signal::new(None),
            over: Signal::new(None),
            pointer: Signal::new((0.0, 0.0)),
            shown: Mutex::new(None),
            spent: AtomicBool::new(false),
            spent_before: AtomicBool::new(false),
            settling: Mutex::new(0.0),
            rooms: Mutex::new(None),
        }
    }
}

impl ShellModel {
    /// Who can be taken to another room, and who is on the way.
    pub fn moves(&self) -> MemberMoves {
        self.inner.signals.moves.get()
    }

    /// Whom the pointer holds.
    pub(crate) fn held(&self) -> Option<Held> {
        self.inner.holding.held.get()
    }

    /// What of the left panel the pointer that holds somebody is over.
    pub(crate) fn held_over(&self) -> Option<Over> {
        self.inner.holding.over.get()
    }

    /// Where the pointer that holds somebody is. It changes with each of its
    /// moves: only what follows it reads this.
    pub(crate) fn held_at(&self) -> (f32, f32) {
        self.inner.holding.pointer.get()
    }

    /// Takes where the left panel draws the rooms from now on.
    pub(crate) fn rooms_are_at(&self, place: Arc<RoomsPlace>) {
        *lock(&self.inner.holding.rooms) = Some(place);
    }

    /// Something went down on the row of a member: a button of the mouse or
    /// a finger. The press that was on becomes no hold any more.
    pub(crate) fn hold_new_press(&self) {
        self.hold_not_begun();
        let holding = &self.inner.holding;
        let last = holding.spent.swap(false, Ordering::Relaxed);
        holding.spent_before.store(last, Ordering::Relaxed);
    }

    /// Whether the press on a row before the last one was a hold: then the
    /// two are no double click, however close. To be asked of a double click
    /// on a row, whose two presses these are.
    pub(crate) fn press_after_hold(&self) -> bool {
        self.inner.holding.spent_before.load(Ordering::Relaxed)
    }

    /// The left button of the mouse went down at `at` on the row of a
    /// member. Returns whether it can become a hold of them.
    pub(crate) fn hold_pressed(
        &self,
        (user, name, avatar): (UserId, &str, &Avatar),
        at: (f32, f32),
    ) -> bool {
        let holding = &self.inner.holding;
        *lock(&holding.shown) = Some(self.place_shown());
        let moves = &self.inner.signals.moves;
        let holds = moves.with_untracked(|moves: &MemberMoves| moves.movable(user).is_some());
        *lock(&holding.press) = holds.then(|| Press {
            user,
            name: name.to_owned(),
            avatar: avatar.clone(),
            at,
        });
        holds
    }

    /// The press that is on becomes no hold any more.
    pub(crate) fn hold_not_begun(&self) {
        *lock(&self.inner.holding.press) = None;
    }

    /// The pointer is at `at` now.
    pub(crate) fn hold_moved(&self, at: (f32, f32)) {
        let holding = &self.inner.holding;
        if holding.held.with_untracked(Option::is_some) {
            holding.pointer.set(at);
            self.look_under();
            return;
        }
        let far = |press: &mut Press| {
            let (x, y) = press.at;
            (at.0 - x).hypot(at.1 - y) > BEGINS_AFTER
        };
        let Some(press) = lock(&holding.press).take_if(far) else {
            return;
        };
        let moves = &self.inner.signals.moves;
        let Some(rooms) = moves.with_untracked(|moves: &MemberMoves| {
            moves
                .movable(press.user)
                .map(|movable| movable.rooms.clone())
        }) else {
            return;
        };
        holding.spent.store(true, Ordering::Relaxed);
        holding.pointer.set(at);
        holding.held.set(Some(Held {
            user: press.user,
            name: press.name,
            avatar: press.avatar,
            rooms,
        }));
        self.look_under();
    }

    /// The left button went up at `at`: whoever is still held goes where
    /// they are let go.
    pub(crate) fn hold_let_go(&self, at: (f32, f32)) {
        self.hold_not_begun();
        let holding = &self.inner.holding;
        let Some(held) = holding.held.get_untracked() else {
            return;
        };
        holding.pointer.set(at);
        self.look_under();
        let over = holding.over.get_untracked();
        self.end_hold();
        let moves = &self.inner.signals.moves;
        let command = moves.with_untracked(|moves: &MemberMoves| match over {
            Some(Over::Room(room)) => let_go_over(moves.movable(held.user)?, room),
            Some(Over::TextChannels) | None => None,
        });
        if let Some(command) = command {
            self.dispatch(command);
        }
    }

    /// Ends the hold without a move: what the pointer does until the button
    /// is up does nothing. Returns whether somebody was held.
    pub(crate) fn end_hold(&self) -> bool {
        self.hold_not_begun();
        let holding = &self.inner.holding;
        let held = holding.held.with_untracked(Option::is_some);
        if held {
            holding.held.set(None);
            set_if_changed(&holding.over, None);
        }
        held
    }

    /// Whether the click `event` is one of a press that was a hold: the
    /// pointer came back to the row it began on.
    pub(crate) fn click_was_hold(&self, event: &MouseEvent) -> bool {
        !event.from_keyboard && self.inner.holding.spent.load(Ordering::Relaxed)
    }

    /// Follows nothing.
    fn place_shown(&self) -> PlaceShown {
        let signals = &self.inner.signals;
        let fills = |view: &StreamView| view.fullscreen;
        PlaceShown {
            view: signals.switcher.with_untracked(|switcher| switcher.view),
            party_settings: signals.party_settings.with_untracked(Option::is_some),
            stream_fullscreen: signals
                .stream_view
                .with_untracked(|view| view.as_ref().is_some_and(fills)),
            picture_viewer: self.inner.chat_pictures.viewer_open_untracked(),
        }
    }

    /// Takes who can be taken to another room now, once the window has the
    /// rest of the state. A hold ends when the member can be held no more or
    /// has gone to another room, and so does it, with a press that is none
    /// yet, when the window shows something else.
    pub(super) fn take_moves(&self, moves: MemberMoves) {
        set_if_changed(&self.inner.signals.moves, moves);
        let holding = &self.inner.holding;
        if *lock(&holding.shown) != Some(self.place_shown()) {
            self.end_hold();
        }
        let Some(held) = holding.held.get_untracked() else {
            return;
        };
        let stays = self.inner.signals.moves.with_untracked(|moves| {
            let movable = moves.movable(held.user);
            movable.is_some_and(|movable| movable.rooms == held.rooms)
        });
        if stays {
            *lock(&holding.settling) = ROOMS_SETTLE;
        } else {
            self.end_hold();
        }
    }

    /// The wheel turned by `by` logical pixels while somebody is held.
    pub(crate) fn hold_scrolled(&self, by: f32) {
        let holding = &self.inner.holding;
        let Some(rooms) = lock(&holding.rooms).clone() else {
            return;
        };
        let to = (rooms.scroll.scroll_y() + by).clamp(0.0, rooms.end());
        rooms.scroll.set_scroll(0.0, to);
        // The rooms are elsewhere once they are laid out: what follows the
        // pointer is drawn again and looks under it for a while.
        *lock(&holding.settling) = ROOMS_SETTLE;
        holding.pointer.set(holding.pointer.get_untracked());
    }

    /// Works out what is under the pointer that holds somebody.
    fn look_under(&self) {
        let holding = &self.inner.holding;
        let pointer = holding.pointer.get_untracked();
        let over = lock(&holding.rooms)
            .as_ref()
            .and_then(|rooms| rooms.under(pointer));
        set_if_changed(&holding.over, over);
    }

    /// One frame of `seconds` while somebody is held: the list scrolls under
    /// a pointer at its edge, and what is under the pointer is looked at
    /// again. Returns whether there is something to do in the next frame.
    pub(crate) fn step_hold(&self, seconds: f32) -> bool {
        let holding = &self.inner.holding;
        if holding.held.with_untracked(Option::is_none) {
            return false;
        }
        self.look_under();
        let settles = {
            let mut settling = lock(&holding.settling);
            *settling = (*settling - seconds).max(0.0);
            *settling > 0.0
        };
        let Some(rooms) = lock(&holding.rooms).clone() else {
            return settles;
        };
        let speed = rooms.speed(holding.pointer.get_untracked());
        if speed != 0.0 {
            let by = speed * seconds.min(LONGEST_STEP);
            let to = (rooms.scroll.scroll_y() + by).clamp(0.0, rooms.end());
            rooms.scroll.set_scroll(0.0, to);
        }
        settles || speed != 0.0
    }

    /// Whether the row of `user` looks held: they are, or they were let go
    /// over a room and the party has not answered.
    pub(crate) fn looks_held(&self, user: UserId) -> bool {
        let held = self.held().is_some_and(|held| held.user == user);
        held || self
            .inner
            .signals
            .moves
            .with(|moves| moves.way_of(user).is_some())
    }

    /// Whether the row of `user` can be held.
    pub(crate) fn can_hold(&self, user: UserId) -> bool {
        self.inner
            .signals
            .moves
            .with(|moves| moves.movable(user).is_some())
    }

    /// How a room looks now.
    pub(crate) fn room_look(&self, room: RoomId) -> RoomLook {
        let (held, over) = (self.held(), self.held_over());
        self.inner.signals.moves.with(|moves| {
            let held = held.and_then(|held| moves.movable(held.user));
            match held.map(|held| held.taken_by(room)) {
                Some(Ok(())) if over == Some(Over::Room(room)) => RoomLook::Chosen,
                Some(Ok(())) => RoomLook::Takes,
                Some(Err(_)) => RoomLook::Refuses,
                None if moves.leading_to(room).next().is_some() => RoomLook::Takes,
                None => RoomLook::Usual,
            }
        })
    }

    /// Whether somebody has been on the way to a room for so long that the
    /// room says so.
    pub(crate) fn says_moving(&self, room: RoomId) -> bool {
        let moves = &self.inner.signals.moves;
        moves.with(|moves| moves.leading_to(room).any(|way| way.said))
    }
}

/// What letting `held` go over `room` does. A room that refuses for who may
/// enter it, or because it is full, is asked all the same: whoever let go
/// there meant it, and hears why it does not work.
fn let_go_over(held: &Movable, room: RoomId) -> Option<Command> {
    match held.taken_by(room) {
        Err(MoveRefusal::AlreadyThere) => None,
        _ if held.is_self => Some(Command::JoinRoom(room)),
        _ => Some(Command::Admin(AdminCommand::MoveMember {
            user: held.user,
            room,
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_scrolls_only_in_the_bands_at_its_ends_and_faster_nearer_the_edge() {
        let speed = |at: f32| band_speed(at, 100.0, 300.0);
        for still in [250.0, 124.0, 113.0, 376.0, 387.0] {
            assert_eq!(speed(still), 0.0, "{still}");
        }
        assert!(speed(110.0) < 0.0 && speed(101.0) < speed(110.0));
        assert!(speed(390.0) > 0.0 && speed(399.0) > speed(390.0));
        assert!(speed(60.0) < speed(101.0), "past the edge it goes on");
    }

    #[test]
    fn where_a_member_is_let_go_says_what_is_sent() {
        let (here, takes, refuses) = (RoomId(1), RoomId(2), RoomId(3));
        let member = |is_self: bool| Movable {
            user: UserId(8),
            is_self,
            rooms: vec![here],
            refused: vec![
                (here, MoveRefusal::AlreadyThere),
                (refuses, MoveRefusal::MemberMayNotEnter),
            ],
        };
        let moved = |room| {
            Some(Command::Admin(AdminCommand::MoveMember {
                user: UserId(8),
                room,
            }))
        };
        assert_eq!(let_go_over(&member(false), here), None);
        assert_eq!(let_go_over(&member(false), takes), moved(takes));
        assert_eq!(let_go_over(&member(false), refuses), moved(refuses));
        assert_eq!(let_go_over(&member(true), here), None);
        assert_eq!(
            let_go_over(&member(true), takes),
            Some(Command::JoinRoom(takes))
        );
    }
}
