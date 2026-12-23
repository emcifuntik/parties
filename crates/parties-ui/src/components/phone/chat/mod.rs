//! The chat: its channels, and a channel with its messages and what is
//! written into it.
//!
//! - [`channels`]: the root page of the tab.
//! - [`messages`]: the list of the messages and where it stands; [`message`]
//!   draws a line of it and [`attachments`] its images and files.
//! - [`composer`]: the field a message is written into, and [`lines`] what
//!   stands over it.
//! - [`menu`], [`emoji`]: what the sheets of a message show.
//! - [`image`]: an image that fills the phone.
//!
//! What a message says of itself and how a mention is written is the same as
//! on a desktop ([`message_facts`](crate::components::message_facts),
//! [`mentions`](crate::components::mentions)).

mod attachments;
mod channels;
mod composer;
mod emoji;
mod image;
mod lines;
mod menu;
mod message;
mod messages;
mod part;
mod place;

pub(super) use self::{
    channels::Channels,
    emoji::emoji_sheet,
    image::{FilledImage, OpenImage, ShownImage},
    menu::message_sheet,
};

use std::time::Duration;

use lurq::{
    app::{
        component::Component,
        ctx::{Ctx, Timeout},
        events::MouseEvent,
    },
    components::{Column, Stack},
    core::Signal,
    node::Element,
};

use self::{
    composer::{Composer, ComposerProps, may_not_write},
    lines::{names, purpose, typing, uploads},
    messages::{Messages, nobody_wrote, on_their_way},
    part::Listed,
};
use super::{
    connection_lost::lost_in_front,
    frame::{Frame, GAP},
    navigation::Navigation,
    panel::{middle, panel, panels},
};
use crate::{
    components::{surface::FILL, tokens},
    model::Chat,
    theme::{Tokens, tokens::RADIUS_PANEL},
};

/// How long messages may take before the page says that it waits.
const SAYS_IT_WAITS: Duration = Duration::from_millis(600);

/// The page of one channel. Another channel is another one.
pub(super) struct Channel {
    messages: Messages,
    /// The messages take long.
    is_slow: Signal<bool>,
    slow: Timeout,
}

impl Component for Channel {
    type Props = Navigation;

    fn create(ctx: &mut Ctx) -> Self {
        let is_slow = ctx.signal(false);
        let say = is_slow.clone();
        Self {
            messages: Messages::new(ctx),
            is_slow,
            slow: ctx.create_timeout(SAYS_IT_WAITS, move || say.set(true)),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let navigation = ctx.props::<Navigation>().clone();
        let model = navigation.model().clone();
        let chat = model.chat();
        let is_lost = lost_in_front(&model).is_some();
        let (may_write, typing_line) = (chat.may_write, chat.typing_line());
        let composer = ComposerProps {
            navigation: navigation.clone(),
            channel: chat.name.clone(),
            is_lost,
        };

        let mut content = Column::new().size(FILL, FILL).child(self.over_composer(
            ctx,
            &tokens,
            &frame,
            &navigation,
            chat,
        ));
        if let Some(line) = typing_line {
            content = content.child(typing(&tokens, &line));
        }
        // What was begun stays in the state, and is there again with the
        // right to write.
        if may_write {
            if let Some(line) = purpose(&tokens, &model) {
                content = content.child(line.inert(is_lost));
            }
            if let Some(line) = uploads(&tokens, &model) {
                content = content.child(line.inert(is_lost));
            }
        }
        let composer = if may_write {
            ctx.mount_keyed::<Composer>("composer", composer)
        } else {
            may_not_write(&tokens).into()
        };
        let composer = Column::new()
            .key("composer")
            .width(FILL)
            .padding(GAP)
            .child(composer);
        let content = Stack::new()
            .size(FILL, FILL)
            .rounded(RADIUS_PANEL)
            .clip()
            .child(content.child(composer));

        // Over the keyboard the page itself keeps the space.
        let under = if frame.keyboard_up { 0.0 } else { GAP };
        let panel = panel(&tokens, content).id("phone-chat-panel").flex(1.0);
        let panels = panels().padding_bottom(under).flex(1.0).child(panel);
        middle(&frame, panels).height(FILL)
    }

    fn after_layout(&self) {
        self.messages.after_layout();
    }
}

impl Channel {
    /// The messages with what lies over them. A tap on them sends the
    /// keyboard away.
    fn over_composer(
        &self,
        ctx: &mut Ctx,
        tokens: &Tokens,
        frame: &Frame,
        navigation: &Navigation,
        chat: Chat,
    ) -> Stack {
        let model = navigation.model();
        let is_empty = chat.items.is_empty();
        let says_it_waits = self.waits(is_empty && chat.loading);
        let is_lost = lost_in_front(model).is_some();
        let away = navigation.clone();
        let place = Stack::new()
            .key("messages")
            .width(FILL)
            .flex(1.0)
            .clip()
            .on_click(move |_: MouseEvent| {
                away.put_keyboard_away();
            });
        let names = model
            .mention()
            .filter(|picker| !picker.rows.is_empty() && chat.may_write && !is_lost)
            .map(|picker| names(tokens, frame, model, &picker));
        let (channel, may_write) = (chat.channel, chat.may_write);
        let has_newer = chat.has_newer;
        let is_whole = !chat.has_older && !has_newer;
        let messages = Listed {
            items: chat.items,
            has_older: chat.has_older,
            has_newer,
            is_loading: chat.loading,
            highlighted: chat.highlighted,
        };
        let is_loading = messages.is_loading;
        let list = self
            .messages
            .list(ctx, tokens, navigation, channel, messages, is_lost)
            .key("list");
        let mut place = place.child(list);
        if says_it_waits {
            place = place.child(on_their_way(tokens).key("waits"));
        } else if is_empty && is_whole && !is_loading {
            place = place.child(nobody_wrote(tokens, may_write).key("empty"));
        }
        if let Some(names) = names {
            return place.child(names);
        }
        match self
            .messages
            .to_newest(tokens, navigation, channel, has_newer)
        {
            Some(button) => place.child(button),
            None => place,
        }
    }

    /// Whether to say that the messages are on their way, while they `are`.
    fn waits(&self, are: bool) -> bool {
        let is_slow = self.is_slow.get();
        if !are {
            self.slow.cancel();
            if is_slow {
                self.is_slow.set(false);
            }
            return false;
        }
        if !is_slow && !self.slow.is_active() {
            self.slow.start();
        }
        is_slow
    }
}
