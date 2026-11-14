//! The composer at the bottom of the chat panel: attach, the draft, emoji,
//! send.

use lurq::{
    app::{
        component::Component,
        ctx::Ctx,
        events::{KeyboardEvent, MouseEvent},
    },
    components::{Column, Row, Spacer, TextOverflow},
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element, padding::Padding},
};

use super::{
    icon::{Icon, icon},
    icon_button,
    surface::{FILL, surfaced},
    tokens,
};
use crate::{
    commands::Command,
    theme::{
        TextRole,
        tokens::RADIUS_CHIP,
        typography::{text, text_input},
    },
    view_model::{ComposerMode, ShellModel},
};

/// Height of the composer field.
const FIELD: f32 = 48.0;
/// Side of a button inside the field.
const BUTTON: f32 = 32.0;
/// The bar above the field that says what the composer answers or edits.
const MODE_BAR: f32 = 30.0;

pub(crate) struct Composer;

impl Component for Composer {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();

        let side_button = |glyph: Icon| {
            icon_button(
                glyph,
                18.0,
                tokens.text_secondary,
                (BUTTON, BUTTON),
                RADIUS_CHIP,
                tokens.tile.fill,
            )
        };
        let mode = model.composer_mode();
        let send_on_enter = model.clone();
        let editing = mode == ComposerMode::Editing;
        let draft = text_input(
            TextRole::Body,
            tokens.text,
            tokens.text_muted,
            model.draft_signal(),
        )
        .id("composer-input")
        .placeholder("Write a message")
        .caret_color(tokens.accent)
        .selection_color(tokens.accent_line)
        .flex(1.0)
        .on_key_down(move |event: KeyboardEvent| {
            if event.key == "Enter" && !event.shift {
                event.prevent_default();
                send_on_enter.dispatch(Command::SendDraft);
            } else if event.key == "Escape" {
                // Out of an edit or an answer; the plain composer has
                // nothing to leave.
                send_on_enter.dispatch(if editing {
                    Command::CancelEdit
                } else {
                    Command::CancelReply
                });
            }
        });

        let field = surfaced!(
            Row::new()
                .id("composer")
                .width(FILL)
                .height(FIELD)
                .padding_horizontal(8.0)
                .spacing(6.0)
                .align_items(Alignment::Center),
            tokens.composer
        )
        .child(side_button(Icon::Attach).id("composer-attach"))
        .child(Row::new().flex(1.0).padding_left(2.0).child(draft))
        .child(side_button(Icon::Emoji).id("composer-emoji"))
        .child(
            Row::new()
                .id("composer-send")
                .size(BUTTON, BUTTON)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .rounded(tokens.send.radius)
                .background(tokens.send.fill)
                .cursor(CursorIcon::Pointer)
                .on_click(move |_: MouseEvent| model.dispatch(Command::SendDraft))
                .child(icon(Icon::Send, 16.0, tokens.on_accent)),
        );

        let column = Column::new()
            .width(FILL)
            .padding_custom(Padding::new().top(2.0).right(16.0).bottom(16.0).left(16.0));
        let (glyph, label, quote, way_out) = match &mode {
            ComposerMode::Writing => return column.child(field),
            ComposerMode::Replying(reply) => (
                Icon::Reply,
                format!("Replying to {}", reply.author),
                reply.excerpt.clone(),
                Command::CancelReply,
            ),
            ComposerMode::Editing => (
                Icon::Edit,
                "Editing your message".to_owned(),
                String::new(),
                Command::CancelEdit,
            ),
        };
        let close = ctx.props::<ShellModel>().clone();
        column
            .child(
                Row::new()
                    .id("composer-mode")
                    .width(FILL)
                    .height(MODE_BAR)
                    .padding_custom(Padding::new().left(12.0).right(4.0))
                    .spacing(8.0)
                    .align_items(Alignment::Center)
                    .child(icon(glyph, 14.0, tokens.text_muted))
                    .child(
                        text(TextRole::CaptionStrong, tokens.text_secondary, &label)
                            .id("composer-mode-label"),
                    )
                    .child(
                        text(TextRole::Caption, tokens.text_muted, &quote)
                            .text_overflow(TextOverflow::Elipsis)
                            .flex(1.0),
                    )
                    .child(Spacer::new().width(4.0))
                    .child(
                        icon_button(
                            Icon::Close,
                            12.0,
                            tokens.text_muted,
                            (22.0, 22.0),
                            6.0,
                            tokens.tile.fill,
                        )
                        .id("composer-mode-cancel")
                        .on_click(close.command(way_out)),
                    ),
            )
            .child(field)
    }
}
