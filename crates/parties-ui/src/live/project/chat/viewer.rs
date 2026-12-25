//! The viewer of a picture, and the menu of a picture, out of the chat they
//! are about.

use super::super::super::picture::size_of;
use super::super::super::pictures::PicturesView;
use super::super::super::source::{ChatData, PartyData};
use super::images::{ImagePolicy, is_picture, pictures_with};
use crate::model::{Chat, Picture, PicturePage, PictureViewer};

/// Puts the viewer and the menu into `chat`, whose rows are there: both are
/// about a picture one of the messages of `window` has.
pub(super) fn show(
    chat: &mut Chat,
    (data, window): (&PartyData, &ChatData),
    pictures: &PicturesView,
    policy: &ImagePolicy<'_>,
) {
    chat.picture_menu = pictures
        .menu
        .filter(|id| is_picture(data, window, policy, *id));
    let Some(looked_at) = pictures.viewer else {
        return;
    };
    let viewer =
        pictures_with(data, window, policy, looked_at.attachment).and_then(|(message, files)| {
            PictureViewer::among(chat, chat.message(message)?, &files, looked_at.attachment)
        });
    chat.viewer = viewer.map(|viewer| {
        let said = |attachment, preview: Option<&Picture>| {
            stated_size(window, attachment)
                // Nobody says how large it is: it stands as its small copy
                // does.
                .or_else(|| size_of(&preview?.bytes).ok())
        };
        let pages = viewer.pages.into_iter().map(|page| PicturePage {
            pixels: said(page.attachment, page.preview.as_ref()),
            ..page
        });
        PictureViewer {
            full: looked_at.full,
            pixels: looked_at
                .pixels
                .or_else(|| said(viewer.attachment, viewer.preview.as_ref())),
            pages: pages.collect(),
            ..viewer
        }
    });
}

/// The size of a picture as the record of its file has it: a word of the
/// server, good for the room it is given until it is there.
fn stated_size(window: &ChatData, attachment: u64) -> Option<(u32, u32)> {
    let mut files = window.messages.values().flat_map(|row| &row.attachments);
    let file = files.find(|file| file.id == attachment)?;
    (file.width != 0 && file.height != 0).then_some((file.width, file.height))
}
