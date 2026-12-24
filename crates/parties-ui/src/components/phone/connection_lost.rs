//! What stands over the pages of a party that was lost, while the client
//! tries to get back to it.

use lurq::{
    components::{Column, Row, Stack},
    layout::Alignment,
    node::Element,
};

use super::{
    frame::Frame,
    navigation::Navigation,
    panel::{middle, panels},
    places::Place,
};
use crate::{
    components::{
        icon::{Icon, icon},
        surface::{FILL, glass},
    },
    model::Reconnecting,
    msg,
    theme::{
        Animated, Glass, TextRole, Tokens,
        typography::{paragraph, text},
    },
    view_model::ShellModel,
};

/// How much of the page under it still shows.
const UNDER: f32 = 0.5;

/// The loss `place` speaks of, if any: that of the party in front, on the
/// pages that show what is in it.
pub(super) fn lost_at(place: Place, navigation: &Navigation) -> Option<Reconnecting> {
    if !matches!(place, Place::Party | Place::Room | Place::Channel) {
        return None;
    }
    lost_in_front(navigation.model())
}

/// The loss of the party in front, while the client tries to get back to it.
pub(super) fn lost_in_front(model: &ShellModel) -> Option<Reconnecting> {
    let lost = model.reconnecting()?;
    let party = model.switcher().connected?;
    lost.is_of(party).then_some(lost)
}

/// `page`, which is the content of `place`, as it is, or, while its party is
/// `lost`, dim and deaf under the panel that says so. The messages of a
/// channel can still be read: that page itself says what of it is deaf.
pub(super) fn under(
    tokens: &Tokens,
    frame: &Frame,
    lost: Option<&Reconnecting>,
    place: Place,
    page: Element,
) -> Column {
    let mut content = Column::new().width(FILL).flex(1.0);
    if let Some(lost) = lost {
        content = content.child(middle(frame, panels().child(says_lost(tokens, lost))));
    }
    let page = Column::new()
        .key("under")
        .id("phone-page")
        .width(FILL)
        .flex(1.0)
        .follows_state()
        .child(page);
    content.child(if lost.is_some() && place != Place::Channel {
        page.class("dim").opacity(UNDER).inert(true)
    } else {
        page.opacity(1.0)
    })
}

fn says_lost(tokens: &Tokens, lost: &Reconnecting) -> Stack {
    let next = match &lost.rejoin {
        Some(room) => msg::phone_coming_back_to(room),
        None => msg::phone_coming_back().to_owned(),
    };
    let words = Column::new()
        .flex(1.0)
        .spacing(2.0)
        .child(text(
            TextRole::Title,
            tokens.text,
            msg::phone_connection_lost(),
        ))
        .child(
            paragraph(TextRole::Detail, tokens.text_secondary, &next)
                .id("phone-coming-back")
                .width(FILL),
        );
    let row = Row::new()
        .width(FILL)
        .padding(16.0)
        .spacing(14.0)
        .align_items(Alignment::Center)
        .child(icon(Icon::Warning, 24.0, tokens.idle))
        .child(words);
    let framed = Glass {
        border_top: tokens.idle_line,
        border_bottom: tokens.idle_line,
        ..tokens.panel_reading
    };
    glass(&framed, row).id("phone-connection-lost").width(FILL)
}
