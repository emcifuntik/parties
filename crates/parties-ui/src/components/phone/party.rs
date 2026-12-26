//! A party: its voice rooms with the people in them, and its text channels.

use lurq::{
    app::{component::Component, ctx::Ctx, window::WindowHandle},
    components::{Column, Rect, Stack},
    node::Element,
};

use super::{
    frame::{Frame, GAP},
    long_list::{LongList, Placed, placed},
    navigation::Navigation,
    panel::{GROUP_TITLE, group_title, middle, nothing, panel, panels},
    rows::{PERSON, ROW, channel_row, into_room, person_row, rests, room_row},
};
use crate::{
    commands::Command,
    components::{
        surface::{FILL, surfaced},
        tokens,
    },
    model::{RoomId, RoomMember, TextChannel, UserId, VoiceRoom},
    msg,
    theme::Tokens,
};

/// Around the rows of the panel.
const PADDING: f32 = GAP;
/// Under the people of the room the user is in.
const UNDER_OWN: f32 = 6.0;

pub(super) struct Party {
    list: LongList,
}

/// What stands on a line of the page.
#[derive(Clone, Copy)]
enum Line<'a> {
    Title(&'static str, &'static str),
    /// A room, and whether the user is in it.
    Room(&'a VoiceRoom, bool),
    Person(RoomId, &'a RoomMember),
    /// The end of the block of the room the user is in.
    End,
    Channel(&'a TextChannel),
}

impl Component for Party {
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
        let window = ctx.window();
        let navigation = ctx.props::<Navigation>().clone();
        let model = navigation.model();
        let (rooms, channels, me) = (model.voice_rooms(), model.text_channels(), model.me());
        let rows = lines(&rooms, &channels, me.room_here().map(|room| room.id));
        let content: Element = if rows.is_empty() {
            nothing(&tokens, msg::phone_no_channels())
                .id("phone-no-channels")
                .into()
        } else {
            let around = (PADDING, frame.height);
            let list = self
                .list
                .list(&rows, around, Line::is_pressed, |line, stop| {
                    line_row(&tokens, &navigation, &window, me.user, line, stop)
                });
            let mut stack = Stack::new().width(FILL);
            if let Some((top, height)) = own_block(&rows) {
                let block = Rect::new(FILL, height).absolute(0.0, top, FILL, height);
                stack = stack.child(surfaced!(block, tokens.block_lit).id("phone-own-room"));
            }
            let content = Column::new()
                .width(FILL)
                .padding(PADDING)
                .child(stack.child(list));
            self.list.scrolls(&tokens, content).height(FILL).into()
        };
        let panel = panel(&tokens, content).id("phone-rooms").flex(1.0);
        middle(&frame, panels().flex(1.0).child(panel)).height(FILL)
    }

    fn after_layout(&self) {
        self.list.after_layout();
    }
}

impl Line<'_> {
    const fn height(&self) -> f32 {
        match self {
            Self::Title(..) => GROUP_TITLE,
            Self::Room(..) | Self::Channel(_) => ROW,
            Self::Person(..) => PERSON,
            Self::End => UNDER_OWN,
        }
    }

    const fn is_pressed(&self) -> bool {
        !matches!(self, Self::Title(..) | Self::End)
    }
}

/// The page from its top down: a group without rows is not there.
fn lines<'a>(
    rooms: &'a [VoiceRoom],
    channels: &'a [TextChannel],
    own: Option<RoomId>,
) -> Vec<Placed<Line<'a>>> {
    let mut lines = Vec::new();
    if !rooms.is_empty() {
        lines.push(Line::Title("voice", msg::channels_voice_rooms()));
    }
    for room in rooms {
        let is_own = own == Some(room.id);
        lines.push(Line::Room(room, is_own));
        lines.extend(
            room.members
                .iter()
                .map(|person| Line::Person(room.id, person)),
        );
        if is_own {
            lines.push(Line::End);
        }
    }
    if !channels.is_empty() {
        lines.push(Line::Title("text", msg::channels_text_channels()));
    }
    lines.extend(channels.iter().map(Line::Channel));
    placed(lines.into_iter().map(|line| (line, line.height())), 0.0)
}

/// Where the block around the room the user is in begins, and its height.
fn own_block(lines: &[Placed<Line<'_>>]) -> Option<(f32, f32)> {
    let first = lines
        .iter()
        .find(|line| matches!(line.item, Line::Room(_, true)))?;
    let end = lines.iter().find(|line| matches!(line.item, Line::End))?;
    Some((first.top, end.bottom() - first.top))
}

/// The row of `line` with its key, `stop` being its number among those the
/// arrows go through. `me` is the user.
fn line_row(
    tokens: &Tokens,
    navigation: &Navigation,
    window: &WindowHandle,
    me: UserId,
    line: &Line<'_>,
    stop: usize,
) -> (String, Element) {
    let model = navigation.model();
    match line {
        Line::Title(key, title) => (format!("title-{key}"), group_title(tokens, title).into()),
        Line::Room(room, is_own) => {
            let count = match room.members.len() {
                0 => String::new(),
                people => people.to_string(),
            };
            // Who is on the way out of it into another one is taken back.
            let is_there = *is_own && model.me().going_into.is_none();
            let row = room_row(tokens, &room.name, &count, *is_own)
                .id(format!("phone-room-{}", room.id.0))
                .focus_row(stop)
                .on_click(into_room(navigation, window, room.id, is_there));
            (format!("room-{}", room.id.0), row.into())
        }
        Line::Person(room, person) => {
            let card = Command::ToggleProfileCard(person.user);
            let row = person_row(tokens, person, person.user == me)
                .id(format!("phone-person-{}", person.user.0))
                .focus_row(stop)
                .on_click(model.command(card.clone()))
                .on_long_press(rests(model, window, card));
            (format!("person-{}-{}", room.0, person.user.0), row.into())
        }
        Line::End => ("end".to_owned(), Column::new().into()),
        Line::Channel(channel) => {
            let id = channel.id;
            let row = channel_row(tokens, channel)
                .id(format!("phone-channel-{}", id.0))
                .focus_row(stop)
                .on_click(navigation.on_press(move |navigation| navigation.open_channel(id)));
            (format!("channel-{}", id.0), row.into())
        }
    }
}
