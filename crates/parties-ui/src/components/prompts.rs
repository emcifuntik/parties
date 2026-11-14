//! The small dialogs of a party: "Create a voice room", "Create a text
//! channel", "Rename channel", the join code the party menu creates, and the
//! question before something that cannot be taken back.
//!
//! [`size`] and [`content`] give the dialog layer what it needs; the layer
//! draws the scrim and the glass around it.

use lurq::{
    app::events::KeyboardEvent,
    components::{Column, Rect, Row, ScrollVertical, Spacer},
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element},
};

use super::{
    avatar::{AvatarLook, avatar},
    icon::{Icon, icon},
    icon_button,
    list_popup::opens_list,
    party_settings::{BUTTON, list_field, plain_button, primary_button, role_color},
    qr::qr_code,
    settings::switch,
    settings_voice::field_label,
    surface::{FILL, scrollbar, surfaced},
};
use crate::{
    commands::{AdminCommand, Command},
    model::{
        AdminChannel, Confirm, CreateChannel, JoinQr, ListField, NewJoinCode, Nickname, PickMark,
        PickRow, Picker, Prompt, RenameChannel, Role,
    },
    theme::{
        Surface, TextRole, Tokens,
        tokens::{RADIUS_CHIP, RADIUS_CONTROL},
        typography::{paragraph, text, text_input},
    },
    view_model::ShellModel,
};

const WIDTH: f32 = 440.0;
const PADDING: f32 = 24.0;
const TITLE: f32 = 24.0;
const FIELD: f32 = 40.0;
/// A label, the space under it and a field.
const LABELLED: f32 = 16.0 + 6.0 + FIELD;
/// The line of the switch of a private channel.
const SWITCH_LINE: f32 = 36.0;
/// The code of a new join code, in its box.
const CODE_BOX: f32 = 56.0;
/// The text of a question: two lines.
const QUESTION: f32 = 40.0;
/// A person or a role to pick.
const PICK_ROW: f32 = 40.0;
/// The side of the QR code of a join link.
const QR: f32 = 232.0;
/// The line under the title of a list to pick from.
const EXPLANATION: f32 = 20.0;

/// The height of the list of `picker`: its rows, up to as many as show
/// before it scrolls. The search narrows the rows and not the list, so
/// the dialog keeps its size while its field is typed into.
fn pick_list(picker: &Picker) -> f32 {
    picker.rows.len().clamp(1, Picker::VISIBLE_ROWS) as f32 * PICK_ROW
}

/// The size of the dialog of `prompt`.
pub(crate) fn size(prompt: &Prompt) -> (f32, f32) {
    let frame = PADDING * 2.0 + TITLE;
    let height = match prompt {
        Prompt::CreateChannel(create) if create.voice => {
            frame + 16.0 + LABELLED + 16.0 + LABELLED + 20.0 + BUTTON
        }
        Prompt::CreateChannel(_) => frame + 16.0 + LABELLED + 16.0 + SWITCH_LINE + 20.0 + BUTTON,
        Prompt::RenameChannel(_) | Prompt::Nickname(_) => {
            frame + 16.0 + LABELLED + 6.0 + 16.0 + 20.0 + BUTTON
        }
        Prompt::JoinCode(_) => {
            frame + 5.0 + 17.0 + 13.0 + CODE_BOX + 14.0 + BUTTON + 14.0 + LABELLED + 14.0 + 20.0
        }
        Prompt::Confirm(_) => frame + 10.0 + QUESTION + 20.0 + BUTTON,
        Prompt::JoinQr(_) => frame + 6.0 + EXPLANATION + 16.0 + QR + 12.0 + 18.0 + 20.0 + BUTTON,
        Prompt::Pick(picker) => {
            let search = if picker.searchable() {
                FIELD + 10.0
            } else {
                0.0
            };
            frame + 6.0 + EXPLANATION + 14.0 + search + pick_list(picker) + 20.0 + BUTTON
        }
    };
    (WIDTH, height)
}

