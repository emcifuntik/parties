//! The check of a party's key: what the client shows before it trusts a
//! party it has not connected to before, and what it shows when a party it
//! knows presents another key.
//!
//! A changed key has no "trust it anyway" here: the connection is refused and
//! the only way on is Disconnect, as `docs/rust-rewrite/04-connection-security.md`
//! section 4 asks. Trusting a new key is a deliberate act on the party's
//! entry, which is not built yet.

use lurq::{
    components::{Column, Row, Spacer},
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element, color::Color},
};

use super::{
    icon::{Icon, icon},
    surface::{FILL, surfaced},
};
use crate::{
    commands::Command,
    model::{TrustDialog, TrustKind},
    theme::{
        Surface, TextRole, Tokens,
        tokens::RADIUS_CONTROL,
        typography::{paragraph, text},
    },
    view_model::ShellModel,
};

/// Width of the dialog, and its height in each of its two forms.
const WIDTH: f32 = 480.0;
const FIRST_CONTACT_HEIGHT: f32 = 432.0;
const KEY_CHANGED_HEIGHT: f32 = 458.0;
/// Padding inside the dialog.
const PADDING: f32 = 24.0;
/// Side of the tile next to the title.
const TILE: f32 = 40.0;
/// Height of the box a fingerprint stands in.
const KEY_BOX: f32 = 50.0;
/// Height of a paragraph of two lines.
const PARAGRAPH: f32 = 40.0;
/// Height of a button.
const BUTTON: f32 = 36.0;

/// The size of the dialog for `trust`.
pub(crate) const fn size(trust: &TrustDialog) -> (f32, f32) {
    match trust.kind {
        TrustKind::FirstContact { .. } => (WIDTH, FIRST_CONTACT_HEIGHT),
        TrustKind::KeyChanged { .. } => (WIDTH, KEY_CHANGED_HEIGHT),
    }
}

/// The tile and the title at the top of the dialog.
fn header(tokens: &Tokens, tile: Surface, glyph: Icon, color: Color, title: &str) -> Row {
    Row::new()
        .width(FILL)
        .height(TILE)
        .spacing(12.0)
        .align_items(Alignment::Center)
        .child(
            surfaced!(
                Row::new()
                    .size(TILE, TILE)
                    .align_items(Alignment::Center)
                    .justify(Justify::Center),
                Surface {
                    radius: RADIUS_CONTROL,
                    ..tile
                }
            )
            .child(icon(glyph, 20.0, color)),
        )
        .child(text(TextRole::HeadingPage, tokens.text, title).id("trust-title"))
}

fn two_lines(tokens: &Tokens, content: &str) -> Element {
    paragraph(TextRole::Detail, tokens.text_secondary, content)
        .width(FILL)
        .height(PARAGRAPH)
        .into()
}

/// A label on the left and a note on the right, on one line.
fn label_line(tokens: &Tokens, label: &str, note: impl Into<Element>) -> Row {
    Row::new()
        .width(FILL)
        .height(16.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::Control, tokens.text_secondary, label))
        .child(Spacer::new().flex(1.0))
        .child(note)
}

/// A fingerprint in its box.
fn key_box(surface: Surface, color: Color, id: &'static str, fingerprint: &str) -> Row {
    surfaced!(
        Row::new()
            .width(FILL)
            .height(KEY_BOX)
            .align_items(Alignment::Center)
            .justify(Justify::Center),
        surface
    )
    .child(text(TextRole::CodeLarge, color, fingerprint).id(id))
}

/// A button that takes the accent: the one the dialog recommends.
fn primary(tokens: &Tokens, id: &'static str, label: &str) -> Row {
    Row::new()
        .id(id)
        .height(BUTTON)
        .padding_horizontal(16.0)
        .align_items(Alignment::Center)
        .rounded(RADIUS_CONTROL)
        .background(tokens.accent)
        .cursor(CursorIcon::Pointer)
        .child(text(TextRole::LabelStrong, tokens.on_accent, label))
}

/// What the dialog holds, for either form.
pub(crate) fn content(tokens: &Tokens, model: &ShellModel, trust: &TrustDialog) -> Column {
    let column = Column::new().width(FILL).height(FILL).padding(PADDING);
    match &trust.kind {
        TrustKind::FirstContact {
            fingerprint,
            matches_link,
            remember,
        } => first_contact(
            tokens,
            model,
            trust,
            column,
            fingerprint,
            *matches_link,
            *remember,
        ),
        TrustKind::KeyChanged {
            known,
            trusted_since,
            presented,
        } => key_changed(
            tokens,
            model,
            trust,
            column,
            known,
            trusted_since,
            presented,
        ),
    }
}

