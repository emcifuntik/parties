//! The small dialogs of a party: "Create a voice room", "Create a text
//! channel", "Rename channel", the join code the party menu creates, and the
//! question before something that cannot be taken back.
//!
//! [`size`] and [`content`] give the dialog layer what it needs; the layer
//! draws the scrim and the glass around it.

use lurq::{
    components::{Button, Column, Rect, Row, ScrollVertical, Spacer},
    layout::{Alignment, layout_kind::Justify},
    node::Element,
};

use super::{
    avatar::{AvatarLook, avatar},
    control::{Grouped, Named, Off, Role as Kind, Said, control, filled},
    icon::{Icon, icon},
    icon_button,
    list_popup::opens_list,
    party_settings::{BUTTON, list_field, plain_button, primary_button, role_color},
    qr::qr_code,
    settings::{check_mark, switch},
    settings_voice::field_label,
    surface::{FILL, scrollbar, sentence, surfaced},
};
use crate::{
    commands::{AdminCommand, Command},
    model::{
        AdminChannel, Confirm, CreateChannel, JoinQr, ListField, NewJoinCode, Nickname, PickMark,
        PickRow, Picker, Prompt, RenameChannel, Role, shown_once,
    },
    msg,
    theme::{
        Animated, Surface, TextRole, Tokens,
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
/// A line of a new join code in its box, and the room above and below
/// the lines.
const CODE_LINE: f32 = 18.0;
const CODE_BOX_PADDING: f32 = 14.0;
/// The line under a new join code that says how often it works.
const VALIDITY_LINE: f32 = 17.0;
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
        // What the code is to be: its role and lifetime, and its note.
        Prompt::JoinCode(code) if !code.is_made() => {
            frame + 6.0 + EXPLANATION + 16.0 + LABELLED + 14.0 + LABELLED + 20.0 + BUTTON
        }
        Prompt::JoinCode(code) => {
            frame
                + 5.0
                + 17.0
                + 13.0
                + code_box_height(code)
                + 14.0
                + BUTTON
                + 14.0
                + LABELLED
                + 14.0
                + VALIDITY_LINE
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

/// A name for what the dialog of `prompt` shows, which changes when its
/// fields do: the dialog layer gives the keyboard to a dialog as it comes.
pub(crate) fn name(prompt: &Prompt) -> &'static str {
    match prompt {
        Prompt::CreateChannel(_) => "create-channel",
        Prompt::RenameChannel(_) => "rename-channel",
        Prompt::JoinCode(code) if !code.is_made() => "join-code-draft",
        Prompt::JoinCode(_) => "join-code",
        Prompt::Confirm(_) => "confirm",
        Prompt::Pick(picker) if picker.searchable() => "pick-search",
        Prompt::Pick(_) => "pick",
        Prompt::Nickname(_) => "nickname",
        Prompt::JoinQr(_) => "join-qr",
    }
}

/// Whether the dialog of this [`name`] has a text field.
pub(crate) fn has_field(name: &str) -> bool {
    matches!(
        name,
        "create-channel" | "rename-channel" | "join-code-draft" | "pick-search" | "nickname"
    )
}

/// What the dialog of `prompt` holds. `roles` names the role of a join
/// code.
pub(crate) fn content(
    tokens: &Tokens,
    model: &ShellModel,
    prompt: &Prompt,
    roles: &[Role],
) -> Column {
    let column = Column::new().width(FILL).padding(PADDING);
    match prompt {
        Prompt::CreateChannel(create) => create_channel(tokens, model, column, create),
        Prompt::RenameChannel(rename) => rename_channel(tokens, model, column, rename),
        Prompt::JoinCode(code) if !code.is_made() => code_draft(tokens, model, column, code, roles),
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
fn name_field(
    tokens: &Tokens,
    model: &ShellModel,
    glyph: Icon,
    (label, placeholder): (&str, &str),
) -> Row {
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
        .called(label)
        .autofocus(true)
        .placeholder(placeholder)
        .caret_color(tokens.accent)
        .selection_color(tokens.accent_line)
        .flex(1.0),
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
            plain_button(tokens, "prompt-cancel", msg::common_cancel())
                .on_click(model.command(Command::CancelPrompt)),
        )
        .child(accept)
}

fn accept_button(tokens: &Tokens, model: &ShellModel, label: &str) -> Button {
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
        (
            msg::prompt_create_room(),
            Icon::Speaker,
            msg::prompt_room_placeholder(),
        )
    } else {
        (
            msg::prompt_create_channel(),
            Icon::Hash,
            msg::prompt_channel_placeholder(),
        )
    };
    let column = column
        .child(title(tokens, heading))
        .child(Spacer::new().height(16.0))
        .child(labelled(
            tokens,
            msg::prompt_name(),
            name_field(tokens, model, glyph, (msg::prompt_name(), placeholder)),
        ))
        .child(Spacer::new().height(16.0));
    let column = if create.voice {
        column.child(labelled(
            tokens,
            msg::prompt_user_limit(),
            opens_list(
                model,
                ListField::NewRoomUserLimit,
                list_field(tokens, "prompt-user-limit", None, &create.user_limit),
            )
            .called(msg::prompt_user_limit())
            .width(FILL)
            .height(FIELD),
        ))
    } else {
        let row = control(tokens)
            .switched(create.private)
            .id("prompt-private")
            .width(FILL)
            .height(SWITCH_LINE)
            .spacing(12.0)
            .align_items(Alignment::Center)
            .on_click(model.command(Command::SetPromptPrivate(!create.private)))
            .child(
                Column::new()
                    .flex(1.0)
                    .spacing(2.0)
                    .child(text(TextRole::Label, tokens.text, msg::prompt_private()))
                    .child(text(
                        TextRole::Caption,
                        tokens.text_muted,
                        msg::prompt_private_hint(),
                    )),
            )
            .child(switch(tokens, create.private));
        column.child(if create.private { row.class("on") } else { row })
    };
    column.child(Spacer::new().height(20.0)).child(buttons(
        tokens,
        model,
        accept_button(tokens, model, msg::prompt_create()),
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
        .child(title(tokens, msg::prompt_rename()))
        .child(Spacer::new().height(16.0))
        .child(labelled(
            tokens,
            msg::prompt_name(),
            name_field(
                tokens,
                model,
                glyph,
                (msg::prompt_name(), msg::prompt_rename_placeholder()),
            ),
        ))
        .child(Spacer::new().height(6.0))
        .child(
            Row::new()
                .height(16.0)
                .align_items(Alignment::Center)
                .child(text(
                    TextRole::Caption,
                    tokens.text_muted,
                    msg::prompt_rename_hint(),
                )),
        )
        .child(Spacer::new().height(20.0))
        .child(buttons(
            tokens,
            model,
            accept_button(tokens, model, msg::common_save()),
        ))
}

/// The height of the box that shows a new join code: its lines, however
/// many the address in it makes.
fn code_box_height(code: &NewJoinCode) -> f32 {
    code.lines().len() as f32 * CODE_LINE + 2.0 * CODE_BOX_PADDING
}

/// The role and the lifetime of a new join code, side by side: lists while
/// the code is asked about, what it was made with once it is.
fn code_fields(tokens: &Tokens, model: &ShellModel, code: &NewJoinCode, roles: &[Role]) -> Row {
    let role = roles
        .iter()
        .find(|role| role.id == code.role)
        .map_or("", |role| role.name.as_str());
    Row::new()
        .width(FILL)
        .spacing(8.0)
        .child(
            labelled(
                tokens,
                msg::prompt_code_role(),
                opens_list(
                    model,
                    ListField::PromptCodeRole,
                    list_field(tokens, "prompt-code-role", None, role),
                )
                .called(msg::prompt_code_role())
                .width(FILL)
                .height(FIELD),
            )
            .flex(1.0),
        )
        .child(
            labelled(
                tokens,
                msg::prompt_code_expires(),
                opens_list(
                    model,
                    ListField::PromptCodeExpires,
                    list_field(tokens, "prompt-code-expires", None, &code.expires),
                )
                .called(msg::prompt_code_expires())
                .width(FILL)
                .height(FIELD),
            )
            .flex(1.0),
        )
}

/// A new join code before it is made: who it is for and how long it lives.
/// Nothing is sent until "Create code" is pressed, and then once.
fn code_draft(
    tokens: &Tokens,
    model: &ShellModel,
    column: Column,
    code: &NewJoinCode,
    roles: &[Role],
) -> Column {
    column
        .child(title(tokens, msg::prompt_code_new()))
        .child(Spacer::new().height(6.0))
        .child(sentence(
            EXPLANATION,
            paragraph(TextRole::Detail, tokens.text_muted, msg::prompt_code_hint())
                .id("prompt-code-hint"),
        ))
        .child(Spacer::new().height(16.0))
        .child(code_fields(tokens, model, code, roles))
        .child(Spacer::new().height(14.0))
        .child(labelled(
            tokens,
            msg::prompt_code_note(),
            name_field(
                tokens,
                model,
                Icon::Ticket,
                (msg::prompt_code_note(), msg::prompt_code_note_placeholder()),
            ),
        ))
        .child(Spacer::new().height(20.0))
        .child(buttons(
            tokens,
            model,
            accept_button(tokens, model, msg::prompt_code_make()),
        ))
}

/// The join code the party menu created: shown once, whole, with the way
/// to hand it over. The code names the party's address and key, so there
/// is nothing else to send along.
fn join_code(
    tokens: &Tokens,
    model: &ShellModel,
    column: Column,
    code: &NewJoinCode,
    roles: &[Role],
) -> Column {
    let mut shown = Column::new()
        .id("prompt-code-text")
        .align_items(Alignment::Center);
    for (index, line) in code.lines().iter().enumerate() {
        shown = shown.child(
            Row::new()
                .height(CODE_LINE)
                .align_items(Alignment::Center)
                .child(
                    text(TextRole::Code, tokens.text, line).id(format!("prompt-code-line-{index}")),
                ),
        );
    }
    column
        .child(
            Row::new()
                .width(FILL)
                .height(TITLE)
                .align_items(Alignment::Center)
                .child(
                    text(TextRole::HeadingPage, tokens.text, msg::prompt_code()).id("prompt-title"),
                )
                .child(Spacer::new().flex(1.0))
                .child(
                    icon_button(
                        tokens,
                        Icon::Close,
                        13.0,
                        tokens.text_muted,
                        (28.0, 28.0),
                        RADIUS_CHIP,
                        tokens.row_hover.fill,
                    )
                    .id("prompt-close")
                    .on_click(model.command(Command::CancelPrompt))
                    .named(msg::common_close()),
                ),
        )
        .child(Spacer::new().height(5.0))
        .child(
            Row::new()
                .height(17.0)
                .align_items(Alignment::Center)
                .child(
                    text(TextRole::Detail, tokens.text_muted, shown_once()).id("prompt-code-hint"),
                ),
        )
        .child(Spacer::new().height(13.0))
        .child(
            surfaced!(
                Row::new()
                    .id("prompt-code")
                    .width(FILL)
                    .height(code_box_height(code))
                    .align_items(Alignment::Center)
                    .justify(Justify::Center),
                tokens.field
            )
            .child(shown),
        )
        .child(Spacer::new().height(14.0))
        .child(
            Row::new().width(FILL).height(BUTTON).spacing(8.0).child(
                filled(tokens)
                    .id("prompt-copy-code")
                    .autofocus(true)
                    .flex(1.0)
                    .height(BUTTON)
                    .spacing(8.0)
                    .align_items(Alignment::Center)
                    .justify(Justify::Center)
                    .rounded(RADIUS_CONTROL)
                    .on_click(model.admin(AdminCommand::CopyNewJoinCode))
                    .child(icon(Icon::Copy, 14.0, tokens.on_accent))
                    .child(text(
                        TextRole::LabelStrong,
                        tokens.on_accent,
                        msg::prompt_code_copy(),
                    )),
            ),
        )
        .child(Spacer::new().height(14.0))
        // What it was made with.
        .child(code_fields(tokens, model, code, roles))
        .child(Spacer::new().height(14.0))
        // How often the code works and until when, in plain words.
        .child(
            Row::new()
                .height(VALIDITY_LINE)
                .align_items(Alignment::Center)
                .child(
                    text(TextRole::Caption, tokens.text_muted, &code.validity)
                        .id("prompt-code-validity"),
                ),
        )
}

/// A question, with the way out first and the way through in red.
fn question(tokens: &Tokens, model: &ShellModel, column: Column, confirm: &Confirm) -> Column {
    let accept = surfaced!(
        control(tokens)
            .id("prompt-accept")
            .height(BUTTON)
            .padding_horizontal(14.0)
            .align_items(Alignment::Center)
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
                .min_height(QUESTION),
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
                msg::prompt_no_such_name(),
            ))
            .into()
    } else {
        let mut rows = Column::new().width(FILL).arrows();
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
        .child(sentence(
            EXPLANATION,
            paragraph(
                TextRole::Detail,
                tokens.text_secondary,
                &picker.explanation(),
            )
            .id("prompt-body"),
        ))
        .child(Spacer::new().height(14.0));
    if picker.searchable() {
        column = column
            .child(name_field(
                tokens,
                model,
                Icon::Search,
                (msg::prompt_search_members(), msg::prompt_search_members()),
            ))
            .child(Spacer::new().height(10.0));
    }
    let ways_out = if picker.multiple() {
        buttons(
            tokens,
            model,
            accept_button(tokens, model, msg::common_save()),
        )
    } else {
        // A press on a row is the pick: all that is left is not to.
        Row::new()
            .width(FILL)
            .height(BUTTON)
            .justify(Justify::End)
            .child(
                plain_button(tokens, "prompt-cancel", msg::common_cancel())
                    .on_click(model.command(Command::CancelPrompt)),
            )
    };
    column
        .child(Column::new().id("pick-list").width(FILL).child(list))
        .child(Spacer::new().height(20.0))
        .child(ways_out)
}

fn pick_row(tokens: &Tokens, model: &ShellModel, multiple: bool, row: &PickRow) -> Button {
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
    let mut line = control(tokens)
        .role(if multiple {
            Kind::Checkbox
        } else {
            Kind::Choice
        })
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
        line = line
            .checked(row.checked)
            .child(check_mark(tokens, row.checked));
        if row.checked {
            line = line.class("checked");
        }
    }
    if row.locked {
        line.opacity(0.45).off().class("locked")
    } else {
        let hover = tokens.row_hover.fill;
        line.hover_fill(hover)
            .on_click(model.command(Command::Pick(row.id)))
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
            msg::prompt_nickname(),
            name_field(
                tokens,
                model,
                Icon::Members,
                (msg::prompt_nickname(), msg::prompt_nickname_placeholder()),
            ),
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
        .child(buttons(
            tokens,
            model,
            accept_button(tokens, model, msg::common_save()),
        ))
}

/// A join code as a QR code: the picture holds the code in its other
/// spelling, the `parties://` link, and a phone that scans it joins with
/// the address, the party's key and the secret.
fn join_qr(tokens: &Tokens, model: &ShellModel, column: Column, qr: &JoinQr) -> Column {
    column
        .child(title(tokens, msg::prompt_qr_title()))
        .child(Spacer::new().height(6.0))
        .child(sentence(
            EXPLANATION,
            paragraph(
                TextRole::Detail,
                tokens.text_secondary,
                &msg::prompt_qr_point(&qr.party),
            )
            .id("prompt-body"),
        ))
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
            sentence(
                18.0,
                paragraph(
                    TextRole::Caption,
                    tokens.text_muted,
                    &msg::prompt_qr_warning(&qr.validity),
                )
                .id("qr-warning"),
            )
            .justify(Justify::Center),
        )
        .child(Spacer::new().height(20.0))
        .child(
            Row::new()
                .width(FILL)
                .height(BUTTON)
                .spacing(8.0)
                .justify(Justify::End)
                .child(
                    plain_button(tokens, "qr-copy-link", msg::prompt_qr_copy_link())
                        .on_click(model.admin(AdminCommand::CopyJoinLink)),
                )
                .child(
                    primary_button(tokens, "prompt-cancel", None, msg::common_done())
                        .autofocus(true)
                        .on_click(model.command(Command::CancelPrompt)),
                ),
        )
}
