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
//!
//! # The message in the viewer
//!
//! While the viewer is open it goes on over the images of the message it is
//! on, whatever became of their small copies and however many images came
//! after them ([`kept_in_view`]), and says itself what is wrong with one.
//! That is a list of its own ([`pictures_with`]): the rows of the chat
//! behind it are drawn as they are without a viewer, so that nothing moves
//! as it opens and closes.

use std::collections::{BTreeMap, BTreeSet};

use parties_core::{ChatMessage, Delivery as Sent, PictureHash};
use parties_proto::v2;

use super::super::super::limits::{MAX_PREVIEW_FILE_BYTES, MAX_SHOWN_PREVIEWS};
use super::super::super::source::{ChatData, PartyData, Sources};
use super::super::super::text;
use super::super::super::view::ViewState;
use super::transfers::{download_of, transfer_state};
use crate::model::{Attachment, FileKind, MessageId, PictureStep, Transfer};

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
    /// The attachment in the viewer: for the viewer the images of its
    /// message stay pictures.
    pub looked_at: Option<u64>,
}

impl<'a> ImagePolicy<'a> {
    /// The policy for the chats of `party`, from the setting and from what
    /// the user asked to see.
    pub fn of(sources: &Sources, view: &'a ViewState, party: u64) -> Self {
        Self {
            by_themselves: sources.client.settings.appearance.show_chat_images,
            party,
            asked: &view.revealed,
            looked_at: view.pictures.viewer.map(|viewer| viewer.attachment),
        }
    }

    /// Whether the image with this hash is shown as a picture.
    fn shows(&self, hash: &PictureHash) -> bool {
        self.by_themselves || self.asked.contains(&(self.party, *hash))
    }
}

/// An image of a message on show: how far its message is, the hash of its
/// file, and the record.
type ImageOf<'a> = (&'a Sent, PictureHash, &'a v2::Attachment);

fn images_of(row: &ChatMessage) -> impl Iterator<Item = ImageOf<'_>> {
    row.attachments
        .iter()
        .filter_map(|file| Some((&row.delivery, preview_candidate(file)?, file)))
}

/// The files of the images of a chat, each with its record in the newest
/// message that was delivered.
fn delivered(chat: &ChatData) -> BTreeMap<PictureHash, &v2::Attachment> {
    let mut files = BTreeMap::new();
    for (delivery, hash, file) in chat.newest_first().flat_map(images_of) {
        if *delivery == Sent::Sent {
            files.entry(hash).or_insert(file);
        }
    }
    files
}

/// The record a file of a message is asked for by: its own once its
/// message was delivered, and until then that of the same image in another
/// message that was. `None` when the party would not hand the file out.
fn handed_out<'a>(
    delivered: &BTreeMap<PictureHash, &'a v2::Attachment>,
    delivery: &Sent,
    file: &'a v2::Attachment,
) -> Option<&'a v2::Attachment> {
    if *delivery == Sent::Sent {
        return Some(file);
    }
    delivered.get(&preview_candidate(file)?).copied()
}

/// The record the file of an attachment on show is asked for by, to be
/// shown or saved ([`handed_out`]).
pub(in crate::live) fn delivered_file(chat: &ChatData, attachment: u64) -> Option<&v2::Attachment> {
    let row = message_of(chat, attachment)?;
    let file = row.attachments.iter().find(|file| file.id == attachment)?;
    handed_out(&delivered(chat), &row.delivery, file)
}

/// The images that stay pictures while the viewer is open: those of its
/// message, but for the ones the user has not asked to see.
fn kept_in_view<'a>(
    chat: &'a ChatData,
    policy: &ImagePolicy<'_>,
) -> impl Iterator<Item = ImageOf<'a>> {
    let row = policy.looked_at.and_then(|id| message_of(chat, id));
    row.into_iter()
        .flat_map(images_of)
        .filter(|(_, hash, file)| policy.shows(hash) || policy.looked_at == Some(file.id))
}

/// The message on show that has this attachment.
fn message_of(chat: &ChatData, attachment: u64) -> Option<&ChatMessage> {
    chat.newest_first()
        .find(|row| row.attachments.iter().any(|file| file.id == attachment))
}

/// The images of a chat that are drawn as pictures, newest first, each
/// file once: at most [`MAX_SHOWN_PREVIEWS`], and besides them those of the
/// message in the viewer.
fn drawn_files(chat: &ChatData, policy: &ImagePolicy<'_>) -> Vec<PictureHash> {
    let mut seen = BTreeSet::new();
    let mut files: Vec<PictureHash> = chat
        .newest_first()
        .flat_map(images_of)
        .filter(|(delivery, ..)| !matches!(delivery, Sent::Failed(_)))
        .map(|(_, hash, _)| hash)
        .filter(|hash| policy.shows(hash) && seen.insert(*hash))
        .take(MAX_SHOWN_PREVIEWS)
        .collect();
    for (_, hash, _) in kept_in_view(chat, policy) {
        if !files.contains(&hash) {
            files.push(hash);
        }
    }
    files
}

