//! The window of a stream that was popped out: the stream alone, with
//! nothing around it.
//!
//! [`PopOut`] is the root of that window. It draws the picture of the
//! stream on show (`stream_picture`) and nothing of the room: no camera
//! in a corner, no strip of people, no bar. Two controls are there while
//! the pointer is over the window, and leave when it leaves: one puts the
//! stream back into the main window ([`Command::ReturnStream`]), one
//! closes it ([`Command::CloseStream`]). The picture moves the window
//! when it is dragged, and the edges change its size.
//!
//! The window is the toolkit's and the system's; what is decided here needs
//! neither and is the model's: the stream is in its own window for as long
//! as the state says so ([`StreamView::popped_out`]). When it no longer
//! does (the stream ended, the room was left, the user put it back or
//! closed it) the component closes its window. It remembers where the
//! window is ([`ShellModel::set_pop_out_place`]) and keeps it in the shape
//! of its picture when that shape changes ([`PopOutPlace::fitted`]).
//!
//! Two things the toolkit cannot do are the platform shell's
//! ([`PopOutProps::settle`]): keeping the window above the others, and
//! keeping its proportions while an edge is dragged.

use core::time::Duration;
use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicU32, Ordering},
};

use lurq::{
    app::{
        component::Component,
        ctx::{Ctx, Timeout},
        events::{MouseButton, MouseEvent},
        window::{WindowHandle, WindowResizeDirection},
    },
    components::{Row, Stack},
    core::Signal,
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element, color::Color},
};

use super::{
    icon::{Icon, icon},
    shell::PictureDriver,
    stream_view::{problem, stream_picture},
    surface::{FILL, surfaced},
    swallow_press,
};
use crate::{
    commands::Command,
    model::{Edge, PopOutPlace, Proportions, RoomStream, StreamView},
    theme::{Animated, Enter, Exit, Motion, Surface, Tokens, tokens::RADIUS_CONTROL},
    view_model::ShellModel,
};

/// The title of the window: what the taskbar shows, and what the platform
/// shell finds the window by. Never the title of the main window.
pub const TITLE: &str = "Parties stream";

/// How wide the zone along each edge is that changes the size of the
/// window, in logical pixels; a corner is a square of twice that.
const EDGE: f32 = 6.0;
/// Side of a control, and its distance from the edges of the window.
const CONTROL: f32 = 30.0;
const CONTROL_INSET: f32 = 10.0;

/// How often the platform shell is asked to take the window in hand
/// until it has found it, and how many times at most: two seconds.
const SETTLE_EVERY: Duration = Duration::from_millis(50);
const SETTLE_TRIES: u32 = 40;

/// Takes the window in hand, as only the platform can: keeps it above the
/// other windows, and in `Proportions` while one of its edges is dragged.
/// Called on the window's thread once the window is open, and again when
/// the proportions of the picture change. `false` when the platform has
/// not found the window yet: it is then asked again, a few times.
pub type Settle = Arc<dyn Fn(Proportions) -> bool + Send + Sync>;

/// What the window of a popped-out stream is mounted with.
#[derive(Clone)]
pub struct PopOutProps {
    /// The state of the main window: the stream on show is the stream this
    /// window draws.
    pub model: ShellModel,
    /// The platform's part; without it the window is an ordinary one, and
    /// a drag of an edge gives the picture bars.
    pub settle: Option<Settle>,
}

impl PopOutProps {
    /// A window on `model` that the platform does nothing for: what a
    /// fixture and a test mount.
    pub fn plain(model: ShellModel) -> Self {
        Self {
            model,
            settle: None,
        }
    }
}