fn first_contact(
    tokens: &Tokens,
    model: &ShellModel,
    trust: &TrustDialog,
    column: Column,
    fingerprint: &str,
    matches_link: bool,
    remember: bool,
) -> Column {
    let hover = tokens.control_hover.fill;
    let copy = Row::new()
        .id("trust-copy")
        .spacing(6.0)
        .align_items(Alignment::Center)
        .cursor(CursorIcon::Pointer)
        .on_click(model.command(Command::CopyPartyKey))
        .child(icon(Icon::Copy, 13.0, tokens.accent_text))
        .child(text(TextRole::Control, tokens.accent_text, "Copy"));
    let (match_surface, match_icon, match_color, match_text) = if matches_link {
        (
            tokens.positive,
            Icon::CheckCircle,
            tokens.online,
            "Matches the key in your invite link",
        )
    } else {
        (
            tokens.card,
            Icon::Info,
            tokens.text_secondary,
            "You have no invite link to compare this key with",
        )
    };
    let checkbox = if remember {
        Row::new()
            .size(18.0, 18.0)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .rounded(5.0)
            .background(tokens.accent)
            .child(icon(Icon::Check, 12.0, tokens.on_accent))
    } else {
        Row::new()
            .size(18.0, 18.0)
            .rounded(5.0)
            .border_inside(1.5, tokens.text_muted)
    };
    let remember_row = Row::new()
        .id("trust-remember")
        .height(20.0)
        .spacing(10.0)
        .align_items(Alignment::Center)
        .cursor(CursorIcon::Pointer)
        .on_click(model.command(Command::SetRememberKey(!remember)))
        .child(checkbox)
        .child(text(TextRole::Label, tokens.text, "Remember this key"));
    let remember_row = if remember {
        remember_row.class("on")
    } else {
        remember_row
    };

    column
        .child(header(
            tokens,
            tokens.tile_party,
            Icon::ShieldCheck,
            tokens.accent,
            &format!("Check the key of {}", trust.party_name),
        ))
        .child(Spacer::new().height(15.0))
        .child(two_lines(
            tokens,
            &format!(
                "This device has not connected to {} before. A party is identified by its key, not by its address.",
                trust.address
            ),
        ))
        .child(Spacer::new().height(16.0))
        .child(label_line(tokens, "Key fingerprint", copy))
        .child(Spacer::new().height(7.0))
        .child(key_box(
            tokens.field,
            tokens.text,
            "trust-fingerprint",
            fingerprint,
        ))
        .child(Spacer::new().height(18.0))
        .child(
            surfaced!(
                Row::new()
                    .id("trust-match")
                    .width(FILL)
                    .height(36.0)
                    .padding_horizontal(13.0)
                    .spacing(10.0)
                    .align_items(Alignment::Center),
                Surface {
                    radius: RADIUS_CONTROL,
                    ..match_surface
                }
            )
            .child(icon(match_icon, 15.0, match_color))
            .child(text(TextRole::Label, match_color, match_text)),
        )
        .child(Spacer::new().height(16.0))
        .child(two_lines(
            tokens,
            "If someone gave you only an address, compare this key with them over another channel.",
        ))
        .child(Spacer::new().height(15.0))
        .child(remember_row)
        .child(Spacer::new().height(19.0))
        .child(
            Row::new()
                .width(FILL)
                .spacing(8.0)
                .justify(Justify::End)
                .child(
                    surfaced!(
                        Row::new()
                            .id("trust-cancel")
                            .height(BUTTON)
                            .padding_horizontal(14.0)
                            .align_items(Alignment::Center)
                            .cursor(CursorIcon::Pointer)
                            .hovered(move |style| style.background(hover))
                            .on_click(model.command(Command::CancelTrust)),
                        tokens.control
                    )
                    .child(text(TextRole::LabelStrong, tokens.text, "Cancel")),
                )
                .child(
                    primary(tokens, "trust-join", "Trust and join")
                        .on_click(model.command(Command::TrustParty)),
                ),
        )
}

fn key_changed(
    tokens: &Tokens,
    model: &ShellModel,
    trust: &TrustDialog,
    column: Column,
    known: &str,
    trusted_since: &str,
    presented: &str,
) -> Column {
    column
        .child(header(
            tokens,
            tokens.control_danger,
            Icon::ShieldWarning,
            tokens.danger_icon,
            &format!("The key of {} has changed", trust.party_name),
        ))
        .child(Spacer::new().height(15.0))
        .child(two_lines(
            tokens,
            &format!(
                "{} presented a different key than the one this device trusts for {}.",
                trust.address, trust.party_name
            ),
        ))
        .child(Spacer::new().height(16.0))
        .child(label_line(
            tokens,
            "Known key",
            text(
                TextRole::Caption,
                tokens.text_muted,
                // No day on record (a key that was never pinned here):
                // say nothing rather than half a sentence.
                &if trusted_since.is_empty() {
                    String::new()
                } else {
                    format!("Trusted since {trusted_since}")
                },
            ),
        ))
        .child(Spacer::new().height(7.0))
        .child(key_box(
            tokens.field,
            tokens.text_secondary,
            "trust-known",
            known,
        ))
        .child(Spacer::new().height(17.0))
        .child(label_line(
            tokens,
            "Presented now",
            text(TextRole::Control, tokens.danger_label, "Does not match"),
        ))
        .child(Spacer::new().height(7.0))
        .child(key_box(
            tokens.control_danger,
            tokens.danger_label,
            "trust-presented",
            presented,
        ))
        .child(Spacer::new().height(17.0))
        .child(
            surfaced!(
                Row::new()
                    .id("trust-warning")
                    .width(FILL)
                    .height(64.0)
                    .padding_horizontal(14.0)
                    .spacing(10.0)
                    .align_items(Alignment::Center),
                tokens.control_danger
            )
            .child(icon(Icon::Warning, 16.0, tokens.danger_icon))
            .child(
                paragraph(
                    TextRole::Detail,
                    tokens.text,
                    "This can mean someone is intercepting the connection. The connection is refused until an owner confirms the new key.",
                )
                .flex(1.0),
            ),
        )
        .child(Spacer::new().height(20.0))
        .child(
            Row::new()
                .width(FILL)
                .spacing(8.0)
                .justify(Justify::End)
                .child(
                    primary(tokens, "trust-disconnect", "Disconnect")
                        .on_click(model.command(Command::CancelTrust)),
                ),
        )
}
