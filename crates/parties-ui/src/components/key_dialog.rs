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
    control::{Off, Said},
    icon::{Icon, icon},
    onboarding::{WORDS_HEIGHT, word_grid},
    party_settings::{BUTTON, plain_button, primary_button},
    surface::{FILL, sentence, surfaced},
};
use crate::{
    ON_A_MAC,
    commands::Command,
    model::{
        HardwareKeyName, KeyAsker, KeyDialog, KeyFault, KeyKind, KeyLinkState, KeyProblem,
        KeyReplug, KeyWait, PartyLinkLine, WaitSign,
    },
    msg,
    theme::{
        Surface, TextRole, Tokens,
        typography::{paragraph, text, text_input},
    },
    view_model::ShellModel,
};

mod pin;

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
/// How much of a control is seen that takes nothing now.
const DISABLED: f32 = 0.45;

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
            frame + TITLE + 6.0 + 51.0 + 14.0 + boxed(3, POINT_TALL, 8.0) + 20.0 + BUTTON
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
        KeyDialog::Pin(_) => pin::ONE_FIELD,
        KeyDialog::SetPin(_) => pin::TWO_FIELDS,
        KeyDialog::RecoveryPhrase(_) => {
            return (
                PHRASE_WIDTH,
                frame + TITLE + 4.0 + 40.0 + 14.0 + WORDS_HEIGHT + 20.0 + BUTTON,
            );
        }
        KeyDialog::Problem(_) | KeyDialog::Replug(_) => {
            frame + DISC + 16.0 + TITLE + 6.0 + 20.0 + 16.0 + boxed(3, POINT, 7.5) + 20.0 + BUTTON
        }
    };
    (WIDTH, height)
}

/// A name for what the dialog shows, which changes when its fields do:
/// the dialog layer gives the keyboard to a dialog as it comes. While a
/// key checks a PIN its fields take nothing, and the name is another one:
/// the caret comes back with the answer of the key.
pub(crate) const fn name(dialog: &KeyDialog) -> &'static str {
    match dialog {
        KeyDialog::Waiting(_) => "key-waiting",
        KeyDialog::PasskeyIntro => "key-passkey-intro",
        KeyDialog::PasskeyLinked(_) => "key-passkey-linked",
        KeyDialog::NameHardwareKey(_) => "key-name",
        KeyDialog::Pin(pin) if pin.checking => "key-pin-checking",
        KeyDialog::Pin(_) => "key-pin",
        KeyDialog::SetPin(pin) if pin.checking => "key-set-pin-checking",
        KeyDialog::SetPin(_) => "key-set-pin",
        KeyDialog::Replug(_) => "key-replug",
        KeyDialog::Problem(_) => "key-problem",
        KeyDialog::RecoveryPhrase(_) => "key-phrase",
    }
}

/// Whether the dialog named `name` leaves the keyboard alone as it takes
/// the place of the one named `before`: the user typed a PIN, and the key
/// goes on by itself. An Enter too many must not press "Cancel".
pub(crate) fn goes_on_by_itself(before: &str, name: &str) -> bool {
    let pins = [
        "key-pin",
        "key-set-pin",
        "key-pin-checking",
        "key-set-pin-checking",
        "key-replug",
    ];
    pins.contains(&before)
        && matches!(
            name,
            "key-waiting" | "key-replug" | "key-pin-checking" | "key-set-pin-checking"
        )
}

