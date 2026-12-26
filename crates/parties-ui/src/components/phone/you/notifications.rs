//! "Notifications": of what the user is told while they look elsewhere. A row
//! leads here only where the application can tell anybody.
//!
//! The page has no switch of a sound and none for the user's own stream: a
//! phone plays none of the interface sounds, and shares no screen.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::Column,
    node::Element,
};

use super::{hint, inside, scrolls};
use crate::{
    commands::Command,
    components::{
        control::Said,
        phone::{
            frame::Frame,
            navigation::Navigation,
            panel::{panel, panels},
            setting_rows::{SETTING, rows_panel, switch_row},
        },
        surface::FILL,
        tokens,
    },
    model::AppSwitch,
    msg,
    theme::{TextRole, typography::paragraph},
};

/// What the user can be told of.
pub(super) const NOTICES: [AppSwitch; 3] = [
    AppSwitch::NoticeMentions,
    AppSwitch::NoticeRoom,
    AppSwitch::NoticeStreams,
];

pub(super) struct Notifications;

impl Component for Notifications {
    type Props = Navigation;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let model = ctx.props::<Navigation>().model().clone();
        let app = model.app();
        let switches = NOTICES.map(|which| {
            let on = app.is_on(which);
            let row = switch_row(&tokens, None, (which.title(), None), on, SETTING)
                .id(format!("phone-{}", which.slug()))
                .on_click(model.command(Command::SetAppSwitch(which, !on)));
            match which.spoken_name() {
                Some(name) => row.called(&name).into(),
                None => row.into(),
            }
        });
        let when = paragraph(
            TextRole::Detail,
            tokens.text_muted,
            msg::phone_notify_hint(),
        );
        let when = inside(Column::new()).child(when.id("phone-notify-hint").width(FILL));
        let mut page = panels();
        if app.do_not_disturb {
            let line = msg::app_notifications_do_not_disturb();
            page = page.child(hint(&tokens, line).id("phone-not-disturbed"));
        }
        let page = page
            .child(rows_panel(&tokens, switches).id("phone-notices-of"))
            .child(panel(&tokens, when));
        scrolls(&tokens, &frame, page)
    }
}
