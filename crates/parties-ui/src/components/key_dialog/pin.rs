//! The two dialogs that take a PIN: the one a key has, and a new one for a
//! key that has none. One field, one row under it and one card, for both.

use lurq::{
    app::events::TextInputEvent,
    components::{Column, Row, Spacer},
    layout::Alignment,
    node::Element,
};
use parties_identity::pin::MAX_PIN_BYTES;

use super::{DISABLED, PADDING, TITLE, buttons, cancel, go_on, heading, line};
use crate::{
    commands::Command,
    components::{
        control::{Named, Off, Said},
        icon::{Icon, icon},
        icon_button,
        party_settings::BUTTON,
        settings_voice::field_label,
        surface::{FILL, surfaced},
    },
    model::{KeyPin, NewKeyPin, PinField, PinRow},
    msg,
    theme::{
        Surface, TextRole, Tokens,
        tokens::RADIUS_CHIP,
        typography::{paragraph, text_input},
    },
    view_model::ShellModel,
};

const FIELD: f32 = 44.0;
const LABEL: f32 = 16.0;
/// The row under the fields: always there, so that a dialog keeps its
/// height.
const ROW: f32 = 16.0;
const CARD: f32 = 62.0;

/// Everything of the two dialogs but what is about their fields.
const AROUND: f32 =
    PADDING * 2.0 + TITLE + 4.0 + 20.0 + 14.0 + 8.0 + ROW + 16.0 + CARD + 22.0 + BUTTON;

pub(super) const ONE_FIELD: f32 = AROUND + LABEL + 6.0 + FIELD;
pub(super) const TWO_FIELDS: f32 = ONE_FIELD + 12.0 + LABEL + 6.0 + FIELD;

/// A field for a PIN.
struct Field<'a> {
    id: &'static str,
    label: &'a str,
    field: PinField,
    /// The PIN is shown as typed.
    shown: bool,
    /// The key has the PIN: nothing can be typed.
    checking: bool,
}

/// The field with its label above it and its eye in it.
///
/// Its text is hidden from the start; hidden, the toolkit lets none of it
/// be copied, and the accessibility tree has its marks only.
fn pin_field(tokens: &Tokens, model: &ShellModel, column: Column, of: &Field<'_>) -> Column {
    let place = model.pin_place(of.field);
    let (round, node) = place.round.get();
    let focused = node.focus_signal().get();
    let left = place.clone();
    let input = text_input(
        TextRole::Body,
        tokens.text,
        tokens.text_muted,
        place.text.clone(),
    )
    .id(format!("{}-input", of.id))
    // Emptied, it is another field: what the toolkit kept to undo is gone
    // with the one before.
    .key(format!("{}-{round}", of.id))
    .ref_element(node)
    .called(of.label)
    .autofocus(of.field == PinField::First)
    .disabled(of.checking)
    .caret_color(tokens.accent)
    .selection_color(tokens.accent_line)
    .on_input(|event: TextInputEvent| {
        if event.new_value().len() > MAX_PIN_BYTES {
            event.prevent_default();
        }
    })
    .on_blur(move || left.leave(round))
    .flex(1.0);
    let input = if of.shown { input } else { input.mask() };
    let eye = icon_button(
        tokens,
        if of.shown {
            Icon::Hidden
        } else {
            Icon::Watching
        },
        15.0,
        tokens.text_muted,
        (30.0, 30.0),
        RADIUS_CHIP,
        tokens.row_hover.fill,
    )
    .id(format!("{}-show", of.id));
    let eye = if of.checking {
        eye.off()
    } else {
        eye.on_click(model.command(Command::SetPinShown(!of.shown)))
    };
    let eye: Element = if of.shown {
        eye.class("on").named(msg::control_hide_pin())
    } else {
        eye.named(msg::control_show_pin())
    };
    column
        .child(field_label(tokens, of.label))
        .child(Spacer::new().height(6.0))
        .child(
            surfaced!(
                Row::new()
                    .id(of.id)
                    .width(FILL)
                    .height(FIELD)
                    .padding_left(12.0)
                    .padding_right(6.0)
                    .spacing(6.0)
                    .align_items(Alignment::Center),
                Surface {
                    border: if focused {
                        tokens.accent
                    } else {
                        tokens.field.border
                    },
                    ..tokens.field
                }
            )
            .opacity(if of.checking { DISABLED } else { 1.0 })
            .child(input)
            .child(eye),
        )
}

