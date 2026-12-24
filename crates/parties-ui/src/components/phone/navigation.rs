//! Where the phone is: the chosen tab, the pages of each tab, and the one
//! "back".
//!
//! This is view state. It is kept here and nowhere in the state of the
//! window; what the state has to know of it is said through
//! [`places`](super::places) after every step.

use std::sync::{
    Arc, Mutex, MutexGuard, PoisonError,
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
    connection_lost::lost_in_front,
    own_room::{can_fill, is_filled},
    places::{self, Place, Shown, Tab},
    shows::{Shows, may_show_words},
    whole::Whole,
};
use crate::{
    commands::Command,
    model::{ChannelId, JoinHolds, KeyDialog, Layer, PartyId, TrustDialog, TrustKind, View},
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
    /// The page of the whole window that was in front then.
    whole: Arc<Mutex<Option<Whole>>>,
    /// What tells the sheet that is up from any other, once it was brought up:
    /// one that takes the place of another waits until that is gone.
    sheet: Signal<Option<String>>,
    /// Whether the party in front was lost then.
    lost: Arc<AtomicBool>,
    joining: Arc<Joining>,
}

/// What of joining a party is the phone's own.
#[derive(Default)]
struct Joining {
    /// The page was asked for on the phone, and not by a link.
    by_hand: AtomicBool,
    /// The address of the party "Join" was pressed for, which is to be shown
    /// once it is joined.
    sent_to: Mutex<Option<String>>,
}

