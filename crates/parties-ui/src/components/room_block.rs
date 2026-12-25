//! A voice room of the left panel: its row, and the rows of its people. The
//! room the user is in is a lit block around both. While a member is held
//! every room is a block: a room that takes them has an outline, one that
//! does not is dim, and the one under the pointer lights up.

use lurq::{
    components::{Column, Spacer},
    core::ElementRef,
    layout::{Alignment, layout_kind::Justify},
    node::{Element, padding::Padding},
};

use super::{
    channel_list::ROW,
    control::{HasMenu, control},
    icon::{Icon, icon},
    member_hold::DIM,
    room_members::{MEMBER_ROW, rename_row, room_member},
    surface::FILL,
};
use crate::{
    commands::Command,
    model::{AdminChannel, RoomId, UserId, VoiceRoom},
    msg,
    theme::{
        Animated, Exit, Surface, TextRole, Tokens,
        motion::{self, ListRow},
        tokens::{RADIUS_BLOCK, RADIUS_CONTROL},
        typography::{fixed, text},
    },
    view_model::{RoomLook, ShellModel},
};

/// The surface behind the rows of a room. `lit` says that the user is in it.
fn surface(tokens: &Tokens, look: RoomLook, lit: bool) -> Surface {
    match (look, lit) {
        (RoomLook::Chosen, _) => Surface {
            radius: RADIUS_BLOCK,
            ..tokens.control_lit
        },
        (_, true) => tokens.block_lit,
        (RoomLook::Takes, false) => tokens.block,
        (RoomLook::Refuses | RoomLook::Usual, false) => Surface {
            fill: motion::clear(tokens.block.fill),
            border: motion::clear(tokens.block.border),
            ..tokens.block
        },
    }
}

/// What stands at the end of the row of a room: how many are in it, or what
/// letting go of whoever is held does.
fn at_the_end(
    tokens: &Tokens,
    model: &ShellModel,
    room: &VoiceRoom,
    look: RoomLook,
) -> Option<Element> {
    let id = |what: &str| format!("room-{}-{what}", room.id.0);
    if look == RoomLook::Chosen {
        let own = model
            .held()
            .is_some_and(|held| held.user == model.me().user);
        let words = if own {
            msg::channel_menu_join()
        } else {
            msg::room_move_here()
        };
        let words = fixed(TextRole::CaptionStrong, tokens.accent_text, words);
        return Some(words.id(id("takes")).into());
    }
    if model.says_moving(room.id) {
        let words = fixed(TextRole::Caption, tokens.text_muted, msg::room_moving());
        return Some(words.id(id("moving")).into());
    }
    let count = room.members.len();
    (count > 0).then(|| fixed(TextRole::Control, tokens.text_muted, &count.to_string()).into())
}

/// The block of a room: where a member who is held is let go over it.
pub(super) fn room_block(
    tokens: &Tokens,
    model: &ShellModel,
    room: &VoiceRoom,
    (lit, me, card_of): (bool, UserId, Option<UserId>),
    anchor: Option<&ElementRef>,
    renaming: Option<&ElementRef>,
) -> Column {
    let look = model.room_look(room.id);
    let (icon_color, name_color) = if lit || look == RoomLook::Chosen {
        (tokens.accent, tokens.text)
    } else {
        (tokens.text_muted, tokens.text_secondary)
    };
    let mut row = control(tokens)
        .id(format!("room-{}", room.id.0))
        .width(FILL)
        .height(ROW)
        .padding_horizontal(8.0)
        .spacing(8.0)
        .align_items(Alignment::Center)
        .rounded(RADIUS_CONTROL)
        // The room the user is in comes into view; another one is joined.
        .on_click(model.command(if lit {
            Command::ShowRoom
        } else {
            Command::JoinRoom(room.id)
        }))
        .has_menu(
            model,
            Command::OpenChannelMenu(AdminChannel::Voice(room.id)),
        )
        .child(icon(Icon::Speaker, 16.0, icon_color))
        .child(text(TextRole::Label, name_color, &room.name))
        .child(Spacer::new().flex(1.0));
    if let Some(anchor) = anchor {
        row = row.ref_element(anchor.clone());
    }
    if !lit {
        let hover = tokens.row_hover.fill;
        row = row.hover_fill(hover);
    }
    if let Some(end) = at_the_end(tokens, model, room, look) {
        row = row.child(end);
    }

    // In the lit block the rows touch; outside it they keep the panel's
    // 2 px rhythm, which each member's place holds above its row. A
    // member who leaves the room gives the place back: the row fades as
    // the ones under it move up.
    let leaves = if lit {
        ListRow::RoomMember
    } else {
        ListRow::RoomMemberApart
    };
    let mut block = Column::new().width(FILL).keeps_leaving().child(row);
    for member in &room.members {
        let is_self = member.user == me;
        let card_open = card_of == Some(member.user);
        let place = Column::new()
            .key(member_key(room.id, member.user))
            .width(FILL)
            .justify(Justify::End)
            .clip();
        block = match renaming.filter(|_| is_self) {
            // The field is higher than a row: its place is as high as it.
            Some(field) => block.child(
                place
                    .padding_top(leaves.slot_height() - MEMBER_ROW)
                    .child(rename_row(tokens, model, member, field)),
            ),
            None => block.child(
                place
                    .height(leaves.slot_height())
                    .leaving(tokens.motion, Exit::Row(leaves))
                    .child(room_member(
                        tokens,
                        model,
                        room,
                        member,
                        (is_self, card_open),
                    )),
            ),
        };
    }
    if lit {
        block = block
            .padding_custom(Padding::new().top(2.0).right(2.0).bottom(4.0).left(2.0))
            .class("lit-room");
    }
    let surface = surface(tokens, look, lit);
    let refuses = look == RoomLook::Refuses;
    block
        .class(match look {
            RoomLook::Usual => "room",
            RoomLook::Takes => "takes",
            RoomLook::Chosen => "chosen",
            RoomLook::Refuses => "refuses",
        })
        .background(surface.fill)
        .border_inside(1.0, surface.border)
        .rounded(surface.radius)
        .opacity(if refuses { DIM } else { 1.0 })
        .transition(motion::state_fill())
        .transition(motion::state_stroke())
        .transition(motion::dim())
}

fn member_key(room: RoomId, user: UserId) -> String {
    format!("room-{}-member-{}", room.0, user.0)
}
