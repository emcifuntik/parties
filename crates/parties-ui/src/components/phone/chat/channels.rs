//! The root page of the chat: the text channels of the party in front.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::Column,
    node::Element,
};

use crate::{
    components::{
        phone::{
            frame::{Frame, GAP},
            long_list::{LongList, placed},
            navigation::Navigation,
            panel::{middle, nothing, panel, panels},
            rows::{ROW, channel_row},
        },
        surface::FILL,
        tokens,
    },
    msg,
};

/// Around the rows of the panel.
const PADDING: f32 = GAP;

pub(in crate::components::phone) struct Channels {
    list: LongList,
}

impl Component for Channels {
    type Props = Navigation;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            list: LongList::new(ctx),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        self.list.begin();
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let navigation = ctx.props::<Navigation>().clone();
        let channels = navigation.model().text_channels();
        if channels.is_empty() {
            return nothing(&tokens, msg::phone_no_channels()).id("phone-no-channels");
        }
        let rows = placed(channels.iter().map(|channel| (channel, ROW)), 0.0);
        let around = (PADDING, frame.height);
        let list = self.list.list(
            &rows,
            around,
            |_| true,
            |channel, stop| {
                let id = channel.id;
                let row = channel_row(&tokens, channel)
                    .id(format!("phone-chat-{}", id.0))
                    .focus_row(stop)
                    .on_click(navigation.on_press(move |navigation| navigation.open_channel(id)));
                (id.0.to_string(), row.into())
            },
        );
        let content = Column::new().width(FILL).padding(PADDING).child(list);
        let content = self.list.scrolls(&tokens, content).height(FILL);
        let panel = panel(&tokens, content).id("phone-channel-list").flex(1.0);
        middle(&frame, panels().flex(1.0).child(panel)).height(FILL)
    }

    fn after_layout(&self) {
        self.list.after_layout();
    }
}
