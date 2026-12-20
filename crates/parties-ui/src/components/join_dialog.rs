//! "Join a party": the dialog that Home opens for a join code.
//!
//! It lies over the window in the layer of [`super::dialog`], and is as
//! high as what it shows ([`size`]): no room is kept for a line that is
//! not there.
//!
//! The dialog has the one field of the window a join code is pasted into:
//! a join code, or the `parties://` link that is another spelling of one.
//! Home's "Join with a code" opens it empty, with the caret in the field.
//! A join code holds the party's address, the hash of its key and the
//! secret that admits, so there is nothing else to type. Under the field
//! the dialog says what the text holds, read from the text alone and
//! before anything is sent ([`JoinHolds`]): where it leads, and that a
//! server with another key is refused; or what is wrong with it, a typing
//! mistake above all. Then, once the party answered, that it did; and its
//! name, when a key the client trusts signed the answer. Asking the party
//! is the work of the client core: the fixture core only accepts or
//! refuses the code.

use lurq::{
    app::events::KeyboardEvent,
    components::{Column, Rect, Row, Spacer},
    core::ElementRef,
    layout::{Alignment, layout_kind::Justify},
    node::CursorIcon,
};

use super::{
    icon::{Icon, icon},
    surface::{FILL, surfaced},
};
use crate::{
    commands::Command,
    model::{JoinDialog, JoinHolds, JoinServer},
    theme::{
        Animated, TextRole, Tokens,
        tokens::RADIUS_CONTROL,
        typography::{paragraph, text, text_input},
    },
    view_model::ShellModel,
};

/// Width of the dialog.
const WIDTH: f32 = 500.0;
/// The dot in front of the line of the party, and the gap after it.
const SERVER_DOT: f32 = 8.0;
const SERVER_DOT_GAP: f32 = 8.0;
/// Padding inside the dialog.
const PADDING: f32 = 24.0;
/// Height of a field and of a button.
const FIELD: f32 = 40.0;
const BUTTON: f32 = 36.0;
/// A line of what the code holds: where it leads, the line about the key,
/// the hint under an empty field.
const HOLDS_LINE: f32 = 17.0;
/// A sentence of what the code holds that may take two lines of caption
/// text (16 px each): what is wrong with the text, and what a code without
/// a secret does.
const HOLDS_PARAGRAPH: f32 = 32.0;
/// The line of the party, and the two lines of a refusal.
const SERVER_LINE: f32 = 16.0;
const REFUSAL_LINE: f32 = 17.0;
const REFUSAL: f32 = 2.0 * REFUSAL_LINE;
/// The space above the line of the party and above a refusal, each of
/// which is only there when it says something.
const OPTIONAL_GAP: f32 = 8.0;
/// Heights of the lines and spaces that are always there, from the top
/// padding to the bottom one: the title (20) and the line under it (17),
/// the label (16) and field of the code, what the code holds (counted
/// apart), the label and field of the name, the line about codes (16) and
/// the buttons, with the spaces between them.
const ALWAYS: f32 = PADDING
    + 20.0
    + 8.0
    + 17.0
    + 21.0
    + 16.0
    + 6.0
    + FIELD
    + 10.0
    + 14.0
    + 16.0
    + 6.0
    + FIELD
    + 18.0
    + 16.0
    + 20.0
    + BUTTON
    + PADDING;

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

/// The size of the dialog for `dialog`: as high as the lines it shows.
pub(crate) fn size(dialog: &JoinDialog) -> (f32, f32) {
    let server = if shows_server(&dialog.server) {
        OPTIONAL_GAP + SERVER_LINE
    } else {
        0.0
    };
    let refusal = if dialog.error.is_some() {
        OPTIONAL_GAP + REFUSAL
    } else {
        0.0
    };
    (
        WIDTH,
        ALWAYS + holds_height(&dialog.holds) + server + refusal,
    )
}

/// Height of what the code holds: one line for an empty field and an
/// unfinished code, the sentence of what is wrong, and for a whole code the
/// line of where it leads and the one about the key, with the sentence of a
/// code without a secret under them.
fn holds_height(holds: &JoinHolds) -> f32 {
    match holds {
        JoinHolds::Nothing | JoinHolds::Unfinished => HOLDS_LINE,
        JoinHolds::Invalid { .. } => HOLDS_PARAGRAPH,
        JoinHolds::Party { admits: true, .. } => 2.0 * HOLDS_LINE,
        JoinHolds::Party { admits: false, .. } => 2.0 * HOLDS_LINE + HOLDS_PARAGRAPH,
    }
}

