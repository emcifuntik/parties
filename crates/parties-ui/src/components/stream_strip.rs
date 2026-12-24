//! The strip under a stream that is watched: a small picture of every
//! stream of the room, and the people who share none.
//!
//! With two streams or more that have a picture, each has a tile, the one
//! on show too: a press puts the stream of a tile on show. With one there
//! is nothing to switch to, and the strip has the people without its owner.
//! Music has no picture: whoever shares only that is a person with a sign.
//!
//! The pictures are the stills of the room's tiles ([`RoomStream::preview`]),
//! also of the stream that plays above: no stream is received for the strip.
//! Of the user's own streams it is the still the others are sent.
//!
//! What does not fit is scrolled to: with the wheel, with the arrow over the
//! end behind which there is more, and by the keyboard, which goes through
//! the streams as one stop. The strip scrolls by itself only to the stream
//! that comes on show.
//!
//! Every tile has a place of its own in the row, reckoned here: one that
//! fades out leaves its place at once to those that stay.

use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use lurq::{
    app::{
        component::Component,
        ctx::{Ctx, FocusHandle, Timeout},
        events::{MouseEvent, ScrollEvent},
    },
    components::{Button, Row, ScrollHorizontal, Stack},
    core::{ElementRef, Signal},
    layout::{
        Alignment,
        layout_kind::{Justify, ScrollState},
        scrollbar::ScrollBarStyle,
    },
    node::Element,
};

use super::{
    card_place::OpensCard,
    control::{Grouped, Said, control},
    icon::{Icon, icon},
    person_tile::strip_tile,
    stream_tile::{Control, Shown, StreamName, StreamTile, StreamTileProps, stream_id},
    surface::{FILL, surfaced},
    tokens,
};
use crate::{
    model::{RoomMember, RoomStream, STRIP_TILES_FROM, StreamSource, UserId, VoiceRoom},
    msg,
    theme::{
        Animated, Enter, Exit, Surface, Tokens,
        tokens::{RADIUS_CHIP, RADIUS_MENU},
    },
    view_model::{CardSide, ShellModel},
};

/// The gap between the stream and the strip, and between its tiles.
pub(super) const GAP: f32 = 12.0;
/// Height of the strip.
pub(super) const STRIP: f32 = 116.0;
/// Width of the tile of a stream, which has the shape of a screen.
pub(super) const STREAM: f32 = 206.0;
/// The least the tile of a person is wide; the people share what the
/// streams leave.
const PERSON_LEAST: f32 = 176.0;
/// An arrow, and how far it stands from the end of the strip.
const ARROW: (f32, f32) = (28.0, 44.0);
const ARROW_INSET: f32 = 8.0;
/// How long after a press on an arrow its place takes the presses that
/// follow, when the arrow is gone: as long as the second press of a double
/// one may take.
pub const ARROW_LINGER: Duration = Duration::from_millis(500);
/// Less than this out of view is nothing to scroll to.
const SAME: f32 = 0.5;

#[derive(Clone, PartialEq)]
pub(super) struct StreamStripProps {
    pub(super) model: ShellModel,
    pub(super) me: UserId,
    pub(super) room: VoiceRoom,
    /// The stream above the strip.
    pub(super) on_show: StreamName,
    /// It is in a window of its own.
    pub(super) popped_out: bool,
    /// The width of the strip.
    pub(super) width: f32,
}

pub(super) struct StreamStrip {
    model: ShellModel,
    focus: FocusHandle,
    scroll: ScrollState,
    /// Whether there is more on the left and on the right.
    more: Signal<(bool, bool)>,
    /// The arrow that was pressed, for [`ARROW_LINGER`] or until the pointer
    /// moves off its place.
    pressed: Signal<Option<Side>>,
    lets_go: Timeout,
    drawn: Mutex<Drawn>,
    /// The tile the keyboard was on is gone.
    left_the_keyboard: AtomicBool,
}

/// What the strip was drawn with last.
#[derive(Default)]
struct Drawn {
    /// `None` before the first time.
    on_show: Option<StreamName>,
    tiles: Vec<Placed>,
}

