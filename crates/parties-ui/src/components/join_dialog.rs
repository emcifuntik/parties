//! "Join a party": the dialog that Home opens for a join code.
//!
//! It lies over the window in the layer of [`super::dialog`].
//!
//! The dialog has one field: a join code, or the `parties://` link that is
//! another spelling of one. A join code holds the party's address, the
//! hash of its key and the secret that admits, so there is nothing else to
//! type. Under the
//! field the dialog says what the text holds, read from the text alone and
//! before anything is sent ([`JoinHolds`]): where it leads, and that a
//! server with another key is refused; or what is wrong with it, a typing
//! mistake above all. Then, once the party answered, that it did; and its
//! name, when a key the client trusts signed the answer. Asking the party
//! is the work of the client core: the fixture core only accepts or
//! refuses the code.

use lurq::{
    app::events::KeyboardEvent,
    components::{Column, Rect, Row, Spacer},
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element},
};

use super::{
    icon::{Icon, icon},
    surface::{FILL, surfaced},
};
use crate::{
    commands::Command,
    model::{JoinDialog, JoinHolds, JoinServer},
    theme::{
        TextRole, Tokens,
        tokens::RADIUS_CONTROL,
        typography::{paragraph, text, text_input},
    },
    view_model::ShellModel,
};

/// Size of the dialog. It is the same whatever the field holds: what the
/// code holds, the line of the party and the refusal each have their room.
const SIZE: (f32, f32) = (500.0, 486.0);
/// The dot in front of the line of the party, and the gap after it.
const SERVER_DOT: f32 = 8.0;
const SERVER_DOT_GAP: f32 = 8.0;
/// Padding inside the dialog.
const PADDING: f32 = 24.0;
/// Height of a field and of a button.
const FIELD: f32 = 40.0;
const BUTTON: f32 = 36.0;
/// A line of what the code holds, and the room for all of them: where it
/// leads, the line about the key, and two lines for a code without a
/// secret.
const HOLDS_LINE: f32 = 17.0;
const HOLDS: f32 = 4.0 * HOLDS_LINE;
/// The line of the party, and the two lines of a refusal.
const SERVER_LINE: f32 = 16.0;
const REFUSAL: f32 = 34.0;

/// What the field says while it is empty: what belongs there. A join code
/// is one piece of letters, digits, `-` and `_` with nothing to it that a
/// pattern could show.
const PLACEHOLDER: &str = "Paste a join code";

/// What stands under an empty field.
const NOTHING_YET: &str = "A join code is about fifty characters long. Capitals matter.";

/// The line of a party that answers at the address of the code, when no
/// key the client trusts signed the answer.
const ANSWERS: &str = "A server answers at this address. Its key is checked when you join.";

/// What stands under a text that is shorter than a join code.
const UNFINISHED: &str = "This is not a whole join code yet.";

/// The size of the dialog for `dialog`.
pub(crate) const fn size(_dialog: &JoinDialog) -> (f32, f32) {
    SIZE
}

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

/// One line of what the code holds: a glyph and a sentence.
fn holds_line(tokens: &Tokens, id: &'static str, glyph: Icon, content: &str) -> Row {
    Row::new()
        .height(HOLDS_LINE)
        .spacing(8.0)
        .align_items(Alignment::Center)
        .child(icon(glyph, 13.0, tokens.text_muted))
        .child(text(TextRole::Caption, tokens.text_secondary, content).id(id))
}

/// What the text in the field holds, read from the text alone: shown
/// before anything is sent.
fn holds(tokens: &Tokens, holds: &JoinHolds) -> Column {
    let column = Column::new().id("join-holds").width(FILL).height(HOLDS);
    match holds {
        JoinHolds::Nothing => column.child(
            Row::new()
                .height(HOLDS_LINE)
                .align_items(Alignment::Center)
                .child(text(TextRole::Caption, tokens.text_muted, NOTHING_YET).id("join-hint")),
        ),
        JoinHolds::Unfinished => column.child(
            Row::new()
                .height(HOLDS_LINE)
                .align_items(Alignment::Center)
                .child(text(TextRole::Caption, tokens.text_muted, UNFINISHED).id("join-hint")),
        ),
        JoinHolds::Invalid { reason } => column.child(
            Row::new()
                .width(FILL)
                .spacing(7.0)
                .child(
                    Row::new()
                        .height(HOLDS_LINE)
                        .align_items(Alignment::Center)
                        .child(icon(Icon::Warning, 13.0, tokens.danger_icon)),
                )
                .child(
                    paragraph(TextRole::Caption, tokens.danger_label, reason)
                        .id("join-invalid")
                        .flex(1.0),
                ),
        ),
        JoinHolds::Party { address, admits } => {
            let column = column
                .child(holds_line(
                    tokens,
                    "join-leads",
                    Icon::Globe,
                    &format!("Leads to the party at {address}"),
                ))
                .child(holds_line(
                    tokens,
                    "join-key",
                    Icon::ShieldCheck,
                    JoinHolds::KEY_LINE,
                ));
            if *admits {
                column
            } else {
                column.child(
                    Row::new()
                        .width(FILL)
                        .spacing(8.0)
                        .child(
                            Row::new()
                                .height(HOLDS_LINE)
                                .align_items(Alignment::Center)
                                .child(icon(Icon::Info, 13.0, tokens.text_muted)),
                        )
                        .child(
                            paragraph(
                                TextRole::Caption,
                                tokens.text_secondary,
                                JoinHolds::ADDRESS_ONLY_LINE,
                            )
                            .id("join-address-only")
                            .flex(1.0),
                        ),
                )
            }
        }
    }
}

