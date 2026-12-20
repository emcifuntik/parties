//! The small dialogs around keys: a passkey being asked for or made, the
//! parties it is linked to, a hardware key being touched, unlocked with its
//! PIN or named, and what went wrong.
//!
//! [`size`] and [`content`] give the dialog layer what it needs.

use lurq::{
    components::{Column, Row, Spacer},
    layout::{Alignment, layout_kind::Justify},
    node::{Element, color::Color},
};

use super::{
    icon::{Icon, icon},
    icon_button,
    onboarding::{WORDS_HEIGHT, word_grid},
    party_settings::{BUTTON, plain_button, primary_button},
    settings_voice::field_label,
    surface::{FILL, surfaced},
};
use crate::{
    commands::Command,
    model::{
        HardwareKeyName, KeyDialog, KeyFault, KeyKind, KeyLinkState, KeyPin, KeyProblem, KeyWait,
        PartyLinkLine,
    },
    theme::{
        Surface, TextRole, Tokens,
        tokens::RADIUS_CHIP,
        typography::{paragraph, text, text_input},
    },
    view_model::ShellModel,
};

const WIDTH: f32 = 440.0;
/// The recovery phrase needs the width its twelve boxes have in the first
/// run.
const PHRASE_WIDTH: f32 = 540.0;
const PADDING: f32 = 24.0;
const TITLE: f32 = 24.0;
/// The emblem of a wait: a glyph in three rings.
const EMBLEM: f32 = 104.0;
/// The emblem of a problem: a glyph on a disc.
const DISC: f32 = 56.0;
/// A point of an explanation that takes two lines, and one that takes one.
const POINT_TALL: f32 = 46.0;
const POINT: f32 = 25.0;
/// A party in the list of what a passkey is linked to.
const LINK_ROW: f32 = 27.0;
/// A step of adding a hardware key.
const STEP: f32 = 34.0;
const FIELD: f32 = 40.0;
const PIN_FIELD: f32 = 44.0;

/// The height of the box around `rows` rows of `row` each.
fn boxed(rows: usize, row: f32, padding: f32) -> f32 {
    rows as f32 * row + padding * 2.0
}

/// The size of the dialog of `dialog`.
pub(crate) fn size(dialog: &KeyDialog) -> (f32, f32) {
    let frame = PADDING * 2.0;
    let height = match dialog {
        KeyDialog::Waiting(_) => {
            frame + EMBLEM + 20.0 + TITLE + 6.0 + 20.0 + 6.0 + 16.0 + 14.0 + BUTTON
        }
        KeyDialog::PasskeyIntro => {
            frame + TITLE + 6.0 + 40.0 + 14.0 + boxed(3, POINT_TALL, 8.0) + 20.0 + BUTTON
        }
        KeyDialog::PasskeyLinked(lines) => {
            frame
                + TITLE
                + 4.0
                + 20.0
                + 14.0
                + boxed(lines.len(), LINK_ROW, 7.0)
                + 16.0
                + 16.0
                + 20.0
                + BUTTON
        }
        KeyDialog::NameHardwareKey(_) => {
            frame + TITLE + 4.0 + 20.0 + 12.0 + STEP * 3.0 + FIELD + 16.0 + 34.0 + 18.0 + BUTTON
        }
        KeyDialog::Pin(_) => {
            frame
                + TITLE
                + 4.0
                + 20.0
                + 14.0
                + 16.0
                + 6.0
                + PIN_FIELD
                + 8.0
                + 16.0
                + 16.0
                + 62.0
                + 22.0
                + BUTTON
        }
        KeyDialog::RecoveryPhrase(_) => {
            return (
                PHRASE_WIDTH,
                frame + TITLE + 4.0 + 40.0 + 14.0 + WORDS_HEIGHT + 20.0 + BUTTON,
            );
        }
        KeyDialog::Problem(_) => {
            frame + DISC + 16.0 + TITLE + 6.0 + 20.0 + 16.0 + boxed(3, POINT, 7.5) + 20.0 + BUTTON
        }
    };
    (WIDTH, height)
}

