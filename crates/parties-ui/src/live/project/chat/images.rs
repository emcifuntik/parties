//! The images of a chat: which are drawn as pictures, which of those are
//! fetched, and how a file of a message is drawn.
//!
//! A file of a message that says it is an image, and is short enough
//! ([`preview_candidate`]), is drawn as a picture once the driver has made
//! a small copy of it ([`Previews`](super::super::super::source::Previews));
//! until then its frame is empty, and a file that turned out to be no
//! picture is a file card like any other file. Only the newest images of a
//! chat are candidates ([`DrawnImages`]).
//!
//! That is what "Show images in chat" does while it is on. Off, an image
//! is a file card that offers to show it, and only the images the user
//! asked for are pictures ([`ImagePolicy`]).
//!
//! # A message the party does not have
//!
//! A party hands out a file only once a message names it, and what was
//! asked for too early is not asked for again for a while. So a file is
//! fetched only when a message that was delivered names it
//! ([`preview_files`]). The image of a message on its way has its frame
//! already: the picture follows as soon as the message is delivered. The
//! image of a message that was not sent is a file card, because nothing is
//! on its way to a frame.

use std::collections::{BTreeMap, BTreeSet};

use parties_core::{Delivery as Sent, PictureHash};
use parties_proto::v2;

use super::super::super::limits::{MAX_PREVIEW_FILE_BYTES, MAX_SHOWN_PREVIEWS};
use super::super::super::source::{ChatData, PartyData, Sources};
use super::super::super::text;
use super::super::super::view::ViewState;
use super::{download_of, transfer_state};
use crate::model::{Attachment, FileKind, Transfer};

/// The media types whose files the window shows as pictures: the ones a
/// server finds in the content of a file, and the ones the window can
/// decode. What the file really is, is read from its bytes once they are
/// here.
const PREVIEW_MEDIA_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/// The hash a file of a message is known by when the window may show it
/// as a picture: it says it is an image of a kind the window decodes, it
/// is not longer than the window fetches by itself, and its record names
/// a file. What the server says about the file decides only whether it is
/// fetched; what it is, is read from its bytes.
pub(in crate::live) fn preview_candidate(attachment: &v2::Attachment) -> Option<PictureHash> {
    let image = PREVIEW_MEDIA_TYPES.contains(&attachment.media_type.as_str());
    let fits = attachment.size != 0 && attachment.size <= MAX_PREVIEW_FILE_BYTES;
    (image && fits && attachment.id != 0)
        .then(|| PictureHash::from_slice(&attachment.sha512))
        .flatten()
}

/// Which images of a party the window shows as pictures: all of them, by
/// themselves, as "Show images in chat" has it, or only the ones the user
/// asked for.
#[derive(Clone, Copy, Debug)]
pub(in crate::live) struct ImagePolicy<'a> {
    /// The setting is on: an image is fetched and shown without being
    /// asked for.
    pub by_themselves: bool,
    /// The party the chat is in.
    pub party: u64,
    /// What the user asked to see ([`ViewState::revealed`]).
    pub asked: &'a [(u64, PictureHash)],
}

impl<'a> ImagePolicy<'a> {
    /// The policy for the chats of `party`, from the setting and from what
    /// the user asked to see.
    pub fn of(sources: &Sources, view: &'a ViewState, party: u64) -> Self {
        Self {
            by_themselves: sources.client.settings.appearance.show_chat_images,
            party,
            asked: &view.revealed,
        }
    }

    /// Whether the image with this hash is shown as a picture.
    fn shows(&self, hash: &PictureHash) -> bool {
        self.by_themselves || self.asked.contains(&(self.party, *hash))
    }
}

