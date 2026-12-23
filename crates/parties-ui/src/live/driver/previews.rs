//! The small copies of the images the window draws: those of the messages on
//! show, fetched, made and kept within bounds, and those of the files the
//! user attached to the message being written.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parties_core::{InlineLookup, PictureHash};

use super::super::limits::{
    MAX_HELD_PREVIEWS, MAX_PREVIEW_FILE_BYTES, PREVIEW_ASK_INTERVAL, PREVIEW_PICTURES_BYTES,
};
use super::super::pictures::WantedPreview;
use super::super::preview;
use super::super::source::Previews;
use super::{Shared, lock};
use crate::model::Picture;

/// The pictures of the images of messages the driver has made for the
/// window, within two bounds: [`MAX_HELD_PREVIEWS`] of them, and
/// [`PREVIEW_PICTURES_BYTES`] together. What was wanted longest ago goes
/// first; what is wanted now stays.
#[derive(Default)]
pub(super) struct PreviewBook {
    /// What the window is given: the copy of each image, or `None` for a
    /// file that is no picture the window shows.
    pub(super) ready: Previews,
    /// When each was last wanted, on the book's own counter.
    used: BTreeMap<PictureHash, u64>,
    clock: u64,
    /// The files the engine could not hand out, and when each is asked
    /// for again. Only files that are wanted now are remembered.
    again: BTreeMap<PictureHash, Instant>,
}

impl PreviewBook {
    /// The bytes of all copies held.
    fn bytes(&self) -> usize {
        self.ready
            .values()
            .flatten()
            .map(|picture| picture.bytes.len())
            .sum()
    }

    /// A new wish: what it wants and the book has is wanted now, a file
    /// whose time to be asked for again has come is forgotten so that it
    /// is, and what is beyond the bounds goes.
    fn keep(&mut self, wanted: &[WantedPreview], now: Instant) {
        self.clock += 1;
        self.again
            .retain(|hash, _| wanted.iter().any(|item| item.hash == *hash));
        let due: Vec<PictureHash> = self
            .again
            .iter()
            .filter(|(_, at)| **at <= now)
            .map(|(hash, _)| *hash)
            .collect();
        for hash in due {
            self.again.remove(&hash);
            self.used.remove(&hash);
            Arc::make_mut(&mut self.ready).remove(&hash);
        }
        for item in wanted {
            if self.ready.contains_key(&item.hash) {
                self.used.insert(item.hash, self.clock);
            }
        }
        self.trim();
    }

    /// Adds the copy of an image, or that its file is no picture.
    fn insert(&mut self, hash: PictureHash, picture: Option<Picture>) {
        Arc::make_mut(&mut self.ready).insert(hash, picture);
        self.used.insert(hash, self.clock);
        self.trim();
    }

    /// The engine could not hand a file out: it is a file card until
    /// `again`, and asked for again then.
    fn unavailable(&mut self, hash: PictureHash, again: Instant) {
        self.insert(hash, None);
        self.again.insert(hash, again);
    }

    /// Drops what was wanted longest ago until the book is within its
    /// bounds. What is wanted now is never dropped: there are fewer of
    /// those than the book holds.
    fn trim(&mut self) {
        while self.ready.len() > MAX_HELD_PREVIEWS || self.bytes() > PREVIEW_PICTURES_BYTES {
            let oldest = self
                .used
                .iter()
                .filter(|(_, used)| **used != self.clock)
                .min_by_key(|(_, used)| **used)
                .map(|(hash, _)| *hash);
            let Some(oldest) = oldest else {
                break;
            };
            self.used.remove(&oldest);
            self.again.remove(&oldest);
            Arc::make_mut(&mut self.ready).remove(&oldest);
        }
    }

    /// When the next file is asked for again.
    fn next_retry(&self) -> Option<Instant> {
        self.again.values().min().copied()
    }
}

/// The small copy of the image at `path`, a file the user attached, as
/// its chip in the composer shows it: made as the picture of an image in a
/// message is ([`preview::make`]: what the file is, is read from its
/// bytes, and decoding is bounded). `None` for a file that is no picture
/// the window shows, that cannot be read, or that is longer than
/// [`MAX_PREVIEW_FILE_BYTES`]: no more than that is read of any file.
///
/// It reads a file and decodes: for the blocking pool.
pub(super) fn upload_picture(path: &Path) -> Option<Picture> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_PREVIEW_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    let fits = u64::try_from(bytes.len()).is_ok_and(|length| length <= MAX_PREVIEW_FILE_BYTES);
    fits.then(|| preview::make(&bytes)).flatten()
}