/// A name for what the dialog shows, which changes when its fields do:
/// the dialog layer gives the keyboard to a dialog as it comes.
pub(crate) const fn name(dialog: &KeyDialog) -> &'static str {
    match dialog {
        KeyDialog::Waiting(_) => "key-waiting",
        KeyDialog::PasskeyIntro => "key-passkey-intro",
        KeyDialog::PasskeyLinked(_) => "key-passkey-linked",
        KeyDialog::NameHardwareKey(_) => "key-name",
        KeyDialog::Pin(_) => "key-pin",
        KeyDialog::Problem(_) => "key-problem",
        KeyDialog::RecoveryPhrase(_) => "key-phrase",
    }
}

/// What the dialog of `dialog` holds.
pub(crate) fn content(tokens: &Tokens, model: &ShellModel, dialog: &KeyDialog) -> Column {
    let column = Column::new().width(FILL).height(FILL).padding(PADDING);
    match dialog {
        KeyDialog::Waiting(wait) => waiting(tokens, model, column, wait),
        KeyDialog::PasskeyIntro => passkey_intro(tokens, model, column),
        KeyDialog::PasskeyLinked(lines) => passkey_linked(tokens, model, column, lines),
        KeyDialog::NameHardwareKey(name) => name_hardware_key(tokens, model, column, name),
        KeyDialog::Pin(pin) => pin_entry(tokens, model, column, pin),
        KeyDialog::Problem(problem) => trouble(tokens, model, column, *problem),
        KeyDialog::RecoveryPhrase(words) => recovery_phrase(tokens, model, column, words),
    }
}

// --- Pieces ---

fn heading(tokens: &Tokens, content: &str, centred: bool) -> Row {
    let row = Row::new()
        .width(FILL)
        .height(TITLE)
        .align_items(Alignment::Center)
        .child(text(TextRole::HeadingPage, tokens.text, content).id("key-dialog-title"));
    if centred {
        row.justify(Justify::Center)
    } else {
        row
    }
}

fn line(color: Color, role: TextRole, content: &str, height: f32, centred: bool) -> Row {
    let row = Row::new()
        .width(FILL)
        .height(height)
        .align_items(Alignment::Center)
        .child(text(role, color, content));
    if centred {
        row.justify(Justify::Center)
    } else {
        row
    }
}

/// The buttons of a dialog, at its right edge: the ways out first, the way
/// on last.
fn buttons(controls: Vec<Element>) -> Row {
    let mut row = Row::new()
        .width(FILL)
        .height(BUTTON)
        .spacing(8.0)
        .justify(Justify::End);
    for control in controls {
        row = row.child(control);
    }
    row
}

fn cancel(tokens: &Tokens, model: &ShellModel) -> Element {
    plain_button(tokens, "key-dialog-cancel", "Cancel")
        .on_click(model.command(Command::KeyDialogCancel))
        .into()
}

fn way_around(tokens: &Tokens, model: &ShellModel, label: &str) -> Element {
    plain_button(tokens, "key-dialog-alternative", label)
        .on_click(model.command(Command::KeyDialogAlternative))
        .into()
}

fn accept(tokens: &Tokens, model: &ShellModel, label: &str) -> Element {
    primary_button(tokens, "key-dialog-accept", None, label)
        .on_click(model.command(Command::KeyDialogAccept))
        .into()
}