/// A tile that is in the strip.
#[derive(Clone)]
struct Placed {
    id: String,
    /// The control of the tile of a stream.
    button: ElementRef,
    /// It came after the strip was first drawn.
    came: bool,
}

impl Drawn {
    /// Takes the tiles that are drawn now. Returns whether the keyboard was
    /// on one that is gone.
    fn follow(&mut self, ids: impl Iterator<Item = String>) -> bool {
        let first = self.on_show.is_none();
        let mut before = core::mem::take(&mut self.tiles);
        self.tiles = ids
            .map(|id| match before.iter().position(|tile| tile.id == id) {
                Some(known) => before.swap_remove(known),
                None => Placed {
                    id,
                    button: ElementRef::new(),
                    came: !first,
                },
            })
            .collect();
        before
            .iter()
            .any(|gone| gone.button.focus_signal().get_untracked())
    }

    fn tile(&self, id: &str) -> Option<&Placed> {
        self.tiles.iter().find(|tile| tile.id == id)
    }
}

/// The streams of the room that have a tile, each with who shares it.
fn streams(room: &VoiceRoom) -> Vec<(&RoomStream, &RoomMember)> {
    let shown: Vec<_> = room
        .streams
        .iter()
        .filter(|stream| stream.source != StreamSource::Music)
        .filter_map(|stream| {
            let mut members = room.members.iter();
            let owner = members.find(|member| member.user == stream.owner)?;
            Some((stream, owner))
        })
        .collect();
    if shown.len() < STRIP_TILES_FROM {
        return Vec::new();
    }
    shown
}

fn person_id(member: &RoomMember) -> String {
    format!("strip-person-{}", member.user.0)
}

/// Where the tiles stand in a strip `width` wide with `streams` tiles of
/// streams and `people` of persons.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Places {
    streams: usize,
    person: f32,
    /// The width of all of them: at least that of the strip.
    whole: f32,
}

impl Places {
    fn new(width: f32, streams: usize, people: usize) -> Self {
        let taken = streams as f32 * (STREAM + GAP);
        let shared = people as f32;
        let gaps = (shared - 1.0).max(0.0) * GAP;
        let person = ((width - taken - gaps) / shared.max(1.0)).max(PERSON_LEAST);
        let tiles = if people == 0 {
            (taken - GAP).max(0.0)
        } else {
            taken + shared * person + gaps
        };
        Self {
            streams,
            person,
            whole: tiles.max(width),
        }
    }

    fn stream(index: usize) -> (f32, f32) {
        (index as f32 * (STREAM + GAP), STREAM)
    }

    fn person(self, index: usize) -> (f32, f32) {
        let begins = self.streams as f32 * (STREAM + GAP);
        (begins + index as f32 * (self.person + GAP), self.person)
    }
}

impl Component for StreamStrip {
    type Props = StreamStripProps;