/// The images of a chat that are drawn as pictures, newest first, each
/// file once: at most [`MAX_SHOWN_PREVIEWS`]. With each its record in the
/// newest message that was delivered, or `None` while only a message on
/// its way names the file.
fn drawn_files<'a>(
    chat: &'a ChatData,
    policy: &ImagePolicy<'_>,
) -> Vec<(PictureHash, Option<&'a v2::Attachment>)> {
    let images = || {
        chat.newest_first().flat_map(|row| {
            let image = |file| Some((&row.delivery, preview_candidate(file)?, file));
            row.attachments.iter().filter_map(image)
        })
    };
    let mut delivered = BTreeMap::new();
    for (_, hash, file) in images().filter(|(delivery, ..)| **delivery == Sent::Sent) {
        delivered.entry(hash).or_insert(file);
    }
    let mut seen = BTreeSet::new();
    images()
        .filter(|(delivery, ..)| !matches!(delivery, Sent::Failed(_)))
        .map(|(_, hash, _)| hash)
        .filter(|hash| policy.shows(hash) && seen.insert(*hash))
        .take(MAX_SHOWN_PREVIEWS)
        .map(|hash| (hash, delivered.get(&hash).copied()))
        .collect()
}

/// The images of a chat whose files are fetched, newest first, each file
/// once: those that are drawn as pictures and that a delivered message
/// names.
pub(in crate::live) fn preview_files<'a>(
    chat: &'a ChatData,
    policy: &ImagePolicy<'_>,
) -> Vec<(PictureHash, &'a v2::Attachment)> {
    drawn_files(chat, policy)
        .into_iter()
        .filter_map(|(hash, record)| Some((hash, record?)))
        .collect()
}

/// Which images of a chat its rows draw as pictures.
pub(super) struct DrawnImages {
    /// The files, and whether a delivered message names each.
    files: BTreeMap<PictureHash, bool>,
    /// An image that is not drawn offers to be: images are not shown by
    /// themselves.
    offered: bool,
}

impl DrawnImages {
    pub fn of(chat: &ChatData, policy: &ImagePolicy<'_>) -> Self {
        Self {
            files: drawn_files(chat, policy)
                .into_iter()
                .map(|(hash, record)| (hash, record.is_some()))
                .collect(),
            offered: !policy.by_themselves,
        }
    }

    /// Whether a message with this delivery draws the image as a picture.
    /// One that was not sent only borrows the picture of one that was.
    fn draws(&self, hash: &PictureHash, delivery: &Sent) -> bool {
        self.files
            .get(hash)
            .is_some_and(|delivered| *delivered || !matches!(delivery, Sent::Failed(_)))
    }
}

/// A file of a message as the panel draws it: a picture when it is one of
/// the `images` that are drawn and its picture is there or on its way; a
/// file card otherwise. Where images are not shown by themselves, the card
/// of one that could be fetched offers to show it.
pub(super) fn attachment_row(
    data: &PartyData,
    attachment: &v2::Attachment,
    delivery: &Sent,
    images: &DrawnImages,
) -> Attachment {
    let id = attachment.id;
    let name = attachment.name.clone();
    let size = text::size(attachment.size);
    let download = download_of(data, id).map_or(Transfer::Idle, transfer_state);
    let candidate = preview_candidate(attachment);
    let picture = candidate
        .filter(|hash| images.draws(hash, delivery))
        .map(|hash| data.previews.get(&hash));
    match picture {
        // On its way: the frame is there, so that nothing moves when the
        // picture arrives.
        Some(None) => Attachment::Image {
            id,
            name,
            size,
            picture: None,
            download,
        },
        Some(Some(Some(picture))) => Attachment::Image {
            id,
            name,
            size,
            picture: Some(picture.clone()),
            download,
        },
        // No image, too long, too old, not asked for, not sent, or not
        // what it said it was.
        None | Some(Some(None)) => Attachment::File {
            id,
            // What the party found in the file, before its name.
            kind: FileKind::of(&name, &attachment.media_type),
            name,
            size,
            download,
            // One that was asked for and turned out to be no picture is
            // not offered again, and one the party does not have cannot
            // be fetched.
            can_show: images.offered
                && *delivery == Sent::Sent
                && candidate.is_some()
                && picture.is_none(),
        },
    }
}