/// A box of points: a glyph and a sentence each.
fn points(tokens: &Tokens, entries: &[(Icon, &str)], row: f32, padding: f32) -> Column {
    let mut list = surfaced!(
        Column::new()
            .id("key-dialog-points")
            .width(FILL)
            .height(boxed(entries.len(), row, padding))
            .padding_custom(
                lurq::node::padding::Padding::new()
                    .top(padding)
                    .right(14.0)
                    .bottom(padding)
                    .left(14.0)
            ),
        tokens.card
    );
    for (glyph, sentence) in entries {
        list = list.child(
            Row::new()
                .width(FILL)
                .height(row)
                .spacing(12.0)
                .align_items(Alignment::Center)
                .child(icon(*glyph, 14.0, tokens.text_muted))
                .child(paragraph(TextRole::Detail, tokens.text_secondary, sentence).flex(1.0)),
        );
    }
    list
}

// --- Waiting for the system or the key ---

/// A glyph in three rings: something outside the window is asking.
fn emblem(tokens: &Tokens, glyph: Icon) -> Row {
    let ring = |side: f32| {
        Row::new()
            .size(side, side)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .rounded(side / 2.0)
            .border_inside(1.0, tokens.hairline)
    };
    Row::new()
        .width(FILL)
        .height(EMBLEM)
        .justify(Justify::Center)
        .child(
            ring(EMBLEM).child(
                ring(80.0).child(
                    surfaced!(
                        Row::new()
                            .size(DISC, DISC)
                            .align_items(Alignment::Center)
                            .justify(Justify::Center),
                        Surface {
                            radius: DISC / 2.0,
                            ..tokens.control_lit
                        }
                    )
                    .child(icon(glyph, 24.0, tokens.accent)),
                ),
            ),
        )
}

fn waiting(tokens: &Tokens, model: &ShellModel, column: Column, wait: &KeyWait) -> Column {
    let glyph = match wait.kind {
        KeyKind::Passkey => Icon::Fingerprint,
        KeyKind::HardwareKey => Icon::Key,
    };
    let mut controls = Vec::new();
    if wait.another_key {
        controls.push(way_around(tokens, model, "Use another key"));
    }
    controls.push(cancel(tokens, model));
    column
        .child(emblem(tokens, glyph))
        .child(Spacer::new().height(20.0))
        .child(heading(tokens, &wait.title, true))
        .child(Spacer::new().height(6.0))
        .child(line(
            tokens.text_secondary,
            TextRole::Body,
            &wait.line,
            20.0,
            true,
        ))
        .child(Spacer::new().height(6.0))
        .child(line(
            tokens.text_muted,
            TextRole::Caption,
            &wait.note,
            16.0,
            true,
        ))
        .child(Spacer::new().height(14.0))
        .child(buttons(controls))
}

// --- A passkey ---

/// "Keep your key in a passkey". A passkey is a copy that cannot be lost,
/// not a stronger lock: the words say only that.
fn passkey_intro(tokens: &Tokens, model: &ShellModel, column: Column) -> Column {
    column
        .child(heading(tokens, "Keep your key in a passkey", false))
        .child(Spacer::new().height(6.0))
        .child(
            paragraph(
                TextRole::Detail,
                tokens.text_secondary,
                "Windows Hello or your password manager keeps a copy of your key, so you cannot lose it. Parties asks for it once on each device.",
            )
            .width(FILL)
            .height(40.0),
        )
        .child(Spacer::new().height(14.0))
        .child(points(
            tokens,
            &[
                (
                    Icon::Refresh,
                    "A synced passkey brings your identity to your other devices.",
                ),
                (
                    Icon::Fingerprint,
                    "Confirm with your face, fingerprint or PIN the first time on each device.",
                ),
                (
                    Icon::Lifebuoy,
                    "Deleting the passkey deletes this copy. Keep a recovery phrase or a second key.",
                ),
            ],
            POINT_TALL,
            8.0,
        ))
        .child(Spacer::new().height(20.0))
        .child(buttons(vec![
            cancel(tokens, model),
            accept(tokens, model, "Create passkey"),
        ]))
}

