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
//!   into it. [`viewer`]: a picture of a message at its full size, over it.
//! - [`stage`], [`tiles`]: the streams and the people of the room, which
//!   [`own_room`] finds in the state, and [`controls`], which stand under
//!   them in the place of the strip.
//! - [`filled`], [`speaker`]: a stream that has the phone for itself.
//!   [`turning`] says when a phone that is turned gives it that.
//!   [`over_picture`], [`camera_inset`]: what lies on a picture, there and on
//!   the stage. [`parts`]: that it goes by itself, over a stream and in the
//!   viewer.
//! - [`members`]: the people of the party, which [`held_rows`] keeps in
//!   place while others come and go, and [`member`], the sheet of one.
//! - [`you`]: the user, and their pages, which [`own_pages`] lists.
//! - [`panel`], [`rows`], [`setting_rows`], [`long_list`]: what that is made
//!   from.
//! - [`whole`]: the pages that have the window for themselves: [`joining`],
//!   [`party_key`], [`first_start`], [`phrase`], [`picture`]. They are laid
//!   out by [`whole_page`], with [`slider`]. [`just_came`] keeps the second
//!   tap of two from what came to the front between them, and [`looked_at`]
//!   keeps a key from being agreed to that nobody saw.
//! - [`tabs`], [`voice_strip`]: the two bars at the lower edge.
//!   [`voice_notice`]: what they and the controls say of the way into a room,
//!   and to who is not heard.
//! - [`sheets`], [`notices`]: what lies over the pages. [`shows`] says what
//!   a sheet shows.
//! - [`question`], [`party_menu`], [`join_code`]: what the sheets show, made
//!   from [`sheet_parts`] and [`field`].
//! - [`buttons`]: the shapes of button they all have. [`waits`]: how a page
//!   says that something lasts.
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
mod first_start;
mod frame;
mod held_rows;
mod join_code;
mod joining;
mod just_came;
mod long_list;
mod looked_at;
mod member;
mod members;
mod navigation;
mod no_room;
mod notices;
mod over_picture;
mod own_pages;
mod own_room;
mod pages;
mod panel;
mod parties;
mod parts;
mod party;
mod party_key;
mod party_menu;
mod phrase;
mod picture;
mod places;
mod question;
mod ring;
mod room;
mod rows;
mod setting_rows;
mod sheet_parts;
mod sheets;
mod shows;
mod slider;
mod speaker;
mod stage;
mod tabs;
mod tiles;
mod turning;
mod viewer;
mod voice_notice;
mod voice_strip;
mod waits;
mod whole;
mod whole_page;
mod you;

use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicU32, Ordering},
};

use lurq::{
    app::{
        component::Component,
        ctx::Ctx,
        events::{HistoryEvent, KeyboardEvent, MouseEvent},
        window::Haptic,
    },
    components::{Column, Row, Spacer, Stack, TabOutlet, TabOutletProps},
    node::Element,
};

use self::{
    controls::{Controls, held_line},
    filled::PhoneStream,
    frame::{BAR_HEIGHT, Frame, GAP, MARGIN},
    just_came::{Hearing, JustCame},
    navigation::Navigation,
    notices::Notices,
    own_room::{is_filled, room_shown},
    places::Place,
    sheets::Sheets,
    tabs::TabBar,
    turning::Turning,
    viewer::ViewerLayer,
    voice_notice::OnTheWay,
    voice_strip::VoiceStrip,
    whole::Whole,
};
use super::{
    surface::FILL,
    swapped_as, tokens,
    window_root::{LetGo, WindowLook, backdrop},
};
use crate::{
    theme::{Animated, Enter},
    view_model::ShellModel,
};

/// The application on a phone. Mount it as the root with the window's
/// [`ShellModel`], in an application prepared with
/// [`theme::install_for_phone`](crate::theme::install_for_phone).
pub struct PhoneShell {
    look: WindowLook,
    navigation: Navigation,
    hearing: Hearing,
    ways: Ways,
}

