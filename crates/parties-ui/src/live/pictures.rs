//! The viewer of a picture and the menu of a picture, as the core keeps
//! them: which picture is looked at, what came of fetching it whole, and
//! what the driver is asked for and says.
//!
//! The pixels are not among it. The driver gives them to the view model
//! (`driver::full_picture`) and says here only that they are there.

use parties_core::PictureHash;
use parties_proto::v2;

use super::source::SessionKey;
use crate::model::FullPicture;

/// What the window shows of the pictures of the chat on show besides the
/// chat itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PicturesView {
    /// The picture in the viewer, while it is open.
    pub viewer: Option<LookedAt>,
    /// The picture whose menu is open, by the id of its attachment.
    pub menu: Option<u64>,
    /// How often the viewer has started on a picture. It goes on over every
    /// chat and every party, so that no two starts have the same number.
    turns: u64,
}

/// The picture in the viewer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LookedAt {
    pub attachment: u64,
    /// The number of this start of the viewer: as it opened, went to
    /// another picture, or was told to try again. What is wanted for it and
    /// what is said about it carry the number, and nothing else tells one
    /// start from the next: the picture may be the same, and two parties
    /// may give two files the same id.
    pub turn: u64,
    /// The user asked for it again after it did not come.
    pub again: bool,
    pub full: FullPicture,
    /// How many pixels it has, once it was decoded.
    pub pixels: Option<(u32, u32)>,
}

impl PicturesView {
    /// The viewer turns to a picture: nothing of it is there yet. On the
    /// one it is on already it stays as it is.
    pub fn look_at(&mut self, attachment: u64) {
        if self.viewer.is_some_and(|at| at.attachment == attachment) {
            return;
        }
        self.turns += 1;
        self.viewer = Some(LookedAt {
            attachment,
            turn: self.turns,
            again: false,
            full: FullPicture::Coming(0),
            pixels: None,
        });
    }

    /// Starts again on a picture that did not come. Any other stays as it
    /// is.
    pub fn look_again(&mut self) {
        if let Some(viewer) = &mut self.viewer
            && viewer.full == FullPicture::Failed
        {
            self.turns += 1;
            viewer.turn = self.turns;
            viewer.again = true;
            viewer.full = FullPicture::Coming(0);
        }
    }

    /// Closes the viewer and the menu.
    pub const fn close(&mut self) {
        self.viewer = None;
        self.menu = None;
    }
}

/// An image of the chat on show whose picture the window wants: the
/// session to ask, the hash its file is known by, and its record.
#[derive(Clone, Debug, PartialEq)]
pub struct WantedPreview {
    pub session: SessionKey,
    pub hash: PictureHash,
    pub attachment: v2::Attachment,
}

/// The picture the viewer wants whole.
#[derive(Clone, Debug, PartialEq)]
pub struct WantedFull {
    /// The session to ask.
    pub session: SessionKey,
    /// The attachment the viewer is on.
    pub picture: u64,
    /// The record its file is asked for by: that of the same file in
    /// another message when the one in view was not sent.
    pub file: v2::Attachment,
    /// See [`LookedAt::turn`] and [`LookedAt::again`].
    pub turn: u64,
    pub again: bool,
}

/// What the driver says about the full picture it was asked for with this
/// turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FullNews {
    pub turn: u64,
    pub full: FullPicture,
    /// Its size in pixels, when it was decoded.
    pub pixels: Option<(u32, u32)>,
}