fn link_row(tokens: &Tokens, index: usize, entry: &PartyLinkLine) -> Row {
    let (glyph, color) = match entry.state {
        KeyLinkState::Linked => (Icon::Check, tokens.text_secondary),
        KeyLinkState::Linking => (Icon::Refresh, tokens.accent_text),
        KeyLinkState::Later => (Icon::Clock, tokens.text_muted),
    };
    Row::new()
        .id(format!("key-link-{index}"))
        .width(FILL)
        .height(LINK_ROW)
        .spacing(8.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::Label, tokens.text, &entry.party))
        .child(Spacer::new().flex(1.0))
        .child(icon(glyph, 13.0, color))
        .child(text(TextRole::Caption, color, entry.state.label()))
}

fn passkey_linked(
    tokens: &Tokens,
    model: &ShellModel,
    column: Column,
    lines: &[PartyLinkLine],
) -> Column {
    let mut list = surfaced!(
        Column::new()
            .id("key-links")
            .width(FILL)
            .height(boxed(lines.len(), LINK_ROW, 7.0))
            .padding_custom(
                lurq::node::padding::Padding::new()
                    .top(7.0)
                    .right(14.0)
                    .bottom(7.0)
                    .left(14.0)
            ),
        tokens.card
    );
    for (index, entry) in lines.iter().enumerate() {
        list = list.child(link_row(tokens, index, entry));
    }
    column
        .child(heading(tokens, "Passkey added", false))
        .child(Spacer::new().height(4.0))
        .child(line(
            tokens.text_secondary,
            TextRole::Detail,
            "The app links it to each party as it connects.",
            20.0,
            false,
        ))
        .child(Spacer::new().height(14.0))
        .child(list)
        .child(Spacer::new().height(16.0))
        .child(line(
            tokens.text_muted,
            TextRole::Caption,
            "Until a party is linked, sign in there with one of your other keys.",
            16.0,
            false,
        ))
        .child(Spacer::new().height(20.0))
        .child(buttons(vec![accept(tokens, model, "Done")]))
}

// --- A hardware key ---

/// A step of a short list: done, or the one in hand.
fn step(tokens: &Tokens, number: usize, label: &str, done: bool) -> Row {
    let disc = Row::new()
        .size(24.0, 24.0)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .rounded(12.0);
    let disc = if done {
        surfaced!(
            disc,
            Surface {
                radius: 12.0,
                ..tokens.control
            }
        )
        .child(text(
            TextRole::Caption,
            tokens.text_muted,
            &number.to_string(),
        ))
    } else {
        disc.background(tokens.accent).child(text(
            TextRole::CaptionStrong,
            tokens.on_accent,
            &number.to_string(),
        ))
    };
    let mut row = Row::new()
        .id(format!("key-step-{number}"))
        .width(FILL)
        .height(STEP)
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(disc)
        .child(text(TextRole::Label, tokens.text, label))
        .child(Spacer::new().flex(1.0));
    if done {
        row = row
            .class("done")
            .child(icon(Icon::Check, 14.0, tokens.positive.border));
    }
    row
}

