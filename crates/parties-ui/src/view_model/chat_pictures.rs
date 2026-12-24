//! The picture of a message that is looked at: the viewer, the menu of a
//! picture, and the pixels of the full picture.
//!
//! In the state the first two are part of the chat. Here they have signals
//! of their own, so that what arrives of a full picture draws the viewer
//! again and not the messages behind it. The pixels are not state: whoever
//! owns the state gives them by themselves ([`ShellModel::set_full_picture`]).

use std::sync::{Arc, Mutex, PoisonError};

use lurq::{
    core::{ElementRef, Signal},
    images::ImageData,
};

use super::{ShellModel, set_if_changed, set_unless_kept};
use crate::model::{Chat, PictureViewer};

/// The full picture of one attachment: its pixels, and the same picture at
/// half the size, at half of that and so on. The toolkit draws a picture
/// from the nearest of its pixels only, which makes one that is drawn much
/// smaller than it is rough; so the size next above what is drawn is taken.
#[derive(Clone)]
pub struct FullPixels {
    /// The attachment it is the picture of.
    pub attachment: u64,
    /// Largest first. Never empty: [`Self::new`].
    sizes: Arc<[ImageData]>,
}

impl FullPixels {
    /// The picture of `attachment` in its `sizes`, largest first. `None`
    /// without any.
    pub fn new(attachment: u64, sizes: Vec<ImageData>) -> Option<Self> {
        (!sizes.is_empty()).then(|| Self {
            attachment,
            sizes: sizes.into(),
        })
    }

    /// The picture as it is, at its own size.
    pub fn whole(&self) -> &ImageData {
        &self.sizes[0]
    }

    /// The smallest of the sizes that is at least `width` by `height`
    /// pixels of the screen; the picture itself where none is.
    pub fn at_least(&self, width: f32, height: f32) -> &ImageData {
        self.sizes
            .iter()
            .rev()
            .find(|size| size.width() as f32 >= width && size.height() as f32 >= height)
            .unwrap_or_else(|| self.whole())
    }
}

impl PartialEq for FullPixels {
    fn eq(&self, other: &Self) -> bool {
        self.attachment == other.attachment && self.whole().id() == other.whole().id()
    }
}

impl std::fmt::Debug for FullPixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FullPixels")
            .field("attachment", &self.attachment)
            .field("size", &(self.whole().width(), self.whole().height()))
            .finish_non_exhaustive()
    }
}

/// What the view model holds of the viewer and of the menu of a picture.
pub(super) struct ChatPictures {
    viewer: Signal<Option<PictureViewer>>,
    /// The picture whose menu is open, and whether it still is: a popup
    /// closes by writing `false`.
    menu: Signal<Option<u64>>,
    menu_open: Signal<bool>,
    /// Where in the window the menu was asked for with the mouse; `None`
    /// when a key asked for it.
    menu_point: Mutex<Option<(f32, f32)>>,
    full: Signal<Option<FullPixels>>,
    /// The picture of a message whose menu was opened last, or the viewer:
    /// the menu hangs from it, and the keyboard goes back to it.
    origin: Signal<Option<u64>>,
    origin_element: ElementRef,
    /// The viewer: [`ShellModel::picture_viewer_root`].
    viewer_element: ElementRef,
}

impl ChatPictures {
    /// Takes the viewer and the menu out of `chat`, into signals of their
    /// own.
    pub(super) fn of(chat: &mut Chat) -> Self {
        let (viewer, menu) = (chat.viewer.take(), chat.picture_menu.take());
        let looked_at = viewer.as_ref().map(|viewer| viewer.attachment);
        Self {
            origin: Signal::new(looked_at.or(menu)),
            origin_element: ElementRef::new(),
            viewer_element: ElementRef::new(),
            menu_open: Signal::new(menu.is_some()),
            menu: Signal::new(menu),
            menu_point: Mutex::new(None),
            viewer: Signal::new(viewer),
            full: Signal::new(None),
        }
    }

