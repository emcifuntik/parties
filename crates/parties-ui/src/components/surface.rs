//! Surfaces: the glass panel and the flat surfaces drawn inside it.
//!
//! lurq paints one background, one solid border and box shadows per element,
//! and blurs what is behind an element. The design's glass needs two things
//! lurq does not have as such:
//!
//! - a fill under a sheen gradient: flattened into one gradient by the theme
//!   ([`Glass::fill_top`](crate::theme::Glass) and `fill_bottom`);
//! - a border that fades from top to bottom: composed here from two clipped
//!   rings and two gradient lines ([`glass_border`]).

use lurq::{
    components::{Column, Grid, Rect, Row, Stack, Text},
    layout::{Alignment, grid::GridTrack, layout_kind::Justify, scrollbar::ScrollBarStyle},
    node::{BoxShadow, Element, Gradient, HitTestBehavior, color::Color, dimension::Dimension},
};

use crate::theme::{Glass, Tokens, tokens::Shadow};

/// Applies a flat [`Surface`](crate::theme::Surface) (fill, 1 px inside
/// border, radius) to any container builder. A macro because lurq's builders
/// share their methods by name, not through a trait.
///
/// The fill and the border blend when a render gives the element another
/// surface (a card that becomes the chosen one, a button that is lit), and
/// when the pointer comes over it.
macro_rules! surfaced {
    ($node:expr, $surface:expr) => {{
        let surface: $crate::theme::Surface = $surface;
        $node
            .background(surface.fill)
            .border_inside(1.0, surface.border)
            .rounded(surface.radius)
            .transition($crate::theme::motion::fill())
            .transition($crate::theme::motion::stroke())
    }};
}
pub(crate) use surfaced;

/// Full size of the parent.
pub(crate) const FILL: Dimension = Dimension::Pct(100.0);

fn vertical(top: Color, bottom: Color) -> Gradient {
    // 180 degrees points down: the first stop is at the top edge.
    Gradient::linear(180.0, [top, bottom])
}

/// A glass surface around `content`: what is behind it shows through its
/// fill, blurred.
///
/// The caller gives the returned stack its width, and its height or none:
/// a surface with no height of its own is as high as `content`. That is
/// what lets a card hold text that wraps: no height is computed for it
/// anywhere. (A surface that takes its width from its content is
/// [`glass_fitted`].)
///
/// The border is an overlay as large as the surface. lurq cannot size an
/// overlay to a parent that takes its size from its content (a length in
/// percent of such a parent is nothing), but the items of a grid cell are
/// stretched to the cell, and the cell is as large as its largest item.
/// So the content and the border share the one cell of a grid: the content
/// sizes it where the caller did not, and the border is stretched over it.
pub(crate) fn glass(glass: &Glass, content: impl Into<Element>) -> Stack {
    glass_ground(glass).child(
        Grid::new()
            .columns([GridTrack::Fr(1.0)])
            .rows([GridTrack::Fr(1.0)])
            .width(FILL)
            .height(FILL)
            // The grid is no surface of its own: a press on it is a
            // press on the stack, which the caller may have told to
            // let presses through.
            .hit_test(HitTestBehavior::ContentOnly)
            // The first item takes the cell; the second names it, and
            // is put there over the first.
            .child(content)
            .child(glass_border(glass).grid_column(0).grid_row(0)),
    )
}

/// A glass surface that is as wide as `content` makes it: a list whose
/// longest row decides. The caller gives the height. The border is laid
/// over the stack once the stack has its size: the grid of [`glass`] asks
/// for the whole width there is, which a surface without a width of its
/// own does not have to give.
pub(crate) fn glass_fitted(glass: &Glass, content: impl Into<Element>) -> Stack {
    glass_ground(glass)
        .child(content)
        .child(glass_border(glass).absolute(0.0, 0.0, FILL, FILL))
}

/// What lies under the content of a glass surface: the blur of what is
/// behind it, its fill, and the shadow of one that floats.
fn glass_ground(glass: &Glass) -> Stack {
    let ground = Stack::new()
        .rounded(glass.radius)
        .backdrop_blur(glass.backdrop_blur)
        .background_gradient(vertical(glass.fill_top, glass.fill_bottom));
    throwing(ground, glass.shadow)
}

/// `stack` with `shadow` below it, where it has one.
pub(crate) fn throwing(stack: Stack, shadow: Option<Shadow>) -> Stack {
    match shadow {
        Some(shadow) => stack.box_shadow(BoxShadow::new(
            0.0,
            shadow.offset_y,
            shadow.blur,
            shadow.color,
        )),
        None => stack,
    }
}

/// The fading border of a glass surface, as an overlay that takes no input.
///
/// A lurq border has one colour, and per-side borders do not follow the
/// corner radius. So the top and the bottom of the outline are each a full
/// ring in one colour, clipped to a band as tall as the radius, and the two
/// sides between the bands are 1 px lines with the gradient. The gradient
/// changes by a fraction of a percent across a band, so the joins do not show.
fn glass_border(glass: &Glass) -> Column {
    let radius = glass.radius;
    let band = |color: Color, ring_y: f32| {
        Stack::new().width(FILL).height(radius).clip().child(
            Rect::new(FILL, radius * 2.0)
                .absolute(0.0, ring_y, FILL, radius * 2.0)
                .rounded(radius)
                .border_inside(1.0, color),
        )
    };
    let side = || {
        Rect::new(1.0, FILL).background_gradient(vertical(glass.border_top, glass.border_bottom))
    };
    Column::new()
        .width(FILL)
        .height(FILL)
        .pointer_events_none()
        .child(band(glass.border_top, 0.0))
        .child(
            Row::new()
                .width(FILL)
                .flex(1.0)
                .justify(Justify::SpaceBetween)
                .child(side())
                .child(side()),
        )
        .child(band(glass.border_bottom, -radius))
}

/// A sentence of a dialog in a row `height` high, which is one line of it.
/// In a language that says it with more words it wraps and the row grows.
pub(crate) fn sentence(height: f32, words: Text) -> Row {
    Row::new()
        .width(FILL)
        .min_height(height)
        .align_items(Alignment::Center)
        .child(words.flex_shrink(1.0))
}

/// The scrollbar of every scrolling area: a thin thumb over the content,
/// without a track.
pub(crate) fn scrollbar(tokens: &Tokens) -> ScrollBarStyle {
    ScrollBarStyle {
        thumb_color: tokens.scrollbar_thumb,
        track_color: Color::new(0, 0, 0, 0),
        ..ScrollBarStyle::thin()
    }
}