/// Whether the line of the party says something: not before the field
/// names a party.
const fn shows_server(server: &JoinServer) -> bool {
    !matches!(server, JoinServer::Unknown)
}

fn label(tokens: &Tokens, content: &str) -> Row {
    Row::new()
        .height(16.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::Control, tokens.text_secondary, content))
}

/// A text field of the dialog over `value`, with the ids of the field and
/// of its text input; `input` is attached to the text input, for the layer
/// to give it the keyboard focus.
fn field(
    tokens: &Tokens,
    (id, input_id, input): (&'static str, &'static str, Option<&ElementRef>),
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
    let mut text_input = text_input(role, tokens.text, tokens.text_faint, value)
        .id(input_id)
        .placeholder(placeholder)
        .caret_color(tokens.accent)
        .selection_color(tokens.accent_line)
        .flex(1.0)
        .on_key_down(move |event: KeyboardEvent| {
            if event.key == "Enter" {
                event.prevent_default();
                submit.dispatch(Command::ContinueJoin);
            }
        });
    if let Some(input) = input {
        text_input = text_input.ref_element(input.clone());
    }
    field.child(text_input)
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
    let column = Column::new()
        .id("join-holds")
        .width(FILL)
        .height(holds_height(holds));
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
                .height(HOLDS_PARAGRAPH)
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
                        .height(HOLDS_PARAGRAPH)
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
/// `None` before the field names a party: the line is not there.
fn server_line(tokens: &Tokens, server: &JoinServer) -> Option<Row> {
    let row = Row::new()
        .height(SERVER_LINE)
        .spacing(SERVER_DOT_GAP)
        .align_items(Alignment::Center);
    let (dot, line) = match server {
        // No party is named yet: the line is not there.
        JoinServer::Unknown => return None,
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
    Some(
        row.child(
            Rect::new(SERVER_DOT, SERVER_DOT)
                .rounded(SERVER_DOT / 2.0)
                .background(dot),
        )
        .child(text(TextRole::Caption, tokens.text_secondary, &line).id("join-server")),
    )
}

/// The two lines of a refusal: why, and what to do about it.
fn refusal(tokens: &Tokens, error: &str) -> Column {
    Column::new()
        .id("join-error")
        .width(FILL)
        .height(REFUSAL)
        .child(
            Row::new()
                .height(REFUSAL_LINE)
                .spacing(7.0)
                .align_items(Alignment::Center)
                .child(icon(Icon::Warning, 13.0, tokens.danger_icon))
                .child(text(TextRole::Caption, tokens.danger_label, error).id("join-error-text")),
        )
        .child(
            Row::new()
                .height(REFUSAL_LINE)
                .align_items(Alignment::Center)
                .child(text(
                    TextRole::Caption,
                    tokens.text_muted,
                    "Ask the person who invited you for a new one.",
                )),
        )
}

/// What the dialog holds. `code_input` is attached to the text input of
/// the code, for the layer to give it the keyboard focus as the dialog
/// opens.
pub(crate) fn content(
    tokens: &Tokens,
    model: &ShellModel,
    dialog: &JoinDialog,
    code_input: &ElementRef,
) -> Column {
    let hover = tokens.control_hover.fill;
    let mut column = Column::new()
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
            ("join-code", "join-code-input", Some(code_input)),
            Some(Icon::Ticket),
            TextRole::CodeBody,
            PLACEHOLDER,
            model.join_code_dialog_signal(),
            model,
        ))
        .child(Spacer::new().height(10.0))
        .child(holds(tokens, &dialog.holds));
    // The line of the party and a refusal are there only when they say
    // something; no room is kept for them otherwise.
    if let Some(line) = server_line(tokens, &dialog.server) {
        column = column.child(Spacer::new().height(OPTIONAL_GAP)).child(line);
    }
    if let Some(error) = dialog.error.as_deref() {
        column = column
            .child(Spacer::new().height(OPTIONAL_GAP))
            .child(refusal(tokens, error));
    }
    column
        .child(Spacer::new().height(14.0))
        .child(label(tokens, "Your name in this party"))
        .child(Spacer::new().height(6.0))
        .child(field(
            tokens,
            ("join-name", "join-name-input", None),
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
                ))
                .id("join-no-code"),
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
                            .pressable()
                            .hover_tint(hover)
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
                        .pressable()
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
