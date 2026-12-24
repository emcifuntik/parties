//! The files of a message, as its row in the chat draws them: a picture in
//! its frame, and a card for every other file, with what became of saving
//! it.
//!
//! A press on a picture looks at it at its full size (the viewer), and the
//! right button on it opens its own menu; the menu of its message is
//! reached on everything else of the message.

use lurq::{
    app::events::MouseEvent,
    components::{Column, Row},
    core::ElementRef,
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element},
    ui::PictureFit,
};

use super::{
    control::{HasMenu, InGrid, Named, control},
    file_name::file_name,
    icon::{Icon, icon},
    icon_button,
    picture::picture as pictured,
    picture_caption::{PictureCaption, picture_caption},
    surface::{FILL, surfaced},
};
use crate::{
    commands::Command,
    model::{Attachment, FileKind, Transfer},
    msg,
    theme::{
        TextRole, Tokens,
        tokens::{RADIUS_CHIP, RADIUS_CONTROL},
        typography::text,
    },
    view_model::ShellModel,
};

/// Size of an image attachment's preview.
const IMAGE_PREVIEW: (f32, f32) = (248.0, 140.0);
/// Width of a file attachment card.
const FILE_CARD: f32 = 340.0;

/// The picture the keyboard goes back to and a menu hangs from, and the
/// element it takes ([`ShellModel::picture_origin`]).
pub(crate) type Origin = (Option<u64>, ElementRef);

/// A file of a message. `next` gives each control of it its place in the
/// row of the message.
pub(crate) fn attached(
    tokens: &Tokens,
    model: &ShellModel,
    file: &Attachment,
    origin: &Origin,
    next: &mut impl FnMut() -> (usize, usize),
) -> Column {
    match file {
        Attachment::Image { .. } => picture_attachment(tokens, model, file, origin, next()),
        Attachment::File {
            id,
            name,
            size,
            download,
            kind,
            can_show,
        } => Column::new().child(file_card(
            tokens,
            model,
            *id,
            (name, size),
            *download,
            (*kind, *can_show),
            (can_show.then(&mut *next), next()),
        )),
    }
}

/// What stands beside the name of a file: its size, and what became of
/// saving it to this device.
pub(crate) fn file_detail(size: &str, download: Transfer) -> String {
    match download {
        Transfer::Idle => size.to_owned(),
        Transfer::Running(percent) => {
            format!("{size} \u{b7} {}", msg::common_percent(percent))
        }
        Transfer::Done => format!("{size} \u{b7} {}", msg::chat_file_here()),
        Transfer::Failed => format!("{size} \u{b7} {}", msg::chat_file_not_saved()),
    }
}

/// A picture of a message: the picture in its frame, and under it what the
/// file is and what became of saving it. A press opens the viewer, whatever
/// that is.
fn picture_attachment(
    tokens: &Tokens,
    model: &ShellModel,
    file: &Attachment,
    origin: &Origin,
    (row, column): (usize, usize),
) -> Column {
    let Attachment::Image {
        id,
        name,
        size,
        picture,
        download,
    } = file
    else {
        return Column::new();
    };
    let id = *id;
    let (width, height) = IMAGE_PREVIEW;
    let pressed = model.clone();
    let frame = control(tokens)
        .id(format!("attachment-{id}"))
        .class("image-attachment")
        .size(width, height)
        .rounded(RADIUS_CONTROL)
        .background(tokens.card.fill)
        .border_inside(1.0, tokens.image_border)
        .clip()
        .on_click(move |event: MouseEvent| {
            event.stop_propagation();
            pressed.pressed(&event);
            pressed.let_go(&event);
            // The menu hangs from the picture, so the toolkit does not take
            // a press on it for one beside the menu.
            if !pressed.close_picture_menu() {
                pressed.dispatch(Command::OpenPicture(id));
            }
        })
        .has_menu(model, Command::OpenPictureMenu(id))
        // Before its message, whose own menu the same key opens.
        .keys_first(true)
        .cell(row, column);
    let frame = match download {
        Transfer::Running(_) => frame.class("running"),
        Transfer::Done => frame.class("done"),
        Transfer::Failed => frame.class("failed"),
        Transfer::Idle => frame,
    };
    let frame = if origin.0 == Some(id) {
        frame.ref_element(origin.1.clone())
    } else {
        frame
    };
    let frame = match picture {
        Some(picture) => frame.child(
            pictured(picture)
                .fit(PictureFit::Cover)
                .size_px(width, height),
        ),
        None => frame,
    };
    Column::new()
        .spacing(6.0)
        .child(frame.named(&msg::control_open_picture(name)))
        .child(picture_caption(PictureCaption {
            id,
            name: name.clone(),
            detail: file_detail(size, *download),
            width,
        }))
}

