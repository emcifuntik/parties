//! The one slider of the window: a volume, a sensitivity, a zoom, a
//! bitrate. Wherever a number is set by hand it is set with this.

use lurq::{
    components::{Row, Slider, Text},
    core::Signal,
    layout::{Alignment, layout_kind::Justify},
};

use super::{control::Said, surface::FILL};
use crate::theme::{Animated, Tokens};

/// Height of a slider's row; the thumb is as tall.
pub(crate) const SLIDER: f32 = 16.0;

/// The least the place of a percent behind a slider is wide: "200%", the
/// most one shows, also as languages write it that part the sign from the
/// number.
const PERCENT: f32 = 42.0;

/// `percent` in the place it has behind a slider. The place is as wide for
/// "0%" as for "200%": a slider that takes the rest of a row would
/// otherwise change its width, and move under the pointer, while it is
/// dragged.
pub(crate) fn percent_behind(percent: Text) -> Row {
    Row::new()
        .min_width(PERCENT)
        .align_items(Alignment::Center)
        .justify(Justify::End)
        .child(percent)
}

/// A slider over `value` from `min` to `max`, called `name`. The arrows
/// move it, Home and End go to its ends.
pub(crate) fn slider(
    tokens: &Tokens,
    (id, name): (&str, &str),
    value: Signal<i32>,
    range: (i32, i32),
) -> Row {
    placed(id, track(tokens, (id, name), value, range))
}

/// A [`slider`] whose value is set by a command: `changed` is told each
/// value a person moves it to, as it moves.
pub(crate) fn slider_telling(
    tokens: &Tokens,
    (id, name): (&str, &str),
    value: Signal<i32>,
    range: (i32, i32),
    changed: impl Fn(i32) + Send + Sync + 'static,
) -> Row {
    let track = track(tokens, (id, name), value, range)
        // A slider of one value gives that value as both its ends.
        .on_change(move |value, _| changed(value.round() as i32));
    placed(id, track)
}

fn placed(id: &str, track: Slider) -> Row {
    Row::new()
        .id(id)
        .width(FILL)
        .height(SLIDER)
        .align_items(Alignment::Center)
        .child(track)
}

fn track(
    tokens: &Tokens,
    (id, name): (&str, &str),
    value: Signal<i32>,
    (min, max): (i32, i32),
) -> Slider {
    let (track, fill, thumb) = (tokens.switch_track, tokens.accent, tokens.slider_thumb);
    Slider::new(value)
        .range(min, max)
        .tab_index(0)
        .id(format!("{id}-slider"))
        .called(name)
        .ringed_apart(tokens.focus_ring)
        .track(move |part| part.height(3.0).rounded(1.5).background(track))
        .fill(move |part| part.height(3.0).rounded(1.5).background(fill))
        .thumb(move |part| {
            part.size(SLIDER, SLIDER)
                .rounded(SLIDER / 2.0)
                .background(thumb)
        })
        .width(FILL)
        .height(SLIDER)
}
