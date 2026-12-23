//! The four tabs at the lower edge.

use lurq::{
    app::{component::Component, ctx::Ctx, window::Haptic},
    components::{Button, Column, Row, Stack},
    layout::{Alignment, layout_kind::Justify},
    node::Element,
};

use super::{
    frame::{BAR_HEIGHT, ICON},
    navigation::Navigation,
    places::Tab,
    rows::{DOT, badge, dot},
};
use crate::{
    components::{
        control::{Grouped, Said, control},
        icon::{Icon, icon},
        surface::{FILL, glass},
        tokens,
    },
    model::TextChannel,
    msg,
    theme::{
        Animated, Surface, TextRole, Tokens, motion::clear, tokens::RADIUS_MENU, typography::text,
    },
};

/// Space between the edge of the bar and a tab.
const PADDING: f32 = 4.0;
/// Height of a badge, and the room for the widest: "99+".
const BADGE: f32 = 16.0;
const BADGE_ROOM: f32 = 40.0;
/// How far a mark reaches past the upper right corner of the icon.
const MARK_OUT: (f32, f32) = (8.0, 4.0);

impl Tab {
    const fn icon(self) -> Icon {
        match self {
            Self::Parties => Icon::Parties,
            Self::Room => Icon::Speaker,
            Self::Chat => Icon::Chat,
            Self::You => Icon::Profile,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Parties => msg::phone_tab_parties(),
            Self::Room => msg::phone_tab_room(),
            Self::Chat => msg::control_chat(),
            Self::You => msg::settings_group_you(),
        }
    }
}

pub(super) struct TabBar;

impl Component for TabBar {
    type Props = Navigation;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let navigation = ctx.props::<Navigation>().clone();
        let window = ctx.window();
        let chosen = navigation.place().tab();
        let mut row = Row::new().size(FILL, FILL).padding(PADDING).arrows();
        for tab in Tab::ALL {
            let mark = match tab {
                Tab::Chat => mark(&tokens, &navigation.model().text_channels()),
                Tab::Parties | Tab::Room | Tab::You => None,
            };
            let window = window.clone();
            let press = navigation.on_press(move |navigation| {
                if navigation.press(tab) {
                    window.haptic(Haptic::Selection);
                }
            });
            row = row.child(tab_button(&tokens, tab, tab == chosen, mark).on_click(press));
        }
        glass(&tokens.panel_reading, row)
            .id("phone-tabs")
            .width(FILL)
            .height(BAR_HEIGHT)
    }
}

fn tab_button(tokens: &Tokens, tab: Tab, chosen: bool, mark: Option<Element>) -> Button {
    let color = if chosen {
        tokens.accent
    } else {
        tokens.text_muted
    };
    let lit = tokens.control_lit;
    let surface = if chosen {
        lit
    } else {
        Surface {
            fill: clear(lit.fill),
            border: clear(lit.border),
            ..lit
        }
    };
    let mut picture =
        Stack::new()
            .size(ICON, ICON)
            .overflow_visible()
            .child(icon(tab.icon(), ICON, color));
    if let Some(mark) = mark {
        picture = picture.child(mark);
    }
    control(tokens)
        .id(format!("phone-tab-{}", tab.key()))
        .shows_page(chosen)
        .flex(1.0)
        .height(FILL)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .background(surface.fill)
        .border_inside(1.0, surface.border)
        .rounded(RADIUS_MENU)
        .follows_state()
        .child(
            Column::new()
                .align_items(Alignment::Center)
                .spacing(2.0)
                // The mark reaches out of the icon and of this column.
                .overflow_visible()
                .child(picture)
                .child(text(TextRole::Micro, color, tab.label())),
        )
}

/// What the tab of the chat says about `channels`: how many messages mention
/// the user, or that there is something to read.
fn mark(tokens: &Tokens, channels: &[TextChannel]) -> Option<Element> {
    let mentions = channels
        .iter()
        .fold(0_u32, |sum, channel| sum.saturating_add(channel.mentions));
    if let Some(count) = TextChannel::badge_of(mentions) {
        // It grows away from the icon, not over it.
        let (x, y) = (ICON + MARK_OUT.0 - BADGE, -MARK_OUT.1);
        let badge = badge(tokens, BADGE, &count).id("phone-tab-chat-badge");
        // Its place is wider than the icon, which would hold it in.
        let place = Row::new().absolute(x, y, BADGE_ROOM, BADGE).child(badge);
        return Some(place.into());
    }
    channels.iter().any(|channel| channel.unread).then(|| {
        let (x, y) = (ICON + MARK_OUT.0 - DOT, -MARK_OUT.1);
        dot(tokens.accent)
            .id("phone-tab-chat-dot")
            .absolute(x, y, DOT, DOT)
            .into()
    })
}