/// What the dialog of `prompt` holds. `roles` names the role of a join
/// code.
pub(crate) fn content(
    tokens: &Tokens,
    model: &ShellModel,
    prompt: &Prompt,
    roles: &[Role],
) -> Column {
    let column = Column::new().width(FILL).height(FILL).padding(PADDING);
    match prompt {
        Prompt::CreateChannel(create) => create_channel(tokens, model, column, create),
        Prompt::RenameChannel(rename) => rename_channel(tokens, model, column, rename),
        Prompt::JoinCode(code) => join_code(tokens, model, column, code, roles),
        Prompt::Confirm(confirm) => question(tokens, model, column, confirm),
        Prompt::Pick(picker) => pick(tokens, model, column, picker),
        Prompt::Nickname(nickname) => name_in_party(tokens, model, column, nickname),
        Prompt::JoinQr(qr) => join_qr(tokens, model, column, qr),
    }
}

fn title(tokens: &Tokens, content: &str) -> Row {
    Row::new()
        .height(TITLE)
        .align_items(Alignment::Center)
        .child(text(TextRole::HeadingPage, tokens.text, content).id("prompt-title"))
}

/// The name field: lit like a field that has the caret, since the dialog
/// opens to be typed into. Enter goes through with the dialog.
fn name_field(tokens: &Tokens, model: &ShellModel, glyph: Icon, placeholder: &str) -> Row {
    let accept = model.clone();
    surfaced!(
        Row::new()
            .id("prompt-name")
            .width(FILL)
            .height(FIELD)
            .padding_horizontal(12.0)
            .spacing(9.0)
            .align_items(Alignment::Center),
        Surface {
            border: tokens.accent,
            ..tokens.field
        }
    )
    .child(icon(glyph, 15.0, tokens.text_muted))
    .child(
        text_input(
            TextRole::Body,
            tokens.text,
            tokens.text_muted,
            model.prompt_name_signal(),
        )
        .id("prompt-name-input")
        .placeholder(placeholder)
        .caret_color(tokens.accent)
        .selection_color(tokens.accent_line)
        .flex(1.0)
        .on_key_down(move |event: KeyboardEvent| {
            if event.key == "Enter" {
                event.prevent_default();
                accept.dispatch(Command::AcceptPrompt);
            }
        }),
    )
}

/// Cancel, and the button that goes through with the dialog.
fn buttons(tokens: &Tokens, model: &ShellModel, accept: impl Into<Element>) -> Row {
    Row::new()
        .width(FILL)
        .height(BUTTON)
        .spacing(8.0)
        .justify(Justify::End)
        .child(
            plain_button(tokens, "prompt-cancel", "Cancel")
                .on_click(model.command(Command::CancelPrompt)),
        )
        .child(accept)
}

fn accept_button(tokens: &Tokens, model: &ShellModel, label: &str) -> Row {
    primary_button(tokens, "prompt-accept", None, label)
        .on_click(model.command(Command::AcceptPrompt))
}

fn labelled(tokens: &Tokens, label: &str, control: impl Into<Element>) -> Column {
    Column::new()
        .width(FILL)
        .child(field_label(tokens, label))
        .child(Spacer::new().height(6.0))
        .child(control)
}

fn create_channel(
    tokens: &Tokens,
    model: &ShellModel,
    column: Column,
    create: &CreateChannel,
) -> Column {
    let (heading, glyph, placeholder) = if create.voice {
        ("Create a voice room", Icon::Speaker, "The name of the room")
    } else {
        (
            "Create a text channel",
            Icon::Hash,
            "the-name-of-the-channel",
        )
    };
    let column = column
        .child(title(tokens, heading))
        .child(Spacer::new().height(16.0))
        .child(labelled(
            tokens,
            "Name",
            name_field(tokens, model, glyph, placeholder),
        ))
        .child(Spacer::new().height(16.0));
    let column = if create.voice {
        column.child(labelled(
            tokens,
            "User limit",
            opens_list(
                model,
                ListField::NewRoomUserLimit,
                list_field(tokens, "prompt-user-limit", None, &create.user_limit),
            )
            .width(FILL)
            .height(FIELD),
        ))
    } else {
        let row = Row::new()
            .id("prompt-private")
            .width(FILL)
            .height(SWITCH_LINE)
            .spacing(12.0)
            .align_items(Alignment::Center)
            .cursor(CursorIcon::Pointer)
            .on_click(model.command(Command::SetPromptPrivate(!create.private)))
            .child(
                Column::new()
                    .flex(1.0)
                    .spacing(2.0)
                    .child(text(TextRole::Label, tokens.text, "Private channel"))
                    .child(text(
                        TextRole::Caption,
                        tokens.text_muted,
                        "Only chosen roles can read it.",
                    )),
            )
            .child(switch(tokens, create.private));
        column.child(if create.private { row.class("on") } else { row })
    };
    column.child(Spacer::new().height(20.0)).child(buttons(
        tokens,
        model,
        accept_button(tokens, model, "Create"),
    ))
}

