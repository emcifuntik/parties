//! The picture of a stream: live or a still, the same wherever a stream is
//! drawn.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Stack, Video},
    core::Signal,
    node::Element,
    ui::{Length, PictureFit},
};

use super::{picture::picture as pictured, surface::FILL};
use crate::{
    model::{Picture, RoomStream},
    view_model::ShellModel,
};

/// The picture of a stream in its box: the live picture while the stream
/// has one ([`ShellModel::stream_surface`]), which shows whatever frame
/// its owner drew into it last, else the still the room has of the stream
/// ([`RoomStream::preview`]): the preview picture its owner sends for
/// those who do not watch.
///
/// One rule sizes the live picture wherever it is drawn, on a tile of the
/// room as in the stream view: the whole picture, as large as fits the
/// box, in its middle, with what the box is filled with around it. Nothing
/// of a shared window is cut off, whatever the shape of the box; a picture
/// in the proportions of its box fills it.
///
/// The still follows the other rule, in both places: it fills its box and
/// is never squeezed. It is scaled the same in both directions until it
/// covers the box, and what reaches past the box is cut off, the same on
/// both sides ([`cover`](crate::model::cover) says which part is drawn;
/// the toolkit's `PictureFit::Cover` draws that part). A preview twice as
/// wide as its tile loses its left and its right quarter. The toolkit
/// decodes a picture on a thread of its own and draws nothing of it until
/// then, so a still that takes the place of another is drawn over the one
/// before it ([`RoomStream::preview_before`]), which stays until the new
/// one is decoded: a tile does not go empty whenever its still changes
/// ([`Still`]).
///
/// The live picture is lurq's `Video` node: the toolkit draws the main
/// window again when the picture has a frame it has not drawn, and takes the
/// pixels the surface holds then. Nothing is built again for a frame there;
/// the window of a popped-out stream has to ask (`pop_out::PopOutPicture`).
pub(crate) fn stream_picture(model: &ShellModel, stream: &RoomStream) -> Option<Element> {
    live_picture(model, stream).or_else(|| still_picture(stream))
}

/// The live picture of a stream, if it has one: the first rule of
/// [`stream_picture`].
pub(crate) fn live_picture(model: &ShellModel, stream: &RoomStream) -> Option<Element> {
    let live = model.stream_surface(stream.owner, stream.source)?;
    let slug = stream.source.slug();
    Some(
        Video::new(live)
            .contain()
            .id(format!("stream-live-{}-{slug}", stream.owner.0))
            .width(FILL)
            .height(FILL)
            .into(),
    )
}

/// The still of a stream, if there is one yet: the second rule of
/// [`stream_picture`].
pub(crate) fn still_picture(stream: &RoomStream) -> Option<Element> {
    let slug = stream.source.slug();
    Some(Element::component::<Still>(StillProps {
        id: format!("stream-still-{}-{slug}", stream.owner.0),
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
