//! The page of the voice room the user is in, or on the way into: its streams,
//! and under them, or beside them in a low window, the music and the people.

use std::collections::HashSet;

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Column, ScrollVertical, Stack},
    layout::{scrollbar::ScrollBarStyle, text_style::TextAlign},
    node::{Element, padding::Padding},
};

use super::{
    connection_lost::lost_in_front,
    frame::{BAR_HEIGHT, Frame, MARGIN},
    long_list::{LongList, height, in_columns},
    navigation::Navigation,
    own_room::{OwnRoom, is_filled, key_of},
    stage::{self, STILLS, stage, stills},
    tiles::{MUSIC, TILE, columns, music, tile},
    voice_notice::OnTheWay,
};
use crate::{
    components::{Arrivals, surface::FILL, tokens},
    model::{RoomId, RoomMember, StreamSource, UserId},
    msg,
    theme::{Animated, Enter, Exit, TextRole, Tokens, typography::paragraph},
    view_model::ShellModel,
};

/// Space above the first block of the page and between two of them.
const OVER: f32 = 4.0;
const BETWEEN: f32 = MARGIN;
/// The people of an upright phone, side by side.
const COLUMNS: usize = 3;
/// How much of the width of a low window the stage takes at most.
const LOW_STAGE: f32 = 0.6;

/// What came into the room after its page was opened comes in with a motion.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Arrived {
    Stage,
    Stream(UserId, StreamSource),
    Person(UserId),
}

pub(super) struct Room {
    /// What scrolls while the phone is upright, and what does in a low window.
    /// Each is where it was when the phone is turned back.
    upright: LongList,
    low: LongList,
    arrivals: Arrivals<RoomId, Arrived>,
}

impl Component for Room {
    type Props = Navigation;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            upright: LongList::new(ctx),
            low: LongList::new(ctx),
            arrivals: Arrivals::new(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        self.upright.begin();
        self.low.begin();
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let navigation = ctx.props::<Navigation>().clone();
        let model = navigation.model();
        // While the party is lost its room may be gone for a while.
        let Some(own) = OwnRoom::of(model) else {
            return Element::new();
        };
        let known = self.arrivals.opened_with(own.room.id, || everything(&own));
        // The last render before the page goes behind a stream or another tab.
        if is_filled(model) || !ctx.is_in_front() {
            self.arrivals.forget();
        }
        let page = Page {
            tokens: &tokens,
            own: &own,
            known: &known,
        };
        let width = frame.width - frame.left - frame.right - 2.0 * MARGIN;
        // Nothing is shown of the streams of a party that is lost: what says
        // so stands in their place.
        let is_lost = lost_in_front(model).is_some();
        let has_streams = !is_lost && own.on_stage().is_some();
        if frame.low {
            return self
                .low(ctx, &page, &navigation, (width, has_streams))
                .into();
        }
        let mut content = blocks().keeps_leaving();
        let mut above = OVER;
        if has_streams {
            let (streams, height) = page.streams(model, (width, (width * stage::SHAPE).round()));
            content = content.child(streams.key("streams").leaving(tokens.motion, Exit::Fade));
            above += height + BETWEEN;
        }
        let list = &self.upright;
        let people = people(ctx, (list, &page), &navigation, (width, above), COLUMNS);
        let page = list.scrolls(&tokens, content.child(people));
        Stack::new()
            .size(FILL, FILL)
            .child(page.height(FILL))
            .into()
    }

    fn after_layout(&self) {
        self.upright.after_layout();
        self.low.after_layout();
    }
}

/// All that has a motion of its own when it comes into the room.
fn everything(own: &OwnRoom) -> HashSet<Arrived> {
    let people = own.people().map(|person| person.user);
    let streams = own.room.streams.iter().map(key_of);
    let stage = own.on_stage().map(|_| Arrived::Stage);
    people
        .map(Arrived::Person)
        .chain(streams.map(|(owner, source)| Arrived::Stream(owner, source)))
        .chain(stage)
        .collect()
}

/// The blocks of the page under each other.
fn blocks() -> Column {
    Column::new().width(FILL).spacing(BETWEEN).padding_custom(
        Padding::new()
            .top(OVER)
            .right(MARGIN)
            .bottom(MARGIN)
            .left(MARGIN),
    )
}

/// The stage of a low window: no higher than what the page has beside the
/// stills, so that all of it is seen, and no lower than its buttons need. The
/// line over the controls takes `over_controls` of the page.
fn low_stage(frame: &Frame, own: &OwnRoom, over_controls: f32, width: f32) -> (f32, f32) {
    let bars = BAR_HEIGHT + frame.under_bars() + over_controls;
    let mut room = frame.height - frame.top - frame.head() - bars - OVER;
    if own.beside_stage().next().is_some() {
        room -= BETWEEN + STILLS;
    }
    let widest = width * LOW_STAGE;
    let high = (widest * stage::SHAPE).min(room).max(stage::LEAST);
    ((high / stage::SHAPE).min(widest).floor(), high.floor())
}

/// What a render of the page draws from.
struct Page<'a> {
    tokens: &'a Tokens,
    own: &'a OwnRoom,
    /// What was there when the page was opened.
    known: &'a HashSet<Arrived>,
}