/// The sign of a file, by what the file is. The message list and the
/// composer draw the same sign for the same file: what a file is, is said
/// in one place ([`FileKind::of`]), and which sign that gets, here.
pub(crate) const fn file_icon(kind: FileKind) -> Icon {
    match kind {
        FileKind::Image => Icon::Image,
        FileKind::Audio => Icon::FileAudio,
        FileKind::Video => Icon::FileVideo,
        FileKind::Code => Icon::FileCode,
        FileKind::Archive => Icon::FileArchive,
        FileKind::Text => Icon::FileText,
        FileKind::Other => Icon::File,
    }
}

/// A file of a message: what it is, and the button that saves it to this
/// device, which shows how far that got. An image that is not shown by
/// itself (`can_show`) has "Show image" beside its size: a press fetches
/// that one picture and draws it in the place of the card.
fn file_card(
    tokens: &Tokens,
    model: &ShellModel,
    id: u64,
    (name, size): (&str, &str),
    download: Transfer,
    (kind, can_show): (FileKind, bool),
    (show, save): (Option<(usize, usize)>, (usize, usize)),
) -> Row {
    let button = |glyph: Icon, color| {
        icon_button(
            tokens,
            glyph,
            18.0,
            color,
            (32.0, 32.0),
            RADIUS_CHIP,
            tokens.tile.fill,
        )
        .id(format!("attachment-{id}-download"))
        .cell(save.0, save.1)
    };
    let action: Element = match download {
        Transfer::Idle => button(Icon::Download, tokens.text_secondary)
            .on_click(model.command(Command::DownloadAttachment(id)))
            .named(&msg::control_download(name)),
        // A press stops it.
        Transfer::Running(_) => button(Icon::Close, tokens.text_secondary)
            .class("running")
            .on_click(model.command(Command::CancelDownload(id)))
            .named(&msg::control_stop_download(name)),
        // Only a sign that it is here; the line says so too.
        Transfer::Done => button(Icon::Check, tokens.accent)
            .class("done")
            .focusable(false)
            .cursor(CursorIcon::Default)
            .into(),
        Transfer::Failed => button(Icon::Retry, tokens.danger_icon)
            .class("failed")
            .on_click(model.command(Command::DownloadAttachment(id)))
            .named(&msg::control_download(name)),
    };
    let mut about = Row::new()
        .spacing(8.0)
        .align_items(Alignment::Center)
        .child(
            text(
                TextRole::Caption,
                tokens.text_muted,
                &file_detail(size, download),
            )
            .id(format!("attachment-{id}-detail")),
        );
    if let Some((row, column)) = show.filter(|_| can_show) {
        about = about.child(
            control(tokens)
                .cell(row, column)
                .on_click(model.command(Command::ShowImage(id)))
                .child(
                    text(
                        TextRole::CaptionStrong,
                        tokens.accent_text,
                        msg::chat_show_image(),
                    )
                    .id(format!("attachment-{id}-show")),
                ),
        );
    }
    surfaced!(
        Row::new()
            .id(format!("attachment-{id}"))
            .class("file-attachment")
            .width(FILE_CARD)
            .padding(8.0)
            .spacing(10.0)
            .align_items(Alignment::Center),
        tokens.card
    )
    .child(
        Row::new()
            .id(format!("attachment-{id}-icon"))
            .class(kind.slug())
            .size(36.0, 36.0)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .rounded(RADIUS_CHIP)
            .background(tokens.tile.fill)
            .child(icon(file_icon(kind), 18.0, tokens.text)),
    )
    .child(
        Column::new()
            .flex(1.0)
            .spacing(1.0)
            .child(Row::new().width(FILL).child(file_name(
                TextRole::Label,
                tokens.text,
                name,
                format!("attachment-{id}-name"),
            )))
            .child(about),
    )
    .child(action)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_gets_the_sign_of_what_it_is() {
        // The chip of the composer and the card of a message both ask
        // here: an image has the picture sign, never the one of code.
        for name in ["shot.png", "photo.jpg", "dance.gif", "sticker.webp"] {
            assert_eq!(file_icon(FileKind::of(name, "")), Icon::Image, "{name}");
        }
        assert_eq!(file_icon(FileKind::of("main.rs", "")), Icon::FileCode);
        assert_eq!(file_icon(FileKind::of("pack.zip", "")), Icon::FileArchive);
        assert_eq!(file_icon(FileKind::of("notes.txt", "")), Icon::FileText);
        assert_eq!(file_icon(FileKind::of("voice.opus", "")), Icon::FileAudio);
        assert_eq!(file_icon(FileKind::of("clip.mp4", "")), Icon::FileVideo);
        assert_eq!(file_icon(FileKind::of("notes.bin", "")), Icon::File);
    }
}
