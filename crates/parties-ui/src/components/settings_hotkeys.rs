//! The Hotkeys page of Settings: one card with a shortcut for each thing the
//! user does mid-conversation.
//!
//! A click on a shortcut starts capturing a new one, and a click on the
//! capturing field stops it; the cross beside a shortcut takes it away. Keys
//! that another action has are not taken from it unasked: the page asks
//! which of the two keeps them. Reading the keys themselves is the work of the
//! client core and its shell (the shortcuts work while the window is in the
//! background); this page shows the state they report.

use lurq::{
    components::{Button, Column, Rect, Row, Spacer, Stack},
    layout::{Alignment, layout_kind::Justify},
    node::Element,
};

use super::{
    control::{Named, Said, control},
    icon::{Icon, icon},
    settings::card,
    settings_voice::icon_text_button,
    surface::{FILL, surfaced},
};
use crate::{
    commands::Command,
    model::{HotkeyAction, HotkeyClash, Hotkeys, Shortcut},
    msg,
    theme::{
        Animated, Surface, TextRole, Tokens,
        tokens::{RADIUS_CHIP, RADIUS_CONTROL},
        typography::{paragraph, text},
    },
    view_model::ShellModel,
};

/// Height of a shortcut's row: two lines of text, and the field.
const ROW: f32 = 36.0;
/// Width of a shortcut field.
const FIELD_WIDTH: f32 = 200.0;
/// Space above and below the hairline between two shortcuts.
const DIVIDER_GAP: (f32, f32) = (9.0, 10.0);
/// The notice under a shortcut another application has taken, and the space
/// above it.
const NOTICE: f32 = 38.0;
const NOTICE_GAP: f32 = 9.0;
/// Width of the cross that takes a shortcut away.
const UNSET: f32 = 24.0;

/// The card of the page.
pub(crate) fn hotkeys_card(tokens: &Tokens, model: &ShellModel) -> Stack {
    let hotkeys = model.hotkeys();
    let mut list = Column::new().width(FILL);
    let mut height = 0.0;
    if hotkeys.held_back {
        list = list
            .child(held_back_notice(tokens, model))
            .child(Spacer::new().height(DIVIDER_GAP.1));
        height += NOTICE + DIVIDER_GAP.1;
    }
    for (index, shortcut) in hotkeys.shortcuts.iter().enumerate() {
        if index > 0 {
            list = list
                .child(Spacer::new().height(DIVIDER_GAP.0))
                .child(Rect::new(FILL, 1.0).background(tokens.hairline))
                .child(Spacer::new().height(DIVIDER_GAP.1));
            height += DIVIDER_GAP.0 + 1.0 + DIVIDER_GAP.1;
        }
        list = list.child(shortcut_row(tokens, model, &hotkeys, shortcut));
        height += ROW;
        if let Some(clash) = hotkeys
            .clash
            .as_ref()
            .filter(|clash| clash.action == shortcut.action)
        {
            list = list
                .child(Spacer::new().height(NOTICE_GAP))
                .child(clash_question(tokens, model, clash));
            height += NOTICE_GAP + NOTICE;
        } else if let (true, Some(keys)) = (shortcut.conflict, &shortcut.keys) {
            list = list
                .child(Spacer::new().height(NOTICE_GAP))
                .child(conflict_notice(
                    tokens,
                    model,
                    shortcut.action,
                    &keys.label(),
                ));
            height += NOTICE_GAP + NOTICE;
        }
    }
    card(
        tokens,
        "settings-shortcuts",
        msg::hotkeys_title(),
        None,
        Some(
            icon_text_button(tokens, Icon::Reset, msg::hotkeys_reset())
                .id("hotkeys-reset")
                .on_click(model.command(Command::ResetHotkeys))
                .into(),
        ),
        height,
        list,
    )
}

/// The field of a shortcut, in one of its three states.
fn shortcut_field(
    tokens: &Tokens,
    model: &ShellModel,
    shortcut: &Shortcut,
    capturing: bool,
) -> Button {
    let slug = shortcut.action.slug();
    // The text of the field, whatever its state.
    let keys_id = format!("hotkey-{slug}-keys");
    let field = control(tokens)
        .called(shortcut.action.title())
        .id(format!("hotkey-{slug}"))
        .size(FIELD_WIDTH, ROW)
        .padding_horizontal(12.0)
        .spacing(8.0)
        .align_items(Alignment::Center);
    if capturing {
        return surfaced!(
            field.on_click(model.command(Command::CancelHotkeyCapture)),
            Surface {
                radius: RADIUS_CONTROL,
                ..tokens.block_lit
            }
        )
        .border_inside(1.5, tokens.accent)
        .class("capturing")
        .child(Rect::new(8.0, 8.0).rounded(4.0).background(tokens.accent))
        .child(
            text(
                TextRole::CodeBody,
                tokens.accent_text,
                msg::hotkeys_press_keys(),
            )
            .id(keys_id),
        );
    }
    let hover = tokens.control_hover.fill;
    let field = surfaced!(
        field
            .on_click(model.command(Command::CaptureHotkey(shortcut.action)))
            .hover_tint(hover),
        tokens.field
    );
    match &shortcut.keys {
        Some(keys) => field.child(text(TextRole::CodeBody, tokens.text, &keys.label()).id(keys_id)),
        None => field
            .child(icon(Icon::Plus, 14.0, tokens.text_secondary))
            .child(text(TextRole::Label, tokens.text, msg::hotkeys_add()).id(keys_id)),
    }
}