fn rename_channel(
    tokens: &Tokens,
    model: &ShellModel,
    column: Column,
    rename: &RenameChannel,
) -> Column {
    let glyph = match rename.channel {
        AdminChannel::Voice(_) => Icon::Speaker,
        AdminChannel::Text(_) => Icon::Hash,
    };
    column
        .child(title(tokens, "Rename channel"))
        .child(Spacer::new().height(16.0))
        .child(labelled(
            tokens,
            "Name",
            name_field(tokens, model, glyph, "The name of the channel"),
        ))
        .child(Spacer::new().height(6.0))
        .child(
            Row::new()
                .height(16.0)
                .align_items(Alignment::Center)
                .child(text(
                    TextRole::Caption,
                    tokens.text_muted,
                    "Members see the new name right away.",
                )),
        )
        .child(Spacer::new().height(20.0))
        .child(buttons(tokens, model, accept_button(tokens, model, "Save")))
}

/// The join code the party menu created: shown once, with the two ways to
/// hand it over.
fn join_code(
    tokens: &Tokens,
    model: &ShellModel,
    column: Column,
    code: &NewJoinCode,
    roles: &[Role],
) -> Column {
    let hover = tokens.control_hover.fill;
    let role = roles
        .iter()
        .find(|role| role.id == code.role)
        .map_or("", |role| role.name.as_str());
    column
        .child(
            Row::new()
                .width(FILL)
                .height(TITLE)
                .align_items(Alignment::Center)
                .child(text(TextRole::HeadingPage, tokens.text, "Join code").id("prompt-title"))
                .child(Spacer::new().flex(1.0))
                .child(
                    icon_button(
                        Icon::Close,
                        13.0,
                        tokens.text_muted,
                        (28.0, 28.0),
                        RADIUS_CHIP,
                        tokens.row_hover.fill,
                    )
                    .id("prompt-close")
                    .on_click(model.command(Command::CancelPrompt)),
                ),
        )
        .child(Spacer::new().height(5.0))
        .child(
            Row::new()
                .height(17.0)
                .align_items(Alignment::Center)
                .child(text(
                    TextRole::Detail,
                    tokens.text_muted,
                    "Shown once. Give it to one person.",
                )),
        )
        .child(Spacer::new().height(13.0))
        .child(
            surfaced!(
                Row::new()
                    .id("prompt-code")
                    .width(FILL)
                    .height(CODE_BOX)
                    .align_items(Alignment::Center)
                    .justify(Justify::Center),
                tokens.field
            )
            .child(text(TextRole::CodeLarge, tokens.text, &code.grouped()).id("prompt-code-text")),
        )
        .child(Spacer::new().height(14.0))
        .child(
            Row::new()
                .width(FILL)
                .height(BUTTON)
                .spacing(8.0)
                .child(
                    Row::new()
                        .id("prompt-copy-code")
                        .flex(1.0)
                        .height(BUTTON)
                        .spacing(8.0)
                        .align_items(Alignment::Center)
                        .justify(Justify::Center)
                        .rounded(RADIUS_CONTROL)
                        .background(tokens.accent)
                        .cursor(CursorIcon::Pointer)
                        .on_click(model.admin(AdminCommand::CopyNewJoinCode))
                        .child(icon(Icon::Copy, 14.0, tokens.on_accent))
                        .child(text(TextRole::LabelStrong, tokens.on_accent, "Copy code")),
                )
                .child(
                    surfaced!(
                        Row::new()
                            .id("prompt-copy-link")
                            .flex(1.0)
                            .height(BUTTON)
                            .spacing(8.0)
                            .align_items(Alignment::Center)
                            .justify(Justify::Center)
                            .cursor(CursorIcon::Pointer)
                            .hovered(move |style| style.background(hover))
                            .on_click(model.admin(AdminCommand::CopyJoinLink)),
                        tokens.control
                    )
                    .child(icon(Icon::Link, 14.0, tokens.text))
                    .child(text(TextRole::Label, tokens.text, "Copy link")),
                ),
        )
        .child(Spacer::new().height(14.0))
        .child(
            Row::new()
                .width(FILL)
                .spacing(8.0)
                .child(
                    labelled(
                        tokens,
                        "Role",
                        opens_list(
                            model,
                            ListField::PromptCodeRole,
                            list_field(tokens, "prompt-code-role", None, role),
                        )
                        .width(FILL)
                        .height(FIELD),
                    )
                    .flex(1.0),
                )
                .child(
                    labelled(
                        tokens,
                        "Expires in",
                        opens_list(
                            model,
                            ListField::PromptCodeExpires,
                            list_field(tokens, "prompt-code-expires", None, &code.expires),
                        )
                        .width(FILL)
                        .height(FIELD),
                    )
                    .flex(1.0),
                ),
        )
        .child(Spacer::new().height(14.0))
        .child(
            Row::new()
                .height(20.0)
                .spacing(8.0)
                .align_items(Alignment::Center)
                .child(
                    surfaced!(
                        Row::new()
                            .height(20.0)
                            .padding_horizontal(7.0)
                            .align_items(Alignment::Center),
                        Surface {
                            radius: 6.0,
                            ..tokens.chip_mine
                        }
                    )
                    .child(text(
                        TextRole::MicroStrong,
                        tokens.accent_text,
                        "Single use",
                    )),
                )
                .child(text(
                    TextRole::Caption,
                    tokens.text_muted,
                    "Stops working after one join",
                )),
        )
}

