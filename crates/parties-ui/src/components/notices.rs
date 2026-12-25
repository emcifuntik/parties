//! What lies over the window without stopping it: the banner of a
//! reconnect and the short notices under it, in a column at the top.
//!
//! The column is as wide as a notice and as tall as what it holds, and no
//! more: a layer over the whole window would take the presses meant for the
//! panels under it.
//!
//! A notice takes its place as it comes (its height grows, it comes down
//! and fades in) and gives it back as it goes, so the ones under it move
//! up without a jump. The column stays mounted for that: a notice that was
//! sent away is still drawn while it leaves, and takes no press.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Column, Row, Spacer, Stack},
    layout::{Alignment, layout_kind::Justify},
    node::Element,
};

use super::{
    avatar::{AvatarLook, avatar},
    control::control,
    icon::{Icon, icon},
    party_settings::plain_button,
    surface::{FILL, glass, surfaced},
    tokens,
};
use crate::{
    commands::Command,
    model::{Reconnecting, Toast, ToastKind},
    msg,
    theme::{
        Animated, Enter, Exit, Glass, Surface, TextRole, Tokens,
        metrics::{TITLE_BAR_HEIGHT, TOAST_GAP},
        motion::NoticeLines,
        tokens::RADIUS_CONTROL,
        typography::{figures, paragraph, text},
    },
    view_model::ShellModel,
};

/// Width of the column and of the banner.
pub(crate) const WIDTH: f32 = 416.0;
/// Space between the title bar and the first notice.
const TOP: f32 = 8.0;
const GAP: f32 = TOAST_GAP;
/// About how many characters of a notice fit one line of the column: the
/// column less the mark and the padding, in the label's size. Fewer than
/// really fit, so that a long notice gets a line too many rather than one
/// too few.
pub(crate) const LINE_CHARS: usize = 44;
/// The most lines a notice is given.
pub(crate) const MAX_LINES: u32 = 3;

/// How many lines a notice takes: one for the short ones the design shows,
/// more for a sentence that would not fit the column, which is wrapped
/// instead of cut off.
fn toast_lines(toast: &Toast) -> u32 {
    let lines = toast.text.chars().count().div_ceil(LINE_CHARS);
    u32::try_from(lines)
        .unwrap_or(MAX_LINES)
        .clamp(1, MAX_LINES)
}

/// The size of a notice of so many lines.
fn toast_size(lines: u32) -> NoticeLines {
    match lines {
        0 | 1 => NoticeLines::One,
        2 => NoticeLines::Two,
        _ => NoticeLines::Three,
    }
}

/// The place of one notice in the column: as high as the notice with the
/// gap under it, which comes and goes with it.
fn slot(tokens: &Tokens, key: String, size: NoticeLines, notice: impl Into<Element>) -> Row {
    Row::new()
        .key(key)
        .width(FILL)
        .height(size.slot_height())
        .align_items(Alignment::Start)
        .overflow_visible()
        .entering(tokens.motion, Enter::Notice(size))
        .leaving(tokens.motion, Exit::Notice(size))
        .child(notice)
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

        // What comes, what leaves and what moves up into a freed place are
        // drawn past the edge of the column, which is as high as the
        // notices that stay.
        let mut column = Column::new().width(FILL).overflow_visible().keeps_leaving();
        let mut height = 0.0;
        if let Some(banner) = &reconnecting {
            let size = NoticeLines::Banner;
            column = column.child(slot(
                &tokens,
                "reconnecting".to_owned(),
                size,
                reconnect_banner(&tokens, &model, banner),
            ));
            height += size.slot_height();
        }
        for toast in &toasts {
            let size = toast_size(toast_lines(toast));
            column = column.child(slot(
                &tokens,
                format!("toast-{}", toast.id),
                size,
                toast_row(&tokens, &model, toast, size),
            ));
            height += size.slot_height();
        }
        // As high as what it holds, less the gap under the last notice;
        // with nothing to show it has no height and no name, and what
        // leaves is drawn past its edge.
        let shown = height > 0.0;
        let frame = Stack::new()
            .absolute(
                ((width - WIDTH) / 2.0).max(0.0),
                TITLE_BAR_HEIGHT + TOP,
                WIDTH,
                (height - GAP).max(0.0),
            )
            .overflow_visible()
            .child(column);
        if shown { frame.id("notices") } else { frame }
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
                        figures(text(TextRole::Caption, tokens.text_muted, &banner.detail()))
                            .id("reconnecting-detail"),
                    ),
            )
            .child(
                plain_button(tokens, "reconnecting-cancel", msg::common_cancel())
                    .on_click(model.command(Command::CancelReconnect)),
            ),
    )
    .id("reconnecting")
    .width(FILL)
    .height(NoticeLines::Banner.height())
}

/// One notice: as wide as its text, in the middle of the column; a
/// sentence longer than the column is wrapped and the notice is as wide
/// as the column. A click sends it away.
fn toast_row(tokens: &Tokens, model: &ShellModel, toast: &Toast, size: NoticeLines) -> Row {
    let (surface, color, mark): (Surface, _, Element) = match &toast.kind {
        ToastKind::Done => (
            tokens.overlay_panel,
            tokens.text,
            icon(Icon::CheckCircle, 17.0, tokens.accent).into(),
        ),
        ToastKind::Moved => (
            tokens.overlay_panel,
            tokens.text,
            icon(Icon::ArrowRight, 17.0, tokens.accent).into(),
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
    let height = size.height();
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
    let mut panel = control(tokens);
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
