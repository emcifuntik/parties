//! The viewer: a picture of a message at its full size, over the window.
//!
//! It is a view of its own between the card of a member and the notices,
//! and no dialog: what the window says or asks meanwhile lies over it. A
//! scrim lies behind the title bar, which stays bright and keeps its
//! presses as under a dialog, so that the window can still be moved and
//! closed. Escape leaves it by the one rule of the layers (`model::layer`).
//!
//! While the full picture is on its way the small copy of the message
//! stands in the place it will have. Where that place is: [`stage`].
//!
//! # The keyboard
//!
//! The viewer has the keyboard while it is open. Tab goes round its
//! controls and does not leave it, the arrows go to the picture before and
//! the next one wherever the keyboard is in it. It gives the keyboard back
//! to the picture of the message it was opened from.

mod parts;
mod stage;

use std::{
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use lurq::{
    app::{
        component::Component,
        ctx::{Ctx, FocusHandle, Timeout},
        events::{KeyboardEvent, MouseEvent},
    },
    components::{Button, Column, Rect, Row, Stack},
    core::{ElementRef, Signal},
    layout::{Alignment, layout_kind::Justify},
    node::{Element, HitTestBehavior},
    ui::PictureFit,
};

use self::stage::{BAR, BUTTON, MARGIN, Place, place_of, stage};
use super::{
    control::{HasMenu, Named, Off, is_menu_key},
    icon::Icon,
    layer_host,
    picture::{picture as pictured, pixels},
    picture_menu::{picture_popup, viewer_picture_menu},
    stream_view::bar_button,
    surface::FILL,
    tokens,
};
use crate::{
    commands::Command,
    model::{FullPicture, PictureStep, PictureViewer},
    msg,
    theme::{Animated, Enter, Exit, Tokens, metrics::TITLE_BAR_HEIGHT},
    view_model::{FullPixels, ShellModel},
};

/// How long a picture may take before the viewer says that it is on its
/// way: one the engine still holds shows no flash of it.
const LOADING_AFTER: Duration = Duration::from_millis(200);
/// How far inside the corner of the picture its menu stands that a key
/// opened.
const MENU_INSIDE: f32 = 12.0;
/// How solid an arrow is that has nowhere to go.
const NOWHERE: f32 = 0.45;

/// The layer the viewer lies in. The shell keeps it mounted.
pub(crate) struct ViewerLayer {
    spots: Spots,
    drawn: Mutex<Drawn>,
    /// Counts the pictures that were turned to, the same one again too.
    turn: Arc<AtomicU64>,
    /// The turn that has lasted for [`LOADING_AFTER`].
    late: Signal<u64>,
    wait: Timeout,
}

/// Where the keyboard finds the parts of the viewer.
#[derive(Default)]
struct Spots {
    close: ElementRef,
    previous: ElementRef,
    next: ElementRef,
    /// The button of the card over the picture: asks again, or saves.
    card: ElementRef,
    save: ElementRef,
    picture: ElementRef,
}

/// What the render before this one drew.
#[derive(Default)]
struct Drawn {
    /// The attachment in the viewer; `None` while it was closed.
    attachment: Option<u64>,
    /// The picture that stood there, and whether it was the full one.
    picture: Option<(u64, bool)>,
    /// How that picture came in. It must be told so on every render.
    enter: Option<Enter>,
    /// The card over it had a button.
    card: bool,
}

impl Component for ViewerLayer {
    type Props = ShellModel;

    fn create(ctx: &mut Ctx) -> Self {
        let turn = Arc::new(AtomicU64::new(0));
        let late = ctx.signal(0);
        let wait = ctx.create_timeout(LOADING_AFTER, {
            let (turn, late) = (Arc::clone(&turn), late.clone());
            move || late.set(turn.load(Ordering::Relaxed))
        });
        Self {
            spots: Spots::default(),
            drawn: Mutex::default(),
            turn,
            late,
            wait,
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let mut drawn = self.drawn.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(viewer) = model.picture_viewer() else {
            if core::mem::take(&mut *drawn).attachment.is_some() {
                self.wait.cancel();
                if let Some(picture) = model.picture_to_return_to() {
                    ctx.focus(&picture);
                }
            }
            return layer_host(None);
        };
        // While the viewer is open its root is there.
        let root = model.picture_viewer_root();
        self.turn_to(&mut drawn, &viewer);
        self.follow_keyboard(ctx, &mut drawn, &model, &viewer, &root);

        let (window, density) = {
            let window = ctx.window();
            (
                (window.logical_width(), window.logical_height()),
                window.info().scale_factor,
            )
        };
        let full = model
            .full_picture(viewer.attachment)
            .filter(|_| viewer.full == FullPicture::Ready);
        let known = full
            .as_ref()
            .map(|full| (full.whole().width(), full.whole().height()))
            .or(viewer.pixels);
        let place = known.map(|pixels| place_of(window, pixels, density));

        let motion = tokens.motion;
        let mut layer = Stack::new()
            .id("picture-viewer")
            .absolute(0.0, 0.0, FILL, FILL)
            // The title bar under it keeps its presses.
            .hit_test(HitTestBehavior::ContentOnly)
            .ref_element(root)
            .focusable(true)
            .tab_index(-1)
            .on_key_down(self.keys(ctx, &model, &viewer, place))
            .entering(motion, Enter::Layer)
            .leaving(motion, Exit::Layer);
        for scrim in scrims(&tokens, &model) {
            layer = layer.child(scrim);
        }
        if let Some(place) = place {
            let enter = drawn.comes_in(viewer.attachment, full.is_some());
            let picture = self.picture(&tokens, &model, &viewer, (full, place, density));
            layer = layer.child(
                Stack::new()
                    .absolute(0.0, 0.0, FILL, FILL)
                    .hit_test(HitTestBehavior::ContentOnly)
                    .child(
                        picture
                            .entering(motion, enter)
                            .leaving(motion, Exit::Dialog),
                    ),
            );
        }
        layer = layer.child(self.card(&tokens, &model, &viewer, window));
        for button in self.buttons(&tokens, &model, &viewer, window) {
            layer = layer.child(button);
        }
        layer = layer.child(
            parts::bar(&tokens, &model, &viewer, &self.spots.save).absolute(
                MARGIN,
                window.1 - MARGIN - BAR,
                (window.0 - 2.0 * MARGIN).max(0.0),
                BAR,
            ),
        );
        if place.is_some() && model.picture_menu() == Some(viewer.attachment) {
            let menu = viewer_picture_menu(&tokens, &model, viewer.attachment, viewer.download);
            let anchor = self.spots.picture.clone();
            layer = layer.child(picture_popup(ctx, &tokens, &model, anchor, menu));
        }
        layer_host(Some(layer.into()))
    }
}

/// The two that darken what lies under the viewer: one over the title
/// bar, which keeps its presses, and one under it, a press on which
/// closes.
fn scrims(tokens: &Tokens, model: &ShellModel) -> [Rect; 2] {
    let (beside, scrim) = (model.clone(), model.clone());
    [
        Rect::new(FILL, TITLE_BAR_HEIGHT)
            .id("viewer-title-scrim")
            .absolute(0.0, 0.0, FILL, TITLE_BAR_HEIGHT)
            .background(tokens.scrim)
            .pointer_events_none(),
        Rect::new(FILL, FILL)
            .id("viewer-scrim")
            .absolute(0.0, TITLE_BAR_HEIGHT, FILL, FILL)
            .background(tokens.viewer_scrim)
            .on_mouse_down(move |_: MouseEvent| scrim.press_on_scrim())
            .on_click(move |event: MouseEvent| {
                if beside.scrim_leaves() {
                    closes(&beside, &event);
                } else {
                    event.stop_propagation();
                }
            }),
    ]
}

/// Closes the viewer for a press. The keyboard goes back to the picture,
/// so the press does not take it from everything
/// ([`ShellModel::let_go`]).
fn closes(model: &ShellModel, event: &MouseEvent) {
    event.stop_propagation();
    model.pressed(event);
    model.dispatch(Command::ClosePicture);
}

impl Drawn {
    /// How the picture comes in: with the viewer as it opens, else over
    /// the one before it.
    fn comes_in(&mut self, attachment: u64, full: bool) -> Enter {
        let picture = Some((attachment, full));
        let enter = match self.enter {
            Some(enter) if self.picture == picture => enter,
            Some(_) => Enter::Fade,
            None => Enter::Dialog,
        };
        self.picture = picture;
        self.enter = Some(enter);
        enter
    }
}

impl ViewerLayer {
    /// Starts the wait for the card that says a picture is on its way,
    /// when the viewer opened or went to another picture.
    fn turn_to(&self, drawn: &mut Drawn, viewer: &PictureViewer) {
        if drawn.attachment != Some(viewer.attachment) {
            self.turn.fetch_add(1, Ordering::Relaxed);
            self.wait.restart();
        }
    }

    /// Takes the keyboard as the viewer opens, and keeps it when the
    /// control it was on goes.
    fn follow_keyboard(
        &self,
        ctx: &Ctx,
        drawn: &mut Drawn,
        model: &ShellModel,
        viewer: &PictureViewer,
        root: &ElementRef,
    ) {
        let card = matches!(viewer.full, FullPicture::Failed | FullPicture::NotShown);
        let has = |spot: &ElementRef| spot.focus_signal().get_untracked();
        let (back, on) = (
            viewer.can_step(PictureStep::Previous),
            viewer.can_step(PictureStep::Next),
        );
        if drawn.attachment.is_none() {
            if model.pressed_by_key() {
                ctx.focus_visible(&self.spots.close);
            } else {
                ctx.focus(root);
            }
        } else if has(&self.spots.previous) && !back {
            ctx.focus_visible(if on { &self.spots.next } else { root });
        } else if has(&self.spots.next) && !on {
            ctx.focus_visible(if back { &self.spots.previous } else { root });
        } else if drawn.card && !card && has(&self.spots.card) {
            ctx.focus(root);
        }
        drawn.attachment = Some(viewer.attachment);
        drawn.card = card;
    }

    /// What the keys do in the viewer: Tab goes round, the arrows step, and
    /// the menu key opens the menu. A menu or a dialog over it has the
    /// keys first.
    fn keys(
        &self,
        ctx: &Ctx,
        model: &ShellModel,
        viewer: &PictureViewer,
        place: Option<Place>,
    ) -> impl Fn(KeyboardEvent) + Send + Sync + 'static {
        let (model, focus) = (model.clone(), ctx.focus_handle());
        let stops = self.stops(viewer);
        let viewer = viewer.clone();
        move |event: KeyboardEvent| {
            let elsewhere = event.text_input_focused && !event.focus_within;
            if event.composing || elsewhere || !model.picture_viewer_has_keys() {
                return;
            }
            let with_a_modifier = event.ctrl || event.alt || event.meta;
            match event.key.as_str() {
                "Tab" if !with_a_modifier => go_round(&focus, &stops, event.shift),
                "ArrowLeft" if !with_a_modifier => {
                    step(&model, &viewer, PictureStep::Previous);
                }
                "ArrowRight" if !with_a_modifier => step(&model, &viewer, PictureStep::Next),
                _ => {
                    let Some(place) = place.filter(|_| is_menu_key(&event)) else {
                        return;
                    };
                    let corner = (place.x + MENU_INSIDE, place.y + MENU_INSIDE);
                    model.menu_asked_at(Some(corner));
                    model.dispatch(Command::OpenPictureMenu(viewer.attachment));
                }
            }
            event.prevent_default();
            event.stop_propagation();
        }
    }

    /// The controls Tab goes through, in its order.
    fn stops(&self, viewer: &PictureViewer) -> Vec<ElementRef> {
        let card = matches!(viewer.full, FullPicture::Failed | FullPicture::NotShown);
        [
            (true, &self.spots.close),
            (viewer.can_step(PictureStep::Previous), &self.spots.previous),
            (viewer.can_step(PictureStep::Next), &self.spots.next),
            (card, &self.spots.card),
            (true, &self.spots.save),
        ]
        .into_iter()
        .filter(|(there, _)| *there)
        .map(|(_, spot)| spot.clone())
        .collect()
    }

    /// The picture in its place: the full one, or the small copy whole and
    /// in the middle of the place the full one will have.
    fn picture(
        &self,
        tokens: &Tokens,
        model: &ShellModel,
        viewer: &PictureViewer,
        (full, place, density): (Option<FullPixels>, Place, f32),
    ) -> Stack {
        let (width, height) = (place.width, place.height);
        let frame = Stack::new()
            .id("viewer-picture")
            .key(format!(
                "viewer-picture-{}-{}",
                viewer.attachment,
                full.is_some()
            ))
            .class(if full.is_some() { "full" } else { "preview" })
            .absolute(place.x, place.y, width, height)
            .border_outside(1.0, tokens.image_border)
            // The menu hangs from it, and gives the keyboard back to it.
            .ref_element(self.spots.picture.clone())
            .focusable(true)
            .tab_index(-1)
            .on_click(|event: MouseEvent| event.stop_propagation())
            .has_menu(model, Command::OpenPictureMenu(viewer.attachment));
        if let Some(full) = full {
            let nearest = full.at_least(width * density, height * density).clone();
            return frame
                .background(tokens.card.fill)
                .child(pixels(nearest).fit(PictureFit::Fill).size_px(width, height));
        }
        let frame = frame.background(tokens.overlay_panel.fill);
        match &viewer.preview {
            Some(preview) => frame.child(
                pictured(preview)
                    .fit(PictureFit::Contain)
                    .size_px(width, height),
            ),
            None => frame,
        }
    }

    /// What is said over the picture while it is on its way and when it
    /// did not come, in the middle of the stage.
    fn card(
        &self,
        tokens: &Tokens,
        model: &ShellModel,
        viewer: &PictureViewer,
        window: (f32, f32),
    ) -> Stack {
        let late = self.late.get() == self.turn.load(Ordering::Relaxed);
        let card: Option<Column> = match viewer.full {
            FullPicture::Coming(percent) => late.then(|| parts::loading(tokens, percent)),
            FullPicture::Ready => None,
            FullPicture::Failed => Some(parts::not_loaded(tokens, model, &self.spots.card)),
            FullPicture::NotShown => {
                Some(parts::not_shown(tokens, model, viewer, &self.spots.card))
            }
        };
        let stage = stage(window);
        let host = Row::new()
            .absolute(stage.x, stage.y, stage.width, stage.height)
            .hit_test(HitTestBehavior::ContentOnly)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .keeps_leaving();
        let host = match card {
            Some(card) => host.child(
                card.entering(tokens.motion, Enter::Fade)
                    .leaving(tokens.motion, Exit::Fade)
                    // A press on it is none beside the picture.
                    .on_click(|event: MouseEvent| event.stop_propagation()),
            ),
            None => host,
        };
        Stack::new()
            .absolute(0.0, 0.0, FILL, FILL)
            .hit_test(HitTestBehavior::ContentOnly)
            .child(host)
    }

    /// The cross, and the two arrows where the message has more pictures
    /// than this one. An arrow with nowhere to go keeps its place.
    fn buttons(
        &self,
        tokens: &Tokens,
        model: &ShellModel,
        viewer: &PictureViewer,
        window: (f32, f32),
    ) -> Vec<Stack> {
        let right = window.0 - MARGIN - BUTTON;
        let at = |x: f32, y: f32, button: Element| {
            Stack::new().absolute(x, y, BUTTON, BUTTON).child(button)
        };
        let close = model.clone();
        let close = bar_button(tokens, Icon::Close, false)
            .id("viewer-close")
            .ref_element(self.spots.close.clone())
            .on_click(move |event: MouseEvent| closes(&close, &event))
            .named(msg::common_close());
        let mut buttons = vec![at(right, TITLE_BAR_HEIGHT + MARGIN, close)];
        if viewer.count > 1 {
            let arrow = |glyph, id: &str, spot: &ElementRef, way: PictureStep| -> Button {
                let button = bar_button(tokens, glyph, false)
                    .id(id)
                    .ref_element(spot.clone());
                if viewer.can_step(way) {
                    button.on_click(model.command(Command::StepPicture(way)))
                } else {
                    button.opacity(NOWHERE).off()
                }
            };
            let middle = stage(window).middle(BUTTON);
            let previous = arrow(
                Icon::CaretLeft,
                "viewer-previous",
                &self.spots.previous,
                PictureStep::Previous,
            );
            let next = arrow(
                Icon::CaretRight,
                "viewer-next",
                &self.spots.next,
                PictureStep::Next,
            );
            buttons.push(at(
                MARGIN,
                middle,
                previous.named(msg::control_previous_picture()),
            ));
            buttons.push(at(right, middle, next.named(msg::control_next_picture())));
        }
        buttons
    }
}

/// Goes to the next of `stops`, or back, and round at either end.
fn go_round(focus: &FocusHandle, stops: &[ElementRef], back: bool) {
    let count = stops.len();
    if count == 0 {
        return;
    }
    let here = stops
        .iter()
        .position(|stop| stop.focus_signal().get_untracked());
    let to = match (here, back) {
        (Some(at), false) => (at + 1) % count,
        (Some(at), true) => (at + count - 1) % count,
        (None, false) => 0,
        (None, true) => count - 1,
    };
    focus.focus_visible(&stops[to]);
}

fn step(model: &ShellModel, viewer: &PictureViewer, way: PictureStep) {
    if viewer.can_step(way) {
        model.dispatch(Command::StepPicture(way));
    }
}
