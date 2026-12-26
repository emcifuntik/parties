//! The pictures of a chat, as the fixture core answers for them: showing
//! them, saving them, their menu and the viewer. No party is behind it, so
//! a full picture stays on its way until a test or a screenshot says
//! otherwise.

use super::{FixtureCore, chat, close_menus};
use crate::{
    commands::Command,
    model::{FullPicture, PicturePage, PictureViewer, ShellState},
};

/// How far a full picture is that nobody sends.
const ON_ITS_WAY: FullPicture = FullPicture::Coming(42);

/// The size every picture is said to have.
const STATED: (u32, u32) = (1376, 768);

impl FixtureCore {
    /// A command about a picture or a file of the chat.
    pub(super) fn picture(&mut self, state: &mut ShellState, command: &Command) {
        match command {
            Command::SetShowChatImages(on) => {
                state.show_chat_images = *on;
                // The images of every chat follow at once.
                let hidden = &mut self.hidden_pictures;
                chat::show_images(hidden, &mut state.chat, *on);
                for parked in self.parked_chats.values_mut() {
                    chat::show_images(hidden, parked, *on);
                }
            }
            Command::ShowImage(id) => {
                chat::show_image(&mut self.hidden_pictures, &mut state.chat, *id);
            }
            Command::DownloadAttachment(id) => chat::download(state, *id),
            Command::CancelDownload(id) => chat::cancel_download(state, *id),
            Command::OpenPictureMenu(id) => {
                close_menus(state);
                let there = state.chat.message_of_picture(*id).is_some();
                state.chat.picture_menu = there.then_some(*id);
            }
            Command::OpenPicture(id) => {
                close_menus(state);
                state.mention = None;
                look_at(state, *id);
            }
            Command::ClosePicture => {
                state.chat.viewer = None;
                state.chat.picture_menu = None;
            }
            Command::StepPicture(step) => {
                let beside = state
                    .chat
                    .viewer
                    .as_ref()
                    .and_then(|viewer| state.chat.picture_beside(viewer.attachment, *step));
                if let Some(id) = beside {
                    look_at(state, id);
                }
            }
            Command::RetryPicture => {
                if let Some(viewer) = &mut state.chat.viewer
                    && viewer.full == FullPicture::Failed
                {
                    viewer.full = FullPicture::Coming(0);
                }
            }
            _ => {}
        }
    }
}

fn look_at(state: &mut ShellState, attachment: u64) {
    state.chat.viewer = PictureViewer::on(&state.chat, attachment).map(|viewer| PictureViewer {
        full: ON_ITS_WAY,
        pixels: Some(STATED),
        pages: stated(viewer.pages),
        ..viewer
    });
}

/// The pages with the size every picture is said to have.
fn stated(pages: Vec<PicturePage>) -> Vec<PicturePage> {
    let page = |page| PicturePage {
        pixels: Some(STATED),
        ..page
    };
    pages.into_iter().map(page).collect()
}

/// The viewer says what its message says now, and closes with the message
/// and with the chat.
pub(super) fn follow(state: &mut ShellState) {
    let Some(viewer) = state.chat.viewer.take() else {
        return;
    };
    if state.on_chat() {
        state.chat.viewer =
            PictureViewer::on(&state.chat, viewer.attachment).map(|now| PictureViewer {
                full: viewer.full,
                pixels: viewer.pixels,
                pages: stated(now.pages),
                ..now
            });
    }
}
