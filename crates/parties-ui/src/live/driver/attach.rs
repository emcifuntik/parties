//! What the user attaches to the message being written: files of a dialog,
//! files that were pasted, a picture that was pasted.
//!
//! Every one becomes an upload of the engine and nothing else: how far it
//! is, how large it may be and whether the user may attach at all is the
//! engine's and the party's to say, whatever way it came. A pasted picture
//! has no file: it is encoded here, on the blocking pool, and uploaded out
//! of memory, so nothing of it is ever on the disk, and nothing is left
//! there by a client that was ended.
//!
//! From the paste until it is an upload the window holds a row for it
//! ([`AttachingRows`]), and every end of that row is one of two. The driver
//! says what became of it: every way out of [`Shared::attach_files`] and
//! [`Shared::attach_picture`] is a [`ChatDone::Attached`]. Or the window
//! drops the row (its chip is taken off, the chat is left, the connection is
//! lost), and the driver, which watches the rows, attaches it no more.

use std::path::PathBuf;
use std::sync::Arc;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder as _};
use parties_core::{NewUpload, SessionHandle, TransferError};
use parties_proto::bytes::Bytes;
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinHandle;

use super::super::effect::{Attached, ChatCall, ChatDone, ChatKey, NotAttached};
use super::super::limits::{MAX_PATH_LOOKUPS, MAX_PICTURES_PASTING, MAX_UPLOAD_PICTURES};
use super::super::preview;
use super::super::source::SessionKey;
use super::super::view::AttachingRows;
use super::previews::upload_picture;
use super::{Shared, lock};
use crate::model::{FileKind, PastedPicture};
use crate::view_model::ShellModel;

mod device_path;
mod files;

use self::files::{files_for, refuse};

/// An image that was attached, for the small copy in its chip.
enum Image {
    File(PathBuf),
    /// The bytes of a pasted picture as a file.
    Bytes(Bytes),
}

/// What bounds the attaching, and what is still wanted of it.
pub(super) struct Attaching {
    /// The rows of the window ([`AttachingRows`]) as the last turn left
    /// them, by their numbers. What is not among them is not attached.
    wanted: watch::Sender<Vec<u64>>,
    /// A place for each pasted picture that is being made a file.
    pictures: Arc<Semaphore>,
    /// A place for each paste whose paths the disk is asked about.
    lookups: Arc<Semaphore>,
    /// One place: taken while the small copy of an image is made for its
    /// chip, so that one file is decoded at a time, however many were
    /// attached.
    copies: Semaphore,
}

impl Default for Attaching {
    fn default() -> Self {
        Self {
            wanted: watch::Sender::default(),
            pictures: Arc::new(Semaphore::new(MAX_PICTURES_PASTING)),
            lookups: Arc::new(Semaphore::new(MAX_PATH_LOOKUPS)),
            copies: Semaphore::new(1),
        }
    }
}

impl Attaching {
    /// Takes over which rows the window has after a turn.
    pub(super) fn keep(&self, rows: &AttachingRows) {
        self.wanted.send_if_modified(|wanted| {
            let changed = !rows.iter().map(|row| row.number).eq(wanted.iter().copied());
            if changed {
                *wanted = rows.iter().map(|row| row.number).collect();
            }
            changed
        });
    }

    fn wants(&self, number: u64) -> bool {
        self.wanted.borrow().contains(&number)
    }

    /// Waits for `made`, for as long as the window has the row `number`:
    /// `None` once it has not. Nothing waits then for a disk that is
    /// asleep or a share that is gone.
    async fn while_wanted<T>(&self, number: u64, made: impl Future<Output = T>) -> Option<T> {
        let mut wanted = self.wanted.subscribe();
        tokio::select! {
            biased;
            _ = wanted.wait_for(|rows| !rows.contains(&number)) => None,
            made = made => Some(made),
        }
    }
}

/// Runs `work` on the blocking pool in one of `places`, which it keeps until
/// it has ended, also when nobody waits for it any more. One more than there
/// are places for is refused.
fn in_a_place<T: Send + 'static>(
    places: &Arc<Semaphore>,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<JoinHandle<T>, NotAttached> {
    let place = Arc::clone(places)
        .try_acquire_owned()
        .map_err(|_| NotAttached::Refused(TransferError::TooMany))?;
    Ok(tokio::task::spawn_blocking(move || {
        let done = work();
        drop(place);
        done
    }))
}

/// What the window is told of the row `number` when its session is gone.
pub(super) fn session_gone(number: u64) -> ChatDone {
    let lost = NotAttached::Refused(TransferError::Disconnected);
    became(number, Vec::new(), vec![lost])
}

fn became(number: u64, uploads: Vec<u64>, refused: Vec<NotAttached>) -> ChatDone {
    ChatDone::Attached(Attached {
        number,
        uploads,
        refused,
    })
}

