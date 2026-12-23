//! The application on a phone: one page at a time, tabs at the lower edge,
//! and sheets in place of dialogs. It is the other root of this crate,
//! beside [`Shell`](super::shell::Shell), on the same
//! [`ShellModel`]: what is shown is the same state, and what the user does
//! is the same commands.
//!
//! - [`frame`]: the room the window has, and the sizes every part shares.
//! - [`places`]: every page, and the table that keeps the phone and the
//!   state in step.
//! - [`navigation`]: where the phone is, and the one "back".
//! - [`pages`]: the heads of the pages and the stacks they lie in.
//! - [`parties`], [`party`], [`no_room`]: what the pages show, and
//!   [`connection_lost`], which stands over those of a lost party.
//! - [`panel`], [`rows`], [`long_list`]: what that is made from.
//! - [`tabs`], [`voice_strip`]: the two bars at the lower edge.
//! - [`sheets`], [`notices`]: what lies over the pages. [`shows`] says what
//!   a sheet shows.
//! - [`question`], [`party_menu`], [`join_code`]: what the sheets show, made
//!   from [`sheet_parts`] and [`field`].
//! - [`buttons`]: the shapes of button they all have.
//!
//! Nothing here knows an operating system. It reads how much of the window
//! is covered and hears an event "back"; both are the toolkit's.

mod buttons;
mod connection_lost;
mod field;
mod frame;
mod join_code;
mod long_list;
mod navigation;
mod no_room;
mod notices;
mod pages;
mod panel;
mod parties;
mod party;
mod party_menu;
mod places;
mod question;
mod rows;
mod sheet_parts;
mod sheets;
mod shows;
mod tabs;
mod voice_strip;

use std::sync::atomic::{AtomicU32, Ordering};

use lurq::{
    app::{
        component::Component,
        ctx::Ctx,
        events::{HistoryEvent, KeyboardEvent, MouseEvent},
    },
    components::{Column, Row, Spacer, Stack, TabOutlet, TabOutletProps},
    node::Element,
};

use self::{
    frame::{BAR_HEIGHT, Frame, GAP, MARGIN},
    navigation::Navigation,
    notices::Notices,
    places::Place,
    sheets::Sheets,
    tabs::TabBar,
    voice_strip::VoiceStrip,
};
use super::{
    surface::FILL,
    swapped_as,
    window_root::{LetGo, WindowLook, backdrop},
};
use crate::{theme::Enter, view_model::ShellModel};

/// The application on a phone. Mount it as the root with the window's
/// [`ShellModel`], in an application prepared with
/// [`theme::install_for_phone`](crate::theme::install_for_phone).
pub struct PhoneShell {
    look: WindowLook,
    navigation: Navigation,
}

impl Component for PhoneShell {
    type Props = ShellModel;