/// How what has the window came to it.
#[derive(Default)]
struct Ways(Mutex<Option<(&'static str, Over, Enter)>>);

/// What has the window.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Over {
    /// The pages with their bars: over them there is nothing.
    Nothing,
    /// A stream alone.
    Stream,
    /// A page of the whole window.
    Page,
    /// The same, before there is anything it could lie over.
    FirstStart,
}

impl Ways {
    /// How `view` comes in over what was there before it: a stream that fills
    /// the phone fades where it is, and so does what is there again once
    /// something that lay over it is gone. The answer is the same until another
    /// view is there.
    fn enter(&self, view: &'static str, over: Over) -> Enter {
        let mut last = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let enter = match *last {
            Some((before, _, enter)) if before == view => enter,
            _ if over == Over::Stream => Enter::Fade,
            Some(_) if matches!(over, Over::Page | Over::FirstStart) => Enter::Page,
            Some((_, Over::Stream | Over::Page, _)) => Enter::Fade,
            _ => Enter::View,
        };
        *last = Some((view, over, enter));
        enter
    }
}

impl Component for PhoneShell {
    type Props = ShellModel;

    fn create(ctx: &mut Ctx) -> Self {
        let navigation = Navigation::new(ctx.props::<ShellModel>().clone(), pages::routes);
        ctx.provide(navigation.clone());
        let hearing = Hearing::new(ctx);
        ctx.provide(hearing.clone());
        Self {
            look: WindowLook::of_phone(),
            navigation,
            hearing,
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

        // A page of the whole window, and a stream on the whole screen, have
        // no tabs and no strip: they take the place of all of it. Behind them
        // the pages are kept as they are, each with its scroll, and are not
        // drawn. Before there is a user there are none.
        let (first_run, whole) = (model.onboarding_shown(), Whole::of(&model));
        let fills = whole.is_none() && is_filled(&model);
        let is_seen = whole.is_none() && !fills;
        let pages = if first_run {
            Element::new()
        } else {
            ctx.mount_keyed_offstage::<Pages>("pages", navigation.clone(), is_seen)
        };
        let (id, over, view): (&'static str, Over, Element) = if let Some(whole) = whole {
            let over = if first_run {
                Over::FirstStart
            } else {
                Over::Page
            };
            (whole.key(), over, whole.mount(ctx, navigation))
        } else if fills {
            let stream = ctx.mount::<PhoneStream>(model.clone());
            ("phone-stream", Over::Stream, stream)
        } else {
            ("phone-frame", Over::Nothing, pages)
        };
        let view = swapped_as(tokens.motion, (id, id), self.ways.enter(id, over), view);
        // The viewer is over the page and under every sheet.
        let view = Stack::new()
            .size(FILL, FILL)
            .child(view)
            .child(ctx.mount_keyed::<ViewerLayer>("viewer", navigation.clone()));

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
            .child(self.hearing.page(view))
            .child(
                Stack::new()
                    .id("phone-sheets")
                    .absolute(0.0, 0.0, 0.0, 0.0)
                    .child(ctx.mount_keyed::<Sheets>("sheets", navigation.clone())),
            )
            // After the sheets: of two layers over the window, the one that
            // comes later is over the other.
            .child(ctx.mount_keyed::<JustCame>("just-came", navigation.clone()))
            .child(ctx.mount_keyed::<Notices>("notices", model.clone()))
            .child(ctx.mount_keyed::<LetGo>("let-go", model))
    }
}

/// The pages, and under them the bars.
struct Pages {
    way: OnTheWay,
}

impl Component for Pages {
    type Props = Navigation;

    fn create(ctx: &mut Ctx) -> Self {
        let way = OnTheWay::new(ctx);
        ctx.provide(way.clone());
        Self { way }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let navigation = ctx.props::<Navigation>().clone();
        let frame = Frame::of(ctx);
        let has_arrived = self.way.follow(&navigation.model().me());
        if has_arrived && navigation.place() == Place::Room {
            ctx.window().haptic(Haptic::Light);
        }
        let tabs = TabOutletProps::new(navigation.tabs().clone());
        let pages = Stack::new()
            .id("phone-pages")
            .width(FILL)
            .flex(1.0)
            .child(ctx.mount::<TabOutlet>(tabs));
        let column = Column::new().key("pages").size(FILL, FILL).child(pages);
        // What leaves over the bars fades where it was, and out of the flow:
        // the page has its place by then.
        let all = Stack::new().size(FILL, FILL).keeps_leaving();
        // The keyboard stands where the bars were.
        if frame.keyboard_up {
            return all.child(column);
        }
        let me = navigation.model().me();
        // In the room itself its controls stand under the page. That may also
        // show no room, or not the one the user talks in, which is then a room
        // of another party.
        let has_controls = navigation.place() == Place::Room && room_shown(&me).is_some();
        let notice = self.way.notice(&me).filter(|_| has_controls);
        let over = notice.as_ref().map(|notice| {
            let tokens = tokens(ctx);
            notice.over_controls(&tokens, &frame)
        });
        let bars = bars(ctx, &navigation, &frame, has_controls, notice.is_some());
        let all = all.child(column.child(bars));
        match over {
            Some(over) => all.child(over),
            None => all,
        }
    }
}

/// The voice strip or the controls, and the tabs: under each other, and beside
/// each other in a window that is low. With `is_noticed` they leave the space
/// over them to what is said there.
fn bars(
    ctx: &mut Ctx,
    navigation: &Navigation,
    frame: &Frame,
    has_controls: bool,
    is_noticed: bool,
) -> Element {
    let tokens = tokens(ctx);
    let me = navigation.model().me();
    let strip = if has_controls {
        Some(ctx.mount_keyed::<Controls>("controls", navigation.clone()))
    } else {
        me.can_leave()
            .then(|| ctx.mount_keyed::<VoiceStrip>("strip", navigation.clone()))
    };
    let mut column = Column::new().spacing(GAP);
    if is_noticed {
        column = column.padding_top(voice_notice::taken(frame));
    } else if let Some(held) = held_line(&tokens, &me).filter(|_| has_controls) {
        column = column.child(held);
    }
    let tabs = ctx.mount_keyed::<TabBar>("tabs", navigation.clone());
    if frame.low {
        let part = |key: &str, share: f32, bar: Element| {
            Stack::new().key(key).flex(share).height(FILL).child(bar)
        };
        let mut row = Row::new()
            .key("bars")
            .width(FILL)
            .height(BAR_HEIGHT)
            .spacing(GAP);
        if let Some(strip) = strip {
            row = row.child(part("strip", frame.beside_tabs(), strip));
        }
        column = column.child(row.child(part("tabs", 1.0, tabs)));
    } else {
        if let Some(strip) = strip {
            column = column.child(strip);
        }
        column = column.child(tabs);
    }
    column
        .id("phone-bottom")
        .width(FILL)
        .padding_left(frame.left + MARGIN)
        .padding_right(frame.right + MARGIN)
        .padding_bottom(frame.under_bars())
        .into()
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
