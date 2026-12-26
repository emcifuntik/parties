//! A stream on the whole screen ([`StreamFullscreen`]): it is all the window
//! draws: no title bar, no lists, no strip. What lies on the
//! picture (who shares it, the bar of controls) fades in when the pointer
//! moves and fades out [`FULLSCREEN_BAR_LINGER`] after it stopped, and the
//! pointer of the mouse is hidden with it; Escape and the button of the
//! bar go back into the window.
//!
//! In the middle of the bar, as high as the bar, is the *cursor parking
//! slot*. A pointer that comes to rest in it ([`PARKING_REST`]) is hidden,
//! and so is everything on the picture, without the long wait; it all comes
//! back when the pointer leaves the slot. A pointer on its way from one end
//! of the bar to the other goes through it and parks nowhere. The slot
//! reaches down to the edge of the screen, so a pointer thrown there lands
//! in it.

use core::time::Duration;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[cfg(doc)]
use lurq::node::CursorIcon;
use lurq::{
    app::{
        component::Component,
        ctx::{Ctx, Timeout},
        events::{KeyboardEvent, MouseEvent},
    },
    components::Stack,
    core::{ElementRef, Signal},
    node::Element,
};

use super::{
    stream_view::{Parking, picture},
    surface::FILL,
    tokens,
};
use crate::view_model::ShellModel;

/// How long what lies on a stream on the whole screen stays after the
/// pointer last moved: who shares it, and the bar of controls.
pub const FULLSCREEN_BAR_LINGER: Duration = Duration::from_secs(3);

/// How long a pointer stands still in the cursor parking slot until it is
/// parked: longer than one that only crosses the slot ever does.
pub const PARKING_REST: Duration = Duration::from_millis(200);

/// The watched stream on the whole screen: all the window draws.
///
/// Mounted by the shell in place of every panel while
/// [`ShellModel::stream_fullscreen`] holds. Who shares the stream and the
/// bar of controls are there when it opens, fade in whenever the pointer
/// moves, and fade out [`FULLSCREEN_BAR_LINGER`] after it stopped, or
/// [`PARKING_REST`] after it stopped in the cursor parking slot. Tab brings them
/// back as well, with the keyboard on the first of them, and they stay for
/// as long as it is among them. Escape goes
/// back into the window, unless a dialog or a list is open over the
/// stream, which takes the key first.
///
/// The pointer of the mouse goes with them: it is hidden while nothing
/// lies on the picture and the pointer is over it ([`CursorIcon::None`]),
/// and shown again by whatever brings the controls back. Over another
/// window, a dialog over the stream, and once the stream left the whole
/// screen the pointer shows as ever.
pub(crate) struct StreamFullscreen {
    model: ShellModel,
    /// Whether what lies on the picture is shown.
    overlays: Signal<bool>,
    /// Hides it again.
    hide: Timeout,
    /// The pointer is in the cursor parking slot.
    in_slot: Arc<AtomicBool>,
    /// Parks a pointer that stands still in the slot.
    park: Timeout,
    /// It came to rest there.
    parked: Arc<AtomicBool>,
    /// Where the pointer last was.
    pointer: Arc<PointerPlace>,
    /// The bar of controls.
    bar: ElementRef,
    /// Tab brought the bar back, and the next render, which draws it, gives
    /// it the keyboard.
    enters: Arc<AtomicBool>,
    /// The keyboard is in the bar, which stays for as long as it is.
    keyboard: Arc<AtomicBool>,
}

/// Where the pointer of the mouse last was over the stream.
#[derive(Default)]
struct PointerPlace(std::sync::Mutex<Option<(f32, f32)>>);

impl PointerPlace {
    /// Whether the pointer is somewhere else than at the last report. A
    /// window is told that the pointer moved when nothing did (what is
    /// under it changed, another window went away): that brings nothing
    /// back.
    fn moved_to(&self, place: (f32, f32)) -> bool {
        let mut last = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let moved = *last != Some(place);
        *last = Some(place);
        moved
    }
}

impl Component for StreamFullscreen {
    type Props = ShellModel;