/// What the key said, or what it will take: read out as it changes.
fn row(tokens: &Tokens, id: &'static str, row: &PinRow) -> Row {
    let (glyph, glyph_color, color) = if row.refused {
        (Icon::Warning, tokens.danger_icon, tokens.danger_label)
    } else {
        (Icon::Info, tokens.text_muted, tokens.text_muted)
    };
    Row::new()
        .width(FILL)
        .min_height(ROW)
        .spacing(7.0)
        .align_items(Alignment::Center)
        .child(icon(glyph, 13.0, glyph_color))
        .child(
            paragraph(TextRole::Caption, color, &row.text)
                .id(id)
                .describe("a11y_live", "polite")
                .flex(1.0),
        )
}

fn card(tokens: &Tokens, glyph: Icon, words: &str) -> Row {
    surfaced!(
        Row::new()
            .width(FILL)
            .min_height(CARD)
            .padding_horizontal(14.0)
            .spacing(12.0)
            .align_items(Alignment::Center),
        tokens.card
    )
    .child(icon(glyph, 14.0, tokens.text_muted))
    .child(paragraph(TextRole::Detail, tokens.text_secondary, words).flex(1.0))
}

/// The head of a dialog: what it asks for, and why.
fn head(tokens: &Tokens, column: Column, title: &str, why: &str) -> Column {
    column
        .child(heading(tokens, title, false))
        .child(Spacer::new().height(4.0))
        .child(
            line(tokens.text_secondary, TextRole::Detail, why, 20.0, false).id("key-dialog-line"),
        )
        .child(Spacer::new().height(14.0))
}

/// The buttons: the way out works while the key does too.
fn ways(tokens: &Tokens, model: &ShellModel, (label, can, checking): (&str, bool, bool)) -> Row {
    let label = if checking {
        msg::key_pin_checking()
    } else {
        label
    };
    buttons(vec![
        cancel(tokens, model),
        go_on(tokens, model, label, can),
    ])
}

/// "Enter the PIN of your key".
pub(super) fn pin_entry(
    tokens: &Tokens,
    model: &ShellModel,
    column: Column,
    pin: &KeyPin,
) -> Column {
    let column = head(tokens, column, msg::key_pin_title(), pin.line());
    let field = Field {
        id: "key-pin",
        label: msg::key_pin_label(),
        field: PinField::First,
        shown: pin.shown,
        checking: pin.checking,
    };
    pin_field(tokens, model, column, &field)
        .child(Spacer::new().height(8.0))
        .child(row(tokens, "key-pin-attempts", &pin.row()))
        .child(Spacer::new().height(16.0))
        .child(card(tokens, Icon::Lock, msg::key_pin_passed_on()))
        .child(Spacer::new().height(22.0))
        .child(ways(
            tokens,
            model,
            (msg::common_continue(), pin.can_go_on(), pin.checking),
        ))
}

/// "Set a PIN for your key".
pub(super) fn set_pin(
    tokens: &Tokens,
    model: &ShellModel,
    column: Column,
    pin: &NewKeyPin,
) -> Column {
    let mut column = head(
        tokens,
        column,
        msg::key_new_pin_title(),
        msg::key_new_pin_line(),
    );
    for (id, label, field) in [
        ("key-new-pin", msg::key_new_pin_label(), PinField::First),
        (
            "key-new-pin-again",
            msg::key_new_pin_again_label(),
            PinField::Again,
        ),
    ] {
        if field == PinField::Again {
            column = column.child(Spacer::new().height(12.0));
        }
        let field = Field {
            id,
            label,
            field,
            shown: pin.shown,
            checking: pin.checking,
        };
        column = pin_field(tokens, model, column, &field);
    }
    column
        .child(Spacer::new().height(8.0))
        .child(row(tokens, "key-new-pin-rule", &pin.row()))
        .child(Spacer::new().height(16.0))
        .child(card(tokens, Icon::Key, msg::key_new_pin_for_all()))
        .child(Spacer::new().height(22.0))
        .child(ways(
            tokens,
            model,
            (msg::key_new_pin_set(), pin.can_go_on(), pin.checking),
        ))
}
