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
//! For the keyboard, once the window has it: Tab brings the controls and
//! goes to the first of them, the arrows move the window, and with Shift
//! they change its size.
//!
//! The window is the toolkit's and the system's; what is decided here needs
//! neither and is the model's: the stream is in its own window for as long
//! as the state says so ([`StreamView::popped_out`]). When it no longer
//! does (the stream ended, the room was left, the user put it back or
//! closed it) the component closes its window. It remembers where the
//! window is ([`ShellModel::set_pop_out_place`]) and keeps it in the shape
//! of its picture when that shape changes ([`PopOutPlace::fitted`]).
//!
//! It opens above the other windows and without the keyboard focus
//! (`window::open_pop_out`); from then on a press on it may give it the
//! focus like any window. One thing the toolkit cannot do is the platform
//! shell's ([`PopOutProps::hold_shape`]): keeping its proportions while an
//! edge is dragged.

use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};

use lurq::{
    app::{
        component::Component,
        ctx::{Ctx, FrameCallback},
        events::{KeyboardEvent, MouseButton, MouseEvent},
        window::{WindowHandle, WindowResizeDirection},
    },
    components::{Row, Stack},
    core::{ElementRef, Signal},
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element, color::Color},
    raw_window_handle::RawWindowHandle,
};

use super::{
    control::{Named, arrow, control},
    icon::{Icon, icon},
    stream_view::{problem, stream_picture},
    surface::{FILL, surfaced},
    swallow_press,
};
use crate::{
    commands::Command,
    model::{Edge, PopOutPlace, Proportions, RoomStream, StreamView},
    msg,
    theme::{Animated, Enter, Exit, Motion, Surface, Tokens, tokens::RADIUS_CONTROL},
    view_model::ShellModel,
};

/// The title of the window: what the taskbar shows.
pub fn title() -> &'static str {
    msg::pop_out_title()
}

/// How wide the zone along each edge is that changes the size of the
/// window, in logical pixels; a corner is a square of twice that.
const EDGE: f32 = 6.0;
/// Side of a control, and its distance from the edges of the window.
const CONTROL: f32 = 30.0;
const CONTROL_INSET: f32 = 10.0;

/// A window as the system knows it: on Windows its `HWND`, as the number it
/// is; on macOS the address of the `NSView` it draws into, to find the
/// window by and not to be followed.
pub type NativeWindow = isize;

/// The system's handle of `window`; `None` before the system has made the
/// window, once it is closed, and on a system whose windows have no such
/// number.
pub(crate) fn native(window: &WindowHandle) -> Option<NativeWindow> {
    number_of(window.raw_window_handle()?)
}

fn number_of(handle: RawWindowHandle) -> Option<NativeWindow> {
    match handle {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        RawWindowHandle::AppKit(handle) => Some(handle.ns_view.as_ptr() as NativeWindow),
        _ => None,
    }
}

/// Keeps the window in `Proportions` while one of its edges is dragged, as
/// only the platform can. Called on the window's thread as the window draws
/// its first frame, and again when the proportions of the picture change.
/// The window is `None` until the system has made it: `false` then, and it
/// is called again in the next frame.
pub type HoldShape = Arc<dyn Fn(Option<NativeWindow>, Proportions) -> bool + Send + Sync>;

/// What the window of a popped-out stream is mounted with.
#[derive(Clone)]
pub struct PopOutProps {
    /// The state of the main window: the stream on show is the stream this
    /// window draws.
    pub model: ShellModel,
    /// The platform's part; without it a drag of an edge gives the picture
    /// bars.
    pub hold_shape: Option<HoldShape>,
}

impl PopOutProps {
    /// A window on `model` that the platform does nothing for: what a
    /// fixture and a test mount.
    pub fn plain(model: ShellModel) -> Self {
        Self {
            model,
            hold_shape: None,
        }
    }
}

