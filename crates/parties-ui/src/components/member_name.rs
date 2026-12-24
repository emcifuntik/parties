//! Who a row of the Members page is about: the picture, the name with its
//! marks and, on a narrow page, the day they joined under it.

use lurq::{
    components::{Column, Row},
    layout::Alignment,
};

use super::{
    avatar::{AvatarLook, avatar},
    icon::{Icon, icon},
    surface::FILL,
};
use crate::{
    model::{MemberRow, Presence},
    msg,
    theme::{
        TextRole, Tokens,
        typography::{fixed, if_any, text},
    },
};

/// The member of `row`. On a page that is not `narrow` the day they joined
/// has a column of its own.
pub(super) fn member_name(tokens: &Tokens, row: &MemberRow, narrow: bool) -> Row {
    let offline = row.presence == Presence::Offline;
    let name_color = if offline {
        tokens.text_secondary
    } else {
        tokens.text
    };
    let id = row.user.0;
    // The name gives way to what stands beside it and ends in an
    // ellipsis; "you" and the mark of a mute keep their width.
    let mut name = Row::new()
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::Label, name_color, &row.name).id(format!("member-row-{id}-name")));
    if row.is_self {
        name = name.child(fixed(
            TextRole::Caption,
            tokens.text_muted,
            msg::common_you(),
        ));
    }
    if row.server_muted {
        name = name.child(Row::new().id(format!("member-row-{id}-muted")).child(icon(
            Icon::MicOff,
            14.0,
            tokens.danger_icon,
        )));
    }
    let who = Row::new()
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(avatar(
            tokens,
            &row.avatar,
            AvatarLook::plain(28.0)
                .presence(row.presence)
                .dimmed(offline),
        ));
    if narrow {
        who.child(
            Column::new()
                .flex(1.0)
                .spacing(1.0)
                .child(name.width(FILL))
                .with_children(if_any(
                    text,
                    TextRole::Caption,
                    tokens.text_muted,
                    &row.joined,
                )),
        )
    } else {
        who.child(name.flex(1.0))
    }
}