impl Shared {
    /// Runs a call of the chat that attaches something, or asks the shell
    /// for files to attach, which says by itself what was chosen.
    pub(super) async fn attach(
        self: &Arc<Self>,
        model: &ShellModel,
        session: &SessionHandle,
        chat: ChatKey,
        call: ChatCall,
    ) -> Option<ChatDone> {
        match call {
            ChatCall::Attach { room } => {
                self.choose_for_message(model, chat, room).await;
                None
            }
            ChatCall::AttachFiles {
                number,
                files,
                room,
            } => {
                let row = (chat, number);
                Some(self.attach_files(session, row, files, room).await)
            }
            ChatCall::AttachPicture {
                number,
                name,
                picture,
            } => {
                let row = (chat, number);
                Some(self.attach_picture(session, row, name, picture).await)
            }
            _ => None,
        }
    }

    /// Attaches `files` to the message being written in a chat, up to
    /// `room` of them, and says what became of them. `number` is their row
    /// in the window: once it is gone, no more of them are attached. No
    /// path is made here: every one is the user's choice.
    async fn attach_files(
        self: &Arc<Self>,
        session: &SessionHandle,
        (chat, number): (ChatKey, u64),
        files: Vec<PathBuf>,
        room: usize,
    ) -> ChatDone {
        // What a path leads to is asked of the disk.
        let sorted = match in_a_place(&self.attaching.lookups, move || files_for(files, room)) {
            Ok(sorted) => self.attaching.while_wanted(number, sorted).await,
            Err(refused) => return became(number, Vec::new(), vec![refused]),
        };
        let (files, mut refused) = match sorted {
            Some(Ok(sorted)) => sorted,
            Some(Err(_)) => (Vec::new(), vec![NotAttached::Unreadable]),
            None => return self.given_up(chat, number, Vec::new()),
        };
        // The uploads whose file is called an image: each gets a small copy
        // for its chip. What a file is, is read from its bytes when the
        // copy is made.
        let mut uploads = Vec::new();
        let mut pictured = Vec::new();
        for path in files {
            if !self.attaching.wants(number) {
                return self.given_up(chat, number, uploads);
            }
            let upload = NewUpload::file(path.clone());
            let image = FileKind::of(&upload.name, "") == FileKind::Image;
            match session.upload(chat.channel, upload).await {
                Ok(id) => {
                    uploads.push(id.get());
                    if image {
                        pictured.push((id.get(), Image::File(path)));
                    }
                }
                Err(error) => refuse(&mut refused, NotAttached::Refused(error)),
            }
        }
        self.picture_uploads(chat.session, pictured);
        became(number, uploads, refused)
    }

    /// Makes a file of a pasted picture and attaches it as `name` to the
    /// message being written in a chat; says what became of it. `number` is
    /// its row in the window, as for the files. One more than are made at
    /// once is refused, so that a key held down does not fill the memory
    /// with copies of a screen.
    async fn attach_picture(
        self: &Arc<Self>,
        session: &SessionHandle,
        (chat, number): (ChatKey, u64),
        name: String,
        picture: PastedPicture,
    ) -> ChatDone {
        let refused = |why: NotAttached| became(number, Vec::new(), vec![why]);
        let size = (picture.width(), picture.height());
        let made = match in_a_place(&self.attaching.pictures, move || encoded(&picture)) {
            Ok(made) => self.attaching.while_wanted(number, made).await,
            Err(why) => return refused(why),
        };
        let Some(made) = made else {
            return self.given_up(chat, number, Vec::new());
        };
        let Some(file) = made.ok().flatten().map(Bytes::from) else {
            return refused(NotAttached::Picture);
        };
        let mut upload = NewUpload::bytes(name, file.clone()).with_media_type("image/png");
        (upload.width, upload.height) = size;
        match session.upload(chat.channel, upload).await {
            Ok(id) => {
                self.picture_uploads(chat.session, vec![(id.get(), Image::Bytes(file))]);
                became(number, vec![id.get()], Vec::new())
            }
            Err(error) => refused(NotAttached::Refused(error)),
        }
    }

    /// The window has no row `number` any more. Who took its chip off knows
    /// why, and who lost the connection was told. Who went to another chat
    /// is told now that the rest of it was not attached.
    fn given_up(&self, chat: ChatKey, number: u64, uploads: Vec<u64>) -> ChatDone {
        let left = *self.chat_wanted.borrow() != Some(chat);
        let refused = left.then_some(NotAttached::Refused(TransferError::NotOpen));
        became(number, uploads, refused.into_iter().collect())
    }

    /// Makes the small copies of the images that were just attached, for
    /// their chips in the composer: `attached` names each upload and what
    /// it is made of. A copy is made on this device, off the threads of the
    /// runtime, one at a time; a turn then shows it. A file that is no
    /// picture the window shows keeps the sign of its kind, and so does one
    /// beyond the copies the window holds. Nothing is asked of the party.
    fn picture_uploads(self: &Arc<Self>, session: SessionKey, attached: Vec<(u64, Image)>) {
        if attached.is_empty() {
            return;
        }
        let shared = Arc::clone(self);
        tokio::spawn(async move {
            // The place is given back when the task ends.
            let _place = shared.attaching.copies.acquire().await;
            for (upload, image) in attached {
                if *shared.stopped().borrow() {
                    break;
                }
                let made = tokio::task::spawn_blocking(move || match image {
                    Image::File(path) => upload_picture(&path),
                    Image::Bytes(bytes) => preview::make(&bytes),
                })
                .await
                .ok()
                .flatten();
                let Some(picture) = made else {
                    continue;
                };
                {
                    let mut held = lock(&shared.upload_pictures);
                    if held.len() >= MAX_UPLOAD_PICTURES {
                        break;
                    }
                    Arc::make_mut(&mut held).insert((session, upload), picture);
                }
                // A turn reads the copies and shows what is new.
                shared.changed.notify_one();
            }
        });
    }
}