    fn create(ctx: &mut Ctx) -> Self {
        let navigation = Navigation::new(ctx.props::<ShellModel>().clone(), pages::routes);
        ctx.provide(navigation.clone());
        Self {
            look: WindowLook::new(),
            navigation,
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let model = ctx.props::<ShellModel>().clone();
        let navigation = &self.navigation;
        let tokens = self.look.tokens(ctx, &model);
        let frame = Frame::of(ctx);
        navigation.keyboard_is(frame.keyboard_up);
        // First, so that what it moves is drawn in the same pass.
        let steps = ctx.mount::<InStep>(navigation.clone());

        // The first run and a stream on the whole screen have no tabs and no
        // strip: they take the place of all of it.
        let (key, id, view): (&str, &str, Element) = if model.onboarding_shown() {
            ("first-run", "phone-onboarding", whole_window())
        } else if model.stream_fullscreen() {
            ("stream", "phone-stream", whole_window())
        } else {
            ("frame", "phone-frame", self.pages(ctx, &frame))
        };
        let view = swapped_as(tokens.motion, (key, id), Enter::View, view);

        let (keys, back, press) = (navigation.clone(), navigation.clone(), model.clone());
        // What lies over the view has keys: the view mounts more or fewer
        // parts, without the bars while the keyboard is up, and a part
        // without one is told from another by their number.
        Stack::new()
            .id("phone-shell")
            .size(FILL, FILL)
            .on_key_down(move |event: KeyboardEvent| escape(&keys, &event))
            .on_history_back(move |event: HistoryEvent| {
                if !back.back() {
                    event.pass_on();
                }
            })
            .on_mouse_down(move |event: MouseEvent| press.pressed(&event))
            .child(steps)
            .child(backdrop(&tokens.backdrop, frame.width, frame.height))
            .child(view)
            .child(
                Stack::new()
                    .id("phone-sheets")
                    .absolute(0.0, 0.0, 0.0, 0.0)
                    .child(ctx.mount_keyed::<Sheets>("sheets", navigation.clone())),
            )
            // After the sheets: of two layers over the window, the one that
            // comes later is over the other.
            .child(ctx.mount_keyed::<Notices>("notices", model.clone()))
            .child(ctx.mount_keyed::<LetGo>("let-go", model))
    }
}

impl PhoneShell {
    /// The pages, and under them the bars.
    fn pages(&self, ctx: &mut Ctx, frame: &Frame) -> Element {
        let tabs = TabOutletProps::new(self.navigation.tabs().clone());
        let pages = Stack::new()
            .id("phone-pages")
            .width(FILL)
            .flex(1.0)
            .child(ctx.mount::<TabOutlet>(tabs));
        let column = Column::new().size(FILL, FILL).child(pages);
        // The keyboard stands where the bars were.
        if frame.keyboard_up {
            return column.into();
        }
        column.child(self.bars(ctx, frame)).into()
    }

    /// The voice strip and the tabs: under each other, and beside each other
    /// in a window that is low.
    fn bars(&self, ctx: &mut Ctx, frame: &Frame) -> Element {
        // In the room itself its controls stand here. The page of the room may
        // also show no room, or not the one the user talks in, which is then
        // a room of another party.
        let me = self.navigation.model().me();
        let has_controls = self.navigation.place() == Place::Room && me.room_here().is_some();
        let strip = (me.room.is_some() && !has_controls)
            .then(|| ctx.mount::<VoiceStrip>(self.navigation.clone()));
        let tabs = ctx.mount::<TabBar>(self.navigation.clone());
        if frame.low {
            let half = |bar: Element| Stack::new().flex(1.0).height(FILL).child(bar);
            let mut row = Row::new()
                .height(BAR_HEIGHT + frame.under_bars())
                .spacing(GAP);
            if let Some(strip) = strip {
                row = row.child(half(strip));
            }
            return row
                .id("phone-bottom")
                .width(FILL)
                .padding_left(frame.left + MARGIN)
                .padding_right(frame.right + MARGIN)
                .padding_bottom(frame.under_bars())
                .child(half(tabs))
                .into();
        }
        let mut column = Column::new().spacing(GAP);
        if let Some(strip) = strip {
            column = column.child(strip);
        }
        column
            .id("phone-bottom")
            .width(FILL)
            .padding_left(frame.left + MARGIN)
            .padding_right(frame.right + MARGIN)
            .padding_bottom(frame.under_bars())
            .child(tabs)
            .into()
    }
}

/// What has the window for itself.
fn whole_window() -> Element {
    Stack::new().size(FILL, FILL).into()
}

/// Escape is the way back of a keyboard. One that was taken goes no
/// further: no field hears of it, and the toolkit does not act on it.
fn escape(navigation: &Navigation, event: &KeyboardEvent) {
    // A key of an input method's composition is the composition's.
    if event.composing {
        return;
    }
    navigation.model().key_pressed();
    if event.key == "Escape" && navigation.back() {
        event.prevent_default();
        event.stop_propagation();
    }
}

/// Draws nothing: follows the state where it moved without the phone, and
/// lets the keyboard go when "back" sent it away.
struct InStep {
    keyboard_away: AtomicU32,
}

impl Component for InStep {
    type Props = Navigation;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            keyboard_away: AtomicU32::new(0),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let navigation = ctx.props::<Navigation>().clone();
        let away = navigation.keyboard_away().get();
        if self.keyboard_away.swap(away, Ordering::Relaxed) != away {
            ctx.blur();
        }
        navigation.follow();
        Spacer::new()
    }
}
