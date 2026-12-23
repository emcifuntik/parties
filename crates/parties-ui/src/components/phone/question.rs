//! A question before something that cannot be taken back.

use lurq::components::Column;

use super::{
    buttons::wide_button,
    frame::{Frame, GAP},
    sheet_parts::sheet,
};
use crate::{
    commands::Command,
    components::surface::FILL,
    model::Confirm,
    msg,
    theme::{TextRole, Tokens, typography::paragraph},
    view_model::ShellModel,
};

pub(super) fn asks(
    tokens: &Tokens,
    frame: &Frame,
    model: &ShellModel,
    confirm: &Confirm,
) -> Column {
    let accept = (tokens.control_danger, tokens.danger_label);
    let cancel = (tokens.control, tokens.text);
    let buttons = Column::new()
        .width(FILL)
        .spacing(GAP)
        .child(
            wide_button(tokens, accept, None, &confirm.accept)
                .id("phone-question-accept")
                .on_click(model.command(Command::AcceptPrompt)),
        )
        .child(
            wide_button(tokens, cancel, None, msg::common_cancel())
                .id("phone-question-cancel")
                // The first stop, though it is the last button: Enter must not
                // be what takes something away.
                .tab_index(1)
                .on_click(model.command(Command::CancelPrompt)),
        );
    sheet(frame)
        .id("phone-question")
        .child(
            paragraph(TextRole::HeadingLarge, tokens.text, &confirm.title)
                .id("phone-question-title")
                .width(FILL),
        )
        .child(
            paragraph(TextRole::Body, tokens.text_secondary, &confirm.body)
                .id("phone-question-body")
                .width(FILL),
        )
        .child(buttons)
}
