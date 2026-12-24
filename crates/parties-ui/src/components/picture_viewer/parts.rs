//! The parts of the viewer around its picture: the bar that says what the
//! picture is, the button that saves it, and the cards over a picture that
//! is on its way or did not come.

use lurq::{
    components::{Button, Column, Rect, Row, Stack},
    core::ElementRef,
    layout::{Alignment, layout_kind::Justify, text_style::TextAlign},
    node::{Element, color::Color, dimension::Dimension},
};

use super::{
    super::{
        avatar::{AvatarLook, avatar},
        control::{Said, control},
        file_name::file_name,
        icon::{Icon, icon},
        message_facts::file_detail,
        surface::{FILL, surfaced},
    },
    stage::{BAR, BUTTON},
};
use crate::{
    commands::Command,
    model::{PictureViewer, Transfer},
    msg,
    theme::{
        Animated, Surface, TextRole, Tokens,
        tokens::RADIUS_BLOCK,
        typography::{excerpt, fixed, paragraph, text},
    },
    view_model::ShellModel,
};

const AVATAR: f32 = 28.0;
/// The least width of the save button: it stays as it is when its word
/// changes.
const SAVE_LEAST: f32 = 84.0;
const LOADING: f32 = 200.0;
const PROBLEM: f32 = 340.0;
/// Height of the line that fills while a picture comes.
const LINE: f32 = 3.0;

fn panel(tokens: &Tokens) -> Surface {
    Surface {
        radius: RADIUS_BLOCK,
        ..tokens.overlay_panel
    }
}

/// The bar at the lower edge of the viewer: who sent the picture and when,
/// what its file is, which of how many it is, and the button that saves
/// it. The name of the file gives way first.
pub(super) fn bar(
    tokens: &Tokens,
    model: &ShellModel,
    viewer: &PictureViewer,
    save: &ElementRef,
) -> Row {
    let file = Row::new()
        .width(FILL)
        .spacing(8.0)
        .align_items(Alignment::Center)
        .child(file_name(
            TextRole::Label,
            tokens.text,
            &viewer.name,
            "viewer-name".to_owned(),
        ))
        .child(
            fixed(
                TextRole::Caption,
                tokens.text_muted,
                &file_detail(&viewer.size, viewer.download),
            )
            .id("viewer-detail"),
        );
    let sent = msg::picture_sent(&viewer.author, &viewer.day, &viewer.time);
    let about = Row::new()
        .flex(1.0)
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(avatar(tokens, &viewer.avatar, AvatarLook::plain(AVATAR)))
        .child(
            Column::new()
                .flex(1.0)
                .child(file)
                .child(excerpt(TextRole::Caption, tokens.text_secondary, &sent).id("viewer-sent")),
        );
    let mut bar = surfaced!(Row::new().id("viewer-bar").height(BAR), panel(tokens))
        .padding_left(10.0)
        .padding_right(6.0)
        .spacing(14.0)
        .align_items(Alignment::Center)
        .child(about);
    if viewer.count > 1 {
        let count = msg::picture_count(viewer.place + 1, viewer.count);
        bar = bar.child(fixed(TextRole::Caption, tokens.text_secondary, &count).id("viewer-count"));
    }
    bar.child(save_button(tokens, model, viewer, "viewer-save").ref_element(save.clone()))
}

/// Saves the file of the picture, and saves it again; stops that while it
/// runs.
fn save_button(
    tokens: &Tokens,
    model: &ShellModel,
    viewer: &PictureViewer,
    id: &'static str,
) -> Button {
    let (glyph, color, label) = match viewer.download {
        Transfer::Idle | Transfer::Done => (Icon::Download, tokens.text, msg::common_save()),
        Transfer::Running(_) => (Icon::Close, tokens.text, msg::picture_stop()),
        Transfer::Failed => (Icon::Retry, tokens.danger_icon, msg::common_save()),
    };
    let (command, name) = if let Transfer::Running(_) = viewer.download {
        (
            Command::CancelDownload(viewer.attachment),
            msg::control_stop_download(&viewer.name),
        )
    } else {
        (
            Command::DownloadAttachment(viewer.attachment),
            msg::control_download(&viewer.name),
        )
    };
    word_button(tokens, id, label, Some((glyph, color)))
        .min_width(SAVE_LEAST)
        .called(&name)
        .on_click(model.command(command))
}