/// The file of a pasted picture: a PNG, which loses nothing of a
/// screenshot. A picture that lets nothing through is stored without its
/// alpha, and so is one that would be seen through everywhere: programs put
/// pictures on the clipboard whose alpha they never filled in.
///
/// The bounds of its size are those of [`PastedPicture`]. It is for the
/// blocking pool.
fn encoded(picture: &PastedPicture) -> Option<Vec<u8>> {
    let (width, height) = (picture.width(), picture.height());
    let pixels = picture.rgba().chunks_exact(4);
    let has_alpha = !(pixels.clone().all(|pixel| pixel[3] == u8::MAX)
        || pixels.clone().all(|pixel| pixel[3] == 0));
    let mut file = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut file, CompressionType::Default, FilterType::Adaptive);
    let written = if has_alpha {
        encoder.write_image(picture.rgba(), width, height, ExtendedColorType::Rgba8)
    } else {
        let colours: Vec<u8> = pixels
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
            .collect();
        encoder.write_image(&colours, width, height, ExtendedColorType::Rgb8)
    };
    written.ok().map(|()| file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn one_picture_more_than_are_made_at_once_is_refused() {
        let attaching = Attaching::default();
        let (go_on, waits) = std::sync::mpsc::channel::<()>();
        let waits = Arc::new(std::sync::Mutex::new(waits));
        let start = || {
            let waits = Arc::clone(&waits);
            in_a_place(&attaching.pictures, move || lock(&waits).recv().is_ok())
        };
        let mut making: Vec<_> = (0..MAX_PICTURES_PASTING)
            .map(|_| start().expect("there is a place"))
            .collect();
        let refused = || start().err();
        let too_many = Some(NotAttached::Refused(TransferError::TooMany));
        assert_eq!(refused(), too_many);
        // One nobody waits for any more is still being made.
        drop(making.pop());
        assert_eq!(refused(), too_many);
        // Once one is made there is a place again.
        for _ in 0..MAX_PICTURES_PASTING {
            go_on.send(()).expect("somebody waits");
        }
        for made in making {
            assert!(made.await.expect("it is made"));
        }
        let one_more = start().expect("there is a place");
        go_on.send(()).expect("somebody waits");
        assert!(one_more.await.expect("it is made"));
    }

    #[tokio::test]
    async fn nothing_waits_for_the_disk_once_the_chip_is_gone() {
        let attaching = Attaching::default();
        let mut rows = AttachingRows::default();
        let (kept, gone) = (rows.begin("one".into(), 1), rows.begin("two".into(), 1));
        attaching.keep(&rows);
        assert_eq!(attaching.while_wanted(kept, async { 1 }).await, Some(1));
        let never = std::future::pending::<()>();
        let waiting = attaching.while_wanted(gone, never);
        let ends = async {
            tokio::task::yield_now().await;
            assert!(attaching.wants(gone));
            rows.end(gone);
            attaching.keep(&rows);
        };
        let (waited, ()) = tokio::join!(waiting, ends);
        assert_eq!(waited, None);
        assert!(attaching.wants(kept) && !attaching.wants(gone));
        // One that is gone before anything was asked for it.
        assert_eq!(attaching.while_wanted(gone, async { 1 }).await, None);
    }

    fn file_of(rgba: &[u8]) -> image::DynamicImage {
        let picture = PastedPicture::new(2, 1, rgba).expect("a picture");
        let file = encoded(&picture).expect("a file");
        assert_eq!(
            image::guess_format(&file).ok(),
            Some(image::ImageFormat::Png)
        );
        image::load_from_memory(&file).expect("it can be read")
    }

    #[test]
    fn a_pasted_picture_is_stored_as_it_is() {
        let glass = [10, 20, 30, 128, 40, 50, 60, 255];
        assert_eq!(file_of(&glass).into_rgba8().into_raw(), glass);
        // One that lets nothing through needs no alpha.
        let solid = file_of(&[10, 20, 30, 255, 40, 50, 60, 255]);
        assert_eq!(solid.color(), image::ColorType::Rgb8);
        assert_eq!(solid.into_rgb8().into_raw(), [10, 20, 30, 40, 50, 60]);
        // One whose alpha was never filled in is not a sheet of glass.
        let unfilled = file_of(&[10, 20, 30, 0, 40, 50, 60, 0]);
        assert_eq!(unfilled.into_rgb8().into_raw(), [10, 20, 30, 40, 50, 60]);
    }
}