/// A question, with the way out first and the way through in red.
fn question(tokens: &Tokens, model: &ShellModel, column: Column, confirm: &Confirm) -> Column {
    let accept = surfaced!(
        Row::new()
            .id("prompt-accept")
            .height(BUTTON)
            .padding_horizontal(14.0)
            .align_items(Alignment::Center)
            .cursor(CursorIcon::Pointer)
            .on_click(model.command(Command::AcceptPrompt)),
        tokens.control_danger
    )
    .child(text(
        TextRole::LabelStrong,
        tokens.danger_label,
        &confirm.accept,
    ));
    column
        .child(title(tokens, &confirm.title))
        .child(Spacer::new().height(10.0))
        .child(
            paragraph(TextRole::Detail, tokens.text_secondary, &confirm.body)
                .id("prompt-body")
                .width(FILL)
                .height(QUESTION),
        )
        .child(Spacer::new().height(20.0))
        .child(buttons(tokens, model, accept))
}

/// People or roles to pick from: one press picks, or several rows are
/// ticked and saved.
fn pick(tokens: &Tokens, model: &ShellModel, column: Column, picker: &Picker) -> Column {
    let visible = picker.visible();
    let height = pick_list(picker);
    let list: Element = if visible.is_empty() {
        Row::new()
            .id("pick-empty")
            .width(FILL)
            .height(height)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .child(text(
                TextRole::Detail,
                tokens.text_muted,
                "No one by that name",
            ))
            .into()
    } else {
        let mut rows = Column::new().width(FILL);
        for row in &visible {
            rows = rows.child(pick_row(tokens, model, picker.multiple(), row));
        }
        if visible.len() > Picker::VISIBLE_ROWS {
            ScrollVertical::new(rows)
                .scrollbar(scrollbar(tokens))
                .width(FILL)
                .height(height)
                .into()
        } else {
            Column::new().width(FILL).height(height).child(rows).into()
        }
    };

    let mut column = column
        .child(title(tokens, &picker.title()))
        .child(Spacer::new().height(6.0))
        .child(
            Row::new()
                .width(FILL)
                .height(EXPLANATION)
                .align_items(Alignment::Center)
                .child(
                    text(
                        TextRole::Detail,
                        tokens.text_secondary,
                        &picker.explanation(),
                    )
                    .id("prompt-body"),
                ),
        )
        .child(Spacer::new().height(14.0));
    if picker.searchable() {
        column = column
            .child(name_field(tokens, model, Icon::Search, "Search members"))
            .child(Spacer::new().height(10.0));
    }
    let ways_out = if picker.multiple() {
        buttons(tokens, model, accept_button(tokens, model, "Save"))
    } else {
        // A press on a row is the pick: all that is left is not to.
        Row::new()
            .width(FILL)
            .height(BUTTON)
            .justify(Justify::End)
            .child(
                plain_button(tokens, "prompt-cancel", "Cancel")
                    .on_click(model.command(Command::CancelPrompt)),
            )
    };
    column
        .child(Column::new().id("pick-list").width(FILL).child(list))
        .child(Spacer::new().height(20.0))
        .child(ways_out)
}