/// The window is mounted once: its properties are the same for as long as
/// it lives.
impl PartialEq for PopOutProps {
    fn eq(&self, other: &Self) -> bool {
        self.model == other.model
            && match (&self.settle, &other.settle) {
                (Some(mine), Some(theirs)) => Arc::ptr_eq(mine, theirs),
                (None, None) => true,
                _ => false,
            }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Shows or hides the controls.
fn show_controls(controls: &Signal<bool>, on: bool) {
    if controls.get_untracked() != on {
        controls.set(on);
    }
}

/// The root of the window of a popped-out stream.
pub struct PopOut {
    /// Whether the two controls are shown: the pointer is over the window.
    controls: Signal<bool>,
    /// The proportions the window was last brought into.
    fitted: Arc<Mutex<Option<Proportions>>>,
    /// Asks the platform to take the window in hand.
    settle: Timeout,
    /// How many times it may still be asked; 0 once it has, and while
    /// there is nothing to ask.
    settle_tries: Arc<AtomicU32>,
    /// Counts the asking, so that the window is drawn again and asks
    /// once more while tries are left.
    settle_asked: Signal<u32>,
    /// Where the window was sent when it opened, until it got there: its
    /// place is not remembered before, since the system opens a window
    /// where it likes first.
    sent: Mutex<Option<Sent>>,
}

/// A window on its way to the place it was sent to.
#[derive(Clone, Copy)]
struct Sent {
    /// Where it was sent.
    to: (i32, i32),
    /// Where the system opened it, once that was seen.
    opened_at: Option<(i32, i32)>,
}

impl Component for PopOut {
    type Props = PopOutProps;

    fn create(ctx: &mut Ctx) -> Self {
        let props = ctx.props::<PopOutProps>().clone();
        let controls = ctx.signal(false);
        let fitted: Arc<Mutex<Option<Proportions>>> = Arc::default();
        let settle_tries = Arc::new(AtomicU32::new(0));
        let settle_asked = ctx.signal(0_u32);
        let settle = ctx.create_timeout(SETTLE_EVERY, {
            let (fitted, tries, asked) = (
                Arc::clone(&fitted),
                Arc::clone(&settle_tries),
                settle_asked.clone(),
            );
            let settle = props.settle.clone();
            move || {
                let left = tries.load(Ordering::Acquire);
                let (Some(settle), Some(proportions), true) = (&settle, *lock(&fitted), left > 0)
                else {
                    return;
                };
                tries.store(
                    if settle(proportions) { 0 } else { left - 1 },
                    Ordering::Release,
                );
                asked.set(asked.get_untracked().wrapping_add(1));
            }
        });

        let window = ctx.window();
        // The system or the user closes the window (Alt+F4, the taskbar):
        // that is the control that closes the stream. The request itself
        // is dropped, which keeps the window; it goes when the state says
        // that the stream is no longer here.
        window.on_close_requested({
            let model = props.model.clone();
            move |_request| model.dispatch(Command::CloseStream)
        });
        // A new window opens where the last one was.
        let sent = props.model.pop_out_place().map(|place| Sent {
            to: (place.x, place.y),
            opened_at: None,
        });
        if let Some(sent) = sent {
            window.move_to(sent.to.0, sent.to.1);
        }
        window.set_rounded_corners(true);
        Self {
            controls,
            fitted,
            settle,
            settle_tries,
            settle_asked,
            sent: Mutex::new(sent),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let props = ctx.props::<PopOutProps>().clone();
        let model = props.model;
        // This window has its own tree: the light becomes colours here as
        // in the shell.
        let tokens = Tokens::for_light(model.light());
        let tokens = if model.backdrop_blur() {
            tokens
        } else {
            tokens.without_backdrop_blur()
        };
        // And how much it moves, as in the shell.
        let tokens = tokens.with_motion(Motion::reduced_if(
            ctx.reduced_motion() || model.reduce_motion(),
        ));
        ctx.provide_if_changed(tokens);
        let window = ctx.window();

        let rooms = model.voice_rooms();
        let watched = model
            .stream_view()
            .filter(|view| view.popped_out)
            .and_then(|view| {
                let me = model.me();
                let own = me.room_here()?;
                let stream = rooms
                    .iter()
                    .find(|room| room.id == own.id)?
                    .streams
                    .iter()
                    .find(|stream| stream.owner == view.owner && stream.source == view.source)?
                    .clone();
                Some((stream, view))
            });
        let Some((stream, view)) = watched else {
            // The stream ended, the room was left, or the user put the
            // stream back or closed it: the window goes with it. What is
            // drawn until the toolkit has closed it is marked as closed.
            window.close();
            return Stack::new()
                .id("pop-out")
                .class("closed")
                .width(FILL)
                .height(FILL)
                .background(tokens.well.fill);
        };

        self.keep_place(&model, &window);
        self.keep_shape(&model, &window, &stream, props.settle.is_some());

        let (width, height) = (window.logical_width(), window.logical_height());
        let mut root = Stack::new()
            .id("pop-out")
            .width(FILL)
            .height(FILL)
            .background(tokens.well.fill)
            .clip()
            // The controls fade as they come and go.
            .keeps_leaving()
            .cursor(CursorIcon::Move)
            // The picture is what the window is moved by.
            .on_mouse_down({
                let window = window.clone();
                move |event: MouseEvent| {
                    if event.button == MouseButton::Left {
                        window.start_drag();
                        event.prevent_default();
                    }
                }
            })
            // The controls are there for as long as the pointer is over
            // the window. A move counts as well as the entering: a window
            // that opens under the pointer is never entered.
            .on_mouse_enter({
                let controls = self.controls.clone();
                move || show_controls(&controls, true)
            })
            .on_mouse_move({
                let controls = self.controls.clone();
                move |_: MouseEvent| show_controls(&controls, true)
            })
            .on_mouse_leave({
                let controls = self.controls.clone();
                move || show_controls(&controls, false)
            });
        root = root.child(content(&tokens, &model, &stream, &view));
        // This window has its own tree: what draws it when its picture
        // got new pixels is mounted here as in the shell.
        root = root.child(ctx.mount::<PictureDriver>(model.clone()));
        for zone in resize_zones(&window, width, height) {
            root = root.child(zone);
        }
        if self.controls.get() {
            root = root.child(controls(&tokens, &model, width));
        }
        root
    }
}

impl PopOut {
    /// Remembers where the window is, for the next one to open there: from
    /// the moment it was seen where it was sent.
    fn keep_place(&self, model: &ShellModel, window: &WindowHandle) {
        let info = window.info();
        // Before the system has made the window it is nowhere, and a
        // window that is minimised says nothing of where it is.
        if info.is_minimized || info.resolved_width < 1.0 || info.resolved_height < 1.0 {
            return;
        }
        {
            let mut sent = lock(&self.sent);
            if let Some(on_its_way) = &mut *sent {
                let opened_at = *on_its_way.opened_at.get_or_insert(info.position());
                // Still where the system opened it, and that is not where
                // it was sent: the move has not happened yet.
                if info.position() != on_its_way.to && info.position() == opened_at {
                    return;
                }
                *sent = None;
            }
        }
        // A window nobody placed (a fixture draws this component in a
        // window of its own making) has no place to remember.
        if model.pop_out_place().is_none() {
            return;
        }
        model.set_pop_out_place(PopOutPlace {
            x: info.x,
            y: info.y,
            width: info.resolved_width.round() as u32,
            height: info.resolved_height.round() as u32,
        });
    }

    /// Brings the window into the proportions of its picture when they are
    /// other than the ones it was last brought into: when it opens, and
    /// when the stream changes its size. A drag of an edge is kept in
    /// proportion by the platform, which is told the proportions here.
    fn keep_shape(
        &self,
        model: &ShellModel,
        window: &WindowHandle,
        stream: &RoomStream,
        settles: bool,
    ) {
        let info = window.info();
        let (width, height) = (
            info.resolved_width.round().max(0.0) as u32,
            info.resolved_height.round().max(0.0) as u32,
        );
        // Before the system has made the window there is nothing to bring
        // into shape; this is drawn again when it has a size.
        if width == 0 || height == 0 {
            return;
        }
        let proportions = model
            .stream_surface(stream.owner, stream.source)
            .map_or_else(Proportions::default, |image| {
                Proportions::of(image.width(), image.height())
            });
        let changed = {
            let mut fitted = lock(&self.fitted);
            let changed = *fitted != Some(proportions);
            *fitted = Some(proportions);
            changed
        };
        if changed {
            if !proportions.fits(width, height) {
                let fitted = PopOutPlace {
                    x: info.x,
                    y: info.y,
                    width,
                    height,
                }
                .fitted(proportions);
                window.resize(fitted.width, fitted.height);
            }
            if settles {
                self.settle_tries.store(SETTLE_TRIES, Ordering::Release);
            }
        }
        // Read so that an asking that did not find the window draws this
        // again, which asks once more.
        let _ = self.settle_asked.get();
        if self.settle_tries.load(Ordering::Acquire) > 0 && !self.settle.is_active() {
            self.settle.start();
        }
    }
}

/// The picture of the stream, or the line that says why it has none.
fn content(tokens: &Tokens, model: &ShellModel, stream: &RoomStream, view: &StreamView) -> Element {
    if !view.problem.is_empty() {
        return problem(tokens, &view.problem).into();
    }
    match stream_picture(model, stream) {
        Some(picture) => Stack::new()
            .id("pop-out-picture")
            .width(FILL)
            .height(FILL)
            // The window is moved by what is under the pointer: the picture
            // lets the press through to the window.
            .pointer_events_none()
            .child(picture)
            .into(),
        None => Stack::new().width(FILL).height(FILL).into(),
    }
}

/// The two controls, at the top right: back into the main window, and
/// close.
fn controls(tokens: &Tokens, model: &ShellModel, width: f32) -> Row {
    let button = |id: &'static str, glyph: Icon, command: Command| {
        let hover = tokens.control_hover.fill;
        surfaced!(
            Row::new()
                .id(id)
                .size(CONTROL, CONTROL)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .cursor(CursorIcon::Pointer)
                .pressable()
                .hover_tint(hover)
                // A press on a control does not move the window.
                .on_mouse_down(swallow_press)
                .on_click(model.command(command))
                .child(icon(glyph, 15.0, tokens.text)),
            Surface {
                radius: RADIUS_CONTROL,
                ..tokens.overlay_panel
            }
        )
    };
    let wide = CONTROL * 2.0 + 6.0;
    Row::new()
        .id("pop-out-controls")
        .absolute(
            (width - wide - CONTROL_INSET).max(0.0),
            CONTROL_INSET,
            wide,
            CONTROL,
        )
        .spacing(6.0)
        .entering(tokens.motion, Enter::Fade)
        .leaving(tokens.motion, Exit::Fade)
        .child(button("pop-out-return", Icon::PopIn, Command::ReturnStream))
        .child(button("pop-out-close", Icon::Close, Command::CloseStream))
}

/// What a drag of each edge of the window is to the toolkit.
const fn direction(edge: Edge) -> WindowResizeDirection {
    match edge {
        Edge::Left => WindowResizeDirection::West,
        Edge::Right => WindowResizeDirection::East,
        Edge::Top => WindowResizeDirection::North,
        Edge::Bottom => WindowResizeDirection::South,
        Edge::TopLeft => WindowResizeDirection::NorthWest,
        Edge::TopRight => WindowResizeDirection::NorthEast,
        Edge::BottomLeft => WindowResizeDirection::SouthWest,
        Edge::BottomRight => WindowResizeDirection::SouthEast,
    }
}

const fn cursor(edge: Edge) -> CursorIcon {
    match edge {
        Edge::Left => CursorIcon::WResize,
        Edge::Right => CursorIcon::EResize,
        Edge::Top => CursorIcon::NResize,
        Edge::Bottom => CursorIcon::SResize,
        Edge::TopLeft => CursorIcon::NwResize,
        Edge::TopRight => CursorIcon::NeResize,
        Edge::BottomLeft => CursorIcon::SwResize,
        Edge::BottomRight => CursorIcon::SeResize,
    }
}

/// The zones along the edges and in the corners of a window of `width` by
/// `height` that change its size: a press starts the system's own resize,
/// which the platform keeps in proportion.
fn resize_zones(window: &WindowHandle, width: f32, height: f32) -> Vec<Element> {
    let corner = EDGE * 2.0;
    let along = |length: f32| (length - corner * 2.0).max(0.0);
    Edge::ALL
        .into_iter()
        .map(|edge| {
            let (x, y, wide, high) = match edge {
                Edge::Left => (0.0, corner, EDGE, along(height)),
                Edge::Right => (width - EDGE, corner, EDGE, along(height)),
                Edge::Top => (corner, 0.0, along(width), EDGE),
                Edge::Bottom => (corner, height - EDGE, along(width), EDGE),
                Edge::TopLeft => (0.0, 0.0, corner, corner),
                Edge::TopRight => (width - corner, 0.0, corner, corner),
                Edge::BottomLeft => (0.0, height - corner, corner, corner),
                Edge::BottomRight => (width - corner, height - corner, corner, corner),
            };
            let window = window.clone();
            Row::new()
                .id(format!("pop-out-edge-{edge:?}").to_lowercase())
                .absolute(x.max(0.0), y.max(0.0), wide, high)
                .background(Color::new(0, 0, 0, 0))
                .cursor(cursor(edge))
                .on_mouse_down(move |event: MouseEvent| {
                    if event.button == MouseButton::Left {
                        window.start_resize(direction(edge));
                        event.prevent_default();
                        event.stop_immediate_propagation();
                    }
                })
                .into()
        })
        .collect()
}