impl Joining {
    fn sent_to(&self) -> MutexGuard<'_, Option<String>> {
        self.sent_to.lock().unwrap_or_else(PoisonError::into_inner)
    }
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
            whole: Arc::default(),
            sheet: Signal::new(None),
            lost: Arc::default(),
            joining: Arc::default(),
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

    /// Opens the page a join code is put into, with the keyboard for it.
    pub(super) fn ask_for_code(&self) {
        self.joining.by_hand.store(true, Ordering::Relaxed);
        self.model.dispatch(Command::JoinWithCode);
    }

    /// Whether the page of a join code that comes now was asked for with
    /// [`Self::ask_for_code`]. It is said once.
    pub(super) fn takes_code_by_hand(&self) -> bool {
        self.joining.by_hand.swap(false, Ordering::Relaxed)
    }

    /// Joins the party of the code that was put in.
    pub(super) fn join(&self) {
        self.send_join(Command::ContinueJoin);
    }

    /// Joins with the code again, whose new key the user was shown as `key`
    /// and trusts.
    pub(super) fn join_anew(&self, key: &str) {
        self.send_join(Command::TrustParty(key.to_owned()));
    }

    fn send_join(&self, command: Command) {
        self.put_keyboard_away();
        let holds = self.model.join_dialog().map(|dialog| dialog.holds);
        *self.joining.sent_to() = match holds {
            Some(JoinHolds::Party { address, .. }) => Some(address),
            _ => None,
        };
        self.model.dispatch(command);
    }

    /// Goes back from `whole`, the page that has the window. Whether that is
    /// for the phone to do.
    pub(super) fn leave_whole(&self, whole: Whole) -> bool {
        // Of a join that is given up nothing is shown, whatever comes of it.
        // One under a question about a key goes on, or went through already.
        if whole == Whole::Join {
            *self.joining.sent_to() = None;
        }
        whole.leave(&self.model)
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

    /// Remembers the sheet that is up ([`Shows::key`]).
    pub(super) fn sheet_is(&self, up: Option<String>) {
        if self.sheet.get_untracked() != up {
            self.sheet.set(up);
        }
    }

    /// The sheet that is up. A render that asks follows it.
    pub(super) fn sheet_up(&self) -> Option<String> {
        self.sheet.get()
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
        if self.put_keyboard_away() {
            return true;
        }
        // A sheet is over a page of the whole window, and nothing under that
        // page is seen.
        if Shows::of(&self.model).is_none()
            && let Some(whole) = Whole::of(&self.model)
        {
            return self.leave_whole(whole);
        }
        self.leave_layer() || self.leave_page()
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
    /// front of the others. Of a page that is under one of the whole window
    /// the state is told what it may go on with.
    fn tell(&self, party: Option<PartyId>) {
        let mut place = self.place();
        if Whole::of(&self.model).is_some() {
            place = place.unseen();
        }
        for command in places::commands(place, party, &self.shown()) {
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

    /// Sends the keyboard away that was up over another page than the one that
    /// has the window now, and says to the state whether the page under it is
    /// seen where that makes a difference.
    fn follow_whole(&self) {
        let now = Whole::of(&self.model);
        let mut seen = self.whole.lock().unwrap_or_else(PoisonError::into_inner);
        let before = std::mem::replace(&mut *seen, now);
        drop(seen);
        if before != now && now.is_some() {
            self.put_keyboard_away();
        }
        let place = self.place();
        if before.is_some() != now.is_some() && place.unseen() != place {
            self.tell(self.shown().party);
        }
    }

    /// Lets go of what the state would show in a sheet that is none on a
    /// phone: "back" would leave it, and nobody would see anything go.
    ///
    /// The card of a member is over a page of their party. It goes when that
    /// is lost, and can be opened again for what can still be done. Of what
    /// is said about a key only the recovery phrase has a sheet, and only
    /// where [`may_show_words`] says: the words are not kept for later.
    fn follow_sheets(&self) {
        let is_lost = lost_in_front(&self.model).is_some();
        let was_lost = self.lost.swap(is_lost, Ordering::Relaxed);
        let view = self.model.switcher().view;
        let is_over_party = matches!(view, View::Party(_)) && (was_lost || !is_lost);
        if self.model.profile_card_user().is_some() && !is_over_party {
            self.model.dispatch(Command::CloseMenus);
        }
        let has_sheet = match self.model.key_dialog() {
            Some(KeyDialog::RecoveryPhrase(_)) => may_show_words(&self.model),
            Some(_) => false,
            None => true,
        };
        if !has_sheet {
            self.model.dispatch(Command::KeyDialogCancel);
        }
    }

    /// Shows the party a code was joined with, wherever the user was: the page
    /// in front may be one of a party that stays as it is, or that waited for
    /// one ([`places::follow`]). While something is asked it waits: the join
    /// may end under a question about another party.
    fn follow_join(&self) {
        let is_asked = Whole::of(&self.model).is_some();
        let (trust, shown) = (self.model.trust(), self.shown());
        let mut sent_to = self.joining.sent_to();
        let Some(address) = &*sent_to else {
            return;
        };
        let is_over = !self.model.join_shown();
        if is_over && trust.is_some_and(|trust| is_changed_key_at(&trust, address)) {
            // The join ended in this question, and there is no party to show.
            *sent_to = None;
        }
        if is_asked || sent_to.take().is_none() {
            return;
        }
        drop(sent_to);
        if matches!(shown.view, View::Party(_)) && self.place() != Place::Party {
            self.to_root(Tab::Parties);
            self.open(Place::Party);
        }
    }

    /// Follows the state where it moved without the phone. Called by every
    /// render that hears of a change of what it reads of it.
    pub(super) fn follow(&self) {
        self.follow_whole();
        self.follow_shown();
        self.follow_join();
        self.follow_sheets();
    }

    fn follow_shown(&self) {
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
        let has_come = before.is_some() && party.is_none() && shown.party.is_some();
        if party != shown.party {
            self.leave_pages_of_a_party(shown.party.is_none());
        }
        let place = self.place();
        if let Some(place) = places::follow(place, party, &shown) {
            self.to_root(place.tab());
            self.show(place);
        } else if has_come && place.waits_for_a_party() {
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

/// Whether `trust` says that the server at `address` shows another key than the
/// kept one. A party that was joined there has settled such a question.
fn is_changed_key_at(trust: &TrustDialog, address: &str) -> bool {
    matches!(trust.kind, TrustKind::KeyChanged { .. }) && trust.address == address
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