fn pick_row(tokens: &Tokens, model: &ShellModel, multiple: bool, row: &PickRow) -> Row {
    let mark: Element = match &row.mark {
        PickMark::Person(person) => avatar(tokens, person, AvatarLook::plain(24.0)).into(),
        PickMark::Role(color) => Row::new()
            .size(24.0, 24.0)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .child(
                Rect::new(10.0, 10.0)
                    .rounded(5.0)
                    .background(role_color(tokens, *color)),
            )
            .into(),
    };
    let mut line = Row::new()
        .id(format!("pick-row-{}", row.id))
        .width(FILL)
        .height(PICK_ROW)
        .padding_horizontal(8.0)
        .spacing(10.0)
        .rounded(tokens.row_hover.radius)
        .align_items(Alignment::Center)
        .child(mark)
        .child(text(TextRole::Body, tokens.text, &row.name).id(format!("pick-row-{}-name", row.id)))
        .child(Spacer::new().flex(1.0))
        .child(text(TextRole::Caption, tokens.text_muted, &row.detail));
    if multiple {
        line = line.child(tick(tokens, row.checked));
        if row.checked {
            line = line.class("checked");
        }
    }
    if row.locked {
        line.opacity(0.45).class("locked")
    } else {
        let hover = tokens.row_hover.fill;
        line.cursor(CursorIcon::Pointer)
            .hovered(move |style| style.background(hover))
            .on_click(model.command(Command::Pick(row.id)))
    }
}

/// The box at the end of a row that can be ticked.
fn tick(tokens: &Tokens, on: bool) -> Element {
    if on {
        Row::new()
            .size(18.0, 18.0)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .rounded(5.0)
            .background(tokens.accent)
            .child(icon(Icon::Check, 12.0, tokens.on_accent))
            .into()
    } else {
        Rect::new(18.0, 18.0)
            .rounded(5.0)
            .border_inside(1.5, tokens.text_muted)
            .into()
    }
}

/// The name someone goes by in a party: a field, and what an empty one
/// means.
fn name_in_party(
    tokens: &Tokens,
    model: &ShellModel,
    column: Column,
    nickname: &Nickname,
) -> Column {
    column
        .child(title(tokens, &nickname.title()))
        .child(Spacer::new().height(16.0))
        .child(labelled(
            tokens,
            "Name in this party",
            name_field(tokens, model, Icon::Members, "A name"),
        ))
        .child(Spacer::new().height(6.0))
        .child(
            Row::new()
                .height(16.0)
                .align_items(Alignment::Center)
                .child(
                    text(TextRole::Caption, tokens.text_muted, nickname.hint()).id("prompt-hint"),
                ),
        )
        .child(Spacer::new().height(20.0))
        .child(buttons(tokens, model, accept_button(tokens, model, "Save")))
}

/// A join link as a QR code: a phone scans it and joins with the address,
/// the code and the party's key.
fn join_qr(tokens: &Tokens, model: &ShellModel, column: Column, qr: &JoinQr) -> Column {
    column
        .child(title(tokens, "Scan to join"))
        .child(Spacer::new().height(6.0))
        .child(
            Row::new()
                .width(FILL)
                .height(EXPLANATION)
                .align_items(Alignment::Center)
                .child(
                    text(
                        TextRole::Detail,
                        tokens.text_secondary,
                        &format!("Point the camera of a phone at it to join {}.", qr.party),
                    )
                    .id("prompt-body"),
                ),
        )
        .child(Spacer::new().height(16.0))
        .child(
            Row::new()
                .width(FILL)
                .height(QR)
                .justify(Justify::Center)
                .child(qr_code(tokens, &qr.link, QR)),
        )
        .child(Spacer::new().height(12.0))
        .child(
            Row::new()
                .width(FILL)
                .height(18.0)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .child(
                    text(
                        TextRole::Caption,
                        tokens.text_muted,
                        "Single use. Anyone who scans it first gets in.",
                    )
                    .id("qr-warning"),
                ),
        )
        .child(Spacer::new().height(20.0))
        .child(
            Row::new()
                .width(FILL)
                .height(BUTTON)
                .spacing(8.0)
                .justify(Justify::End)
                .child(
                    plain_button(tokens, "qr-copy-link", "Copy link")
                        .on_click(model.admin(AdminCommand::CopyJoinLink)),
                )
                .child(
                    primary_button(tokens, "prompt-cancel", None, "Done")
                        .on_click(model.command(Command::CancelPrompt)),
                ),
        )
}
