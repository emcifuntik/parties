//! How far the files of the chat are that are being sent or saved.

use parties_core::{TransferKind, TransferStatus};

use super::super::super::effect::ChatKey;
use super::super::super::source::{ChatData, PartyData, TransferData};
use super::super::super::text;
use super::super::super::view::AttachingRows;
use super::super::party::PartyView;
use crate::model::{ChannelId, FileKind, FilesComing, Transfer, Upload};

/// How far a file is, as the window says it.
pub(super) fn transfer_state(transfer: &TransferData) -> Transfer {
    match &transfer.status {
        TransferStatus::Queued
        | TransferStatus::Preparing
        | TransferStatus::Waiting
        | TransferStatus::Active => Transfer::Running(transfer.percent()),
        TransferStatus::Done => Transfer::Done,
        TransferStatus::Failed(_) => Transfer::Failed,
    }
}

/// The download of an attachment, when one was asked for: the last one.
pub(in crate::live) fn download_of(data: &PartyData, attachment: u64) -> Option<&TransferData> {
    data.transfers.values().rev().find(|transfer| {
        transfer.kind
            == TransferKind::Download {
                attachment_id: attachment,
            }
    })
}

/// The files of the message being written: its uploads, and after them what
/// is on the way to being one, which holds the message back as well.
pub(in crate::live) fn uploads(
    data: &PartyData,
    chat: &ChatData,
    attaching: &AttachingRows,
) -> Vec<Upload> {
    let on_the_way = attaching
        .iter()
        .map(|row| Upload::named(row.number, &row.name, "", Transfer::Running(0)));
    chat.uploads
        .iter()
        .filter_map(|id| data.transfers.get(id))
        .map(|transfer| Upload {
            id: transfer.id,
            name: transfer.name.clone(),
            // An upload has no size until its file was read.
            size: if transfer.size == 0 {
                String::new()
            } else {
                text::size(transfer.size)
            },
            state: transfer_state(transfer),
            // By its name, and by what the party found in it once it has
            // the file.
            kind: FileKind::of(&transfer.name, &transfer.media_type),
            picture: data.upload_pictures.get(&transfer.id).cloned(),
        })
        .chain(on_the_way)
        .collect()
}

/// Whether files the user chose are on their way, seen from the chat of
/// `channel`. They stay those of the session they were chosen in: a party that
/// was left and joined again gets none of them.
pub(super) fn files_coming(party: &PartyView<'_>, channel: ChannelId) -> FilesComing {
    let here = ChatKey {
        session: party.session,
        party: party.party,
        channel: channel.0,
    };
    match party.view.files_coming {
        None => FilesComing::No,
        Some(chat) if chat == here => FilesComing::Here,
        Some(_) => FilesComing::Elsewhere,
    }
}
