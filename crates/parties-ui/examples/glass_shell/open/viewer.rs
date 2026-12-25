//! The viewer of a picture and the menu of a picture, for `--open`: no
//! party sends the example a full picture, so it draws one of its own.

use parties_ui::{
    Command, ShellModel,
    fixtures::ATTACHMENT_SCOREBOARD,
    model::{Attachment, ChatItem, FullPicture, Transfer},
};

/// Shared with the example of the phone.
#[path = "../../shared/drawing.rs"]
mod drawing;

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
    model.set_full_picture(drawing::full(ATTACHMENT_SCOREBOARD, (width, height)));
    coming(model, (width, height), FullPicture::Ready);
}
