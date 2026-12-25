//! The viewer of a picture for the views that show it. It opens over the page
//! of its channel, so it is asked for once that page is there.

use parties_ui::{
    Command, ShellModel,
    fixtures::ATTACHMENT_SCOREBOARD,
    model::{Attachment, ChatItem, FullPicture, ShellState, Transfer},
};

use super::{drawing, views::View};

const WIDE: (u32, u32) = (1376, 768);
const TALL: (u32, u32) = (1080, 1920);
/// The second of the pictures of the message that has several.
const SECOND: u64 = 1000;
/// The message has so many beside its own.
const MORE: u64 = 3;

/// Opens what `view` shows, where that is the viewer.
pub fn open(model: &ShellModel, view: View) {
    let ready = FullPicture::Ready;
    let (attachment, pixels, full) = match view {
        View::Picture | View::PictureTurned | View::PictureSaving => {
            (ATTACHMENT_SCOREBOARD, WIDE, ready)
        }
        View::PictureOfSeveral => (SECOND, TALL, ready),
        View::PictureLoading => (ATTACHMENT_SCOREBOARD, WIDE, FullPicture::Coming(42)),
        View::PictureNotLoaded => (ATTACHMENT_SCOREBOARD, WIDE, FullPicture::Failed),
        _ => return,
    };
    if full == ready {
        model.set_full_picture(drawing::full(attachment, pixels));
    }
    model.dispatch(Command::OpenPicture(attachment));
    let mut state = model.snapshot();
    if let Some(viewer) = &mut state.chat.viewer {
        viewer.pixels = Some(pixels);
        viewer.full = full;
        if view == View::PictureSaving {
            viewer.download = Transfer::Running(34);
        }
    }
    model.apply(state);
}

/// Gives the message with a picture more of them.
pub fn give_several(state: &mut ShellState) {
    for item in &mut state.chat.items {
        let ChatItem::Message(entry) = item else {
            continue;
        };
        let Some(Attachment::Image { picture, .. }) = entry.attachments.first() else {
            continue;
        };
        let mut message = (**entry).clone();
        for number in 0..MORE {
            message.attachments.push(Attachment::Image {
                id: SECOND + number,
                name: format!("shot-{number}.png"),
                size: "900 KB".to_owned(),
                picture: picture.clone(),
                download: Transfer::Idle,
            });
        }
        *item = ChatItem::from(message);
    }
}
