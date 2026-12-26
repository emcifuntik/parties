//! The picture of a stream: live or a still, the same wherever a stream is
//! drawn.

use lurq::{components::Video, node::Element};

use super::{stream_still::stream_still, surface::FILL};
use crate::{model::RoomStream, view_model::ShellModel};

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
/// is never squeezed ([`super::stream_still`]).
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
    stream_still("stream", stream)
}