fn name_hardware_key(
    tokens: &Tokens,
    model: &ShellModel,
    column: Column,
    name: &HardwareKeyName,
) -> Column {
    let can_add = !name.name.trim().is_empty();
    let add = primary_button(tokens, "key-dialog-accept", None, "Add key").opacity(if can_add {
        1.0
    } else {
        0.45
    });
    let add: Element = if can_add {
        add.on_click(model.command(Command::KeyDialogAccept)).into()
    } else {
        add.class("inert").into()
    };
    column
        .child(heading(tokens, "Add a hardware key", false))
        .child(Spacer::new().height(4.0))
        .child(line(
            tokens.text_secondary,
            TextRole::Detail,
            "Works with a YubiKey or any other FIDO2 security key.",
            20.0,
            false,
        ))
        .child(Spacer::new().height(12.0))
        .child(step(tokens, 1, "Insert the key", true))
        .child(step(tokens, 2, "Touch it", true))
        .child(step(tokens, 3, "Name it", false))
        .child(
            Row::new().width(FILL).height(FIELD).child(Spacer::new().width(34.0)).child(
                surfaced!(
                    Row::new()
                        .id("key-name")
                        .flex(1.0)
                        .height(FIELD)
                        .padding_horizontal(12.0)
                        .align_items(Alignment::Center),
                    Surface {
                        border: tokens.accent,
                        ..tokens.field
                    }
                )
                .child(
                    text_input(
                        TextRole::Body,
                        tokens.text,
                        tokens.text_muted,
                        model.key_dialog_text_signal(),
                    )
                    .id("key-name-input")
                    .ref_element(model.dialog_field())
                    .placeholder("A name to tell your keys apart")
                    .caret_color(tokens.accent)
                    .selection_color(tokens.accent_line)
                    .flex(1.0),
                ),
            ),
        )
        .child(Spacer::new().height(16.0))
        .child(
            paragraph(
                TextRole::Caption,
                tokens.text_muted,
                "A hardware key cannot be copied. Add a spare key or keep a recovery phrase as well.",
            )
            .width(FILL)
            .height(34.0),
        )
        .child(Spacer::new().height(18.0))
        .child(buttons(vec![cancel(tokens, model), add]))
}

