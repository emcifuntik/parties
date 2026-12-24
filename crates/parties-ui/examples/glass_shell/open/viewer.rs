//! The viewer of a picture and the menu of a picture, for `--open`: no
//! party sends the example a full picture, so it draws one of its own.

use lurq::images::ImageData;
use parties_ui::{
    Command, ShellModel,
    fixtures::ATTACHMENT_SCOREBOARD,
    model::{Attachment, ChatItem, FullPicture, Transfer},
    view_model::FullPixels,
};

/// Opens what `name` says about a picture. Whether there is such a thing.
pub fn open(model: &ShellModel, name: &str) -> bool {
    let menu = |place| {
        model.menu_asked_at(place);
        model.dispatch(Command::OpenPictureMenu(ATTACHMENT_SCOREBOARD));
    };
    match name {
        // Under the picture, as a key opens it.
        "picture-menu" => menu(None),
        // As the right button does near the lower right corner of a window
        // of 1280 by 800.
        "picture-menu-corner" => menu(Some((1270.0, 790.0))),
        "viewer" => full(model, (1376, 768), 0),
        "viewer-tall" => full(model, (1472, 3149), 3),
        "viewer-small" => full(model, (96, 96), 0),
        "viewer-menu" => {
            full(model, (1376, 768), 0);
            menu(Some((640.0, 400.0)));
        }
        "viewer-loading" => coming(model, (1376, 768), FullPicture::Coming(42)),
        "viewer-loading-tall" => coming(model, (1472, 3149), FullPicture::Coming(42)),
        "viewer-not-loaded" => coming(model, (1376, 768), FullPicture::Failed),
        "viewer-not-shown" => coming(model, (1376, 768), FullPicture::NotShown),
        // Being saved, with the notice of the last save over it.
        "viewer-saving" => {
            full(model, (1376, 768), 0);
            model.dispatch(Command::DownloadAttachment(ATTACHMENT_SCOREBOARD));
            let mut state = model.snapshot();
            if let Some(viewer) = &mut state.chat.viewer {
                viewer.download = Transfer::Running(34);
            }
            model.apply(state);
        }
        _ => return false,
    }
    true
}

/// The viewer on a picture of this size that is on its way, or did not
/// come.
fn coming(model: &ShellModel, pixels: (u32, u32), full: FullPicture) {
    model.dispatch(Command::OpenPicture(ATTACHMENT_SCOREBOARD));
    let mut state = model.snapshot();
    if let Some(viewer) = &mut state.chat.viewer {
        viewer.pixels = Some(pixels);
        viewer.full = full;
    }
    model.apply(state);
}

/// The viewer on a picture of this size, whose message has `more` pictures
/// besides.
fn full(model: &ShellModel, (width, height): (u32, u32), more: u64) {
    let mut state = model.snapshot();
    for item in &mut state.chat.items {
        let ChatItem::Message(entry) = item else {
            continue;
        };
        let Some(Attachment::Image { .. }) = entry.attachments.first() else {
            continue;
        };
        let mut message = (**entry).clone();
        for number in 0..more {
            message.attachments.push(Attachment::Image {
                id: 1000 + number,
                name: format!("shot-{number}.png"),
                size: "900 KB".to_owned(),
                picture: None,
                download: Transfer::Idle,
            });
        }
        *item = ChatItem::from(message);
    }
    model.apply(state);
    let mut sizes = Vec::new();
    let (mut across, mut down) = (width, height);
    while sizes.is_empty() || across.max(down) >= 256 {
        sizes.push(drawing((width, height), (across, down)));
        (across, down) = ((across / 2).max(1), (down / 2).max(1));
    }
    model.set_full_picture(FullPixels::new(ATTACHMENT_SCOREBOARD, sizes));
    coming(model, (width, height), FullPicture::Ready);
}

/// A picture with an edge all around, a cross through its corners and a
/// field of lines one pixel wide, `size` of it drawn at `drawn`: what is cut,
/// stretched or blurred shows.
fn drawing(size: (u32, u32), drawn: (u32, u32)) -> ImageData {
    let mut pixels = Vec::with_capacity(drawn.0 as usize * drawn.1 as usize * 4);
    for y in 0..drawn.1 {
        for x in 0..drawn.0 {
            let (right, down) = (
                x as f32 / drawn.0.max(1) as f32,
                y as f32 / drawn.1.max(1) as f32,
            );
            let edge = x < 4 || y < 4 || x + 4 >= drawn.0 || y + 4 >= drawn.1;
            let cross = (right - down).abs() < 0.003 || (right + down - 1.0).abs() < 0.003;
            let lines = size == drawn
                && (0.4..0.6).contains(&right)
                && (0.4..0.6).contains(&down)
                && x % 2 == 0;
            let color = if edge {
                [255, 196, 64, 255]
            } else if cross || lines {
                [240, 240, 244, 255]
            } else {
                [
                    (40.0 + right * 120.0) as u8,
                    (60.0 + down * 100.0) as u8,
                    130,
                    255,
                ]
            };
            pixels.extend_from_slice(&color);
        }
    }
    ImageData::from_rgba(pixels, drawn.0, drawn.1)
}
