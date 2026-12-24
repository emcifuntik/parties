//! "Adjust your picture": the chosen picture under a round frame. One finger
//! moves it, two make it larger, and so does the slider.

use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicI32, Ordering},
};

use lurq::{
    app::{
        component::Component,
        ctx::Ctx,
        events::{DragEvent, EdgePanEvent, GesturePhase, PinchEvent},
    },
    components::{Column, Rect, Row, Stack},
    core::Signal,
    layout::layout_kind::Justify,
    node::Element,
};

use super::{
    buttons::wide_button,
    frame::{Frame, MARGIN},
    navigation::Navigation,
    slider::slider,
    whole::Whole,
    whole_page::{Page, foot_height, one_panel, width},
};
use crate::{
    commands::Command,
    components::{
        control::{Said, dragged},
        picture_crop::cropped,
        surface::FILL,
        tokens,
    },
    model::PictureCrop,
    msg,
    theme::{Tokens, tokens::RADIUS_CONTROL},
    view_model::ShellModel,
};

/// The line that draws the round frame.
const RING: f32 = 2.0;
/// How far an arrow moves the picture.
const KEY_STEP: f32 = 8.0;
/// The smallest the square is drawn: a picture cannot be placed in less.
const LEAST: f32 = 200.0;
/// What stands over and under the square: the title and the slider.
const AROUND: f32 = 172.0;

pub(super) struct Adjust {
    slider_held: Signal<bool>,
    /// How close the picture was when two fingers landed on it.
    pinched_from: Arc<AtomicI32>,
    /// Where the finger was that landed at the edge of the window.
    rim_from: Arc<Mutex<(f32, f32)>>,
}

impl Component for Adjust {
    type Props = Navigation;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            slider_held: ctx.signal(false),
            pinched_from: Arc::new(AtomicI32::new(PictureCrop::ZOOM_MIN)),
            rim_from: Arc::default(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let navigation = ctx.props::<Navigation>().clone();
        let model = navigation.model();
        let Some(crop) = model.crop() else {
            return Element::new();
        };
        let zoom = slider(
            &tokens,
            ("phone-picture-zoom", msg::control_zoom()),
            (
                model.crop_zoom_signal(),
                (PictureCrop::ZOOM_MIN, PictureCrop::ZOOM_MAX),
            ),
            &msg::common_percent(crop.zoom),
            &self.slider_held,
        );
        let side = side(&frame, if model.picks_files() { 2 } else { 1 });
        let square = Row::new()
            .width(FILL)
            .justify(Justify::Center)
            .child(self.square(&tokens, model, &crop, side));
        let save = wide_button(
            &tokens,
            (tokens.send, tokens.on_accent),
            None,
            msg::crop_save(),
        );
        let another = wide_button(
            &tokens,
            (tokens.control, tokens.text),
            None,
            msg::crop_another(),
        );
        let mut foot = vec![
            save.id("phone-picture-save")
                .on_click(model.command(Command::SaveCrop))
                .into(),
        ];
        if model.picks_files() {
            let choose = model.command(Command::ChooseAnotherPicture);
            foot.push(another.id("phone-picture-another").on_click(choose).into());
        }
        let page = Page {
            whole: Whole::Picture,
            title: if crop.for_party {
                msg::crop_title_party()
            } else {
                msg::crop_title()
            },
            over_title: 0.0,
            hint: "",
            content: Column::new()
                .width(FILL)
                .child(square)
                .child(one_panel(&tokens, zoom)),
            line: None,
            foot,
        };
        page.show(&tokens, &frame, &navigation)
    }
}

/// The side of the square over `buttons`: as wide as the page, or smaller where the slider
/// would be out of the window. A finger on the picture moves it and scrolls
/// nothing.
fn side(frame: &Frame, buttons: usize) -> f32 {
    let rest = frame.top + frame.head() + AROUND + foot_height(frame, buttons, false);
    let widest = width(frame) - 2.0 * MARGIN;
    (frame.height - rest).clamp(LEAST, widest.max(LEAST))
}

impl Adjust {
    /// The picture in its square, dim but for the circle that is kept.
    fn square(&self, tokens: &Tokens, model: &ShellModel, crop: &PictureCrop, side: f32) -> Stack {
        let (zoom, center) = (model.crop_zoom_signal(), model.crop_center_signal());
        // The render that captured the crop may be a move behind: the signals
        // say where the picture is now.
        let now = {
            let (crop, zoom, center) = (crop.clone(), zoom.clone(), center.clone());
            move || {
                crop.clone()
                    .at(zoom.get_untracked(), center.get_untracked())
            }
        };
        let (by_key, key_center, from) = (now.clone(), center.clone(), self.pinched_from.clone());
        let (at_rim, rim_center) = (now.clone(), center.clone());
        let rim_from = self.rim_from.clone();
        dragged(tokens, Stack::new(), move |right, down| {
            let by = (right * KEY_STEP, down * KEY_STEP);
            key_center.set(by_key().dragged(by, side));
        })
        .id("phone-picture-square")
        .size(side, side)
        .rounded(RADIUS_CONTROL)
        .background(tokens.crop_backdrop)
        .clip()
        .called(msg::control_crop_frame())
        .finger_drags(true)
        // The square begins where a finger from the edge leads back, and the
        // toolkit tells such a finger in another way.
        .on_edge_pan(move |event: EdgePanEvent| {
            event.prevent_default();
            let at = (event.x, event.y);
            let mut last = rim_from.lock().unwrap_or_else(PoisonError::into_inner);
            let before = std::mem::replace(&mut *last, at);
            if event.phase != GesturePhase::Start {
                rim_center.set(at_rim().dragged((at.0 - before.0, at.1 - before.1), side));
            }
        })
        .on_drag_move(move |event: DragEvent| {
            center.set(now().dragged((event.delta_x, event.delta_y), side));
        })
        .on_pinch(move |event: PinchEvent| match event.phase {
            GesturePhase::Start => from.store(zoom.get_untracked(), Ordering::Relaxed),
            GesturePhase::Change => {
                let closer = from.load(Ordering::Relaxed) as f32 * event.scale;
                zoom.set(
                    (closer.round() as i32).clamp(PictureCrop::ZOOM_MIN, PictureCrop::ZOOM_MAX),
                );
            }
            GesturePhase::End => {}
        })
        .child(cropped(crop, side, 0.0))
        .child(
            Rect::new(side, side)
                .absolute(0.0, 0.0, side, side)
                .background(tokens.crop_dim)
                .pointer_events_none(),
        )
        .child(
            Stack::new()
                .absolute(0.0, 0.0, side, side)
                .rounded(side / 2.0)
                .clip()
                .pointer_events_none()
                .child(cropped(crop, side, 0.0).id("phone-picture-kept")),
        )
        .child(
            Rect::new(side, side)
                .absolute(0.0, 0.0, side, side)
                .rounded(side / 2.0)
                .border_inside(RING, tokens.crop_ring)
                .pointer_events_none(),
        )
    }
}
