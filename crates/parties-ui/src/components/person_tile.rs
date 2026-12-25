//! The tiles of the people in the voice room: on the stage, and in the
//! strip under a stream that is watched.

use lurq::{
    components::{Column, Row, Spacer},
    layout::{
        Alignment,
        layout_kind::{Justify, ShrinkLimit},
        text_style::TextAlign,
    },
    node::{CursorIcon, Element},
};

use super::{
    avatar::{AvatarLook, avatar},
    control::edgeless_stop,
    icon::{Icon, icon},
    room_members::renames,
    surface::{FILL, surfaced},
};
use crate::{
    model::{RoomActivity, RoomMember},
    msg,
    theme::{
        Surface, TextRole, Tokens,
        tokens::{RADIUS_CHIP, RADIUS_MENU},
        typography::{fixed, paragraph, text},
    },
    view_model::{OwnName, ShellModel},
};

/// Side of a person's picture on their tile, and the least it has on a low
/// one.
const AVATAR: f32 = 96.0;
const AVATAR_LEAST: f32 = 42.0;
/// Height of a tile without the picture: the name and the line under it
/// with the spaces between them, on a low tile.
const LOW_REST: f32 = 70.0;
/// The least a tile is high.
pub(super) const LEAST_HEIGHT: f32 = AVATAR_LEAST + LOW_REST;
/// From this height on a tile has the picture whole, and room for the hint
/// how the user renames themself: on a narrow tile it takes two lines, and in
/// a language with longer words three.
const ROOMY: f32 = 230.0;
/// The most lines the hint takes.
const HINT_LINES: f32 = 3.0;

/// What a person in the room is doing, as the line under their name.
/// The user's own says how they rename themself while they do nothing, where
/// the tile has `room_for_hint`.
fn activity_line(tokens: &Tokens, member: &RoomMember, room_for_hint: bool) -> Row {
    let line = Row::new().spacing(6.0).align_items(Alignment::Center);
    match member.activity {
        RoomActivity::Speaking => {
            line.child(icon(Icon::Speaking, 14.0, tokens.accent))
                .child(text(
                    TextRole::Detail,
                    tokens.accent_text,
                    msg::room_speaking(),
                ))
        }
        RoomActivity::Muted => line
            .child(icon(Icon::MicOff, 14.0, tokens.text_muted))
            .child(text(TextRole::Detail, tokens.text_muted, msg::room_muted())),
        RoomActivity::Deafened => line
            .child(icon(Icon::SpeakerOff, 14.0, tokens.text_muted))
            .child(text(
                TextRole::Detail,
                tokens.text_muted,
                msg::room_deafened(),
            )),
        // A sentence, which has as many lines as it needs: the row is higher
        // than the place it hangs from (`person_tile`).
        RoomActivity::Listening | RoomActivity::SharingScreen if room_for_hint => line
            .width(FILL)
            .height(HINT_LINES * TextRole::Detail.line())
            .align_items(Alignment::Start)
            .child(
                paragraph(TextRole::Detail, tokens.text_muted, msg::room_rename_hint())
                    .text_align(TextAlign::Center)
                    .flex(1.0),
            ),
        RoomActivity::Listening | RoomActivity::SharingScreen => line.child(text(
            TextRole::Detail,
            tokens.text_muted,
            msg::room_listening(),
        )),
    }
}

/// The name of the tile of somebody in the room.
pub(super) fn person_id(member: &RoomMember) -> String {
    format!("stage-person-{}", member.user.0)
}

