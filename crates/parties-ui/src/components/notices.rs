//! What lies over the window without stopping it: the banner of a
//! reconnect and the short notices under it, in a column at the top.
//!
//! The column is as wide as a notice and as tall as what it holds, and no
//! more: a layer over the whole window would take the presses meant for the
//! panels under it.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Column, Row, Spacer, Stack},
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element},
};

use super::{
    avatar::{AvatarLook, avatar},
    icon::{Icon, icon},
    party_settings::plain_button,
    surface::{FILL, glass, surfaced},
    tokens,
};
use crate::{
    commands::Command,
    model::{Reconnecting, Toast, ToastKind},
    theme::{
        Glass, Surface, TextRole, Tokens,
        metrics::TITLE_BAR_HEIGHT,
        tokens::RADIUS_CONTROL,
        typography::{paragraph, text},
    },
    view_model::ShellModel,
};

/// Width of the column and of the banner.
pub(crate) const WIDTH: f32 = 416.0;
/// Space between the title bar and the first notice.
const TOP: f32 = 8.0;
const GAP: f32 = 8.0;
const BANNER: f32 = 56.0;
const TOAST: f32 = 44.0;
/// About how many characters of a notice fit one line of the column: the
/// column less the mark and the padding, in the label's size. Fewer than
/// really fit, so that a long notice gets a line too many rather than one
/// too few.
const LINE_CHARS: usize = 44;
/// What a further line adds to the height of a notice.
const LINE: f32 = 18.0;
/// The most lines a notice is given.
const MAX_LINES: u32 = 3;

/// How many lines a notice takes: one for the short ones the design shows,
/// more for a sentence that would not fit the column, which is wrapped
/// instead of cut off.
fn toast_lines(toast: &Toast) -> u32 {
    let lines = toast.text.chars().count().div_ceil(LINE_CHARS);
    u32::try_from(lines)
        .unwrap_or(MAX_LINES)
        .clamp(1, MAX_LINES)
}

/// The height of a notice of so many lines.
fn toast_height(lines: u32) -> f32 {
    match lines {
        0 | 1 => TOAST,
        2 => TOAST + LINE,
        _ => TOAST + 2.0 * LINE,
    }
}

pub(crate) struct Notices;

impl Component for Notices {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let reconnecting = model.reconnecting();
        let toasts = model.toasts();
        let width = ctx.window().logical_width();

        let mut column = Column::new().width(FILL).spacing(GAP);
        let mut height = 0.0;
        if let Some(banner) = &reconnecting {
            column = column.child(reconnect_banner(&tokens, &model, banner));
            height += BANNER + GAP;
        }
        for toast in &toasts {
            column = column.child(toast_row(&tokens, &model, toast));
            height += toast_height(toast_lines(toast)) + GAP;
        }
        let height = (height - GAP).max(0.0);
        Stack::new()
            .id("notices")
            .absolute(
                ((width - WIDTH) / 2.0).max(0.0),
                TITLE_BAR_HEIGHT + TOP,
                WIDTH,
                height,
            )
            .overflow_visible()
            .child(column)
    }
}

/// "Reconnecting to Night Shift, attempt 2", with the way to give up.
fn reconnect_banner(tokens: &Tokens, model: &ShellModel, banner: &Reconnecting) -> Stack {
    glass(
        &Glass {
            radius: RADIUS_CONTROL + 2.0,
            ..tokens.menu
        },
        Row::new()
            .width(FILL)
            .height(FILL)
            .padding_horizontal(10.0)
            .spacing(12.0)
            .align_items(Alignment::Center)
            .child(Spacer::new().width(2.0))
            .child(icon(Icon::Refresh, 18.0, tokens.idle))
            .child(
                Column::new()
                    .flex(1.0)
                    .spacing(2.0)
                    .child(
                        text(TextRole::Label, tokens.text, &banner.title())
                            .id("reconnecting-title"),
                    )
                    .child(
                        text(TextRole::Caption, tokens.text_muted, &banner.detail())
                            .id("reconnecting-detail"),
                    ),
            )
            .child(
                plain_button(tokens, "reconnecting-cancel", "Cancel")
                    .on_click(model.command(Command::CancelReconnect)),
            ),
    )
    .id("reconnecting")
    .width(FILL)
    .height(BANNER)
}

/// One notice: as wide as its text, in the middle of the column; a
/// sentence longer than the column is wrapped and the notice is as wide
/// as the column. A click sends it away.
fn toast_row(tokens: &Tokens, model: &ShellModel, toast: &Toast) -> Row {
    let (surface, color, mark): (Surface, _, Element) = match &toast.kind {
        ToastKind::Done => (
            tokens.overlay_panel,
            tokens.text,
            icon(Icon::CheckCircle, 17.0, tokens.accent).into(),
        ),
        ToastKind::Member(picture) => (
            tokens.overlay_panel,
            tokens.text,
            avatar(tokens, picture, AvatarLook::plain(24.0)).into(),
        ),
        // The danger surface is a tint: over text it needs the dark base of
        // the other notices under it, so only its border is taken.
        ToastKind::Failed => (
            Surface {
                border: tokens.control_danger.border,
                ..tokens.overlay_panel
            },
            tokens.danger_label,
            icon(Icon::Warning, 17.0, tokens.danger_icon).into(),
        ),
    };
    let lines = toast_lines(toast);
    let height = toast_height(lines);
    let words: Element = if lines == 1 {
        text(TextRole::Label, color, &toast.text)
            .id(format!("toast-{}-text", toast.id))
            .into()
    } else {
        paragraph(TextRole::Label, color, &toast.text)
            .max_lines(MAX_LINES)
            .id(format!("toast-{}-text", toast.id))
            .flex(1.0)
            .into()
    };
    let mut panel = Row::new();
    if lines > 1 {
        // As wide as the column: the sentence wraps inside it.
        panel = panel.width(FILL);
    }
    Row::new()
        .width(FILL)
        .height(height)
        .justify(Justify::Center)
        .child(
            surfaced!(
                panel
                    .id(format!("toast-{}", toast.id))
                    .height(height)
                    .padding_horizontal(14.0)
                    .spacing(10.0)
                    .align_items(Alignment::Center)
                    .cursor(CursorIcon::Pointer)
                    .on_click(model.command(Command::DismissToast(toast.id))),
                Surface {
                    radius: RADIUS_CONTROL + 2.0,
                    ..surface
                }
            )
            .child(mark)
            .child(words),
        )
}