/// The window is mounted once: its properties are the same for as long as
/// it lives.
impl PartialEq for PopOutProps {
    fn eq(&self, other: &Self) -> bool {
        self.model == other.model
            && match (&self.hold_shape, &other.hold_shape) {
                (Some(mine), Some(theirs)) => Arc::ptr_eq(mine, theirs),
                (None, None) => true,
                _ => false,
            }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Where `window` is, and how large.
fn place_of(window: &WindowHandle) -> PopOutPlace {
    let info = window.info();
    PopOutPlace {
        x: info.x,
        y: info.y,
        width: info.resolved_width.round().max(0.0) as u32,
        height: info.resolved_height.round().max(0.0) as u32,
    }
}

/// Shows or hides the controls.
fn show_controls(controls: &Signal<bool>, on: bool) {
    if controls.get_untracked() != on {
        controls.set(on);
    }
}

/// The root of the window of a popped-out stream.
pub struct PopOut {
    /// Whether the two controls are shown: the pointer is over the window,
    /// or the keyboard on one of them.
    controls: Signal<bool>,
    /// Where they are.
    bar: ElementRef,
    /// Tab brought them, and the next render, which draws them, gives them
    /// the keyboard.
    enters: Arc<AtomicBool>,
    /// The keyboard is on one of them.
    keyboard: Arc<AtomicBool>,
    /// The proportions the window was last brought into.
    fitted: Arc<Mutex<Option<Proportions>>>,
    /// Tells the platform the proportions, in the next frames until it has
    /// them; `None` without a platform.
    hold: Option<FrameCallback>,
}

impl Component for PopOut {
    type Props = PopOutProps;

    fn create(ctx: &mut Ctx) -> Self {
        let props = ctx.props::<PopOutProps>().clone();
        let controls = ctx.signal(false);
        let fitted: Arc<Mutex<Option<Proportions>>> = Arc::default();
        let window = ctx.window();
        let hold = props.hold_shape.map(|hold_shape| {
            let (fitted, window) = (Arc::clone(&fitted), window.clone());
            // Until there is a picture's shape to hold, and from then on
            // until the platform holds it.
            ctx.on_frame(move |_| {
                let shape = *lock(&fitted);
                shape.is_some_and(|shape| !hold_shape(native(&window), shape))
            })
        });

        // The system or the user closes the window (Alt+F4, the taskbar):
        // that is the control that closes the stream. The request itself
        // is dropped, which keeps the window; it goes when the state says
        // that the stream is no longer here.
        window.on_close_requested({
            let model = props.model.clone();
            move |_request| model.dispatch(Command::CloseStream)
        });
        // It is made as a window that never takes the focus, and the
        // toolkit then shows it without giving it that. From there on a
        // press on it is a press on any window.
        window.set_no_activate(false);
        window.set_rounded_corners(true);
        Self {
            controls,
            bar: ElementRef::new(),
            enters: Arc::default(),
            keyboard: Arc::default(),
            fitted,
            hold,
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
        let tokens = tokens
            .with_motion(Motion::reduced_if(
                ctx.reduced_motion() || model.reduce_motion(),
            ))
            .with_language(model.language());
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
        self.keep_shape(&model, &window, &stream);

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
                let (controls, keyboard) = (self.controls.clone(), Arc::clone(&self.keyboard));
                move || {
                    if !keyboard.load(Ordering::Acquire) {
                        show_controls(&controls, false);
                    }
                }
            })
            .on_key_down({
                let (controls, enters) = (self.controls.clone(), Arc::clone(&self.enters));
                let (window, fitted) = (window.clone(), Arc::clone(&self.fitted));
                move |event: KeyboardEvent| {
                    if event.key == "Tab" && !controls.get_untracked() {
                        event.prevent_default();
                        enters.store(true, Ordering::Release);
                        controls.set(true);
                    } else if let Some(way) = arrow(&event) {
                        event.prevent_default();
                        let shape = lock(&fitted).unwrap_or_default();
                        let place = place_of(&window);
                        if event.shift {
                            let to = place.sized_by_key(way, shape);
                            window.resize(to.width, to.height);
                        } else {
                            let to = place.moved_by_key(way);
                            window.move_to(to.x, to.y);
                        }
                    }
                }
            });
        root = root.child(content(&tokens, &model, &stream, &view));
        for zone in resize_zones(&window, width, height) {
            root = root.child(zone);
        }
        if self.controls.get() {
            if self.enters.swap(false, Ordering::AcqRel) {
                ctx.focus_handle().focus_visible(&self.bar);
            }
            let (came, left) = (Arc::clone(&self.keyboard), Arc::clone(&self.keyboard));
            let shown = self.controls.clone();
            root = root.child(
                controls(&tokens, &model, width)
                    .ref_element(self.bar.clone())
                    .on_focus(move || came.store(true, Ordering::Release))
                    .on_blur(move || {
                        left.store(false, Ordering::Release);
                        show_controls(&shown, false);
                    }),
            );
        }
        root
    }
}

impl PopOut {
    /// Remembers where the window is, for the next one to open there.
    fn keep_place(&self, model: &ShellModel, window: &WindowHandle) {
        let info = window.info();
        // Before the system has made the window it is nowhere, and a
        // window that is minimised says nothing of where it is.
        if info.is_minimized || info.resolved_width < 1.0 || info.resolved_height < 1.0 {
            return;
        }
        // A window nobody placed (a fixture draws this component in a
        // window of its own making) has no place to remember.
        if model.pop_out_place().is_none() {
            return;
        }
        model.set_pop_out_place(place_of(window));
    }

    /// Brings the window into the proportions of its picture when they are
    /// other than the ones it was last brought into: when it opens, and
    /// when the stream changes its size. A drag of an edge is kept in
    /// proportion by the platform, which is told the proportions here.
    fn keep_shape(&self, model: &ShellModel, window: &WindowHandle, stream: &RoomStream) {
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
            if let Some(hold) = &self.hold {
                hold.start();
            }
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
    let button = |id: &'static str, name: &str, glyph: Icon, command: Command| {
        let hover = tokens.control_hover.fill;
        surfaced!(
            control(tokens)
                .id(id)
                .size(CONTROL, CONTROL)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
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
        .named(name)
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
        .child(button(
            "pop-out-return",
            msg::stream_bring_back(),
            Icon::PopIn,
            Command::ReturnStream,
        ))
        .child(button(
            "pop-out-close",
            msg::common_close(),
            Icon::Close,
            Command::CloseStream,
        ))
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

#[cfg(test)]
mod tests {
    use core::num::NonZeroIsize;
    use core::ptr::NonNull;

    use lurq::raw_window_handle::{
        AppKitWindowHandle, RawWindowHandle, Win32WindowHandle, XlibWindowHandle,
    };

    use super::number_of;

    #[test]
    fn a_window_has_the_number_its_system_knows_it_by() {
        let window = NonZeroIsize::new(0x1234).expect("not zero");
        let windows = RawWindowHandle::Win32(Win32WindowHandle::new(window));
        assert_eq!(number_of(windows), Some(0x1234));
        // macOS: the view the window draws into.
        let view = NonNull::from(&windows);
        let macos = RawWindowHandle::AppKit(AppKitWindowHandle::new(view.cast()));
        assert_eq!(number_of(macos), Some(view.as_ptr() as isize));
        // A system the shell does nothing for.
        let other = RawWindowHandle::Xlib(XlibWindowHandle::new(1));
        assert_eq!(number_of(other), None);
    }
}
