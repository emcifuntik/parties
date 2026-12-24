//! "Name and picture": what others see of the user in every party.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Column, ReturnKey, Row},
    core::ElementRef,
    layout::{Alignment, text_style::TextAlign},
    node::Element,
};

use super::{inside, scrolls};
use crate::{
    commands::Command,
    components::{
        avatar::{AvatarLook, avatar},
        on_enter,
        phone::{
            buttons::wide_button,
            field::{field, input},
            frame::{Frame, GAP},
            navigation::Navigation,
            panel::{panel, panels},
            whole_page::InSight,
        },
        surface::FILL,
        tokens,
    },
    msg,
    theme::{TextRole, Tokens, typography::paragraph},
    view_model::ShellModel,
};

const PICTURE: f32 = 96.0;

pub(super) struct NameAndPicture {
    name: ElementRef,
    in_sight: InSight,
}

impl Component for NameAndPicture {
    type Props = Navigation;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            name: ElementRef::new(),
            in_sight: InSight::default(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let navigation = ctx.props::<Navigation>().clone();
        let model = navigation.model().clone();
        self.in_sight.follow(ctx, frame, &[&self.name]);

        let words = (msg::profile_display_name(), msg::profile_name_placeholder());
        // Leaving the field saves too, and what is saved already is not saved
        // again.
        let left = model.clone();
        let name = input(&tokens, model.display_name_signal(), words)
            .id("phone-display-name")
            .ref_element(self.name.clone())
            .return_key(ReturnKey::Done)
            .on_blur(move || left.dispatch(Command::CommitDisplayName));
        let name = on_enter(name, &self.name, move || {
            if !navigation.put_keyboard_away() {
                navigation.model().dispatch(Command::CommitDisplayName);
            }
        });
        let is_focused = self.name.focus_signal().get();
        let content = inside(Column::new())
            .align_items(Alignment::Center)
            .child(avatar(
                &tokens,
                &model.me().avatar,
                AvatarLook::plain(PICTURE),
            ))
            .child(picture_buttons(&tokens, &model))
            .child(
                paragraph(
                    TextRole::Detail,
                    tokens.text_muted,
                    msg::profile_picture_hint(),
                )
                .width(FILL)
                .text_align(TextAlign::Center),
            )
            .child(field(&tokens, words.0, name, is_focused));
        scrolls(&tokens, &frame, panels().child(panel(&tokens, content)))
    }
}

/// What can be done about the picture. Another one is a file of the device,
/// where the platform lets the user choose one; to take one away needs none.
fn picture_buttons(tokens: &Tokens, model: &ShellModel) -> Row {
    let plain = (tokens.control, tokens.text);
    let mut buttons = Row::new().width(FILL).spacing(GAP);
    if model.picks_files() {
        let change = wide_button(tokens, plain, None, msg::profile_change_picture())
            .id("phone-change-picture")
            .flex(1.0)
            .on_click(model.command(Command::ChangePicture));
        buttons = buttons.child(change);
    }
    if model.profile().picture.is_some() {
        let remove = wide_button(tokens, plain, None, msg::common_remove())
            .id("phone-remove-picture")
            .flex(1.0)
            .on_click(model.command(Command::RemovePicture));
        buttons = buttons.child(remove);
    }
    buttons
}
