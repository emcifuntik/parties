//! "Join a party": the dialog that Home opens for a join code or an address.
//!
//! It lies over the window in the layer of [`super::dialog`].
//!
//! The join code is typed into one text input that lies, invisible, over ten
//! boxes; the boxes show what was typed. After Continue comes the check of
//! the party's key ([`super::trust_dialog`]). Asking the address is the
//! work of the client core: the fixture core only accepts or refuses the
//! code.

use lurq::{
    app::events::KeyboardEvent,
    components::{Column, Rect, Row, Spacer, Stack},
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element, color::Color},
};

use super::{
    icon::{Icon, icon},
    surface::{FILL, surfaced},
};
use crate::{
    commands::Command,
    model::{JoinDialog, JoinServer},
    theme::{
        Surface, TextRole, Tokens,
        tokens::RADIUS_CONTROL,
        typography::{paragraph, text, text_input},
    },
    view_model::ShellModel,
};

/// Size of the dialog.
pub(crate) const SIZE: (f32, f32) = (500.0, 498.0);
/// Padding inside the dialog.
const PADDING: f32 = 24.0;
/// Height of a field and of a button.
const FIELD: f32 = 40.0;
const BUTTON: f32 = 36.0;
/// A box of the join code, the gap between two, and the room the dash takes
/// between the two halves: together the ten boxes are as wide as a field.
const CODE_BOX: (f32, f32) = (38.0, 48.0);
const CODE_GAP: f32 = 6.0;
const CODE_DASH: f32 = 24.0;
/// Characters in a join code, and in each of its halves.
const CODE_LEN: usize = JoinDialog::CODE_LEN;
const CODE_HALF: usize = CODE_LEN / 2;

const TRANSPARENT: Color = Color::new(0, 0, 0, 0);

fn label(tokens: &Tokens, content: &str) -> Row {
    Row::new()
        .height(16.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::Control, tokens.text_secondary, content))
}

/// A text field of the dialog over `value`.
fn field(
    tokens: &Tokens,
    id: &'static str,
    glyph: Option<Icon>,
    role: TextRole,
    placeholder: &str,
    value: lurq::core::Signal<String>,
    submit: &ShellModel,
) -> Row {
    let submit = submit.clone();
    let mut field = surfaced!(
        Row::new()
            .id(id)
            .width(FILL)
            .height(FIELD)
            .padding_horizontal(12.0)
            .spacing(10.0)
            .align_items(Alignment::Center),
        tokens.field
    );
    if let Some(glyph) = glyph {
        field = field.child(icon(glyph, 15.0, tokens.text_muted));
    }
    field.child(
        text_input(role, tokens.text, tokens.text_faint, value)
            .placeholder(placeholder)
            .caret_color(tokens.accent)
            .selection_color(tokens.accent_line)
            .flex(1.0)
            .on_key_down(move |event: KeyboardEvent| {
                if event.key == "Enter" {
                    event.prevent_default();
                    submit.dispatch(Command::ContinueJoin);
                }
            }),
    )
}

/// What is known about the address, in one line under its field.
fn server_line(tokens: &Tokens, server: &JoinServer) -> Row {
    let (dot, line) = match server {
        JoinServer::Unknown => (
            tokens.text_faint,
            "Type the address of the party.".to_owned(),
        ),
        JoinServer::Looking => (tokens.idle, "Looking for the party\u{2026}".to_owned()),
        JoinServer::Found {
            name,
            online,
            needs_code,
        } => (
            tokens.online,
            format!(
                "{name}{}{}",
                // A party may keep how many are there to its members.
                online.map_or_else(String::new, |online| format!(" \u{b7} {online} online")),
                if *needs_code {
                    ", needs a join code"
                } else {
                    ""
                }
            ),
        ),
        JoinServer::Unreachable => (
            tokens.do_not_disturb,
            "No party answers at this address.".to_owned(),
        ),
    };
    Row::new()
        .height(16.0)
        .spacing(8.0)
        .align_items(Alignment::Center)
        .child(Rect::new(8.0, 8.0).rounded(4.0).background(dot))
        .child(text(TextRole::Caption, tokens.text_secondary, &line).id("join-server"))
}

/// The ten boxes of the join code with the input that fills them.
fn code_boxes(tokens: &Tokens, model: &ShellModel, typed: &str, refused: bool) -> Stack {
    let characters = JoinDialog::code_characters(typed);
    // The box the next character goes into; the last one when all are full.
    let active = characters.len().min(CODE_LEN - 1);
    let mut boxes = Row::new()
        .id("join-code")
        .height(CODE_BOX.1)
        .align_items(Alignment::Center);
    for index in 0..CODE_LEN {
        if index == CODE_HALF {
            boxes = boxes.child(
                Row::new().width(CODE_DASH).justify(Justify::Center).child(
                    Rect::new(9.0, 2.0)
                        .rounded(1.0)
                        .background(tokens.text_faint),
                ),
            );
        } else if index > 0 {
            boxes = boxes.child(Spacer::new().width(CODE_GAP));
        }
        let (surface, color) = if refused {
            (tokens.control_danger, tokens.danger_label)
        } else if index == active {
            (tokens.block_lit, tokens.text)
        } else {
            (tokens.field, tokens.text)
        };
        let mut cell = surfaced!(
            Row::new()
                .size(CODE_BOX.0, CODE_BOX.1)
                .align_items(Alignment::Center)
                .justify(Justify::Center),
            Surface {
                radius: RADIUS_CONTROL,
                ..surface
            }
        );
        if index == active && !refused {
            cell = cell.border_inside(1.5, tokens.accent).class("active");
        }
        if let Some(character) = characters.get(index) {
            cell = cell.child(text(
                TextRole::HeadingPage,
                color,
                character.encode_utf8(&mut [0; 4]),
            ));
        }
        boxes = boxes.child(cell);
    }
    let submit = model.clone();
    Stack::new()
        .width(FILL)
        .height(CODE_BOX.1)
        .child(boxes)
        // The input itself: invisible, as large as the boxes, on top of
        // them, so that a press on a box puts the caret into it.
        .child(
            text_input(
                TextRole::CodeBody,
                TRANSPARENT,
                TRANSPARENT,
                model.join_code_dialog_signal(),
            )
            .id("join-code-input")
            .caret_color(TRANSPARENT)
            .selection_color(TRANSPARENT)
            .absolute(0.0, 0.0, FILL, CODE_BOX.1)
            .cursor(CursorIcon::Text)
            .on_key_down(move |event: KeyboardEvent| {
                if event.key == "Enter" {
                    event.prevent_default();
                    submit.dispatch(Command::ContinueJoin);
                }
            }),
        )
}