    fn create(ctx: &mut Ctx) -> Self {
        let pressed = ctx.signal(None);
        let lets_go = ctx.create_timeout(ARROW_LINGER, {
            let pressed = pressed.clone();
            move || pressed.set(None)
        });
        Self {
            model: ctx.props::<StreamStripProps>().model.clone(),
            focus: ctx.focus_handle(),
            scroll: ScrollState::new(),
            more: ctx.signal((false, false)),
            pressed,
            lets_go,
            drawn: Mutex::default(),
            left_the_keyboard: AtomicBool::new(false),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let props = ctx.props::<StreamStripProps>().clone();
        let StreamStripProps { model, room, .. } = &props;
        let streams = streams(room);
        // With one stream it is its owner who is not there again.
        let has_a_tile = |user: UserId| {
            user == props.on_show.0 && streams.is_empty()
                || streams.iter().any(|(_, owner)| owner.user == user)
        };
        let people: Vec<&RoomMember> = room.people_without(has_a_tile).collect();
        let places = Places::new(props.width, streams.len(), people.len());

        let name = |stream: &RoomStream| (stream.owner, stream.source);
        let mut drawn = self.drawn.lock().unwrap_or_else(PoisonError::into_inner);
        let ids = streams.iter().map(|(stream, _)| stream_id(name(stream)));
        if drawn.follow(ids.chain(people.iter().map(|member| person_id(member)))) {
            self.left_the_keyboard.store(true, Ordering::Relaxed);
        }
        if drawn.on_show.replace(props.on_show) != Some(props.on_show)
            && let Some(tile) = drawn.tile(&stream_id(props.on_show))
        {
            ctx.scroll_into_view(&tile.button);
        }

        let mut row = Row::new().width(places.whole).height(FILL).keeps_leaving();
        if !streams.is_empty() {
            let mut group = Row::new()
                .id("strip-streams")
                .absolute(0.0, 0.0, Places::stream(streams.len()).0 - GAP, FILL)
                .overflow_visible()
                .arrows()
                .keeps_leaving()
                .leaving(tokens.motion, Exit::Fade);
            for (index, (stream, owner)) in streams.iter().enumerate() {
                let Some(placed) = drawn.tile(&stream_id(name(stream))) else {
                    continue;
                };
                let tile = StreamTileProps {
                    model: model.clone(),
                    stream: (*stream).clone(),
                    owner: (*owner).clone(),
                    is_self: owner.user == props.me,
                    shown: Shown::of(name(stream) == props.on_show, props.popped_out),
                    button: Control(placed.button.clone()),
                };
                let tile = Element::component_keyed::<StreamTile>(placed.id.clone(), tile);
                group = group.child(place(&tokens, placed, Places::stream(index), tile));
            }
            row = row.child(group);
        }
        for (index, member) in people.iter().enumerate() {
            let Some(placed) = drawn.tile(&person_id(member)) else {
                continue;
            };
            let user = member.user;
            let tile = strip_tile(&tokens, member, (user == props.me, room.shares_music(user)))
                .opens_card(model, user, CardSide::Tile);
            row = row.child(place(&tokens, placed, places.person(index), tile));
        }
        drop(drawn);

        let mut strip = Stack::new()
            .id("stream-strip")
            .width(FILL)
            .height(STRIP)
            .rounded(RADIUS_MENU)
            .clip()
            .keeps_leaving()
            .child(
                ScrollHorizontal::new(row)
                    .id("strip-scroll")
                    .with_scroll_state(self.scroll.clone())
                    .scrollbar(ScrollBarStyle::hidden())
                    .fill_width(true)
                    .wheel_across(true)
                    .width(FILL)
                    .height(FILL),
            );
        let (back, more) = self.more.get();
        let step = (props.width - STREAM - GAP).max(STREAM + GAP);
        let right = props.width - ARROW_INSET - ARROW.0;
        for (side, there, x) in [(Side::Back, back, ARROW_INSET), (Side::More, more, right)] {
            if there {
                strip = strip.child(self.arrow(&tokens, side, x, step));
            } else if self.pressed.get() == Some(side) {
                strip = strip.child(self.catcher(side, x));
            }
        }
        strip
    }

    fn after_layout(&self) {
        let left = self.scroll.scroll_x();
        let most = self.scroll.content_width() - self.scroll.viewport_width();
        let more = (left > SAME, left < most - SAME);
        if self.more.get_untracked() != more {
            self.more.set(more);
        }
        if self.left_the_keyboard.swap(false, Ordering::Relaxed) {
            let drawn = self.drawn.lock().unwrap_or_else(PoisonError::into_inner);
            let on_show = drawn.on_show.and_then(|name| drawn.tile(&stream_id(name)));
            // The last tiles went: the stream itself is what is on show.
            match on_show {
                Some(tile) => self.focus.focus_visible(&tile.button),
                None => self.focus.focus_visible(&self.model.stream_area()),
            }
        }
    }
}

/// The place of a tile in the strip, which comes and goes with it.
fn place(
    tokens: &Tokens,
    placed: &Placed,
    (x, width): (f32, f32),
    tile: impl Into<Element>,
) -> Stack {
    let place = Stack::new()
        .key(format!("{}-place", placed.id))
        .absolute(x, 0.0, width, FILL)
        .leaving(tokens.motion, Exit::Fade)
        .child(tile);
    if placed.came {
        place.entering(tokens.motion, Enter::Tile)
    } else {
        place
    }
}

/// The two ends of the strip.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Back,
    More,
}

