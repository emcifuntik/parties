//! Where the phone is: the chosen tab, the pages of each tab, and the one
//! "back".
//!
//! This is view state. It is kept here and nowhere in the state of the
//! window; what the state has to know of it is said through
//! [`places`](super::places) after every step.

use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};

use lurq::{
    app::events::MouseEvent,
    components::{TabItem, Tabs},
    core::Signal,
    router::{RouterHandle, Routes},
};

use super::{
    chat::{OpenImage, ShownImage},
    own_room::{can_fill, is_filled},
    places::{self, Place, Shown, Tab},
    shows::Shows,
};
use crate::{
    commands::Command,
    model::{ChannelId, Layer, PartyId},
    view_model::{KeyOutcome, ShellModel},
};

/// The tabs with their pages. Clones are the same phone.
#[derive(Clone)]
pub(super) struct Navigation {
    model: ShellModel,
    tabs: Tabs,
    /// The pages of each tab, in the order of [`Tab::ALL`].
    routers: [RouterHandle; 4],
    /// Whether the keyboard of the device is up.
    keyboard: Arc<AtomicBool>,
    /// Counts the times the keyboard was sent away.
    keyboard_away: Signal<u32>,
    /// What the state showed when it was looked at last.
    seen: Arc<Mutex<Option<Shown>>>,
    /// The channel whose page was in the tab of the chat then.
    channel: Arc<Mutex<Option<ChannelId>>>,
    /// The image of a message that fills the phone.
    image: Signal<Option<OpenImage>>,
}

impl Navigation {
    /// A phone that starts where the state of `model` is. `routes` are the
    /// pages of a tab.
    pub(super) fn new(model: ShellModel, routes: impl Fn(Tab) -> Routes) -> Self {
        let tabs = Tabs::new();
        let routers = Tab::ALL.map(|tab| {
            let router = RouterHandle::new(routes(tab));
            router.replace(tab.root().path());
            // The bar is the phone's own, so the tab has no title here.
            tabs.add(tab.key(), TabItem::default(), router.clone());
            router
        });
        let navigation = Self {
            model,
            tabs,
            routers,
            keyboard: Arc::default(),
            keyboard_away: Signal::new(0),
            seen: Arc::default(),
            channel: Arc::default(),
            image: Signal::new(None),
        };
        navigation.show(places::start(&navigation.shown()));
        navigation
    }

    pub(super) const fn model(&self) -> &ShellModel {
        &self.model
    }

    pub(super) const fn tabs(&self) -> &Tabs {
        &self.tabs
    }

    const fn router(&self, tab: Tab) -> &RouterHandle {
        &self.routers[tab as usize]
    }

    /// The page in front. A render that asks follows it.
    pub(super) fn place(&self) -> Place {
        let active = self.tabs.active();
        let tab = Tab::ALL
            .into_iter()
            .find(|tab| tab.key() == active)
            .unwrap_or(Tab::Parties);
        Place::at(tab, &self.router(tab).path().get())
    }