/// Makes the pictures of the images the window wants, and no others:
/// always for the latest wish, newest image first.
///
/// For each file the engine is asked. A file it holds is decoded, cut and
/// scaled on the blocking pool ([`preview::make`]), one at a time, and a
/// turn then shows the copy. A file the engine is fetching is asked for
/// again when the engine says its fetch ended, and after
/// [`PREVIEW_ASK_INTERVAL`] in case that went unheard: asking for a file
/// that is being fetched fetches nothing. One the engine cannot hand out
/// is a file card, and asked for again after the same time. A file that is
/// no picture is remembered as such and not decoded twice.
///
/// Nothing here holds a lock across an `await`, and nothing is asked of
/// the engine for a file that is not in the wish.
pub(in crate::live) async fn keep_previews(shared: Arc<Shared>) {
    let mut wanted = shared.previews_wanted.subscribe();
    let mut stopped = shared.stopped();
    loop {
        if *stopped.borrow() {
            break;
        }
        let wish = wanted.borrow_and_update().clone();
        let missing: Vec<WantedPreview> = {
            let mut book = lock(&shared.previews);
            book.keep(&wish, Instant::now());
            wish.into_iter()
                .filter(|item| !book.ready.contains_key(&item.hash))
                .collect()
        };
        // Whether a file is on its way: the engine says when it is there,
        // and is asked again after a while in case that went unheard.
        let mut on_its_way = false;
        for item in missing {
            // A newer wish goes first: what it no longer wants is not
            // asked for.
            if *stopped.borrow() || wanted.has_changed().unwrap_or(true) {
                break;
            }
            let session = shared
                .engine()
                .and_then(|engine| Shared::handle(&engine, item.session));
            let Some(session) = session else {
                continue;
            };
            match session.inline_attachment(&item.attachment) {
                InlineLookup::Pending => {
                    on_its_way = true;
                    continue;
                }
                InlineLookup::Unavailable => lock(&shared.previews)
                    .unavailable(item.hash, Instant::now() + PREVIEW_ASK_INTERVAL),
                InlineLookup::Ready(bytes) => {
                    // Decoding takes a while: not on a thread of the
                    // runtime, and one file at a time.
                    let made = tokio::task::spawn_blocking(move || preview::make(&bytes))
                        .await
                        .ok()
                        .flatten();
                    lock(&shared.previews).insert(item.hash, made);
                }
            }
            // A turn reads the book and shows what is new in it.
            shared.changed.notify_one();
        }
        let retry = [
            lock(&shared.previews).next_retry(),
            on_its_way.then(|| Instant::now() + PREVIEW_ASK_INTERVAL),
        ]
        .into_iter()
        .flatten()
        .min();
        let wait = retry.map_or(Duration::MAX, |at| {
            at.saturating_duration_since(Instant::now())
        });
        tokio::select! {
            _ = stopped.changed() => break,
            changed = wanted.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            () = shared.preview_arrived.notified() => {}
            () = tokio::time::sleep(wait), if retry.is_some() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use parties_proto::v2;

    use super::super::super::limits::MAX_PREVIEW_PICTURE_BYTES;
    use super::super::super::source::SessionKey;
    use super::*;

    /// An image the window wants, known by `mark`.
    fn wanted(mark: u16) -> WantedPreview {
        let mut hash = [0_u8; 64];
        hash[..2].copy_from_slice(&mark.to_be_bytes());
        WantedPreview {
            session: SessionKey(1),
            hash: PictureHash::from_slice(&hash).expect("a hash"),
            attachment: v2::Attachment::default(),
        }
    }

    /// A copy of `len` bytes.
    fn copy(len: usize, mark: u16) -> Option<Picture> {
        let mut bytes = vec![0_u8; len];
        bytes[..2].copy_from_slice(&mark.to_be_bytes());
        Some(Picture::from_bytes(bytes))
    }

    #[test]
    fn the_book_keeps_what_is_wanted_and_drops_what_was_wanted_longest_ago() {
        let start = Instant::now();
        let mut book = PreviewBook::default();
        // Three chats were on show, one after the other, each with as
        // many images as the window draws.
        let per_chat = u16::try_from(MAX_HELD_PREVIEWS / 2).unwrap();
        let chat = |number: u16| -> Vec<WantedPreview> {
            (0..per_chat)
                .map(|image| wanted(number * 1000 + image))
                .collect()
        };
        for number in 1..=3 {
            let wish = chat(number);
            book.keep(&wish, start);
            for item in &wish {
                book.insert(item.hash, copy(100, 1));
            }
            assert!(book.ready.len() <= MAX_HELD_PREVIEWS);
        }
        // The first chat made room; the last two are held.
        assert_eq!(book.ready.len(), MAX_HELD_PREVIEWS);
        assert!(
            chat(1)
                .iter()
                .all(|item| !book.ready.contains_key(&item.hash))
        );
        assert!(
            chat(2)
                .iter()
                .all(|item| book.ready.contains_key(&item.hash))
        );
        assert!(
            chat(3)
                .iter()
                .all(|item| book.ready.contains_key(&item.hash))
        );
        // Coming back to the second keeps it wanted: the third goes first
        // when a fourth arrives.
        book.keep(&chat(2), start);
        let fourth = chat(4);
        book.keep(&fourth, start);
        for item in &fourth {
            book.insert(item.hash, copy(100, 1));
        }
        assert!(
            chat(2)
                .iter()
                .all(|item| book.ready.contains_key(&item.hash))
        );
        assert!(
            chat(3)
                .iter()
                .all(|item| !book.ready.contains_key(&item.hash))
        );
        assert_eq!(book.used.len(), book.ready.len());
    }

    #[test]
    fn the_book_stays_within_its_bytes_and_never_drops_what_is_wanted_now() {
        let start = Instant::now();
        let mut book = PreviewBook::default();
        // Copies at their largest, twice as many as fit, of chats that
        // were on show before.
        let many = u16::try_from(MAX_HELD_PREVIEWS).unwrap();
        for image in 0..many {
            book.keep(&[wanted(image)], start);
            book.insert(wanted(image).hash, copy(MAX_PREVIEW_PICTURE_BYTES, image));
            assert!(book.bytes() <= PREVIEW_PICTURES_BYTES);
            assert!(book.ready.len() <= MAX_HELD_PREVIEWS);
        }
        // What is wanted now is there, whatever else had to go.
        let now: Vec<WantedPreview> = (5000..5010).map(wanted).collect();
        book.keep(&now, start);
        for item in &now {
            book.insert(item.hash, copy(MAX_PREVIEW_PICTURE_BYTES, 7));
        }
        assert!(now.iter().all(|item| book.ready.contains_key(&item.hash)));
        assert!(book.bytes() <= PREVIEW_PICTURES_BYTES);
        // A file that is no picture is remembered, and weighs nothing.
        book.insert(wanted(9999).hash, None);
        assert_eq!(book.ready.get(&wanted(9999).hash), Some(&None));
    }

    #[test]
    fn a_file_the_engine_could_not_hand_out_is_asked_for_again_later() {
        let start = Instant::now();
        let later = start + Duration::from_secs(5);
        let mut book = PreviewBook::default();
        let wish = [wanted(1), wanted(2)];
        book.keep(&wish, start);
        assert_eq!(book.next_retry(), None);
        book.unavailable(wish[0].hash, later);
        book.insert(wish[1].hash, copy(10, 2));
        // A file card meanwhile.
        assert_eq!(book.ready.get(&wish[0].hash), Some(&None));
        assert_eq!(book.next_retry(), Some(later));
        // Not yet.
        book.keep(&wish, start + Duration::from_secs(1));
        assert!(book.ready.contains_key(&wish[0].hash));
        // Its time has come: it is forgotten, so that it is asked for.
        book.keep(&wish, later);
        assert!(!book.ready.contains_key(&wish[0].hash));
        assert!(book.ready.contains_key(&wish[1].hash));
        assert_eq!(book.next_retry(), None);
        // A file nobody wants any more is not asked for again.
        book.unavailable(wish[0].hash, later);
        book.keep(&wish[1..], start);
        assert_eq!(book.next_retry(), None);
    }
}
