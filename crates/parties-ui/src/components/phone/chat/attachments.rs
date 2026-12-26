//! The images and the files of a message.
//!
//! An image has a frame of one size, whether its picture is here or not:
//! nothing under it moves when the picture comes. The picture stands in it
//! whole, in its own shape.

use lurq::{
    components::{Button, Column, Row, Stack},
    layout::Alignment,
    node::Element,
    ui::PictureFit,
};

use crate::{
    commands::Command,
    components::{
        control::{Named, Off, Said, control},
        file_name::cut_name,
        icon::{Icon, icon},
        icon_button,
        message_facts::{Saving, file_icon},
        phone::{
            frame::{ICON, MARGIN, TARGET},
            navigation::Navigation,
            ring::{RING, ring},
        },
        picture::picture as pictured,
        surface::{FILL, surfaced},
    },
    model::{Attachment, FileKind, Picture, Transfer},
    msg,
    theme::{
        Surface, TextRole, Tokens,
        tokens::RADIUS_CONTROL,
        typography::{fixed, text},
    },
};

/// The frame of an image, where the text is as wide.
pub(super) const FRAME: (f32, f32) = (248.0, 140.0);
/// Height of the card of a file.
pub(super) const CARD: f32 = 56.0;

/// What a message was sent with, under its text.
pub(super) fn attachment(
    tokens: &Tokens,
    navigation: &Navigation,
    attachment: &Attachment,
) -> Element {
    match attachment {
        Attachment::Image {
            id, name, picture, ..
        } => framed(tokens, navigation, *id, name, picture.as_ref()),
        Attachment::File {
            id,
            name,
            size,
            download,
            kind,
            can_show,
        } => file_card(
            tokens,
            navigation,
            *id,
            (name, size),
            *download,
            (*kind, *can_show),
        )
        .into(),
    }
}

/// An image. A tap looks at it at its full size, also before its small copy
/// is here; it is saved from there.
fn framed(
    tokens: &Tokens,
    navigation: &Navigation,
    id: u64,
    name: &str,
    picture: Option<&Picture>,
) -> Element {
    let (width, height) = FRAME;
    let well = Surface {
        radius: RADIUS_CONTROL,
        ..tokens.well
    };
    let frame = control(tokens).size(width, height).max_width(FILL).clip();
    let mut frame = surfaced!(frame, well)
        .id(format!("attachment-{id}"))
        .called(&msg::control_open_picture(name))
        .on_click(navigation.on_press(move |navigation| navigation.look_at(id)));
    // The keyboard goes back to it once the viewer closed.
    let (origin, element) = navigation.model().picture_origin();
    if origin == Some(id) {
        frame = frame.ref_element(element);
    }
    if let Some(picture) = picture {
        frame = frame.child(
            pictured(picture)
                .fit(PictureFit::Contain)
                .size_px(width, height),
        );
    }
    frame.into()
}

/// A file: what it is, and the button that saves it to this device. An image
/// that is not shown by itself (`can_show`) is one too, and its card fetches
/// and shows it.
fn file_card(
    tokens: &Tokens,
    navigation: &Navigation,
    id: u64,
    (name, size): (&str, &str),
    download: Transfer,
    (kind, can_show): (FileKind, bool),
) -> Row {
    let model = navigation.model();
    let saving = Saving::of(id, (name, size), download);
    let sign = icon(file_icon(kind), ICON, tokens.text_secondary);
    let mut detail = Row::new().width(FILL).spacing(8.0).child(
        text(TextRole::Caption, tokens.text_muted, &saving.detail)
            .id(format!("attachment-{id}-detail")),
    );
    if can_show {
        detail = detail.child(fixed(
            TextRole::CaptionStrong,
            tokens.accent_text,
            msg::chat_show_image(),
        ));
    }
    let name = cut_name(TextRole::Control, tokens.text, name).id(format!("attachment-{id}-name"));
    let words = Column::new()
        .flex(1.0)
        .child(Row::new().width(FILL).child(name))
        .child(detail);
    let about: Element = if can_show {
        control(tokens)
            .id(format!("attachment-{id}-show"))
            .flex(1.0)
            .height(FILL)
            .spacing(MARGIN)
            .align_items(Alignment::Center)
            .on_click(model.command(Command::ShowImage(id)))
            .child(sign)
            .child(words)
            .into()
    } else {
        Row::new()
            .flex(1.0)
            .height(FILL)
            .spacing(MARGIN)
            .align_items(Alignment::Center)
            .child(sign)
            .child(words)
            .into()
    };
    let button = save_button(tokens, download).id(format!("attachment-{id}-download"));
    let button: Element = match saving.press {
        Some(command) => button
            .on_click(model.command(command))
            .named(&saving.called),
        // It is here: a sign, with nothing left to press.
        None => button.off().into(),
    };
    let card = Row::new()
        .id(format!("attachment-{id}"))
        .class("file-attachment")
        .width(FILL)
        .height(CARD)
        .padding_left(MARGIN)
        .align_items(Alignment::Center);
    let surface = Surface {
        radius: RADIUS_CONTROL,
        ..tokens.card
    };
    surfaced!(card, surface).child(about).child(button)
}

/// The button that saves a file, or stops that, as far as it got.
fn save_button(tokens: &Tokens, download: Transfer) -> Button {
    let plain = tokens.text_secondary;
    let button = |color, glyph| {
        icon_button(
            tokens,
            glyph,
            ICON,
            color,
            (TARGET, TARGET),
            RADIUS_CONTROL,
            tokens.row_hover.fill,
        )
    };
    match download {
        Transfer::Idle => button(plain, Icon::Download),
        Transfer::Running(percent) => {
            let at = (TARGET - RING) / 2.0;
            button(plain, Icon::Close).class("running").child(
                Stack::new()
                    .absolute(at, at, RING, RING)
                    .pointer_events_none()
                    .child(ring(percent, tokens.divider, tokens.accent)),
            )
        }
        Transfer::Done => button(tokens.accent, Icon::Check).class("done"),
        Transfer::Failed => button(tokens.danger_icon, Icon::Retry).class("failed"),
    }
}
