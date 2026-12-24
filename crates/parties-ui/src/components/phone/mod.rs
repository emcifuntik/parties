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
//! - [`parties`], [`party`], [`room`], [`no_room`]: what the pages show, and
//!   [`connection_lost`], which stands over those of a lost party.
//! - [`chat`]: the channels, a channel with its messages and what is written
//!   into it, and an image of a message that has the phone for itself.
//! - [`stage`], [`tiles`]: the streams and the people of the room, which
//!   [`own_room`] finds in the state, and [`controls`], which stand under
//!   them in the place of the strip.
//! - [`filled`], [`speaker`]: a stream that has the phone for itself.
//!   [`turning`] says when a phone that is turned gives it that.
//!   [`over_picture`], [`camera_inset`]: what lies on a picture, there and on
//!   the stage. [`parts`]: that it goes by itself, over a stream and an image.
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
mod camera_inset;
mod chat;
mod connection_lost;
mod controls;
mod field;
mod filled;
mod frame;
mod join_code;
mod long_list;
mod navigation;
mod no_room;
mod notices;
mod over_picture;
mod own_room;
mod pages;
mod panel;
mod parties;
mod parts;
mod party;
mod party_menu;
mod places;
mod question;
mod room;
mod rows;
mod sheet_parts;
mod sheets;
mod shows;
mod speaker;
mod stage;
mod tabs;
mod tiles;
mod turning;
mod voice_strip;

use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicU32, Ordering},
};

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
    chat::{FilledImage, ShownImage},
    controls::{Controls, held_line},
    filled::PhoneStream,
    frame::{BAR_HEIGHT, Frame, GAP, MARGIN},
    navigation::Navigation,
    notices::Notices,
    own_room::is_filled,
    places::Place,
    sheets::Sheets,
    tabs::TabBar,
    turning::Turning,
    voice_strip::VoiceStrip,
};
use super::{
    surface::FILL,
    swapped_as, tokens,
    window_root::{LetGo, WindowLook, backdrop},
};
use crate::{theme::Enter, view_model::ShellModel};

/// The application on a phone. Mount it as the root with the window's
/// [`ShellModel`], in an application prepared with
/// [`theme::install_for_phone`](crate::theme::install_for_phone).
pub struct PhoneShell {
    look: WindowLook,
    navigation: Navigation,
    ways: Ways,
}

/// How what has the window came to it.
#[derive(Default)]
struct Ways(Mutex<Option<(&'static str, Enter)>>);

impl Ways {
    /// How `view` comes in over what was there before it: a stream or an image
    /// that fills the phone, or goes back to its page, fades where it is. The answer is
    /// the same until another view is there.
    fn enter(&self, view: &'static str) -> Enter {
        let mut last = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let enter = match *last {
            Some((before, enter)) if before == view => enter,
            Some((STREAM | IMAGE, _)) => Enter::Fade,
            _ if view == STREAM || view == IMAGE => Enter::Fade,
            _ => Enter::View,
        };
        *last = Some((view, enter));
        enter
    }
}

/// The keys of the views that are a stream or an image alone.
const STREAM: &str = "stream";
const IMAGE: &str = "image";

impl Component for PhoneShell {
    type Props = ShellModel;

    fn create(ctx: &mut Ctx) -> Self {
        let navigation = Navigation::new(ctx.props::<ShellModel>().clone(), pages::routes);
        ctx.provide(navigation.clone());
        Self {
            look: WindowLook::new(),
            navigation,
            ways: Ways::default(),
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

        // The first run and a stream or an image on the whole screen have no
        // tabs and no strip: they take the place of all of it. Behind a
        // picture the pages are kept as they are, each with its scroll, and
        // are not drawn.
        let (first_run, fills) = (model.onboarding_shown(), is_filled(&model));
        let has_image = !fills && ShownImage::of(navigation).is_some();
        let pages = if first_run {
            Element::new()
        } else {
            ctx.mount_keyed_offstage::<Pages>("pages", navigation.clone(), !fills && !has_image)
        };
        let (key, id, view): (&'static str, &str, Element) = if first_run {
            ("first-run", "phone-onboarding", whole_window())
        } else if fills {
            let stream = ctx.mount::<PhoneStream>(model.clone());
            (STREAM, "phone-stream", stream)
        } else if has_image {
            let image = ctx.mount::<FilledImage>(navigation.clone());
            (IMAGE, "phone-image", image)
        } else {
            ("frame", "phone-frame", pages)
        };
        let view = swapped_as(tokens.motion, (key, id), self.ways.enter(key), view);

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

/// The pages, and under them the bars.
struct Pages;

impl Component for Pages {
    type Props = Navigation;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let navigation = ctx.props::<Navigation>().clone();
        let frame = Frame::of(ctx);
        let tabs = TabOutletProps::new(navigation.tabs().clone());
        let pages = Stack::new()
            .id("phone-pages")
            .width(FILL)
            .flex(1.0)
            .child(ctx.mount::<TabOutlet>(tabs));
        let column = Column::new().size(FILL, FILL).child(pages);
        // The keyboard stands where the bars were.
        if frame.keyboard_up {
            return column;
        }
        column.child(bars(ctx, &navigation, &frame))
    }
}

/// The voice strip and the tabs: under each other, and beside each other
/// in a window that is low.
fn bars(ctx: &mut Ctx, navigation: &Navigation, frame: &Frame) -> Element {
    let tokens = tokens(ctx);
    // In the room itself its controls stand here. The page of the room may
    // also show no room, or not the one the user talks in, which is then
    // a room of another party.
    let me = navigation.model().me();
    let has_controls = navigation.place() == Place::Room && me.room_here().is_some();
    let strip = if has_controls {
        Some(ctx.mount_keyed::<Controls>("controls", navigation.clone()))
    } else {
        let in_room = me.room.is_some();
        in_room.then(|| ctx.mount_keyed::<VoiceStrip>("strip", navigation.clone()))
    };
    let held = has_controls.then(|| held_line(&tokens, &me)).flatten();
    let tabs = ctx.mount_keyed::<TabBar>("tabs", navigation.clone());
    if frame.low {
        let half =
            |key: &str, bar: Element| Stack::new().key(key).flex(1.0).height(FILL).child(bar);
        let mut row = Row::new()
            .key("bars")
            .width(FILL)
            .height(BAR_HEIGHT)
            .spacing(GAP);
        if let Some(strip) = strip {
            row = row.child(half("strip", strip));
        }
        let mut column = Column::new().spacing(GAP);
        if let Some(held) = held {
            column = column.child(held);
        }
        return column
            .id("phone-bottom")
            .width(FILL)
            .padding_left(frame.left + MARGIN)
            .padding_right(frame.right + MARGIN)
            .padding_bottom(frame.under_bars())
            .child(row.child(half("tabs", tabs)))
            .into();
    }
    let mut column = Column::new().spacing(GAP);
    if let Some(held) = held {
        column = column.child(held);
    }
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
    turning: Turning,
}

impl Component for InStep {
    type Props = Navigation;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            keyboard_away: AtomicU32::new(0),
            turning: Turning::default(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let navigation = ctx.props::<Navigation>().clone();
        let away = navigation.keyboard_away().get();
        if self.keyboard_away.swap(away, Ordering::Relaxed) != away {
            ctx.blur();
        }
        navigation.follow();
        let window = ctx.window();
        let size = (window.logical_width(), window.logical_height());
        self.turning.follow(&navigation, size);
        Spacer::new()
    }
}
