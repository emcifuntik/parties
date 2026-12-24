//! What the roots of the window share ([`Shell`](super::shell::Shell) and
//! [`PhoneShell`](super::phone::PhoneShell)): the look every component below
//! reads, the backdrop, and the way the keyboard is let go.

use std::sync::atomic::{AtomicBool, Ordering};

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Rect, Spacer, Stack},
    node::{Element, Gradient, GradientStop},
};

use super::surface::FILL;
use crate::{
    theme::{
        Motion, Tokens,
        metrics::Fit,
        tokens::{Backdrop, Wash},
    },
    view_model::ShellModel,
};

/// The look of the window, as its root decides it.
pub(crate) struct WindowLook {
    /// Whether the panels throw a shadow.
    panel_shadows: bool,
    /// Whether the toolkit was told to move less, for the user.
    still: AtomicBool,
}

impl WindowLook {
    pub(crate) const fn of_desktop() -> Self {
        Self {
            panel_shadows: false,
            still: AtomicBool::new(false),
        }
    }

    pub(crate) const fn of_phone() -> Self {
        Self {
            panel_shadows: true,
            ..Self::of_desktop()
        }
    }

    /// The one place the light becomes colours: every component below
    /// reads these tokens from the context. The root calls it first in its
    /// render.
    pub(crate) fn tokens(&self, ctx: &mut Ctx, model: &ShellModel) -> Tokens {
        let tokens = Tokens::for_light(model.light());
        let tokens = if model.backdrop_blur() {
            tokens
        } else {
            tokens.without_backdrop_blur()
        };
        let tokens = if self.panel_shadows {
            tokens.with_panel_shadows()
        } else {
            tokens
        };
        // And the one place that decides how much the window moves: less
        // when the system asks for it, or the user did. The toolkit hears
        // of it too, for what it moves itself: the wheel of a mouse.
        let still = model.reduce_motion();
        if self.still.swap(still, Ordering::Relaxed) != still {
            ctx.theme().set_reduced_motion(still.then_some(true));
        }
        // The toolkit knows what the system asks for in two places, and
        // learns it in one of them only after the first frame.
        let window = ctx.window();
        let motion = Motion::reduced_if(ctx.reduced_motion() || window.system.reduce_motion);
        // And how much room the views have: they lay themselves out by
        // the width of the window, and are rendered again only when it
        // crosses a width that changes a layout.
        model.window_has_keyboard(window.info().is_focused);
        let tokens = tokens
            .with_motion(motion)
            .with_fit(Fit::of_width(window.logical_width()))
            .with_language(model.language());
        ctx.provide_if_changed(tokens);
        tokens
    }
}

/// Draws nothing: takes the keyboard from whatever has it when a click of
/// the mouse was on a control ([`ShellModel::let_go`]). The viewer of a
/// picture has it then, while it is on top: its keys work wherever in it the
/// mouse was used.
pub(crate) struct LetGo;

impl Component for LetGo {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let model = ctx.props::<ShellModel>();
        if model.lets_go() {
            if model.picture_viewer_has_keys() {
                ctx.focus(&model.picture_viewer_root());
            } else {
                ctx.blur();
            }
        }
        Spacer::new()
    }
}

/// The window backdrop: the base colour and the two radial washes.
pub(crate) fn backdrop(backdrop: &Backdrop, width: f32, height: f32) -> Stack {
    Stack::new()
        .id("backdrop")
        .width(FILL)
        .height(FILL)
        .background(backdrop.base)
        .clip()
        .child(wash(&backdrop.wash_top_left, width, height))
        .child(wash(&backdrop.wash_bottom_right, width, height))
}

/// One wash: an ellipse given in fractions of the window.
///
/// lurq's radial gradient reaches its last stop at the farthest corner of
/// the element, which for a centred gradient is `sqrt(2)` times the
/// half-size. The element is the bounding box of the design's ellipse, so
/// the stop positions are divided by `sqrt(2)` to end on the ellipse, and
/// the corners beyond it stay clear.
fn wash(wash: &Wash, width: f32, height: f32) -> Rect {
    let (ellipse_width, ellipse_height) = (wash.size.0 * width, wash.size.1 * height);
    let x = wash.center.0 * width - ellipse_width / 2.0;
    let y = wash.center.1 * height - ellipse_height / 2.0;
    let to_corner = std::f32::consts::FRAC_1_SQRT_2;
    let mut stops: Vec<GradientStop> = wash
        .stops
        .iter()
        .map(|(color, position)| GradientStop::at(*color, position * to_corner))
        .collect();
    if let Some((edge, _)) = wash.stops.last() {
        stops.push(GradientStop::at(*edge, 1.0));
    }
    Rect::new(ellipse_width, ellipse_height)
        .absolute(x, y, ellipse_width, ellipse_height)
        .background_gradient(Gradient::radial(stops))
        .pointer_events_none()
}