    /// Takes the viewer and the menu out of `chat`, the one of a new
    /// state. `base` is the chat that state was made from, where the menu
    /// may have been closed since: then what the toolkit wrote is kept.
    pub(super) fn follow(&self, chat: &mut Chat, base: Option<&Chat>) {
        let (viewer, menu) = (chat.viewer.take(), chat.picture_menu.take());
        let opened = viewer
            .as_ref()
            .map(|viewer| viewer.attachment)
            .filter(|_| !self.viewer_open_untracked());
        let menu_of_message = menu.filter(|_| viewer.is_none());
        if let Some(origin) = opened.or(menu_of_message) {
            set_if_changed(&self.origin, Some(origin));
        }
        let open = menu.is_some();
        let kept = base.is_some_and(|base| base.picture_menu.is_some() == open);
        // Close before the state says whose menu it is, open after.
        if !open {
            set_unless_kept(&self.menu_open, false, kept);
        }
        set_if_changed(&self.menu, menu);
        set_if_changed(&self.viewer, viewer);
        set_unless_kept(&self.menu_open, open, kept);
    }

    /// Puts what [`Self::follow`] took back into the chat of a snapshot.
    pub(super) fn put_back(&self, chat: &mut Chat) {
        chat.viewer = self.viewer.get_untracked();
        chat.picture_menu = self
            .menu
            .get_untracked()
            .filter(|_| self.menu_open.get_untracked());
    }

    fn viewer_open_untracked(&self) -> bool {
        self.viewer.with_untracked(Option::is_some)
    }

    pub(super) const fn menu_signal(&self) -> &Signal<bool> {
        &self.menu_open
    }
}

impl ShellModel {
    /// The picture that is looked at, while the viewer is open.
    pub fn picture_viewer(&self) -> Option<PictureViewer> {
        self.inner.chat_pictures.viewer.get()
    }

    /// Whether the viewer is open. Cheaper to follow than what it shows.
    pub fn picture_viewer_open(&self) -> bool {
        self.inner.chat_pictures.viewer.with(Option::is_some)
    }

    /// The element of the viewer while it is open: what has the keyboard
    /// when nothing in it does.
    pub(crate) fn picture_viewer_root(&self) -> ElementRef {
        self.inner.chat_pictures.viewer_element.clone()
    }

    /// Whether the keys are the viewer's: it is open, and neither a dialog
    /// nor the menu of its picture lies over it. Follows nothing.
    pub(crate) fn picture_viewer_has_keys(&self) -> bool {
        let pictures = &self.inner.chat_pictures;
        pictures.viewer_open_untracked()
            && !pictures.menu_open.get_untracked()
            && !self.dialog_open_untracked()
    }

    /// The picture of a message the viewer was opened from, for the
    /// keyboard to go back to; `None` when the chat on show has it no more.
    /// Follows nothing.
    pub(crate) fn picture_to_return_to(&self) -> Option<ElementRef> {
        let pictures = &self.inner.chat_pictures;
        let origin = pictures.origin.get_untracked()?;
        let state = self.snapshot();
        (state.on_chat() && state.chat.picture(origin).is_some())
            .then(|| pictures.origin_element.clone())
    }

    /// The picture whose menu is open, by the id of its attachment.
    pub fn picture_menu(&self) -> Option<u64> {
        let pictures = &self.inner.chat_pictures;
        pictures.menu.get().filter(|_| pictures.menu_open.get())
    }

    /// Whether the menu of a picture is open; see
    /// [`Self::stream_menu_signal`].
    pub fn picture_menu_signal(&self) -> Signal<bool> {
        self.inner.chat_pictures.menu_signal().clone()
    }

    /// Closes the menu of a picture for a press on the picture it hangs
    /// from. Whether it was open.
    pub(crate) fn close_picture_menu(&self) -> bool {
        let open = self.inner.chat_pictures.menu_signal();
        let was_open = open.get_untracked();
        set_if_changed(open, false);
        was_open
    }

    /// Notes where in the window the menu of a picture was asked for.
    /// `None` for one that a key asks for, which hangs from the picture. The
    /// place of a menu is the view's and no part of the command.
    pub fn menu_asked_at(&self, point: Option<(f32, f32)>) {
        let place = &self.inner.chat_pictures.menu_point;
        *place.lock().unwrap_or_else(PoisonError::into_inner) = point;
    }

