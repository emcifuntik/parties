//! The images and the files of a message.
//!
//! An image has a frame of one size, whether its picture is here or not:
//! nothing under it moves when the picture comes. The picture stands in it
//! whole, in its own shape.

use lurq::{
    components::{Button, Column, Row, Stack, Svg},
    layout::Alignment,
    node::{Element, color::Color},
    svg::SvgData,
    ui::PictureFit,
};

use super::image::OpenImage;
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
        },
        picture::picture as pictured,
        surface::{FILL, surfaced},
    },
    model::{Attachment, ChannelId, FileKind, MessageId, Picture, Transfer},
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
/// The ring around the cross while a file is on its way, and its line.
const RING: f32 = 30.0;
const RING_LINE: f32 = 2.0;

/// What a message was sent with, under its text.
pub(super) fn attachment(
    tokens: &Tokens,
    navigation: &Navigation,
    (channel, message): (ChannelId, MessageId),
    attachment: &Attachment,
) -> Element {
    match attachment {
        Attachment::Image {
            id, name, picture, ..
        } => {
            let image = OpenImage {
                channel,
                message,
                file: *id,
            };
            framed(tokens, navigation, image, name, picture.as_ref())
        }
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

/// An image. A tap fills the phone with it once it is here.
fn framed(
    tokens: &Tokens,
    navigation: &Navigation,
    image: OpenImage,
    name: &str,
    picture: Option<&Picture>,
) -> Element {
    let (width, height) = FRAME;
    let id = format!("attachment-{}", image.file);
    let well = Surface {
        radius: RADIUS_CONTROL,
        ..tokens.well
    };
    let Some(picture) = picture else {
        let frame = Stack::new().size(width, height).max_width(FILL);
        return surfaced!(frame, well).id(id).called(name).into();
    };
    let picture = pictured(picture)
        .fit(PictureFit::Contain)
        .size_px(width, height);
    let frame = control(tokens).size(width, height).max_width(FILL).clip();
    surfaced!(frame, well)
        .id(id)
        .called(name)
        .on_click(navigation.on_press(move |navigation| navigation.fill_with(image)))
        .child(picture)
        .into()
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
    let on_card = |color, glyph| {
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
    let button = save_button(tokens, tokens.text_secondary, download, on_card)
        .id(format!("attachment-{id}-download"));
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

/// The button that saves a file, or stops that, as far as it got: `button`
/// makes one that shows a sign in a colour, which is `plain` where there is
/// nothing to say.
pub(super) fn save_button(
    tokens: &Tokens,
    plain: Color,
    download: Transfer,
    button: impl Fn(Color, Icon) -> Button,
) -> Button {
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

/// A ring that is closed in `lit` as far as `percent` says, from its top on.
fn ring(percent: u8, unlit: Color, lit: Color) -> Svg {
    Svg::new(SvgData::from_str(&ring_source(percent, unlit, lit))).size(RING, RING)
}

fn ring_source(percent: u8, unlit: Color, lit: Color) -> String {
    let middle = RING / 2.0;
    let radius = middle - RING_LINE / 2.0;
    let line = |color: Color| {
        format!(
            r##"fill="none" stroke-width="{RING_LINE}" stroke="#{:02x}{:02x}{:02x}" stroke-opacity="{:.3}""##,
            color.r(),
            color.g(),
            color.b(),
            f32::from(color.a()) / 255.0
        )
    };
    // An arc that ends where it begins is none: the last percent stays open.
    let share = f32::from(percent.min(99)) / 100.0;
    let (sin, cos) = (share * std::f32::consts::TAU).sin_cos();
    let (x, y) = (middle + radius * sin, middle - radius * cos);
    let long = u8::from(share > 0.5);
    let top = middle - radius;
    format!(
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}">"#,
            r#"<circle cx="{middle}" cy="{middle}" r="{radius}" {unlit}/>"#,
            r#"<path d="M{middle} {top}A{radius} {radius} 0 {long} 1 {x:.2} {y:.2}" {lit}/></svg>"#,
        ),
        size = RING,
        middle = middle,
        radius = radius,
        unlit = line(unlit),
        top = top,
        long = long,
        x = x,
        y = y,
        lit = line(lit),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: Color = Color::new(255, 255, 255, 255);

    /// The end of the arc, and whether it goes the long way round.
    fn arc(percent: u8) -> String {
        let source = ring_source(percent, WHITE, WHITE);
        let arc = source.split(" 0 ").last().unwrap();
        arc.split('"').next().unwrap().to_owned()
    }

    #[test]
    fn the_ring_closes_as_the_file_comes() {
        assert_eq!(arc(25), "0 1 29.00 15.00");
        assert_eq!(arc(50), "0 1 15.00 29.00");
        assert_eq!(arc(75), "1 1 1.00 15.00");
        // Whole it would be nothing.
        assert_eq!(arc(100), arc(99));
    }
}