/// The images of a chat whose files are fetched, newest first, each file
/// once: those that are drawn as pictures and that a delivered message
/// names.
pub(in crate::live) fn preview_files<'a>(
    chat: &'a ChatData,
    policy: &ImagePolicy<'_>,
) -> Vec<(PictureHash, &'a v2::Attachment)> {
    let delivered = delivered(chat);
    drawn_files(chat, policy)
        .into_iter()
        .filter_map(|hash| Some((hash, *delivered.get(&hash)?)))
        .collect()
}

/// Which images of a chat are drawn as pictures.
pub(super) struct DrawnImages<'a> {
    files: BTreeSet<PictureHash>,
    /// The files a delivered message names.
    delivered: BTreeMap<PictureHash, &'a v2::Attachment>,
    /// An image that is not drawn offers to be: images are not shown by
    /// themselves.
    offered: bool,
    /// The attachments that stay pictures for the viewer.
    kept: BTreeSet<u64>,
}

impl<'a> DrawnImages<'a> {
    /// For the rows of the chat, which know nothing of the viewer.
    pub fn in_rows(chat: &'a ChatData, policy: &ImagePolicy<'_>) -> Self {
        let policy = ImagePolicy {
            looked_at: None,
            ..*policy
        };
        Self::of(chat, &policy)
    }

    fn of(chat: &'a ChatData, policy: &ImagePolicy<'_>) -> Self {
        Self {
            files: drawn_files(chat, policy).into_iter().collect(),
            delivered: delivered(chat),
            offered: !policy.by_themselves,
            kept: kept_in_view(chat, policy)
                .map(|(_, _, file)| file.id)
                .collect(),
        }
    }

    /// Whether a message with this delivery draws the image as a picture.
    /// One that was not sent only borrows the picture of one that was.
    fn draws(&self, hash: &PictureHash, delivery: &Sent) -> bool {
        self.files.contains(hash)
            && (self.delivered.contains_key(hash) || !matches!(delivery, Sent::Failed(_)))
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
    images: &DrawnImages<'_>,
) -> Attachment {
    let id = attachment.id;
    let name = attachment.name.clone();
    let size = text::size(attachment.size);
    // It is saved by the record it is asked for by.
    let saved_by = handed_out(&images.delivered, delivery, attachment).map_or(id, |file| file.id);
    let download = download_of(data, saved_by).map_or(Transfer::Idle, transfer_state);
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
        Some(Some(copy)) if copy.is_some() || images.kept.contains(&id) => Attachment::Image {
            id,
            name,
            size,
            picture: copy.clone(),
            download,
        },
        // No image, too long, too old, not asked for, not sent, or not
        // what it said it was.
        None | Some(Some(_)) => Attachment::File {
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

/// The message on show that has this attachment, and its files that are
/// pictures, in its order: what its row draws as one, and while the viewer
/// is on the message the files that are kept for it.
pub(super) fn pictures_with(
    data: &PartyData,
    chat: &ChatData,
    policy: &ImagePolicy<'_>,
    attachment: u64,
) -> Option<(MessageId, Vec<Attachment>)> {
    let row = message_of(chat, attachment)?;
    let images = DrawnImages::of(chat, policy);
    let pictures = row
        .attachments
        .iter()
        .map(|file| attachment_row(data, file, &row.delivery, &images))
        .filter(|file| matches!(file, Attachment::Image { .. }))
        .collect();
    Some((MessageId(row.key.get()), pictures))
}

/// Whether an attachment on show is a picture ([`pictures_with`]).
pub(in crate::live) fn is_picture(
    data: &PartyData,
    chat: &ChatData,
    policy: &ImagePolicy<'_>,
    attachment: u64,
) -> bool {
    pictures_with(data, chat, policy, attachment)
        .is_some_and(|(_, pictures)| pictures.iter().any(|file| file.id() == attachment))
}

/// The picture before or after `attachment` in the message that has it
/// ([`pictures_with`]).
pub(in crate::live) fn picture_beside(
    data: &PartyData,
    chat: &ChatData,
    policy: &ImagePolicy<'_>,
    attachment: u64,
    step: PictureStep,
) -> Option<u64> {
    let (_, pictures) = pictures_with(data, chat, policy, attachment)?;
    let pictures: Vec<u64> = pictures.iter().map(Attachment::id).collect();
    step.from(attachment, &pictures)
}
