//! An image of a message that fills the phone: the small copy the state has,
//! as large as it fits, which two fingers bring closer, and over it who sent
//! it and the ways to save it and to leave.

use lurq::{
    app::{
        component::Component,
        ctx::Ctx,
        events::{SwipeDirection, SwipeEvent},
    },
    components::{Stack, ZoomScroll, ZoomScrollProps},
    core::Signal,
    node::Element,
    ui::PictureFit,
};

use super::attachments::save_button;
use crate::{
    components::{
        control::{Named, Off},
        icon::Icon,
        message_facts::Saving,
        phone::{
            buttons::deaf,
            connection_lost::lost_in_front,
            frame::{Frame, GAP, TARGET},
            navigation::Navigation,
            over_picture::{CLOSEST, Edges, chip, over_button},
            parts::Parts,
            places::Place,
        },
        picture::picture as pictured,
        surface::FILL,
        tokens,
    },
    model::{Attachment, ChannelId, MessageId, Picture, Transfer},
    msg,
    theme::{Animated, TextRole, typography::text},
};

/// Which image of which message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::components::phone) struct OpenImage {
    pub(in crate::components::phone) channel: ChannelId,
    pub(in crate::components::phone) message: MessageId,
    pub(in crate::components::phone) file: u64,
}

/// An image that fills the phone, as the state has it.
pub(in crate::components::phone) struct ShownImage {
    file: u64,
    author: String,
    name: String,
    size: String,
    picture: Picture,
    download: Transfer,
}

impl ShownImage {
    /// The image that was opened, while it is there: its channel is the page
    /// in front, and its message was not deleted.
    pub(in crate::components::phone) fn of(navigation: &Navigation) -> Option<Self> {
        let open = navigation.open_image()?;
        if navigation.place() != Place::Channel {
            return None;
        }
        let chat = navigation.model().chat();
        if chat.channel != open.channel {
            return None;
        }
        let entry = chat.message(open.message)?;
        entry.attachments.iter().find_map(|file| match file {
            Attachment::Image {
                id,
                name,
                size,
                picture: Some(picture),
                download,
            } if *id == open.file => Some(Self {
                file: *id,
                author: entry.author.clone(),
                name: name.clone(),
                size: size.clone(),
                picture: picture.clone(),
                download: *download,
            }),
            _ => None,
        })
    }
}

/// The image over the whole window. The caller mounts it while there is one.
pub(in crate::components::phone) struct FilledImage {
    parts: Parts,
    /// How close the picture is.
    zoom: Signal<f32>,
}

impl Component for FilledImage {
    type Props = Navigation;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            parts: Parts::new(ctx),
            zoom: ctx.signal(1.0),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let navigation = ctx.props::<Navigation>().clone();
        let window = (frame.width, frame.height);
        let edges = Edges::of(&frame);
        let ground = Stack::new()
            .id("phone-image-ground")
            .size(FILL, FILL)
            .background(tokens.behind_video)
            .keeps_leaving();
        let all = self.parts.heard(ground);
        let Some(image) = ShownImage::of(&navigation) else {
            return all;
        };
        let picture = pictured(&image.picture)
            .fit(PictureFit::Contain)
            .size_px(window.0, window.1);
        let props = ZoomScrollProps::new(window.0, window.1)
            .range(1.0, CLOSEST)
            .scrollbars(false)
            .zoom(self.zoom.clone());
        let (zoom, away) = (self.zoom.clone(), navigation.clone());
        let picture = Stack::new()
            .key("picture")
            .id("phone-image-picture")
            .size(FILL, FILL)
            .on_click(self.parts.toggle())
            .on_swipe(move |event: SwipeEvent| {
                // A finger moves a picture that is larger.
                let is_whole = zoom.get_untracked() <= 1.0;
                if is_whole && event.fingers == 1 && event.direction == SwipeDirection::Down {
                    away.close_image();
                }
            })
            .child(ZoomScroll::mount(ctx, props, picture));
        let all = all.child(picture);
        if !self.parts.are_shown(ctx) {
            return all;
        }

        let right = frame.width - edges.side - TARGET;
        let low = frame.height - edges.bottom - TARGET;
        let target = (TARGET, TARGET);
        let close = over_button(&tokens, tokens.text, Icon::Close)
            .id("phone-image-close")
            .on_click(navigation.on_press(|navigation| {
                navigation.close_image();
            }))
            .named(msg::common_close());
        let author = chip(&tokens, TARGET, 14.0, GAP)
            .id("phone-image-author")
            .flex_shrink(1.0)
            .child(text(TextRole::Control, tokens.text, &image.author));
        let saving = Saving::of(image.file, (&image.name, &image.size), image.download);
        let save = save_button(&tokens, tokens.text, image.download, |color, glyph| {
            over_button(&tokens, color, glyph)
        })
        .id("phone-image-download");
        let save: Element = match saving.press {
            Some(_) if lost_in_front(navigation.model()).is_some() => {
                deaf(save).named(&saving.called)
            }
            Some(command) => save
                .on_click(navigation.model().command(command))
                .named(&saving.called),
            None => save.off().into(),
        };
        let room = (right - edges.side - GAP, TARGET);
        let parts = &self.parts;
        let close = parts.over(&tokens, "close", (right, edges.top), target, close);
        let author = parts.over(&tokens, "author", (edges.side, edges.top), room, author);
        all.child(close.ref_element(parts.first()))
            .child(author)
            .child(parts.over(&tokens, "download", (right, low), target, save))
    }
}
