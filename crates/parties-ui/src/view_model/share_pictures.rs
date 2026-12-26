//! The small pictures the share dialog and the camera preview are drawn from:
//! made off the thread of the window, and no part of its state.

use lurq::images::ImageData;

use super::{ShellModel, set_if_changed};

/// The small picture of one source of the share dialog, and the icon of
/// its application: pictures of the toolkit, made off the window's
/// thread about once a second while the dialog is open. The dialog knows
/// a source by its number ([`ShareSource::id`](crate::model::ShareSource)).
#[derive(Clone)]
pub struct ShareThumbnail {
    /// The source.
    pub id: u32,
    /// What it shows now. `None` while there is no picture of it: it was
    /// not taken yet, the window is minimised and was never seen, or its
    /// content is kept out of captures.
    pub picture: Option<ImageData>,
    /// The icon of its application, for a window that has one.
    pub icon: Option<ImageData>,
}

impl PartialEq for ShareThumbnail {
    fn eq(&self, other: &Self) -> bool {
        let same = |a: &Option<ImageData>, b: &Option<ImageData>| {
            a.as_ref().map(ImageData::id) == b.as_ref().map(ImageData::id)
        };
        self.id == other.id && same(&self.picture, &other.picture) && same(&self.icon, &other.icon)
    }
}

impl std::fmt::Debug for ShareThumbnail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let size =
            |image: &Option<ImageData>| image.as_ref().map(|image| (image.width(), image.height()));
        f.debug_struct("ShareThumbnail")
            .field("id", &self.id)
            .field("picture", &size(&self.picture))
            .field("icon", &size(&self.icon))
            .finish()
    }
}

impl ShellModel {
    /// The small pictures of what the share dialog lists, by themselves.
    ///
    /// Not part of the state: they are taken while the dialog is open,
    /// about once a second, and written here when one of them changed;
    /// the dialog is drawn again then, and nothing else. An empty list
    /// when the dialog closes lets go of every picture. May be called
    /// from any thread.
    pub fn set_share_thumbnails(&self, thumbnails: Vec<ShareThumbnail>) {
        set_if_changed(&self.inner.signals.share_thumbnails, thumbnails);
    }

    /// The small picture and the icon of a source of the share dialog,
    /// when it has either. A view that reads it is drawn again when the
    /// pictures change.
    pub fn share_thumbnail(&self, id: u32) -> Option<ShareThumbnail> {
        self.inner.signals.share_thumbnails.with(|thumbnails| {
            thumbnails
                .iter()
                .find(|thumbnail| thumbnail.id == id)
                .cloned()
        })
    }

    /// The small pictures there are, as an owner of the state or a test
    /// reads them: nothing follows this read.
    pub fn share_thumbnails(&self) -> Vec<ShareThumbnail> {
        self.inner.signals.share_thumbnails.get_untracked()
    }

    /// The picture of the camera preview of the Video and sharing page,
    /// by itself, or `None` to take it away.
    ///
    /// Like a surface of a stream it is not part of the state: its
    /// pixels change with every frame of the camera, in place. This is
    /// written when the camera delivers its first picture, when the size
    /// of its picture changes, and when the preview ends. May be called
    /// from any thread.
    pub fn set_camera_preview_surface(&self, picture: Option<ImageData>) {
        let signal = &self.inner.signals.camera_preview_surface;
        // Two pictures of the toolkit with the same id are the same one.
        let id = |picture: &Option<ImageData>| picture.as_ref().map(ImageData::id);
        if signal.with_untracked(|current| id(current) != id(&picture)) {
            signal.set(picture);
        }
    }

    /// The picture of the camera preview, when there is one. A view that
    /// reads it is drawn again when the picture comes or leaves.
    pub fn camera_preview_surface(&self) -> Option<ImageData> {
        self.inner.signals.camera_preview_surface.get()
    }

    /// The same, as an owner of the state or a test reads it: nothing
    /// follows this read.
    pub fn camera_preview_picture(&self) -> Option<ImageData> {
        self.inner.signals.camera_preview_surface.get_untracked()
    }
}
