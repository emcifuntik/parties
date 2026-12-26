//! "Storage": what the kept pictures take, and the button that lets go of
//! them. The page is told to the state, which counts them only while it is in
//! front.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::Column,
    node::Element,
};

use super::{inside, scrolls};
use crate::{
    commands::Command,
    components::{
        phone::{
            buttons::{able, wide_button},
            frame::Frame,
            navigation::Navigation,
            panel::{panel, panels},
            setting_rows::words,
        },
        surface::FILL,
        tokens,
    },
    msg,
    theme::{TextRole, typography::paragraph},
};

pub(super) struct Storage;

impl Component for Storage {
    type Props = Navigation;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let model = ctx.props::<Navigation>().model().clone();
        let storage = model.storage();
        let kept = if storage.keeps_pictures {
            let value = Some(storage.pictures_kept.as_str());
            words(&tokens, (msg::storage_in_use(), tokens.text), value)
        } else {
            let line = msg::phone_pictures_not_kept();
            Column::new().child(paragraph(TextRole::Body, tokens.text_secondary, line).width(FILL))
        };
        let plain = (tokens.control, tokens.text);
        let clear = wide_button(&tokens, plain, None, msg::storage_clear());
        let clear = able(
            clear.id("phone-storage-clear"),
            storage.can_clear,
            model.command(Command::ClearPictureCache),
        );
        let content = inside(Column::new())
            .child(kept.id("phone-storage-kept").width(FILL).flex(0.0))
            .child(clear);
        scrolls(&tokens, &frame, panels().child(panel(&tokens, content)))
    }
}
