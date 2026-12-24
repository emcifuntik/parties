//! What comes up from the lower edge: one sheet at a time, over the page,
//! the strip and the tabs.
//!
//! A sheet is open while the state it shows is there, and for no other
//! reason. The toolkit puts one away by itself (a tap beside it, a finger
//! that drags it down); that sends the way out of its layer, so the state
//! follows. One that takes the place of another waits until that is gone.

use std::{
    sync::{Mutex, PoisonError},
    time::Duration,
};

use lurq::{
    app::{
        component::Component,
        ctx::{Ctx, Timeout},
        window::WindowHandle,
    },
    components::{ScrollVertical, Sheet, SheetDetent, SheetNode, SheetProps, SheetStyle},
    core::Signal,
    node::Element,
};

use super::{
    chat::{emoji_sheet, message_sheet},
    frame::Frame,
    join_code::{self, Targets},
    long_list::{LongList, no_bar},
    member::{Volume, member_sheet},
    navigation::Navigation,
    party_menu::{listed_party, party_menu},
    question::asks,
    shows::{Shows, close_empty_menus},
    you::phrase_sheet,
};
use crate::{
    components::tokens,
    model::ListField,
    theme::{Animated, Enter, Exit, Motion, Tokens, tokens::RADIUS_SHEET},
};

const MAX_WIDTH: f32 = 560.0;
/// The mark that says a sheet can be dragged: its size, and its distance
/// from the upper edge.
const GRABBER: (f32, f32) = (40.0, 4.0);
const GRABBER_TOP: f32 = 8.0;
/// How long after its way out a sheet is surely gone: the toolkit lets go of
/// it a little after it came to rest.
const GONE_AFTER: Duration = Duration::from_millis(60);

pub(super) struct Sheets {
    /// What the toolkit opens and closes the sheet by.
    open: Signal<bool>,
    stage: Mutex<Stage>,
    /// Runs while a sheet goes, and counts it once it is gone.
    going: Timeout,
    gone: Signal<u32>,
    /// What a sheet that is higher than its place scrolls by.
    list: LongList,
    /// What of a new join code gets the focus.
    targets: Targets,
}

/// The sheet that is drawn. One that is no longer `up` is on its way out,
/// still shows what it did and hears nothing: the state is at something else.
#[derive(Clone, Default)]
struct Stage {
    shows: Option<Shows>,
    up: bool,
    /// The number of sheets gone when this one was sent away.
    going_since: u32,
    /// Whether it came by a key.
    by_key: bool,
    /// The window it was drawn in last.
    frame: Option<Frame>,
    /// How loud its member is, for a finger on it. Every sheet has its own:
    /// the toolkit lets a finger that holds a slider go on with whatever
    /// slider has the same value.
    volume: Volume,
}

impl Component for Sheets {
    type Props = Navigation;