impl Page<'_> {
    /// `part` with the motion it comes in with, if it came later, and the one
    /// it leaves with.
    fn moving(&self, what: Arrived, part: Stack) -> Stack {
        let part = part.leaving(self.tokens.motion, Exit::Fade);
        if self.known.contains(&what) {
            part
        } else {
            part.entering(self.tokens.motion, Enter::Tile)
        }
    }

    /// The stage, `size` large, with the stills under it, and the height of
    /// both.
    fn streams(&self, model: &ShellModel, size: (f32, f32)) -> (Column, f32) {
        let mut column = Column::new().width(size.0).spacing(BETWEEN).keeps_leaving();
        let mut height = size.1;
        if let Some(stage) = stage(self.tokens, model, self.own, size) {
            column = column.child(self.moving(Arrived::Stage, stage.key("stage")));
        }
        let comes = |stream: &_, still| {
            let (owner, source) = key_of(stream);
            self.moving(Arrived::Stream(owner, source), still)
        };
        if let Some(stills) = stills(self.tokens, model, self.own, comes) {
            column = column.child(stills.key("stills"));
            height += BETWEEN + STILLS;
        }
        (column, height)
    }
}

impl Room {
    /// The page of a low window, `width` wide between its margins: the streams
    /// at the left, if there are any to show, and the people beside them. The
    /// two are placed and do not push each other: one that leaves fades over
    /// what already stands in its place.
    fn low(
        &self,
        ctx: &mut Ctx,
        page: &Page<'_>,
        navigation: &Navigation,
        (width, has_streams): (f32, bool),
    ) -> Stack {
        let tokens = page.tokens;
        let model = navigation.model();
        let mut all = Stack::new().size(FILL, FILL).keeps_leaving();
        let mut start = 0.0;
        if has_streams {
            let frame = Frame::of(ctx);
            let way = ctx.use_context::<OnTheWay>();
            let over_controls = way.map_or(0.0, |way| way.over_controls(&model.me(), &frame));
            let size = low_stage(&frame, page.own, over_controls, width);
            start = size.0 + MARGIN;
            let (streams, _) = page.streams(model, size);
            let streams = Column::new()
                .padding_custom(Padding::new().top(OVER).bottom(MARGIN).left(MARGIN))
                .child(streams);
            let left = Stack::new()
                .key("streams")
                .absolute(0.0, 0.0, start, FILL)
                .leaving(tokens.motion, Exit::Fade)
                .child(
                    ScrollVertical::new(streams)
                        .scrollbar(ScrollBarStyle::hidden())
                        .size(FILL, FILL),
                );
            all = all.child(left);
        }
        let list = &self.low;
        let people = people(ctx, (list, page), navigation, (width - start, OVER), 1);
        let content = blocks().child(people);
        let right = Stack::new()
            .key("beside")
            .absolute(start, 0.0, width + 2.0 * MARGIN - start, FILL)
            .child(list.scrolls(tokens, content).height(FILL));
        all.child(right)
    }
}

/// The music and the people in a column `width` wide that begins `above`
/// under the start of what scrolls, `least` tiles or more in a row.
fn people(
    ctx: &mut Ctx,
    (list, page): (&LongList, &Page<'_>),
    navigation: &Navigation,
    (width, above): (f32, f32),
    least: usize,
) -> Column {
    let (tokens, own, model) = (page.tokens, page.own, navigation.model());
    let window = ctx.window();
    let frame = Frame::of(ctx);
    let mut column = Column::new()
        .key("people")
        .width(FILL)
        .spacing(BETWEEN)
        .keeps_leaving();
    let mut above = above;
    for (stream, owner) in own.music() {
        let is_heard = owner.user != own.me && !own.is_ahead;
        let row = music(tokens, model, stream, owner, is_heard);
        let place = Stack::new()
            .key(format!("music-{}", owner.user.0))
            .width(FILL)
            .child(row);
        let what = Arrived::Stream(stream.owner, stream.source);
        column = column.child(page.moving(what, place));
        above += MUSIC + BETWEEN;
    }
    let people: Vec<&RoomMember> = own.people().collect();
    let is_alone = people.len() == 1 && !own.is_ahead;
    let still = !LongList::all_tiles(people.len());
    let count = columns(width, least);
    let tile_width = (width - (count - 1) as f32 * MARGIN) / count as f32;
    let tiles = in_columns(people, count, (tile_width, TILE), MARGIN);
    let is_stop = |person: &&RoomMember| person.user != own.me;
    let list = list.tiles(&tiles, (above, frame.height), is_stop, |person, stop| {
        let tile = tile(tokens, model, &window, own, person, (tile_width, stop));
        let place = Stack::new().child(tile);
        // Of a long list tiles come and go as it scrolls.
        let place = if still {
            place
        } else {
            page.moving(Arrived::Person(person.user), place)
        };
        (person.user.0.to_string(), place)
    });
    column = column.child(list.key("tiles").id("phone-people").height(height(&tiles)));
    if is_alone {
        column = column.child(
            paragraph(TextRole::Body, tokens.text_muted, msg::phone_alone())
                .key("alone")
                .id("phone-alone")
                .width(FILL)
                .text_align(TextAlign::Center),
        );
    }
    column
}
