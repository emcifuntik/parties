//! The full picture of the viewer: fetched, decoded and given to the
//! window while the viewer is on it, and let go when it is not.
//!
//! Like the other pictures the pixels are **not state**: the window is
//! given them through a signal of their own
//! ([`ShellModel::set_full_picture`]), before the turn that says they are
//! there. How far the picture is, is state: it is said to a turn
//! ([`FullNews`]).
//!
//! One task ([`keep_viewer`]) does all of it, for the latest wish and
//! for no other: there is never more than one full picture. The file comes
//! from the engine, which fetches it into memory as it does for the small
//! copies, holds it to [`MAX_PREVIEW_FILE_BYTES`](super::super::limits::MAX_PREVIEW_FILE_BYTES)
//! and checks its hash; while it is on its way the task asks every
//! [`FULL_PICTURE_POLL`] how much is there. It is decoded within the bounds
//! of [`preview::make_full`], on the blocking pool.
//!
//! A connection that is lost while the file is on its way ends nothing
//! here: the engine keeps the file among those it is to fetch, and the
//! picture is said to be at 0 percent until it comes on the next one.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use lurq::images::ImageData;
use parties_core::{InlineLookup, SessionHandle};
use parties_proto::v2;

use super::super::limits::FULL_PICTURE_POLL;
use super::super::pictures::{FullNews, WantedFull};
use super::super::preview;
use super::{Input, Shared, lock};
use crate::model::FullPicture;
use crate::view_model::{FullPixels, ShellModel};

impl Shared {
    /// What the viewer wants whole, as this turn left it.
    pub(super) fn want_full_picture(&self, wish: Option<WantedFull>) {
        self.full_wanted.send_if_modified(|wanted| {
            let changed = *wanted != wish;
            if changed {
                *wanted = wish;
            }
            changed
        });
    }

    /// Gives the window the pixels of the full picture, or takes them
    /// away. It takes no turn; a host that applies on its own thread is
    /// given them there.
    fn show_full_picture(&self, model: &ShellModel, pixels: Option<FullPixels>) {
        if self.options.apply == super::ApplyOn::Driver {
            model.set_full_picture(pixels);
        } else {
            *lock(&self.full_picture) = Some(pixels);
            self.unapplied.store(true, Ordering::Release);
            if let Some(wake) = &self.options.wake {
                wake();
            }
        }
    }

    /// The pixels a turn off the window's thread left for it.
    pub(super) fn pump_full_picture(&self, model: &ShellModel) {
        let left = lock(&self.full_picture).take();
        if let Some(pixels) = left {
            model.set_full_picture(pixels);
        }
    }
}

/// How much of a file of `size` bytes is there, in percent. It is never
/// all of it: that is said by the picture.
fn percent(received: u64, size: u64) -> u8 {
    let percent = received.saturating_mul(100) / size.max(1);
    u8::try_from(percent.min(99)).unwrap_or(99)
}

fn progress(session: &SessionHandle, file: &v2::Attachment) -> FullPicture {
    let received = session.inline_received(file).unwrap_or(0);
    FullPicture::Coming(percent(received, file.size))
}

/// The pixels of a file, which are those of the picture `attachment`, or
/// `None` when it is no picture the window shows. It decodes: for the
/// blocking pool.
fn pixels(attachment: u64, bytes: &[u8]) -> Option<FullPixels> {
    let sizes = preview::make_full(bytes)?
        .into_iter()
        .map(|size| {
            let (width, height) = (size.width(), size.height());
            ImageData::from_rgba(size.into_raw(), width, height)
        })
        .collect();
    FullPixels::new(attachment, sizes)
}

/// Keeps the full picture of the viewer. See the
/// [module documentation](self).
pub(in crate::live) async fn keep_viewer(shared: Arc<Shared>, model: ShellModel) {
    let mut wanted = shared.full_wanted.subscribe();
    let mut stopped = shared.stopped();
    // The turn of the viewer that is worked on, and what was last said
    // about it.
    let mut on: Option<u64> = None;
    let mut said: Option<FullPicture> = None;
    loop {
        if *stopped.borrow() {
            break;
        }
        let wish = wanted.borrow_and_update().clone();
        // The same turn may ask by another record, when the file is in more
        // messages than one: that is no other picture.
        let turned = wish.as_ref().map(|wish| wish.turn) != on;
        if turned {
            // What the viewer showed before is not kept.
            if said == Some(FullPicture::Ready) {
                shared.show_full_picture(&model, None);
            }
            said = None;
        }
        let session = wish.as_ref().and_then(|wish| {
            let engine = shared.engine()?;
            Shared::handle(&engine, wish.session)
        });
        // Without a wish there is nothing to do, and with one that has
        // come to its end nothing more: until the wish is another one.
        let over = !matches!(said, None | Some(FullPicture::Coming(_)));
        let (Some(wish), Some(session), false) = (wish.as_ref(), session, over) else {
            on = wish.map(|wish| wish.turn);
            tokio::select! {
                _ = stopped.changed() => break,
                changed = wanted.changed() => {
                    if changed.is_err() {
                        break;
                    }
                }
            }
            continue;
        };
        let file = &wish.file;
        let lookup = if turned && wish.again {
            session.retry_inline_attachment(file)
        } else {
            session.inline_attachment(file)
        };
        on = Some(wish.turn);
        let mut size = None;
        let found = match lookup {
            InlineLookup::Pending => progress(&session, file),
            InlineLookup::Unavailable => FullPicture::Failed,
            InlineLookup::Ready(bytes) => {
                let picture = wish.picture;
                let made = tokio::task::spawn_blocking(move || pixels(picture, &bytes));
                let made = made.await.ok().flatten();
                // The viewer may have turned elsewhere meanwhile: then it
                // is not given what it no longer shows.
                if wanted.has_changed().unwrap_or(true) {
                    continue;
                }
                match made {
                    Some(pixels) => {
                        size = Some((pixels.whole().width(), pixels.whole().height()));
                        shared.show_full_picture(&model, Some(pixels));
                        FullPicture::Ready
                    }
                    None => FullPicture::NotShown,
                }
            }
        };
        if said != Some(found) {
            said = Some(found);
            shared.background(
                &model,
                Input::FullPicture(FullNews {
                    turn: wish.turn,
                    full: found,
                    pixels: size,
                }),
            );
        }
        if matches!(found, FullPicture::Coming(_)) {
            tokio::select! {
                _ = stopped.changed() => break,
                changed = wanted.changed() => {
                    if changed.is_err() {
                        break;
                    }
                }
                () = tokio::time::sleep(FULL_PICTURE_POLL) => {}
            }
        }
    }
    shared.show_full_picture(&model, None);
}

#[cfg(test)]
mod tests {
    use super::percent;

    #[test]
    fn a_file_is_never_said_to_be_all_there() {
        assert_eq!(percent(0, 1000), 0);
        assert_eq!(percent(425, 1000), 42);
        assert_eq!(percent(1000, 1000), 99);
        // A party that sends more than it stated, and one that states
        // nothing.
        assert_eq!(percent(u64::MAX, 3), 99);
        assert_eq!(percent(0, 0), 0);
    }
}