/// The two lines under the code: how a code works, or why it was refused.
fn code_note(tokens: &Tokens, error: Option<&str>) -> Element {
    match error {
        Some(error) => Column::new()
            .id("join-error")
            .width(FILL)
            .height(34.0)
            .child(
                Row::new()
                    .height(17.0)
                    .spacing(7.0)
                    .align_items(Alignment::Center)
                    .child(icon(Icon::Warning, 13.0, tokens.danger_icon))
                    .child(
                        text(TextRole::Caption, tokens.danger_label, error).id("join-error-text"),
                    ),
            )
            .child(
                Row::new()
                    .height(17.0)
                    .align_items(Alignment::Center)
                    .child(text(
                        TextRole::Caption,
                        tokens.text_muted,
                        "Ask the person who invited you for a new one.",
                    )),
            )
            .into(),
        None => paragraph(
            TextRole::Caption,
            tokens.text_muted,
            "A join code works once. After you join, the party remembers your key and you will not need a code again.",
        )
        .width(FILL)
        .height(34.0)
        .into(),
    }
}

/// What the dialog holds.
pub(crate) fn content(tokens: &Tokens, model: &ShellModel, dialog: &JoinDialog) -> Column {
    let hover = tokens.control_hover.fill;
    Column::new()
        .width(FILL)
        .height(FILL)
        .padding(PADDING)
        .child(text(TextRole::HeadingPage, tokens.text, "Join a party"))
        .child(Spacer::new().height(8.0))
        .child(
            Row::new()
                .height(17.0)
                .align_items(Alignment::Center)
                .child(text(
                    TextRole::Detail,
                    tokens.text_muted,
                    "Paste an invite link, or type the address and the join code you were given.",
                )),
        )
        .child(Spacer::new().height(21.0))
        .child(label(tokens, "Address or invite link"))
        .child(Spacer::new().height(6.0))
        .child(field(
            tokens,
            "join-address",
            Some(Icon::Link),
            TextRole::CodeBody,
            "party.example.org:7800",
            model.join_address_signal(),
            model,
        ))
        .child(Spacer::new().height(8.0))
        .child(server_line(tokens, &dialog.server))
        .child(Spacer::new().height(18.0))
        .child(label(tokens, "Join code"))
        .child(Spacer::new().height(6.0))
        .child(code_boxes(
            tokens,
            model,
            &dialog.code,
            dialog.error.is_some(),
        ))
        .child(Spacer::new().height(7.0))
        .child(code_note(tokens, dialog.error.as_deref()))
        .child(Spacer::new().height(17.0))
        .child(label(tokens, "Your name in this party"))
        .child(Spacer::new().height(6.0))
        .child(field(
            tokens,
            "join-name",
            None,
            TextRole::Body,
            "Your name",
            model.join_name_signal(),
            model,
        ))
        .child(Spacer::new().height(18.0))
        .child(
            Row::new()
                .height(16.0)
                .spacing(8.0)
                .align_items(Alignment::Center)
                .child(icon(Icon::Info, 13.0, tokens.text_muted))
                .child(text(
                    TextRole::Caption,
                    tokens.text_secondary,
                    "No code? Ask a member who can create join codes.",
                )),
        )
        .child(Spacer::new().height(20.0))
        .child(
            Row::new()
                .width(FILL)
                .spacing(8.0)
                .justify(Justify::End)
                .child(
                    surfaced!(
                        Row::new()
                            .id("join-cancel")
                            .height(BUTTON)
                            .padding_horizontal(14.0)
                            .align_items(Alignment::Center)
                            .cursor(CursorIcon::Pointer)
                            .hovered(move |style| style.background(hover))
                            .on_click(model.command(Command::CancelJoin)),
                        tokens.control
                    )
                    .child(text(TextRole::LabelStrong, tokens.text, "Cancel")),
                )
                .child(
                    Row::new()
                        .id("join-continue")
                        .height(BUTTON)
                        .padding_horizontal(16.0)
                        .align_items(Alignment::Center)
                        .rounded(RADIUS_CONTROL)
                        .background(tokens.accent)
                        .cursor(CursorIcon::Pointer)
                        .on_click(model.command(Command::ContinueJoin))
                        .child(text(TextRole::LabelStrong, tokens.on_accent, "Continue")),
                ),
        )
}
