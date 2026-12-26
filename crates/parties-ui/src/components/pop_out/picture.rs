//! The picture in the window of a popped-out stream, and what makes the
//! toolkit draw that window for a new one.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::Stack,
    core::Signal,
    node::Element,
};

use super::super::{stream_picture::stream_picture, surface::FILL};
use crate::{model::RoomStream, view_model::ShellModel};

/// The picture of the stream, by itself: it is rendered anew for each new
/// picture, and the rest of the window is not.
///
/// The toolkit draws a new picture without that in its main window alone:
/// a second window it draws only when something of its tree changed
/// ([`ShellModel::announce_pictures`]).
pub(super) struct PopOutPicture {
    /// Counts the pictures drawn into the surfaces of the streams.
    drawn: Signal<u64>,
}

#[derive(Clone, PartialEq)]
pub(super) struct PopOutPictureProps {
    pub model: ShellModel,
    pub stream: RoomStream,
}

impl Component for PopOutPicture {
    type Props = PopOutPictureProps;

    fn create(ctx: &mut Ctx) -> Self {
        let drawn = ctx
            .props::<PopOutPictureProps>()
            .model
            .pictures_drawn_signal();
        // A component that is rendered in the middle of a pass has the
        // toolkit (lurq 0.85.0) make a second pass after it, which would be
        // two frames a picture. What is due before the callbacks of a frame
        // is rendered ahead of the pass and costs none: so there is a
        // callback, for the one frame.
        let frame = ctx.on_frame(|_| false);
        ctx.watch(&drawn, move |_| frame.start());
        Self { drawn }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let PopOutPictureProps { model, stream } = ctx.props::<PopOutPictureProps>();
        // Read to be rendered anew when it moves on; the number is nothing
        // to the picture.
        let _drawn = self.drawn.get();
        match stream_picture(model, stream) {
            Some(picture) => Stack::new()
                .id("pop-out-picture")
                .width(FILL)
                .height(FILL)
                // The window is moved by what is under the pointer: the
                // picture lets the press through to the window.
                .pointer_events_none()
                .child(picture),
            None => Stack::new().width(FILL).height(FILL),
        }
    }
}