/// What the dialog of `dialog` holds.
pub(crate) fn content(tokens: &Tokens, model: &ShellModel, dialog: &KeyDialog) -> Column {
    let column = Column::new().width(FILL).padding(PADDING);
    match dialog {
        KeyDialog::Waiting(wait) => waiting(tokens, model, column, wait),
        KeyDialog::PasskeyIntro => passkey_intro(tokens, model, column),
        KeyDialog::PasskeyLinked(lines) => passkey_linked(tokens, model, column, lines),
        KeyDialog::NameHardwareKey(name) => name_hardware_key(tokens, model, column, name),
        KeyDialog::Pin(pin) => pin::pin_entry(tokens, model, column, pin),
        KeyDialog::SetPin(pin) => pin::set_pin(tokens, model, column, pin),
        KeyDialog::Replug(replug) => take_it_out(tokens, model, column, *replug),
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

/// A line of a dialog. It is read out as it changes: the dialog goes on by
/// itself when the key does.
fn line(color: Color, role: TextRole, content: &str, height: f32, centred: bool) -> Row {
    let words = paragraph(role, color, content).describe("a11y_live", "polite");
    let row = sentence(height, words);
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
    plain_button(tokens, "key-dialog-cancel", msg::common_cancel())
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
        .autofocus(true)
        .on_click(model.command(Command::KeyDialogAccept))
        .into()
}

/// The button that goes on, which stands there dim until it can.
fn go_on(tokens: &Tokens, model: &ShellModel, label: &str, can: bool) -> Element {
    let button = primary_button(tokens, "key-dialog-accept", None, label);
    if can {
        button
            .on_click(model.command(Command::KeyDialogAccept))
            .into()
    } else {
        button.opacity(DISABLED).off().into()
    }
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
    let glyph = match wait.sign {
        WaitSign::Finger => Icon::Fingerprint,
        WaitSign::Key => Icon::Key,
        WaitSign::Plug => Icon::Plug,
    };
    let mut controls = Vec::new();
    if let Some(instead) = wait.instead {
        controls.push(way_around(tokens, model, instead.label()));
    }
    let said = if wait.refused {
        tokens.danger_label
    } else {
        tokens.text_secondary
    };
    controls.push(cancel(tokens, model));
    column
        .child(emblem(tokens, glyph))
        .child(Spacer::new().height(20.0))
        .child(heading(tokens, &wait.title, true))
        .child(Spacer::new().height(6.0))
        .child(line(said, TextRole::Body, &wait.line, 20.0, true).id("key-dialog-line"))
        .child(Spacer::new().height(6.0))
        .child(
            line(tokens.text_muted, TextRole::Caption, &wait.note, 16.0, true)
                .id("key-dialog-note"),
        )
        .child(Spacer::new().height(14.0))
        .child(buttons(controls))
}

// --- A passkey ---

/// "Keep your key in a passkey". A passkey is a copy that cannot be lost,
/// not a stronger lock: the words say only that.
fn passkey_intro(tokens: &Tokens, model: &ShellModel, column: Column) -> Column {
    column
        .child(heading(tokens, msg::key_passkey_title(), false))
        .child(Spacer::new().height(6.0))
        .child(
            paragraph(
                TextRole::Detail,
                tokens.text_secondary,
                if ON_A_MAC {
                    msg::key_passkey_intro_mac()
                } else {
                    msg::key_passkey_intro()
                },
            )
            .width(FILL)
            .min_height(51.0),
        )
        .child(Spacer::new().height(14.0))
        .child(points(
            tokens,
            &[
                (Icon::Refresh, msg::key_passkey_synced()),
                (Icon::Fingerprint, msg::key_passkey_confirm()),
                (Icon::Lifebuoy, msg::key_passkey_deleted()),
            ],
            POINT_TALL,
            8.0,
        ))
        .child(Spacer::new().height(20.0))
        .child(buttons(vec![
            cancel(tokens, model),
            accept(tokens, model, msg::key_passkey_create()),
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
        .child(heading(tokens, msg::key_passkey_added(), false))
        .child(Spacer::new().height(4.0))
        .child(line(
            tokens.text_secondary,
            TextRole::Detail,
            msg::key_passkey_links(),
            20.0,
            false,
        ))
        .child(Spacer::new().height(14.0))
        .child(list)
        .child(Spacer::new().height(16.0))
        .child(line(
            tokens.text_muted,
            TextRole::Caption,
            msg::key_passkey_until_linked(),
            16.0,
            false,
        ))
        .child(Spacer::new().height(20.0))
        .child(buttons(vec![accept(tokens, model, msg::common_done())]))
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
    let add = go_on(tokens, model, msg::key_add(), can_add);
    column
        .child(heading(tokens, msg::key_hardware_title(), false))
        .child(Spacer::new().height(4.0))
        .child(line(
            tokens.text_secondary,
            TextRole::Detail,
            msg::key_hardware_works_with(),
            20.0,
            false,
        ))
        .child(Spacer::new().height(12.0))
        .child(step(tokens, 1, msg::key_step_insert(), true))
        .child(step(tokens, 2, msg::key_step_touch(), true))
        .child(step(tokens, 3, msg::key_step_name(), false))
        .child(
            Row::new()
                .width(FILL)
                .height(FIELD)
                .child(Spacer::new().width(34.0))
                .child(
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
                        .called(msg::key_step_name())
                        .autofocus(true)
                        .placeholder(msg::key_name_placeholder())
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
                msg::key_hardware_no_copy(),
            )
            .width(FILL)
            .min_height(34.0),
        )
        .child(Spacer::new().height(18.0))
        .child(buttons(vec![cancel(tokens, model), add]))
}

// --- What went wrong ---

/// A key that takes no PIN before it was out: the dialog goes on once it is
/// back, so the only button is the way out.
fn take_it_out(tokens: &Tokens, model: &ShellModel, column: Column, replug: KeyReplug) -> Column {
    let marks = [Icon::Refresh, Icon::Warning, Icon::Info];
    explained(
        tokens,
        column,
        (Icon::Plug, msg::key_replug(), msg::key_replug_line()),
        (marks, replug.points().each_ref().map(String::as_str)),
        vec![cancel(tokens, model)],
    )
}

fn trouble(tokens: &Tokens, model: &ShellModel, column: Column, problem: KeyProblem) -> Column {
    // The marks of the three lines of advice follow what the lines of
    // the two kinds of key are about.
    let (glyph, marks) = match (problem.fault, problem.kind) {
        (KeyFault::PinBlocked, KeyKind::HardwareKey) if problem.asker == KeyAsker::Window => {
            (Icon::Lock, [Icon::Key, Icon::Warning, Icon::Lifebuoy])
        }
        (KeyFault::NoAuthenticator, KeyKind::HardwareKey) => {
            (Icon::Plug, [Icon::Plug, Icon::Stream, Icon::Window])
        }
        (_, KeyKind::Passkey) => (Icon::Warning, [Icon::Overview, Icon::Key, Icon::Laptop]),
        (_, KeyKind::HardwareKey) => (Icon::Warning, [Icon::Key, Icon::Plug, Icon::Overview]),
    };
    explained(
        tokens,
        column,
        (glyph, problem.title(), &problem.line()),
        (marks, problem.advice()),
        vec![
            way_around(tokens, model, problem.way_around()),
            accept(tokens, model, problem.again()),
        ],
    )
}

/// What is in the way: a glyph on a disc, what it is, and three points
/// about it.
fn explained(
    tokens: &Tokens,
    column: Column,
    (glyph, title, what): (Icon, &str, &str),
    (marks, sentences): ([Icon; 3], [&str; 3]),
    controls: Vec<Element>,
) -> Column {
    let entries: Vec<(Icon, &str)> = marks.into_iter().zip(sentences).collect();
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
        .child(heading(tokens, title, true))
        .child(Spacer::new().height(6.0))
        .child(line(tokens.text_secondary, TextRole::Body, what, 20.0, true).id("key-dialog-line"))
        .child(Spacer::new().height(16.0))
        .child(points(tokens, &entries, POINT, 7.5))
        .child(Spacer::new().height(20.0))
        .child(buttons(controls))
}

/// The words of the recovery phrase, with the two ways to take them along.
fn recovery_phrase(
    tokens: &Tokens,
    model: &ShellModel,
    column: Column,
    words: &[String],
) -> Column {
    column
        .child(heading(tokens, msg::key_phrase_title(), false))
        .child(Spacer::new().height(4.0))
        .child(
            paragraph(
                TextRole::Detail,
                tokens.text_secondary,
                msg::key_phrase_warning(),
            )
            .id("key-dialog-phrase-warning")
            .width(FILL)
            .min_height(40.0),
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
                    plain_button(tokens, "key-dialog-copy", msg::common_copy())
                        .on_click(model.command(Command::CopyRecoveryPhrase)),
                )
                .child(
                    plain_button(tokens, "key-dialog-save", msg::common_save_as_file())
                        .on_click(model.command(Command::SaveRecoveryPhrase)),
                )
                .child(Spacer::new().flex(1.0))
                .child(accept(tokens, model, msg::common_done())),
        )
}