    fn create(ctx: &mut Ctx) -> Self {
        let model = ctx.props::<ShellModel>().clone();
        let overlays = ctx.signal(true);
        let parked = Arc::new(AtomicBool::new(false));
        let hide = ctx.create_timeout(FULLSCREEN_BAR_LINGER, {
            let overlays = overlays.clone();
            move || overlays.set(false)
        });
        let park = ctx.create_timeout(PARKING_REST, {
            let (overlays, hide) = (overlays.clone(), hide.clone());
            let parked = Arc::clone(&parked);
            move || {
                parked.store(true, Ordering::Release);
                hide.cancel();
                overlays.set(false);
            }
        });
        // They are there when the stream opens, to say how to get back.
        hide.start();
        Self {
            model,
            overlays,
            hide,
            in_slot: Arc::default(),
            park,
            parked,
            pointer: Arc::default(),
            bar: ElementRef::new(),
            enters: Arc::default(),
            keyboard: Arc::default(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = self.model.clone();
        let window = {
            let window = ctx.window();
            (window.logical_width(), window.logical_height())
        };
        let me = model.me();
        let rooms = model.voice_rooms();
        let room = me
            .room_here()
            .and_then(|own| rooms.iter().find(|room| room.id == own.id));
        let watched = model.stream_view().and_then(|view| {
            room?
                .streams
                .iter()
                .find(|stream| stream.owner == view.owner && stream.source == view.source)
                .map(|stream| (stream, view))
        });
        let linger = {
            let (hide, keyboard) = (self.hide.clone(), Arc::clone(&self.keyboard));
            move || {
                if !keyboard.load(Ordering::Acquire) {
                    hide.restart();
                }
            }
        };
        let parking = Parking {
            enter: Arc::new({
                let (in_slot, park) = (Arc::clone(&self.in_slot), self.park.clone());
                move || {
                    in_slot.store(true, Ordering::Release);
                    park.restart();
                }
            }),
            leave: Arc::new({
                let (overlays, linger) = (self.overlays.clone(), linger.clone());
                let (in_slot, park) = (Arc::clone(&self.in_slot), self.park.clone());
                let parked = Arc::clone(&self.parked);
                move || {
                    in_slot.store(false, Ordering::Release);
                    park.cancel();
                    if parked.swap(false, Ordering::AcqRel) {
                        overlays.set(true);
                        linger();
                    }
                }
            }),
            bar: self.bar.clone(),
            keyboard: Arc::new({
                let (hide, keyboard) = (self.hide.clone(), Arc::clone(&self.keyboard));
                move |here| {
                    keyboard.store(here, Ordering::Release);
                    if here {
                        hide.cancel();
                    } else {
                        hide.restart();
                    }
                }
            }),
        };
        let shown = self.overlays.get();
        if shown && self.enters.swap(false, Ordering::AcqRel) {
            ctx.focus_handle().focus_visible(&self.bar);
        }
        let stage = match (room, watched) {
            (Some(room), Some((stream, view))) => {
                let owner = room
                    .members
                    .iter()
                    .find(|member| member.user == stream.owner);
                picture(
                    &tokens,
                    &model,
                    stream,
                    owner,
                    &view,
                    (shown, Some(&parking), window),
                )
            }
            // Between two updates of the state there is nothing to draw.
            _ => Stack::new().id("stream-view").background(tokens.well.fill),
        };
        let overlays = self.overlays.clone();
        let (parked, pointer) = (Arc::clone(&self.parked), Arc::clone(&self.pointer));
        let (in_slot, park) = (Arc::clone(&self.in_slot), self.park.clone());
        let (key_overlays, enters) = (self.overlays.clone(), Arc::clone(&self.enters));
        stage
            .width(FILL)
            .height(FILL)
            .on_key_down(move |event: KeyboardEvent| {
                if event.key == "Tab" && !key_overlays.get_untracked() {
                    event.prevent_default();
                    enters.store(true, Ordering::Release);
                    key_overlays.set(true);
                }
            })
            .on_mouse_move(move |event: MouseEvent| {
                // A parked pointer brings nothing back until it leaves
                // its slot, and neither does one that did not move.
                if !pointer.moved_to((event.x, event.y)) || parked.load(Ordering::Acquire) {
                    return;
                }
                if !overlays.get_untracked() {
                    overlays.set(true);
                }
                linger();
                if in_slot.load(Ordering::Acquire) {
                    park.restart();
                }
            })
    }
}
