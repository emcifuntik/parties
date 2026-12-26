//! Files for the message being written: from the paperclip and from a
//! paste. Both end the same way; what differs is where the files come from.

use std::path::PathBuf;

use parties_core::{NewUpload, TransferError, TransferStatus};

use super::super::effect::{Attached, ChatCall, ChatKey, Effect, NotAttached};
use super::super::project::why_not_attach;
use super::super::source::{ChatData, PartyData, SessionSource, Sources};
use super::super::text;
use super::super::view::ViewState;
use super::chat::{call, shown};
use crate::commands::Command;
use crate::l10n::sentences;
use crate::model::{Chat, Pasted};
use crate::msg;

/// Attaches what `command` is about to the message being written in
/// `chat`: what the user chooses in the dialog of the shell, or what was
/// pasted. A message with as many files as it takes says so, and so does a
/// channel the user may attach nothing in; nothing is asked for then. While
/// the files of an earlier choice are on their way, for whatever chat, nobody
/// is asked for more, and nothing is said, since the button is off: a phone
/// gets one choice after the other.
pub(super) fn route(
    view: &mut ViewState,
    chat: ChatKey,
    (data, window): (&PartyData, &ChatData),
    command: Command,
    now_ms: i64,
) -> Vec<Effect> {
    if command == Command::AttachFile && view.files_coming.is_some() {
        return Vec::new();
    }
    if let Some(why) = why_not_attach(data, chat.channel, now_ms) {
        view.failed(sentences(msg::the_file_not_attached(), why), now_ms);
        return Vec::new();
    }
    let taken = window.uploads.len() + view.attaching.places();
    let room = Chat::MAX_UPLOADS.saturating_sub(taken);
    if room == 0 {
        view.failed(msg::chat_error_attachments(), now_ms);
        return Vec::new();
    }
    let attach = match command {
        Command::AttachPasted(Pasted::Files(files)) => {
            let places = files.len().min(room);
            ChatCall::AttachFiles {
                number: view.attaching.begin(files_name(&files, places), places),
                files,
                room,
            }
        }
        Command::AttachPasted(Pasted::Picture(picture)) => {
            let name = picture_name(now_ms);
            ChatCall::AttachPicture {
                number: view.attaching.begin(name.clone(), 1),
                name,
                picture,
            }
        }
        Command::AttachPasted(Pasted::PictureTooLarge) => {
            view.failed(
                sentences(
                    msg::the_file_not_attached(),
                    msg::pasted_picture_too_large(),
                ),
                now_ms,
            );
            return Vec::new();
        }
        _ => ChatCall::Attach { room },
    };
    vec![call(chat, attach)]
}

/// The files the user chose in the dialog that was opened for `chat`: they
/// are attached as pasted ones are. No files when it was closed.
pub(super) fn chosen(
    view: &mut ViewState,
    sources: &Sources,
    chat: ChatKey,
    files: Vec<PathBuf>,
    now_ms: i64,
) -> Vec<Effect> {
    if files.is_empty() {
        return Vec::new();
    }
    match shown(view, sources) {
        Some((now, session, Some(window))) if now == chat => {
            let command = Command::AttachPasted(Pasted::Files(files));
            route(view, chat, (&session.data, window), command, now_ms)
        }
        // The window went to another chat while the dialog was open.
        _ => {
            let left = NotAttached::Refused(TransferError::NotOpen);
            not_attached(view, vec![left], now_ms);
            Vec::new()
        }
    }
}

/// Takes a file off the message being written: an upload is cancelled, and
/// what is no upload yet does not become one.
pub(super) fn remove(
    view: &mut ViewState,
    (chat, window): (ChatKey, &ChatData),
    upload: u64,
) -> Vec<Effect> {
    if !view.attaching.end(upload) && window.uploads.contains(&upload) {
        vec![call(chat, ChatCall::CancelTransfer(upload))]
    } else {
        Vec::new()
    }
}

/// Whether every file of the message being written is at the party: a
/// message does not go out before its files, nor without one that is no
/// upload yet.
pub(super) fn all_there(view: &ViewState, data: &PartyData, window: &ChatData) -> bool {
    view.attaching.is_empty()
        && window.uploads.iter().all(|id| {
            data.transfers
                .get(id)
                .is_some_and(|transfer| transfer.status == TransferStatus::Done)
        })
}

/// A row of what is being attached ended: what became uploads is in the
/// chat by now, and why something did not is said. When the chip of the row
/// was taken off in the last moment, its uploads are not wanted. In a chat
/// that was left they stay, as every upload of a draft does.
pub(super) fn ended(
    view: &mut ViewState,
    chat: ChatKey,
    ended: Attached,
    now_ms: i64,
) -> Vec<Effect> {
    not_attached(view, ended.refused, now_ms);
    let on_show = view.chat_seen.is_some_and(|seen| seen.chat == chat);
    if view.attaching.end(ended.number) || !on_show {
        return Vec::new();
    }
    let cancel = |id| call(chat, ChatCall::CancelTransfer(id));
    ended.uploads.into_iter().map(cancel).collect()
}

/// A lost connection ends what is no upload yet, and the user is told: a
/// share of the network that went with it may never answer.
pub(super) fn connection_changed(
    view: &mut ViewState,
    before: Option<&SessionSource>,
    after: &SessionSource,
    now_ms: i64,
) {
    let was_there = before.is_some_and(|old| old.data.connection.is_connected());
    if was_there && !after.data.connection.is_connected() && !view.attaching.is_empty() {
        view.attaching.clear();
        let lost = NotAttached::Refused(TransferError::Disconnected);
        not_attached(view, vec![lost], now_ms);
    }
}

/// What the chip of `files` says until they are uploads: the name of the
/// file, or how many there are, `places` at most.
fn files_name(files: &[PathBuf], places: usize) -> String {
    match files {
        [file] => NewUpload::file(file.clone()).name,
        _ => msg::chat_files(places),
    }
}

/// The name of a pasted picture, which says when it was pasted: "Screenshot
/// 2026-12-23 at 23.41.07.png". No system refuses it as the name of a file.
fn picture_name(now_ms: i64) -> String {
    let (year, month, day) = text::local_date(now_ms);
    let (hour, minute, second) = text::local_time(now_ms);
    msg::pasted_picture_name(
        &format!("{year:04}-{month:02}-{day:02}"),
        &format!("{hour:02}.{minute:02}.{second:02}"),
    )
}

/// Says why something was not attached, one notice for each reason.
fn not_attached(view: &mut ViewState, reasons: Vec<NotAttached>, now_ms: i64) {
    for reason in reasons {
        let why = match reason {
            NotAttached::NoRoom => {
                view.failed(msg::chat_error_attachments(), now_ms);
                continue;
            }
            NotAttached::NoFile => msg::attach_no_file().to_owned(),
            NotAttached::Unreadable => msg::transfer_io().to_owned(),
            NotAttached::Picture => msg::pasted_picture_unusable().to_owned(),
            NotAttached::Refused(error) => text::transfer_error_text(&error),
        };
        view.failed(sentences(msg::the_file_not_attached(), &why), now_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::picture_name;

    #[test]
    fn a_pasted_picture_is_named_by_when_it_was_pasted() {
        // 2026-03-14 09:05:07 UTC: the tests have no other time zone.
        let morning = 1_773_446_400_000 + ((9 * 60 + 5) * 60 + 7) * 1000;
        let name = picture_name(morning + 999);
        assert_eq!(name, "Screenshot 2026-03-14 at 09.05.07.png");
        assert_ne!(picture_name(morning + 1000), name);
    }
}