/// A shortcut: what it does, a note about its state, and its field.
fn shortcut_row(
    tokens: &Tokens,
    model: &ShellModel,
    hotkeys: &Hotkeys,
    shortcut: &Shortcut,
) -> Row {
    let capturing = hotkeys.capturing == Some(shortcut.action);
    let note: Element = if capturing {
        text(
            TextRole::Caption,
            tokens.text_muted,
            msg::hotkeys_cancel_hint(),
        )
        .into()
    } else if shortcut.keys.is_none() {
        text(TextRole::Caption, tokens.text_muted, msg::hotkeys_not_set()).into()
    } else if shortcut.conflict {
        icon(Icon::Warning, 16.0, tokens.idle).into()
    } else {
        Spacer::new().into()
    };
    Row::new()
        .width(FILL)
        .min_height(ROW)
        .spacing(13.0)
        .align_items(Alignment::Center)
        .child(
            Column::new()
                .flex(1.0)
                .spacing(3.0)
                .child(text(TextRole::Label, tokens.text, shortcut.action.title()))
                .child(
                    paragraph(TextRole::Caption, tokens.text_muted, shortcut.action.hint())
                        .width(FILL),
                ),
        )
        .child(note)
        .child(unset_button(tokens, model, shortcut, capturing))
        .child(shortcut_field(tokens, model, shortcut, capturing))
}

/// The cross that takes a shortcut away. It holds its place while there is
/// nothing to take, so that the fields stand in one column.
fn unset_button(
    tokens: &Tokens,
    model: &ShellModel,
    shortcut: &Shortcut,
    capturing: bool,
) -> Element {
    if capturing || shortcut.keys.is_none() {
        return Spacer::new().size(UNSET, ROW).into();
    }
    let hover = tokens.control_hover.fill;
    control(tokens)
        .size(UNSET, ROW)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .id(format!("hotkey-{}-unset", shortcut.action.slug()))
        .rounded(RADIUS_CHIP)
        .hover_fill(hover)
        .on_click(model.command(Command::SetHotkey(shortcut.action, None)))
        .child(icon(Icon::Close, 12.0, tokens.text_muted))
        .named(&msg::control_unset_shortcut(shortcut.action.title()))
}

/// Says that another application has taken the shortcut, and offers to
/// change it.
fn conflict_notice(tokens: &Tokens, model: &ShellModel, action: HotkeyAction, keys: &str) -> Row {
    let slug = action.slug();
    notice(
        tokens,
        &format!("hotkey-{slug}-conflict"),
        &msg::hotkeys_taken(keys, action.title()),
        notice_button(
            tokens,
            &format!("hotkey-{slug}-change"),
            msg::common_change(),
        )
        .on_click(model.command(Command::CaptureHotkey(action))),
    )
}

/// Says that the system lets the shortcuts work only while the window is in
/// front, and offers to change that.
fn held_back_notice(tokens: &Tokens, model: &ShellModel) -> Row {
    notice(
        tokens,
        "hotkeys-held-back",
        msg::hotkeys_held_back_mac(),
        notice_button(tokens, "hotkeys-allow", msg::hotkeys_allow())
            .on_click(model.command(Command::AllowHotkeysEverywhere)),
    )
}

/// A warning in the card with the button that does something about it.
fn notice(tokens: &Tokens, id: &str, said: &str, button: Button) -> Row {
    surfaced!(
        Row::new()
            .id(id.to_owned())
            .width(FILL)
            .min_height(NOTICE)
            .padding_left(12.0)
            .padding_right(5.0)
            .padding_vertical(5.0)
            .spacing(10.0)
            .align_items(Alignment::Center),
        tokens.card
    )
    .child(icon(Icon::Warning, 14.0, tokens.idle))
    .child(paragraph(TextRole::Caption, tokens.text_secondary, said).flex(1.0))
    .child(button)
}

fn notice_button(tokens: &Tokens, id: &str, label: &str) -> Button {
    surfaced!(
        control(tokens)
            .id(id.to_owned())
            .height(28.0)
            .padding_horizontal(10.0)
            .align_items(Alignment::Center)
            .hover_tint(tokens.control_hover.fill),
        Surface {
            radius: RADIUS_CHIP,
            ..tokens.control
        }
    )
    .child(text(TextRole::CaptionStrong, tokens.text, label))
}

/// Asks which of two actions keeps the keys that were captured for one of
/// them: a button for each.
fn clash_question(tokens: &Tokens, model: &ShellModel, clash: &HotkeyClash) -> Row {
    let hover = tokens.control_hover.fill;
    let choice = |action: HotkeyAction, which: &str| {
        surfaced!(
            control(tokens)
                .id(format!("hotkey-clash-{which}"))
                .height(28.0)
                .padding_horizontal(10.0)
                .align_items(Alignment::Center)
                .hover_tint(hover)
                .on_click(model.command(Command::KeepHotkeyFor(action))),
            Surface {
                radius: RADIUS_CHIP,
                ..tokens.control
            }
        )
        .child(text(TextRole::CaptionStrong, tokens.text, action.title()))
    };
    surfaced!(
        Row::new()
            .id(format!("hotkey-{}-clash", clash.action.slug()))
            .width(FILL)
            .min_height(NOTICE)
            .padding_left(12.0)
            .padding_right(5.0)
            .padding_vertical(5.0)
            .spacing(8.0)
            .align_items(Alignment::Center),
        tokens.card
    )
    .child(icon(Icon::Warning, 14.0, tokens.idle))
    .child(
        paragraph(
            TextRole::Caption,
            tokens.text_secondary,
            &msg::hotkeys_clash(&clash.keys.label(), clash.holder.title()),
        )
        .id("hotkey-clash-text")
        .flex(1.0),
    )
    .child(choice(clash.action, "new"))
    .child(choice(clash.holder, "old"))
}