impl StreamStrip {
    /// The wheel turns the strip over an arrow too.
    fn turned(&self) -> impl Fn(ScrollEvent) + Send + Sync + 'static {
        let scroll = self.scroll.clone();
        move |event: ScrollEvent| {
            event.prevent_default();
            let turned = if event.delta_x == 0.0 {
                event.delta_y
            } else {
                event.delta_x
            };
            scroll.scroll_by(-turned, 0.0);
        }
    }

    /// Stands where the arrow of `side` was when the press on it reached the
    /// end: the second press of a double one is not for the tile under it.
    fn catcher(&self, side: Side, x: f32) -> Stack {
        let id = match side {
            Side::Back => "strip-back-was",
            Side::More => "strip-more-was",
        };
        let (pressed, lets_go) = (self.pressed.clone(), self.lets_go.clone());
        Stack::new()
            .id(id)
            .key(id)
            .absolute(x, (STRIP - ARROW.1) / 2.0, ARROW.0, ARROW.1)
            .on_mouse_down(move |event: MouseEvent| {
                event.stop_propagation();
                lets_go.restart();
            })
            .on_mouse_leave(move || pressed.set(None))
            .on_wheel(self.turned())
    }

    /// The arrow over an end behind which there is more. The keyboard
    /// scrolls the strip with the tiles it goes to and has no use for it.
    fn arrow(&self, tokens: &Tokens, side: Side, x: f32, step: f32) -> Button {
        let (id, glyph, name, by) = match side {
            Side::Back => (
                "strip-back",
                Icon::CaretLeft,
                msg::control_strip_back(),
                -step,
            ),
            Side::More => (
                "strip-more",
                Icon::CaretRight,
                msg::control_strip_more(),
                step,
            ),
        };
        let scroll = self.scroll.clone();
        let (pressed, lets_go) = (self.pressed.clone(), self.lets_go.clone());
        surfaced!(
            control(tokens).id(id).key(id),
            Surface {
                radius: RADIUS_CHIP,
                ..tokens.overlay_panel
            }
        )
        .absolute(x, (STRIP - ARROW.1) / 2.0, ARROW.0, ARROW.1)
        .focusable(false)
        .on_click(move |event: MouseEvent| {
            event.stop_propagation();
            scroll.scroll_by(by, 0.0);
            pressed.set(Some(side));
            lets_go.restart();
        })
        .on_wheel(self.turned())
        .called(name)
        .entering(tokens.motion, Enter::Fade)
        .leaving(tokens.motion, Exit::Fade)
        .child(
            Row::new()
                .width(FILL)
                .height(FILL)
                .rounded(RADIUS_CHIP)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .hover_fill(tokens.control_hover.fill)
                .child(icon(glyph, 14.0, tokens.text)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_people_share_what_the_streams_leave_and_are_never_narrow() {
        // Four people alone: as wide as the strip.
        let alone = Places::new(1108.0, 0, 4);
        assert_eq!((alone.person, alone.whole), (268.0, 1108.0));
        // Three streams and one person fit at 1440 to the pixel.
        let fits = Places::new(832.0, 3, 1);
        assert_eq!(fits.person(0), (654.0, 178.0));
        assert_eq!(fits.whole, 832.0);
        // Eight streams and twenty people.
        let many = Places::new(832.0, 8, 20);
        assert_eq!((many.person, many.whole), (PERSON_LEAST, 5492.0));
        assert_eq!(many.person(19).0 + PERSON_LEAST, 5492.0);
        // Streams keep their size and stand at the left.
        let streams = Places::new(832.0, 2, 0);
        assert_eq!((Places::stream(1), streams.whole), ((218.0, 206.0), 832.0));
        assert_eq!(Places::new(832.0, 0, 0).whole, 832.0);
    }
}