/// What the party the code names answered, in one line: that somebody
/// answers; and the party's name, when its pinned key signed the answer.
fn server_line(tokens: &Tokens, server: &JoinServer) -> Row {
    let row = Row::new()
        .height(SERVER_LINE)
        .spacing(SERVER_DOT_GAP)
        .align_items(Alignment::Center);
    let (dot, line) = match server {
        // No party is named yet: the line says nothing.
        JoinServer::Unknown => return row,
        JoinServer::NotAsked => (
            tokens.text_faint,
            "Nothing was sent to this party yet.".to_owned(),
        ),
        JoinServer::Looking => (tokens.idle, "Looking for the party\u{2026}".to_owned()),
        // Nobody vouches for what was answered: none of it is shown. The
        // code names its key by a hash, which the handshake of "Join"
        // checks before anything is sent.
        JoinServer::Answers => (tokens.idle, ANSWERS.to_owned()),
        JoinServer::Found {
            name,
            online,
            needs_code,
        } => (
            // Only an answer the pinned key of a saved party signed gets
            // here.
            tokens.online,
            format!(
                "{name}{}{}",
                // A party may keep how many are there to its members.
                online.map_or_else(String::new, |online| format!(" \u{b7} {online} online")),
                if *needs_code {
                    " \u{b7} new people need a join code"
                } else {
                    ""
                }
            ),
        ),
        JoinServer::Unreachable => (
            tokens.do_not_disturb,
            "No party with this key answers at this address.".to_owned(),
        ),
    };
    row.child(
        Rect::new(SERVER_DOT, SERVER_DOT)
            .rounded(SERVER_DOT / 2.0)
            .background(dot),
    )
    .child(text(TextRole::Caption, tokens.text_secondary, &line).id("join-server"))
}

/// The two lines of a refusal: why, and what to do about it. Empty while
/// nothing was refused.
fn refusal(tokens: &Tokens, error: Option<&str>) -> Element {
    match error {
        Some(error) => Column::new()
            .id("join-error")
            .width(FILL)
            .height(REFUSAL)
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
        None => Spacer::new().height(REFUSAL).into(),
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
                    "Paste the join code you were given, or its link.",
                )),
        )
        .child(Spacer::new().height(21.0))
        .child(label(tokens, "Join code"))
        .child(Spacer::new().height(6.0))
        .child(field(
            tokens,
            "join-code",
            Some(Icon::Ticket),
            TextRole::CodeBody,
            PLACEHOLDER,
            model.join_code_dialog_signal(),
            model,
        ))
        .child(Spacer::new().height(10.0))
        .child(holds(tokens, &dialog.holds))
        .child(Spacer::new().height(8.0))
        .child(server_line(tokens, &dialog.server))
        .child(Spacer::new().height(8.0))
        .child(refusal(tokens, dialog.error.as_deref()))
        .child(Spacer::new().height(14.0))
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
                        .child(text(TextRole::LabelStrong, tokens.on_accent, "Join")),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A join code is one piece of base64url with no groups and no fixed
    /// start a person could go by: the field and the hint under it say
    /// what to do and how long a code is, and show no pattern.
    #[test]
    fn the_empty_field_says_what_belongs_there_and_shows_no_pattern() {
        assert_eq!(PLACEHOLDER, "Paste a join code");
        assert_eq!(
            NOTHING_YET,
            "A join code is about fifty characters long. Capitals matter."
        );
        for text in [PLACEHOLDER, NOTHING_YET, UNFINISHED, ANSWERS] {
            assert!(!text.contains("XXXX") && !text.contains("starts with"));
            assert!(!text.contains("eighty") && !text.contains("groups"));
        }
        assert_eq!(
            ANSWERS,
            "A server answers at this address. Its key is checked when you join."
        );
    }
}
