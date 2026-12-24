//! A slider at the size of a finger: what it sets and its value, and under
//! them a track the finger takes hold of anywhere.

use lurq::{
    components::{Column, Row, Slider},
    core::Signal,
    layout::Alignment,
};

use super::frame::{GAP, TARGET};
use crate::{
    components::{
        control::{INERT, Said},
        surface::FILL,
    },
    theme::{
        Animated, TextRole, Tokens,
        typography::{fixed, text},
    },
};

const TRACK: f32 = 4.0;
/// The knob, and the same under a finger.
pub(super) const KNOB: f32 = 22.0;
const KNOB_HELD: f32 = 26.0;

/// A slider called `name` over `value`, which goes from `range.0` to
/// `range.1` and is `said` in words. `is_held` is whether a finger is on it.
pub(super) fn slider(
    tokens: &Tokens,
    (id, name): (&'static str, &str),
    (value, range): (Signal<i32>, (i32, i32)),
    said: &str,
    is_held: &Signal<bool>,
) -> Column {
    slider_that(tokens, (id, name), (value, range), said, is_held, |_| {})
}

/// [`slider`] that tells `moved` of each value somebody moves it to.
pub(super) fn slider_that(
    tokens: &Tokens,
    (id, name): (&'static str, &str),
    (value, range): (Signal<i32>, (i32, i32)),
    said: &str,
    is_held: &Signal<bool>,
    moved: impl Fn(f32) + Send + Sync + 'static,
) -> Column {
    let (track, fill, knob) = (tokens.switch_track, tokens.accent, tokens.slider_thumb);
    let side = if is_held.get() { KNOB_HELD } else { KNOB };
    let (lands, lifts, lost) = (is_held.clone(), is_held.clone(), is_held.clone());
    let slides = Slider::new(value)
        .range(range.0, range.1)
        .on_change(move |value, _| moved(value))
        .tab_index(0)
        .id(id)
        .called(name)
        .ringed_apart(tokens.focus_ring)
        .track(move |part| part.height(TRACK).rounded(TRACK / 2.0).background(track))
        .fill(move |part| part.height(TRACK).rounded(TRACK / 2.0).background(fill))
        .thumb(move |part| part.size(side, side).rounded(side / 2.0).background(knob))
        .width(FILL)
        .height(TARGET)
        .on_touch_start(move |_| lands.set(true))
        .on_touch_end(move |_| lifts.set(false))
        .on_touch_cancel(move |_| lost.set(false));
    let title = Row::new()
        .width(FILL)
        .spacing(GAP)
        .align_items(Alignment::Center)
        .child(
            Row::new()
                .flex(1.0)
                .child(text(TextRole::Label, tokens.text, name)),
        )
        .child(fixed(TextRole::Control, tokens.text_muted, said).id(format!("{id}-value")));
    Column::new().width(FILL).child(title).child(slides)
}

/// `part`, which holds a slider, as it is while that sets nothing.
pub(super) fn deaf_slider(part: Column) -> Column {
    part.class("dim").opacity(INERT).inert(true)
}
