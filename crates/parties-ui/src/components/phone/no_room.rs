//! The page of the room while there is none to show: the rooms to go into,
//! or the way to a party that has some.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Column, Rect, Row},
    node::Element,
};

use super::{
    buttons::wide_button,
    frame::{Frame, MARGIN},
    long_list::{LongList, height, placed},
    navigation::Navigation,
    panel::{middle, nothing, panel, panels, says},
    places::Tab,
    rows::{ROW, into_room, room_row},
};
use crate::{
    components::{surface::FILL, tokens},
    model::VoiceRoom,
    msg,
    theme::Tokens,
};

/// Around the rows of the panel, and the line under each but the last.
const PADDING: f32 = 4.0;
const RULE: f32 = 1.0;

pub(super) struct NoRoom {
    list: LongList,
}

impl Component for NoRoom {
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
        let model = ctx.props::<Navigation>().model().clone();
        let rooms = model.voice_rooms();
        let mut page = Column::new().size(FILL, FILL);
        // Who talks in a room of another party is in one, or soon will be.
        if !model.me().can_leave() {
            let words = says(&tokens, msg::phone_no_room(), msg::phone_no_room_hint());
            page = page.child(words.id("phone-no-room"));
        }
        let page = if rooms.is_empty() {
            page.child(nothing(&tokens, msg::phone_no_rooms()).id("phone-no-rooms"))
        } else {
            let list = self.rooms(ctx, &tokens, &frame, &rooms);
            page.child(list)
        };
        middle(&frame, page).height(FILL)
    }

    fn after_layout(&self) {
        self.list.after_layout();
    }
}

impl NoRoom {
    /// The panel with `rooms`: as high as they are, and no higher than the
    /// page has room for.
    fn rooms(&self, ctx: &mut Ctx, tokens: &Tokens, frame: &Frame, rooms: &[VoiceRoom]) -> Column {
        let (navigation, window) = (ctx.props::<Navigation>().clone(), ctx.window());
        let last = rooms.len() - 1;
        let rows = rooms.iter().enumerate().map(|(index, room)| {
            let ruled = index < last;
            ((room, ruled), if ruled { ROW + RULE } else { ROW })
        });
        let rows = placed(rows, 0.0);
        let around = (PADDING, frame.height);
        let list = self.list.list(
            &rows,
            around,
            |_| true,
            |(room, ruled), stop| {
                let row = room_row(tokens, &room.name, &people(room.members.len()), false)
                    .id(format!("phone-room-{}", room.id.0))
                    .focus_row(stop)
                    .on_click(into_room(&navigation, &window, room.id, false));
                let mut place = Column::new().width(FILL).child(row);
                if *ruled {
                    let rule = Rect::new(FILL, RULE).background(tokens.hairline);
                    place = place.child(
                        Row::new()
                            .width(FILL)
                            .padding_horizontal(MARGIN)
                            .child(rule),
                    );
                }
                (format!("room-{}", room.id.0), place.into())
            },
        );
        let content = Column::new().width(FILL).padding(PADDING).child(list);
        let content = self.list.scrolls(tokens, content).height(FILL);
        let panel = panel(tokens, content)
            .id("phone-rooms")
            .height(height(&rows) + 2.0 * PADDING)
            .flex_shrink(1.0);
        panels().flex(1.0).child(panel)
    }
}

/// How many people are in a room, written out.
pub(super) fn people(count: usize) -> String {
    match count {
        0 => msg::phone_room_empty().to_owned(),
        people => msg::home_people(people),
    }
}

/// The page of a party while none is in front: where to open one.
pub(super) fn no_party(tokens: &Tokens, frame: &Frame, navigation: &Navigation) -> Column {
    let plain = (tokens.control, tokens.text);
    let button = wide_button(tokens, plain, None, msg::home_title())
        .id("phone-to-parties")
        .on_click(navigation.on_press(|navigation| {
            navigation.press(Tab::Parties);
        }));
    let page = Column::new()
        .width(FILL)
        .child(says(tokens, msg::phone_no_party(), msg::phone_no_party_hint()).id("phone-no-party"))
        .child(panels().child(button));
    middle(frame, page)
}
