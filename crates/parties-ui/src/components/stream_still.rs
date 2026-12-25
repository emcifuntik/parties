//! The still of a stream: the preview picture its owner sends for those who
//! do not watch.
//!
//! It fills its box and is never squeezed. It is scaled the same in both
//! directions until it covers the box, and what reaches past the box is cut
//! off, the same on both sides ([`cover`](crate::model::cover) says which
//! part is drawn; the toolkit's `PictureFit::Cover` draws that part). A
//! preview twice as wide as its tile loses its left and its right quarter.
//!
//! The toolkit decodes a picture on a thread of its own and draws nothing
//! of it until then, so a still that takes the place of another is drawn
//! over the one before it ([`RoomStream::preview_before`]), which stays
//! until the new one is decoded: a tile does not go empty whenever its
//! still changes ([`Still`]).

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::Stack,
    core::Signal,
    node::Element,
    ui::{Length, PictureFit},
};

use super::{picture::picture as pictured, surface::FILL};
use crate::model::{Picture, RoomStream};

/// The still of a stream alone, for a place that shows no live picture. A
/// stream may have one in two places at once: `place` begins its name.
pub(super) fn stream_still(place: &str, stream: &RoomStream) -> Option<Element> {
    Some(Element::component::<Still>(StillProps {
        id: format!("{place}-still-{}-{}", stream.owner.0, stream.source.slug()),
        shown: stream.preview.clone()?,
        before: stream.preview_before.clone(),
    }))
}

/// The still of a stream, covering its box: the one from before under it
/// until it is decoded, and then it alone.
struct Still {
    /// Counted on when the still's pixels come: what has the one from
    /// before taken away.
    loaded: Signal<u64>,
}

#[derive(Clone, PartialEq)]
struct StillProps {
    id: String,
    shown: Picture,
    before: Option<Picture>,
}

impl Component for Still {
    type Props = StillProps;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            loaded: ctx.signal(0),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let props = ctx.props::<StillProps>().clone();
        let _loaded = self.loaded.get();
        // Keyed by the picture: the still that becomes the one from before
        // keeps its pixels.
        let still = |picture: &Picture| {
            pictured(picture)
                .key(picture.key.to_string())
                .fit(PictureFit::Cover)
                .width(Length::Fill)
                .height(Length::Fill)
        };
        let loaded = self.loaded.clone();
        let shown =
            still(&props.shown).on_load(move || loaded.set(loaded.get_untracked().wrapping_add(1)));
        let before = props
            .before
            .as_ref()
            .filter(|_| shown.pixels().is_none())
            .map(still);
        let mut layers = Stack::new().id(props.id).width(FILL).height(FILL);
        if let Some(before) = before {
            layers = layers.child(before);
        }
        layers.child(shown)
    }
}