    /// The handler of a control that moves the phone and changes nothing
    /// else: `act` is done as [`ShellModel::command`] sends a command.
    pub(super) fn on_press(
        &self,
        act: impl Fn(&Self) + Send + Sync + 'static,
    ) -> impl Fn(MouseEvent) + Send + Sync + 'static {
        let navigation = self.clone();
        move |event: MouseEvent| {
            event.stop_propagation();
            navigation.model.pressed(&event);
            navigation.model.let_go(&event);
            act(&navigation);
        }
    }

    /// Opens `place`: over the page of its tab that is in front, or with
    /// only that one if it is the root.
    pub(super) fn open(&self, place: Place) {
        self.show(place);
        self.tell(self.shown().party);
    }

    fn show(&self, place: Place) {
        if place.is_root() {
            self.to_root(place.tab());
        } else {
            self.router(place.tab()).push(place.path());
        }
        self.tabs.select(place.tab().key());
    }

    /// Takes the pages over the root of `tab` away.
    fn to_root(&self, tab: Tab) {
        self.router(tab).back_by(usize::MAX);
    }

    /// Opens the voice room the user is in, which may be in another party
    /// than the one in front.
    pub(super) fn open_own_room(&self) {
        let shown = self.shown();
        self.show(Place::Room);
        self.tell(shown.room_of.or(shown.party));
    }

    /// Selects `channel` and shows it over the list of the channels, which
    /// "back" leads to.
    pub(super) fn open_channel(&self, channel: ChannelId) {
        self.model.dispatch(Command::SelectChannel(channel));
        self.to_root(Tab::Chat);
        self.open(Place::Channel);
    }

    /// The image that fills the phone, if one was asked to. A render that
    /// asks follows it. Whether it is still there says
    /// [`ShownImage::of`](super::chat::ShownImage::of).
    pub(super) fn open_image(&self) -> Option<OpenImage> {
        self.image.get()
    }

    /// Fills the phone with `image`.
    pub(super) fn fill_with(&self, image: OpenImage) {
        self.put_keyboard_away();
        self.image.set(Some(image));
    }

    /// Goes back from the image to the page. Whether there was one.
    pub(super) fn close_image(&self) -> bool {
        let was_open = self.image.get_untracked().is_some();
        if was_open {
            self.image.set(None);
        }
        was_open
    }

    /// A tap on a tab: another one comes to the front with its pages as
    /// they were, the chosen one goes to its root, and there to its top.
    /// Whether another tab came to the front.
    pub(super) fn press(&self, tab: Tab) -> bool {
        let before = self.place();
        self.tabs.press(tab.key());
        // Also where nothing moved: the state may have left the page without
        // the phone (see [`Self::follow`]), and in step it sends nothing.
        self.tell(self.shown().party);
        before.tab() != tab
    }

    /// Goes to the page under the one in front. Whether there was one.
    pub(super) fn close_page(&self) -> bool {
        let closed = self.router(self.place().tab()).back();
        if closed {
            self.tell(self.shown().party);
        }
        closed
    }

    /// Remembers whether the keyboard of the device is up.
    pub(super) fn keyboard_is(&self, up: bool) {
        self.keyboard.store(up, Ordering::Relaxed);
    }

    /// Whether it is.
    pub(super) fn is_keyboard_up(&self) -> bool {
        self.keyboard.load(Ordering::Relaxed)
    }

    /// Goes up by one each time the keyboard is to go away.
    pub(super) fn keyboard_away(&self) -> Signal<u32> {
        self.keyboard_away.clone()
    }

    /// The one "back": of the system, of Escape, of a finger from the edge.
    /// It does the first of these that there is to do, and answers whether
    /// there was one.
    pub(super) fn back(&self) -> bool {
        self.put_keyboard_away() || self.leave_layer() || self.leave_page()
    }

    /// Sends the keyboard of the device away. Whether it was up.
    pub(super) fn put_keyboard_away(&self) -> bool {
        let up = self.is_keyboard_up();
        if up {
            self.keyboard_away.update(|times| *times += 1);
        }
        up
    }

    /// Leaves what the sheet shows, or else the topmost layer that is seen
    /// from the page in front. One that must not be lost stays, and nothing
    /// under it is left either.
    fn leave_layer(&self) -> bool {
        if self.model.close_emoji_picker() {
            return true;
        }
        let (state, place) = (self.model.snapshot(), self.place());
        // A question comes over an open menu, which the state has as the
        // higher of the two.
        let sheet = Shows::of(&self.model).and_then(|shows| shows.top_layer());
        // The image is over the page and under every sheet.
        if sheet.is_none() && self.close_image() {
            return true;
        }
        let seen = sheet.or_else(|| {
            let mut layers = state.layers().into_iter();
            layers.find(|layer| place.shows(*layer) && self.is_seen(*layer))
        });
        seen.is_some_and(|layer| self.model.leave(&state, layer) != KeyOutcome::Nothing)
    }

    /// Whether `layer` is drawn on a page that shows it: a watched stream is
    /// not once its party is lost, or who shared it has left, and nothing of
    /// a message being written is where the user may not write any more.
    fn is_seen(&self, layer: Layer) -> bool {
        match layer {
            Layer::Stream | Layer::Fullscreen => can_fill(&self.model),
            Layer::Mentions | Layer::Editing | Layer::Replying => self.model.chat().may_write,
            _ => true,
        }
    }

    fn leave_page(&self) -> bool {
        // The first run and a stream on the whole screen are drawn in place
        // of the pages: nobody would see one go.
        if self.model.onboarding_shown() || is_filled(&self.model) {
            return false;
        }
        if self.close_page() {
            return true;
        }
        let elsewhere = self.place().tab() != Tab::Parties;
        if elsewhere {
            self.press(Tab::Parties);
        }
        elsewhere
    }

    /// What the state shows now.
    fn shown(&self) -> Shown {
        let switcher = self.model.switcher();
        Shown {
            view: switcher.view,
            party: switcher.connected,
            center: self.model.center(),
            settings_page: self.model.settings_page(),
            room_of: self.model.me().room.map(|room| room.party_id),
        }
    }

    /// Brings the state in step with the page in front, with `party` in
    /// front of the others.
    fn tell(&self, party: Option<PartyId>) {
        for command in places::commands(self.place(), party, &self.shown()) {
            self.model.dispatch(command);
        }
    }

    /// Leaves the page of a channel that is no longer there: the state goes
    /// on to another channel by itself, and the page would become the page
    /// of that one under the finger of who writes. Whether it left.
    fn follow_channel(&self) -> bool {
        let (channels, selected) = (self.model.text_channels(), self.model.selected_channel());
        let path = self.router(Tab::Chat).path().get();
        let mut opened = self.channel.lock().unwrap_or_else(PoisonError::into_inner);
        let is_gone = |id| channels.iter().all(|channel| channel.id != id);
        let has_left = opened.take().is_some_and(is_gone);
        if has_left {
            self.to_root(Tab::Chat);
        } else if Place::at(Tab::Chat, &path) != Tab::Chat.root() {
            *opened = Some(selected);
        }
        has_left
    }

    /// Lets go of an image that is no longer there: it would fill the phone
    /// again once its page is in front.
    fn follow_image(&self) {
        if self.open_image().is_some() && ShownImage::of(self).is_none() {
            self.close_image();
        }
    }

    /// Follows the state where it moved without the phone. Called by every
    /// render that hears of a change of [`Self::shown`].
    pub(super) fn follow(&self) {
        let has_left_channel = self.follow_channel();
        let shown = self.shown();
        let before = {
            let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
            seen.replace(shown)
        };
        // A change of the middle or of the page of the settings alone is not
        // followed. It is what the phone asked for, or the state's own, and
        // the page in front says it again with the next step
        // ([`Self::press`]).
        let same = before.is_some_and(|before| {
            (before.view, before.party, before.room_of) == (shown.view, shown.party, shown.room_of)
        });
        if same {
            if has_left_channel {
                self.tell(shown.party);
            }
            self.follow_image();
            return;
        }
        let party = before.and_then(|before| before.party);
        if party != shown.party {
            self.leave_pages_of_a_party(shown.party.is_none());
        }
        let place = self.place();
        if let Some(place) = places::follow(place, party, &shown) {
            self.to_root(place.tab());
            self.show(place);
        } else if before.is_some() && party.is_none() && place.waits_for_a_party() {
            // The page in front was filled where it is; the party has its own
            // page all the same.
            self.to_root(Tab::Parties);
            self.router(Tab::Parties).push(Place::Party.path());
        }
        self.tell(shown.party);
        self.follow_image();
    }

    /// The pages over the roots were of the party that was in front.
    fn leave_pages_of_a_party(&self, none_left: bool) {
        self.to_root(Tab::Room);
        self.to_root(Tab::Chat);
        let parties = self.router(Tab::Parties);
        if none_left {
            self.to_root(Tab::Parties);
        } else if parties.path().get_untracked() == Place::PartyMembers.path() {
            parties.back();
        }
    }
}

/// Clones are the same phone, and there is one in a window.
impl PartialEq for Navigation {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.seen, &other.seen)
    }
}

#[cfg(test)]
#[path = "navigation_tests.rs"]
mod tests;