    /// What [`Self::menu_asked_at`] noted last.
    pub(crate) fn menu_point(&self) -> Option<(f32, f32)> {
        let place = &self.inner.chat_pictures.menu_point;
        *place.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The picture of a message its menu hangs from and the viewer was
    /// opened from last, and the element it takes to be found by.
    pub(crate) fn picture_origin(&self) -> (Option<u64>, ElementRef) {
        let pictures = &self.inner.chat_pictures;
        (pictures.origin.get(), pictures.origin_element.clone())
    }

    /// The pixels of the full picture in the viewer, or none. Whoever owns
    /// the state gives them before its state says that they are there, and
    /// takes them away when the viewer closes: a full picture is large. May
    /// be called from any thread.
    pub fn set_full_picture(&self, pixels: Option<FullPixels>) {
        set_if_changed(&self.inner.chat_pictures.full, pixels);
    }

    /// The full picture of `attachment`, when its pixels are there. A view
    /// that reads it is drawn again when they come.
    pub fn full_picture(&self, attachment: u64) -> Option<FullPixels> {
        self.inner
            .chat_pictures
            .full
            .get()
            .filter(|full| full.attachment == attachment)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        commands::Command,
        fixtures::{ATTACHMENT_SCOREBOARD, Pictures, glass_shell},
        model::Popup,
    };

    fn image(width: u32, height: u32) -> ImageData {
        let pixels = vec![0; width as usize * height as usize * 4];
        ImageData::from_rgba(pixels, width, height)
    }

    #[test]
    fn a_picture_is_drawn_from_the_size_next_above() {
        let sizes = vec![image(400, 200), image(200, 100), image(100, 50)];
        let full = FullPixels::new(7, sizes).expect("a picture");
        assert_eq!(full.whole().width(), 400);
        for (drawn, taken) in [
            (1.0, 100),
            (100.0, 100),
            (100.5, 200),
            (399.0, 400),
            (900.0, 400),
        ] {
            let size = full.at_least(drawn, drawn / 2.0);
            assert_eq!(size.width(), taken, "drawn {drawn} wide");
        }
        // Either side may be the one that needs more.
        assert_eq!(full.at_least(90.0, 60.0).width(), 200);
        assert!(FullPixels::new(7, Vec::new()).is_none());
    }

    #[test]
    fn the_pixels_are_those_of_the_picture_asked_for() {
        let model = ShellModel::new(glass_shell(&Pictures::none()));
        model.set_full_picture(FullPixels::new(7, vec![image(4, 4)]));
        assert!(model.full_picture(7).is_some());
        assert!(model.full_picture(8).is_none());
        model.set_full_picture(None);
        assert!(model.full_picture(7).is_none());
    }

    /// The chat the messages are drawn from holds neither: what arrives of
    /// a full picture is no reason to draw them again.
    #[test]
    fn the_messages_do_not_hear_of_the_viewer() {
        let model = ShellModel::new(glass_shell(&Pictures::none()));
        let messages = model.chat();
        model.dispatch(Command::OpenPicture(ATTACHMENT_SCOREBOARD));
        assert!(model.picture_viewer_open());
        assert!(model.snapshot().chat.viewer.is_some());
        assert_eq!(model.chat(), messages);
        model.dispatch(Command::OpenPictureMenu(ATTACHMENT_SCOREBOARD));
        assert!(model.snapshot().chat.picture_menu.is_some());
        assert_eq!(model.chat(), messages);
    }

    #[test]
    fn a_menu_the_user_closed_is_not_opened_again() {
        let model = ShellModel::new(glass_shell(&Pictures::none()));
        model.dispatch(Command::OpenPictureMenu(ATTACHMENT_SCOREBOARD));
        let base = model.snapshot();
        assert_eq!(base.chat.picture_menu, Some(ATTACHMENT_SCOREBOARD));
        // A press beside the menu, while the owner of the state works.
        model.popup_signal(Popup::PictureMenu).set(false);
        model.apply_over(&base, base.clone());
        assert_eq!(model.snapshot().chat.picture_menu, None);
        assert_eq!(model.picture_menu(), None);
    }

    #[test]
    fn the_viewer_remembers_the_picture_it_was_opened_from() {
        let origin = |model: &ShellModel| model.picture_origin().0;
        let model = ShellModel::new(glass_shell(&Pictures::none()));
        assert_eq!(origin(&model), None);
        model.dispatch(Command::OpenPicture(ATTACHMENT_SCOREBOARD));
        assert_eq!(origin(&model), Some(ATTACHMENT_SCOREBOARD));
        // Another picture in the viewer, and its menu: neither is where it
        // was opened from.
        let mut state = model.snapshot();
        if let Some(viewer) = &mut state.chat.viewer {
            viewer.attachment = 77;
        }
        state.chat.picture_menu = Some(77);
        model.apply(state);
        assert_eq!(origin(&model), Some(ATTACHMENT_SCOREBOARD));
        // It stays when the viewer closed: that is when it is needed.
        model.dispatch(Command::ClosePicture);
        assert_eq!(origin(&model), Some(ATTACHMENT_SCOREBOARD));
    }
}
