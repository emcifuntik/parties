//! "Notifications": of what the user is told while they look elsewhere, and
//! how loud. A row leads here only where the application can tell anybody.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::Column,
    core::Signal,
    node::Element,
};

use super::{hint, inside, scrolls};
use crate::{
    commands::Command,
    components::{
        phone::{
            frame::Frame,
            navigation::Navigation,
            panel::{panel, panels},
            setting_rows::{SETTING, rows_panel, switch_row},
            slider::slider,
        },
        settings_app::SOUND_VOLUME_RANGE,
        surface::FILL,
        tokens,
    },
    model::AppSwitch,
    msg,
    theme::{TextRole, typography::paragraph},
};

/// What the user can be told of.
const NOTICES: [AppSwitch; 3] = [
    AppSwitch::NotifyMentions,
    AppSwitch::NotifyRoomJoins,
    AppSwitch::NotifyStreams,
];

pub(super) struct Notifications {
    volume_held: Signal<bool>,
}

impl Component for Notifications {
    type Props = Navigation;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            volume_held: ctx.signal(false),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let model = ctx.props::<Navigation>().model().clone();
        let app = model.app();
        let switches = NOTICES.map(|which| {
            let on = app.is_on(which);
            switch_row(&tokens, None, (which.title(), None), on, SETTING)
                .id(format!("phone-{}", which.slug()))
                .on_click(model.command(Command::SetAppSwitch(which, !on)))
                .into()
        });
        let volume = slider(
            &tokens,
            ("phone-sound-volume", msg::app_sound_volume()),
            (model.sound_volume_signal(), SOUND_VOLUME_RANGE),
            &msg::common_percent(app.sound_volume),
            &self.volume_held,
        );
        let when = paragraph(
            TextRole::Detail,
            tokens.text_muted,
            msg::phone_notify_hint(),
        );
        let sounds = inside(Column::new())
            .child(volume)
            .child(when.id("phone-notify-hint").width(FILL));
        let mut page = panels();
        if app.do_not_disturb {
            page = page.child(hint(&tokens, msg::app_do_not_disturb()).id("phone-not-disturbed"));
        }
        let page = page
            .child(rows_panel(&tokens, switches).id("phone-notices-of"))
            .child(panel(&tokens, sounds));
        scrolls(&tokens, &frame, page)
    }
}