fn word_button(
    tokens: &Tokens,
    id: &'static str,
    label: &str,
    sign: Option<(Icon, Color)>,
) -> Button {
    let mut button = surfaced!(
        control(tokens)
            .id(id)
            .height(BUTTON)
            .padding_horizontal(14.0)
            .spacing(8.0)
            .align_items(Alignment::Center)
            .justify(Justify::Center),
        tokens.control
    )
    .hover_tint(tokens.control_hover.fill);
    if let Some((glyph, color)) = sign {
        button = button.child(icon(glyph, 16.0, color));
    }
    button.child(text(TextRole::Label, tokens.text, label))
}

/// Says how far a picture is that is on its way.
pub(super) fn loading(tokens: &Tokens, percent: u8) -> Column {
    let percent = percent.min(100);
    let words = Row::new()
        .width(FILL)
        .justify(Justify::SpaceBetween)
        .align_items(Alignment::Center)
        .child(text(TextRole::Label, tokens.text, msg::picture_loading()))
        .child(
            fixed(
                TextRole::Caption,
                tokens.text_secondary,
                &msg::common_percent(percent),
            )
            .id("viewer-percent"),
        );
    let line = Stack::new()
        .width(FILL)
        .height(LINE)
        .rounded(LINE / 2.0)
        .background(tokens.switch_track)
        .child(
            Rect::new(Dimension::Pct(f32::from(percent)), LINE)
                .rounded(LINE / 2.0)
                .background(tokens.accent),
        );
    surfaced!(
        Column::new().id("viewer-loading").width(LOADING),
        panel(tokens)
    )
    .padding(12.0)
    .spacing(10.0)
    .child(words)
    .child(line)
}

/// Says that the picture did not come, with a button that asks for it
/// again. `again` is where the keyboard finds that button.
pub(super) fn not_loaded(tokens: &Tokens, model: &ShellModel, again: &ElementRef) -> Column {
    problem(
        tokens,
        (msg::picture_not_loaded(), msg::picture_not_loaded_why()),
        word_button(tokens, "viewer-retry", msg::common_try_again(), None)
            .ref_element(again.clone())
            .on_click(model.command(Command::RetryPicture)),
    )
}

/// Says that the file is no picture the window shows. Asking again would
/// not help; saving the file does.
pub(super) fn not_shown(
    tokens: &Tokens,
    model: &ShellModel,
    viewer: &PictureViewer,
    save: &ElementRef,
) -> Column {
    problem(
        tokens,
        (msg::picture_not_shown(), msg::picture_not_shown_why()),
        save_button(tokens, model, viewer, "viewer-save-instead").ref_element(save.clone()),
    )
}

fn problem(tokens: &Tokens, (head, reason): (&str, &str), way_on: impl Into<Element>) -> Column {
    let words = Column::new()
        .width(FILL)
        .spacing(4.0)
        .align_items(Alignment::Center)
        .child(paragraph(TextRole::LabelStrong, tokens.text, head).text_align(TextAlign::Center))
        .child(
            paragraph(TextRole::Detail, tokens.text_muted, reason).text_align(TextAlign::Center),
        );
    surfaced!(
        Column::new().id("viewer-problem").width(PROBLEM),
        panel(tokens)
    )
    .padding(20.0)
    .spacing(14.0)
    .align_items(Alignment::Center)
    .child(icon(Icon::Warning, 20.0, tokens.danger_icon))
    .child(words)
    .child(way_on)
}