    fn create(ctx: &mut Ctx) -> Self {
        let gone = ctx.signal(0);
        let tell = gone.clone();
        let going = ctx.create_timeout(Motion::Full.carried() + GONE_AFTER, move || {
            tell.update(|sheets: &mut u32| *sheets = sheets.wrapping_add(1));
        });
        Self {
            open: Signal::new(false),
            stage: Mutex::default(),
            going,
            gone,
            list: LongList::new(ctx),
            targets: Targets::default(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        self.list.begin();
        let tokens = tokens(ctx);
        let navigation = ctx.props::<Navigation>().clone();
        let model = navigation.model().clone();
        let frame = Frame::of(ctx);
        close_empty_menus(&model);
        let (choice, framed) = self.drawn(frame);
        let stage = self.follow(Shows::of(&model), model.pressed_by_key(), tokens.motion);
        let is_up = stage.up;
        navigation.sheet_is(stage.shows.as_ref().filter(|_| is_up).map(Shows::key));
        let Some(shows) = &stage.shows else {
            return Element::new();
        };
        if is_up && model.pressed_by_key() {
            self.focus_follows(ctx, choice, shows.choice());
        }
        // The keyboard came up over the field, or the window was turned.
        if framed != Some(frame) && self.targets.note.focused() {
            ctx.scroll_into_view(&self.targets.note);
        }
        let window = ctx.window();
        let content = self.content(&tokens, (&frame, &window), &navigation, (shows, &stage));
        let motion = tokens.motion;
        let (key, may_go) = (shows.key(), shows.may_go());
        let shows = shows.clone();
        let props = SheetProps::new(self.open.clone())
            .detents([SheetDetent::Content])
            .style(SheetStyle {
                grabber: may_go,
                ..style(&tokens)
            })
            .dress(move |part, column| match part {
                SheetNode::Backdrop | SheetNode::Panel => column
                    .inert(!is_up)
                    .entering(motion, Enter::Sheet)
                    .leaving(motion, Exit::Sheet),
                SheetNode::Grabber => column,
            })
            // The toolkit rings what it gives the focus to, also after a
            // press of the mouse: only a key asks for that.
            .takes_focus(stage.by_key)
            // Escape is the shell's: it leaves one layer and not two.
            .dismiss_on_escape(false)
            .dismissable(may_go)
            .scroll(self.list.scroll().clone())
            .on_dismiss(move || shows.leave(&model));
        Sheet::mount_keyed(ctx, &key, props, content)
    }

    fn after_layout(&self) {
        self.list.after_layout();
    }
}

impl Sheets {
    /// The open choice and the window the sheet was drawn with last. Now it
    /// is drawn in `frame`.
    fn drawn(&self, frame: Frame) -> (Option<ListField>, Option<Frame>) {
        let mut stage = self.stage.lock().unwrap_or_else(PoisonError::into_inner);
        let choice = stage.shows.as_ref().and_then(Shows::choice);
        (choice, stage.frame.replace(frame))
    }

    /// Whoever works by keys finds the focus on what is chosen in a list
    /// that opened, and on the row it came from once it closed.
    fn focus_follows(&self, ctx: &Ctx, before: Option<ListField>, now: Option<ListField>) {
        match (before, now) {
            (before, Some(_)) if before != now => ctx.focus(&self.targets.chosen),
            (Some(field), None) => ctx.focus(self.targets.row(field)),
            _ => {}
        }
    }

    /// Brings the sheet that shows `wanted`, or takes the one away that shows
    /// something else; what to draw. `by_key` says whether a key asked for it
    /// now. Between two calls the signal is the toolkit's.
    fn follow(&self, wanted: Option<Shows>, by_key: bool, motion: Motion) -> Stage {
        let mut stage = self.stage.lock().unwrap_or_else(PoisonError::into_inner);
        let gone = self.gone.get();
        let is_wanted = |on: &Shows| wanted.as_ref().is_some_and(|new| new.key() == on.key());
        if stage.up && !stage.shows.as_ref().is_some_and(is_wanted) {
            self.open.set(false);
            self.going.restart();
            (stage.up, stage.going_since) = (false, gone);
        }
        // With less motion the toolkit's own way out would be none: it takes
        // the sheet away at once. One that is no longer mounted leaves as
        // every layer does, by its exit.
        if !stage.up && (motion.is_reduced() || stage.going_since != gone) {
            stage.shows = None;
        }
        if let Some(shows) = wanted
            && stage
                .shows
                .as_ref()
                .is_none_or(|on| on.key() == shows.key())
        {
            if !stage.up {
                self.going.cancel();
                self.open.set(true);
                (stage.up, stage.by_key) = (true, by_key);
                stage.volume = Volume::default();
            }
            if shows.starts_anew(stage.shows.as_ref()) {
                self.list.scroll().set_scroll(0.0, 0.0);
            }
            stage.shows = Some(shows);
        }
        stage.clone()
    }

    /// What the sheet holds, which scrolls where it is higher than its place.
    fn content(
        &self,
        tokens: &Tokens,
        (frame, window): (&Frame, &WindowHandle),
        navigation: &Navigation,
        (shows, stage): (&Shows, &Stage),
    ) -> Element {
        let model = navigation.model();
        let content = match shows {
            // Its search stays where it is, and the emoji under it scroll.
            Shows::Emoji(_) => {
                return emoji_sheet(tokens, frame, model, &self.list, MAX_WIDTH);
            }
            Shows::Message(entry, moderates) => {
                message_sheet(tokens, frame, model, entry, *moderates)
            }
            Shows::Question(confirm) => asks(tokens, frame, model, confirm),
            Shows::NewCode(_, Some(list)) => {
                let chosen = &self.targets.chosen;
                join_code::choice(tokens, frame, model, list, (&self.list, chosen))
            }
            Shows::NewCode(code, None) => {
                join_code::draft(tokens, frame, navigation, code, &self.targets)
            }
            Shows::Code(code) => join_code::made(tokens, frame, model, code),
            Shows::PartyMenu(party) => party_menu(tokens, frame, model, party),
            Shows::ListedParty(party) => listed_party(tokens, frame, model, party),
            Shows::Member(shown) => {
                let volume = (&stage.volume, stage.up);
                member_sheet(tokens, frame, model, window, shown, volume)
            }
            Shows::Phrase(words) => phrase_sheet(tokens, frame, model, words),
        };
        let content = hides_bar(self.list.scrolls(tokens, content));
        content.max_height(frame.sheet()).into()
    }
}

/// `scrolls` without its bar: the toolkit paints it where the sheet was laid
/// out, at the top of the window, and not where it was moved to.
pub(super) fn hides_bar(scrolls: ScrollVertical) -> ScrollVertical {
    scrolls.scrollbar(no_bar())
}

fn style(tokens: &Tokens) -> SheetStyle {
    SheetStyle {
        background: tokens.menu.opaque().fill_bottom,
        glass: None,
        corner_radius: RADIUS_SHEET,
        backdrop: tokens.scrim,
        dim: 1.0,
        grabber_color: tokens.text_muted,
        grabber_width: GRABBER.0,
        grabber_height: GRABBER.1,
        grabber_top: GRABBER_TOP,
        top_margin: Frame::OVER_SHEET,
        max_width: MAX_WIDTH,
        duration: tokens.motion.carried(),
        ..SheetStyle::default()
    }
}
