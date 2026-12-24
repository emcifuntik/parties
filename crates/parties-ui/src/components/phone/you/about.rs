//! "About": what somebody is asked for who reports a problem.

use lurq::{
    app::{component::Component, ctx::Ctx},
    node::Element,
};

use super::scrolls;
use crate::{
    components::{
        phone::{
            frame::Frame,
            navigation::Navigation,
            panel::panels,
            setting_rows::{rows_panel, says_that},
        },
        tokens,
    },
    msg,
    theme::TextRole,
};

pub(super) struct About;

impl Component for About {
    type Props = Navigation;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let app = ctx.props::<Navigation>().model().app();
        let version = (TextRole::Control, app.version.as_str());
        let build = (TextRole::Code, app.build.as_str());
        let mut rows = vec![
            says_that(&tokens, msg::phone_version(), version, "phone-version"),
            says_that(&tokens, msg::app_build(), build, "phone-build"),
        ];
        // An application in one language has nothing to say of it.
        if let Some(language) = &app.language {
            let language = (TextRole::Control, language.as_str());
            let name = msg::app_language();
            rows.push(says_that(&tokens, name, language, "phone-language"));
        }
        let rows = rows.into_iter().map(Element::from);
        scrolls(&tokens, &frame, panels().child(rows_panel(&tokens, rows)))
    }
}
