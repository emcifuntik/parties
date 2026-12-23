//! The rows the pages of a party share: a voice room, somebody in it, a text
//! channel, and the picture of a party.

use lurq::{
    app::{
        events::{LongPressEvent, MouseEvent},
        window::{Haptic, WindowHandle},
    },
    components::{Button, Rect, Row, Text},
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, color::Color},
};

use super::{
    frame::{ICON, MARGIN, TARGET},
    navigation::Navigation,
    places::Place,
};
use crate::{
    commands::Command,
    components::{
        avatar::{AvatarLook, avatar, party_picture},
        control::stop,
        icon::{Icon, icon},
        surface::{FILL, surfaced},
    },
    model::{PartyIcon, Picture, RoomActivity, RoomId, RoomMember, TextChannel},
    msg,
    theme::{
        Animated, Surface, TextRole, Tokens,
        tokens::{RADIUS_BLOCK, RADIUS_CONTROL},
        typography::{fixed, text},
    },
    view_model::ShellModel,
};

/// Height of a room and of a channel.
pub(super) const ROW: f32 = 48.0;
/// Height of somebody in a room: the least a finger needs.
pub(super) const PERSON: f32 = TARGET;
/// Side of the picture of a party.
pub(super) const PARTY_PICTURE: f32 = 48.0;

/// Side of the picture of somebody in a room, and of the sign that says what
/// they do.
const PICTURE: f32 = 28.0;
const SIGN: f32 = 18.0;
/// Height of a badge that counts, and the least of its width.
const BADGE: f32 = 20.0;

/// A row that is pressed as a whole, `height` high: it does not dim but fills.
pub(super) fn row(tokens: &Tokens, height: f32) -> Button {
    stop(tokens)
        .cursor(CursorIcon::Pointer)
        .width(FILL)
        .height(height)
        .padding_horizontal(MARGIN)
        .spacing(MARGIN)
        .align_items(Alignment::Center)
        .rounded(RADIUS_CONTROL)
        .press_fill(tokens.row_hover.fill)
}

/// The text a row begins with: it has the room that the rest of the row
/// leaves.
pub(super) fn first(name: Text) -> Row {
    Row::new().flex(1.0).child(name)
}

/// A voice room called `name`, and `people`: how many are in it, in the words
/// of the page. The one the user is in is lit.
pub(super) fn room_row(tokens: &Tokens, name: &str, people: &str, lit: bool) -> Button {
    let (glyph, color) = if lit {
        (tokens.accent, tokens.accent)
    } else {
        (tokens.text_secondary, tokens.text)
    };
    let row = row(tokens, ROW)
        .child(icon(Icon::Speaker, ICON, glyph))
        .child(first(text(TextRole::Label, color, name)));
    if people.is_empty() {
        row
    } else {
        row.child(fixed(TextRole::Control, tokens.text_muted, people))
    }
}

/// Goes into `room`, or only shows it where the user is `there` already.
pub(super) fn into_room(
    navigation: &Navigation,
    window: &WindowHandle,
    room: RoomId,
    there: bool,
) -> impl Fn(MouseEvent) + Send + Sync + 'static {
    let window = window.clone();
    navigation.on_press(move |navigation| {
        if there {
            navigation.open_own_room();
            return;
        }
        window.haptic(Haptic::Light);
        navigation.model().dispatch(Command::JoinRoom(room));
        navigation.open(Place::Room);
    })
}

/// Somebody in a room, `is_self` for the user.
pub(super) fn person_row(tokens: &Tokens, person: &RoomMember, is_self: bool) -> Button {
    let speaks = person.activity == RoomActivity::Speaking;
    let look = AvatarLook::plain(PICTURE).speaking(speaks);
    let name = text(TextRole::Label, tokens.text_body, &person.name);
    let row = row(tokens, PERSON).child(avatar(tokens, &person.avatar, look));
    let row = if is_self {
        let you = format!("({})", msg::common_you());
        let you = fixed(TextRole::Label, tokens.text_body, &you);
        row.child(first(name).spacing(4.0).child(you))
    } else {
        row.child(first(name))
    };
    match Icon::of_activity(person.activity) {
        Some(glyph) => row.child(icon(glyph, SIGN, activity_color(tokens, person.activity))),
        None => row,
    }
}

pub(super) fn activity_color(tokens: &Tokens, activity: RoomActivity) -> Color {
    match activity {
        RoomActivity::Speaking | RoomActivity::SharingScreen => tokens.accent,
        RoomActivity::Listening | RoomActivity::Muted | RoomActivity::Deafened => tokens.text_muted,
    }
}

/// A text channel, and at its end what is new in it.
pub(super) fn channel_row(tokens: &Tokens, channel: &TextChannel) -> Button {
    let mentions = channel.mention_badge();
    let is_new = channel.unread || mentions.is_some();
    let color = if is_new {
        tokens.text
    } else {
        tokens.text_secondary
    };
    let row = row(tokens, ROW)
        .child(icon(Icon::Hash, ICON, tokens.text_muted))
        .child(first(text(TextRole::Label, color, &channel.name)));
    let id = channel.id.0;
    match mentions {
        Some(count) => {
            row.child(badge(tokens, BADGE, &count).id(format!("phone-channel-{id}-mentions")))
        }
        None if channel.unread => {
            row.child(dot(tokens.accent).id(format!("phone-channel-{id}-unread")))
        }
        None => row,
    }
}

/// A number on the accent, `height` high and at least as wide.
pub(super) fn badge(tokens: &Tokens, height: f32, count: &str) -> Row {
    Row::new()
        .height(height)
        .min_width(height)
        .padding_horizontal(4.0)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .rounded(height / 2.0)
        .background(tokens.accent)
        .child(fixed(TextRole::MicroStrong, tokens.on_accent, count))
}

/// Side of a [`dot`].
pub(super) const DOT: f32 = 8.0;

pub(super) fn dot(color: Color) -> Rect {
    Rect::new(DOT, DOT).rounded(DOT / 2.0).background(color)
}

/// The picture a party chose, or its sign. It is lit for the one the user is
/// connected to.
pub(super) fn party_tile(
    tokens: &Tokens,
    sign: PartyIcon,
    picture: Option<&Picture>,
    lit: bool,
) -> Row {
    let (surface, color) = if lit {
        (tokens.tile_party, tokens.accent)
    } else {
        (tokens.tile, tokens.text_secondary)
    };
    let tile = surfaced!(
        Row::new()
            .size(PARTY_PICTURE, PARTY_PICTURE)
            .align_items(Alignment::Center)
            .justify(Justify::Center),
        Surface {
            radius: RADIUS_BLOCK,
            ..surface
        }
    );
    match picture {
        Some(picture) => tile.child(party_picture(picture, PARTY_PICTURE, RADIUS_BLOCK)),
        None => tile.child(icon(Icon::of_party(sign), 22.0, color)),
    }
}

/// The handler of a finger that rests on a row: it feels that it was heard.
pub(super) fn rests(
    model: &ShellModel,
    window: &WindowHandle,
    command: Command,
) -> impl Fn(LongPressEvent) + Send + Sync + 'static {
    let (model, window) = (model.clone(), window.clone());
    move |event: LongPressEvent| {
        event.stop_propagation();
        // Taken, so that lifting the finger presses nothing.
        event.prevent_default();
        window.haptic(Haptic::Medium);
        model.dispatch(command.clone());
    }
}