fn pin_entry(tokens: &Tokens, model: &ShellModel, column: Column, pin: &KeyPin) -> Column {
    let input = text_input(
        TextRole::Body,
        tokens.text,
        tokens.text_muted,
        model.key_dialog_text_signal(),
    )
    .id("key-pin-input")
    .ref_element(model.dialog_field())
    .caret_color(tokens.accent)
    .selection_color(tokens.accent_line)
    .flex(1.0);
    let input = if pin.shown { input } else { input.mask() };
    let attempts = if pin.attempts_left == 1 {
        "1 attempt left".to_owned()
    } else {
        format!("{} attempts left", pin.attempts_left)
    };
    column
        .child(heading(tokens, "Enter the PIN of your key", false))
        .child(Spacer::new().height(4.0))
        .child(line(
            tokens.text_secondary,
            TextRole::Detail,
            &format!(
                "{} asks for the PIN of your key as well as a touch.",
                pin.party
            ),
            20.0,
            false,
        ))
        .child(Spacer::new().height(14.0))
        .child(field_label(tokens, "PIN"))
        .child(Spacer::new().height(6.0))
        .child(
            surfaced!(
                Row::new()
                    .id("key-pin")
                    .width(FILL)
                    .height(PIN_FIELD)
                    .padding_left(12.0)
                    .padding_right(6.0)
                    .spacing(6.0)
                    .align_items(Alignment::Center),
                Surface {
                    border: tokens.accent,
                    ..tokens.field
                }
            )
            .child(input)
            .child({
                let toggle = icon_button(
                    if pin.shown {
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
                .id("key-pin-show")
                .on_click(model.command(Command::SetPinShown(!pin.shown)));
                if pin.shown {
                    toggle.class("on")
                } else {
                    toggle
                }
            }),
        )
        .child(Spacer::new().height(8.0))
        .child(
            Row::new()
                .height(16.0)
                .spacing(7.0)
                .align_items(Alignment::Center)
                .child(icon(
                    Icon::Info,
                    13.0,
                    if pin.attempts_left <= 1 {
                        tokens.danger_icon
                    } else {
                        tokens.text_muted
                    },
                ))
                .child(
                    text(
                        TextRole::Caption,
                        if pin.attempts_left <= 1 {
                            tokens.danger_label
                        } else {
                            tokens.text_muted
                        },
                        &attempts,
                    )
                    .id("key-pin-attempts"),
                ),
        )
        .child(Spacer::new().height(16.0))
        .child(
            surfaced!(
                Row::new()
                    .width(FILL)
                    .height(62.0)
                    .padding_horizontal(14.0)
                    .spacing(12.0)
                    .align_items(Alignment::Center),
                tokens.card
            )
            .child(icon(Icon::Lock, 14.0, tokens.text_muted))
            .child(
                paragraph(
                    TextRole::Detail,
                    tokens.text_secondary,
                    "The key checks the PIN itself. Neither the app nor the party ever sees it.",
                )
                .flex(1.0),
            ),
        )
        .child(Spacer::new().height(22.0))
        .child(buttons(vec![
            cancel(tokens, model),
            accept(tokens, model, "Continue"),
        ]))
}

// --- What went wrong ---

fn trouble(tokens: &Tokens, model: &ShellModel, column: Column, problem: KeyProblem) -> Column {
    // The marks of the three lines of advice follow what the lines of
    // the two kinds of key are about.
    let (glyph, marks) = match (problem.fault, problem.kind) {
        (KeyFault::NoAuthenticator, KeyKind::HardwareKey) => {
            (Icon::Plug, [Icon::Plug, Icon::Stream, Icon::Window])
        }
        (_, KeyKind::Passkey) => (Icon::Warning, [Icon::Overview, Icon::Key, Icon::Laptop]),
        (_, KeyKind::HardwareKey) => (Icon::Warning, [Icon::Key, Icon::Plug, Icon::Overview]),
    };
    let advice = problem.advice();
    let entries: Vec<(Icon, &str)> = marks.into_iter().zip(advice).collect();
    column
        .child(
            Row::new()
                .width(FILL)
                .height(DISC)
                .justify(Justify::Center)
                .child(
                    surfaced!(
                        Row::new()
                            .id("key-dialog-problem")
                            .size(DISC, DISC)
                            .align_items(Alignment::Center)
                            .justify(Justify::Center),
                        Surface {
                            radius: DISC / 2.0,
                            ..tokens.control_danger
                        }
                    )
                    .child(icon(glyph, 24.0, tokens.danger_icon)),
                ),
        )
        .child(Spacer::new().height(16.0))
        .child(heading(tokens, problem.title(), true))
        .child(Spacer::new().height(6.0))
        .child(line(
            tokens.text_secondary,
            TextRole::Body,
            &problem.line(),
            20.0,
            true,
        ))
        .child(Spacer::new().height(16.0))
        .child(points(tokens, &entries, POINT, 7.5))
        .child(Spacer::new().height(20.0))
        .child(buttons(vec![
            way_around(tokens, model, problem.way_around()),
            accept(tokens, model, "Try again"),
        ]))
}

/// The words of the recovery phrase, with the two ways to take them along.
fn recovery_phrase(
    tokens: &Tokens,
    model: &ShellModel,
    column: Column,
    words: &[String],
) -> Column {
    column
        .child(heading(tokens, "Your recovery phrase", false))
        .child(Spacer::new().height(4.0))
        .child(
            paragraph(
                TextRole::Detail,
                tokens.text_secondary,
                "These words bring your identity back on another device. Anyone who has them \
                 can sign in as you: show them to nobody.",
            )
            .id("key-dialog-phrase-warning")
            .width(FILL)
            .height(40.0),
        )
        .child(Spacer::new().height(14.0))
        .child(word_grid(tokens, words, None))
        .child(Spacer::new().height(20.0))
        .child(
            Row::new()
                .width(FILL)
                .height(BUTTON)
                .spacing(8.0)
                .child(
                    plain_button(tokens, "key-dialog-copy", "Copy")
                        .on_click(model.command(Command::CopyRecoveryPhrase)),
                )
                .child(
                    plain_button(tokens, "key-dialog-save", "Save as file")
                        .on_click(model.command(Command::SaveRecoveryPhrase)),
                )
                .child(Spacer::new().flex(1.0))
                .child(accept(tokens, model, "Done")),
        )
}