/// A person in the room: picture, name and what they are doing. The tile of
/// whoever is speaking is lit. On a low tile (`height`) the picture is smaller.
pub(super) fn person_tile(
    tokens: &Tokens,
    model: &ShellModel,
    member: &RoomMember,
    is_self: bool,
    height: f32,
) -> Column {
    let roomy = height >= ROOMY;
    let (picture, space) = if roomy {
        (AVATAR, 20.0)
    } else {
        ((height - LOW_REST).clamp(AVATAR_LEAST, AVATAR), 12.0)
    };
    let speaking = member.activity == RoomActivity::Speaking;
    let surface = Surface {
        radius: RADIUS_MENU,
        ..if speaking {
            tokens.block_lit
        } else {
            tokens.block
        }
    };
    let words = text(TextRole::Title, tokens.text, &member.name);
    let name: Element = if is_self {
        // A double click on one's own name renames oneself in this party,
        // here as in the list of the room: the field opens there, with
        // the caret in it.
        renames(edgeless_stop(tokens), model, OwnName::Tile)
            .id("stage-own-name")
            .ref_element(model.own_tile_name())
            // Rounded for the ring of the keyboard; it has no fill of its own.
            .corner_radius(RADIUS_CHIP)
            .spacing(8.0)
            .align_items(Alignment::Center)
            .child(words)
            .child(fixed(
                TextRole::Caption,
                tokens.text_muted,
                msg::common_you(),
            ))
            .into()
    } else {
        words.into()
    };
    // One line high on every tile, whatever stands there. What is on a tile
    // is centred as one, and a hint that made its tile's higher would put the
    // picture and the name out of level with the others: its other lines hang
    // under this place.
    let under_the_name = Row::new()
        .width(FILL)
        .height(TextRole::Detail.line())
        .overflow_visible()
        .align_items(Alignment::Start)
        .justify(Justify::Center)
        .child(activity_line(tokens, member, is_self && roomy));
    // The name and the line under it have the width of the tile less
    // this, and end in an ellipsis in it.
    let tile = surfaced!(
        Column::new()
            .id(person_id(member))
            .padding_horizontal(8.0)
            .align_items(Alignment::Center)
            .justify(Justify::Center),
        surface
    )
    .child(avatar(
        tokens,
        &member.avatar,
        AvatarLook::plain(picture).speaking(speaking),
    ))
    .child(Spacer::new().height(space))
    .child(name)
    .child(Spacer::new().height(6.0))
    .child(under_the_name);
    if speaking {
        tile.class("speaking")
    } else {
        tile
    }
}

/// A person of the room in the strip under the stream. `music` says that
/// they share only music: a sign after the name, whatever they do, and the
/// line under it while they do nothing.
pub(super) fn strip_tile(
    tokens: &Tokens,
    member: &RoomMember,
    (is_self, music): (bool, bool),
) -> Row {
    let speaking = member.activity == RoomActivity::Speaking;
    let surface = Surface {
        radius: RADIUS_MENU,
        ..if speaking {
            tokens.block_lit
        } else {
            tokens.block
        }
    };
    let (status, status_color, mark) = match member.activity {
        RoomActivity::Speaking => (
            msg::room_speaking(),
            tokens.accent_text,
            Some((Icon::Speaking, tokens.accent)),
        ),
        RoomActivity::Muted => (
            msg::room_muted(),
            tokens.text_muted,
            Some((Icon::MicOff, tokens.text_muted)),
        ),
        RoomActivity::Deafened => (
            msg::room_deafened(),
            tokens.text_muted,
            Some((Icon::SpeakerOff, tokens.text_muted)),
        ),
        RoomActivity::Listening | RoomActivity::SharingScreen if music => {
            (msg::room_sharing_music(), tokens.text_muted, None)
        }
        RoomActivity::Listening | RoomActivity::SharingScreen => {
            (msg::room_listening(), tokens.text_muted, None)
        }
    };
    let mut name = Row::new()
        .spacing(8.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::Title, tokens.text, &member.name));
    if is_self {
        name = name.child(fixed(
            TextRole::Caption,
            tokens.text_muted,
            msg::common_you(),
        ));
    }
    if music {
        // The name gives way to the sign, which is all there is of the
        // stream here.
        name = Row::new()
            .spacing(6.0)
            .align_items(Alignment::Center)
            .child(name.flex_shrink(1.0))
            .child(
                icon(Icon::Music, 14.0, tokens.text_secondary)
                    .id(format!("strip-person-{}-music", member.user.0)),
            );
    }
    let mut tile = surfaced!(
        Row::new()
            .id(format!("strip-person-{}", member.user.0))
            .width(FILL)
            .height(FILL)
            .padding_horizontal(16.0)
            .spacing(12.0)
            .align_items(Alignment::Center)
            .cursor(CursorIcon::Default),
        surface
    )
    .child(avatar(
        tokens,
        &member.avatar,
        AvatarLook::plain(44.0).speaking(speaking),
    ));
    // The name and what the member does take what the picture leaves and
    // give way inside their own row: on a narrow tile the mark at the
    // right goes first, and only then the name ends in an ellipsis.
    let mut who = Row::new()
        .flex(1.0)
        .spacing(12.0)
        .align_items(Alignment::Center)
        .child(
            Column::new()
                .flex_shrink(1.0)
                .spacing(2.0)
                .child(name)
                .child(text(TextRole::Caption, status_color, status)),
        )
        .child(Spacer::new().flex(1.0));
    if let Some((glyph, color)) = mark {
        who = who.child(
            Row::new()
                .flex_shrink(1.0)
                .shrink_order(-1)
                .shrink_limit(ShrinkLimit::Drop)
                .child(icon(glyph, 16.0, color)),
        );
    }
    tile = tile.child(who);
    if speaking {
        tile.class("speaking")
    } else {
        tile
    }
}
