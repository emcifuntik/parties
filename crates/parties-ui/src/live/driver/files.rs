//! The files of a chat that the shell is asked about: what the user attaches
//! to a message, and where a file of a message is saved.

use std::path::PathBuf;
use std::sync::Arc;

use parties_core::{NewUpload, SessionHandle, TransferId, TransferStatus};
use parties_proto::v2;

use super::super::effect::{ChatDone, ChatKey, Outcome};
use super::super::files::{FileRequest, files_left_out};
use super::Shared;
use crate::model::FileKind;

/// The engine's id of the transfer the window knows by `number`.
pub(super) fn transfer_of(session: &SessionHandle, number: u64) -> Option<TransferId> {
    let state = session.state();
    state.transfers.ids().find(|id| id.get() == number)
}

/// Where the download `id` was to go that failed: what it got is still
/// there. One that is whole is no try to go on with: the user wants the file
/// a second time.
fn failed_at(session: &SessionHandle, id: TransferId) -> Option<PathBuf> {
    let state = session.state();
    let transfer = state.transfers.get(id)?;
    match transfer.status {
        TransferStatus::Failed(_) => transfer.path.clone(),
        _ => None,
    }
}

fn refused(chat: ChatKey, upload: bool, error: parties_core::TransferError) -> Outcome {
    Outcome::Chat {
        chat,
        done: ChatDone::FileRefused { upload, error },
    }
}

impl Shared {
    /// Asks the shell for files. The shell may show a dialog and block for
    /// as long as the user takes: it is called on the blocking pool.
    /// `None` when the shell gave the core no way to ask.
    async fn ask_files(&self, request: FileRequest) -> Option<Vec<PathBuf>> {
        let files = self.options.files.clone()?;
        tokio::task::spawn_blocking(move || files(&request))
            .await
            .ok()
    }

    /// Adds the files the user chooses to the message being written, which
    /// takes `room` more.
    pub(super) async fn attach(
        self: &Arc<Self>,
        chat: ChatKey,
        session: &SessionHandle,
        room: usize,
    ) -> Option<Outcome> {
        // No path is made here: every one is the user's choice.
        let paths = self.ask_files(FileRequest::Attach { room }).await?;
        let too_many = paths.len() > room;
        let mut refusal = None;
        // The uploads whose file is called an image: each gets a small copy
        // for its chip. What a file is, is read from its bytes when the copy
        // is made.
        let mut pictured = Vec::new();
        for path in paths.into_iter().take(room) {
            let upload = NewUpload::file(path.clone());
            let image = FileKind::of(&upload.name, "") == FileKind::Image;
            match session.upload(chat.channel, upload).await {
                Ok(id) if image => pictured.push((id.get(), path)),
                Ok(_) => {}
                Err(error) => refusal = Some(error),
            }
        }
        self.picture_uploads(chat.session, pictured);
        match refusal {
            Some(error) => Some(refused(chat, true, error)),
            None => too_many.then(|| Outcome::NotSaved(files_left_out(room))),
        }
    }

    /// Saves a file of a message where the shell says. `again` is the
    /// transfer of an earlier try, whose row goes.
    pub(super) async fn save_attachment(
        &self,
        chat: ChatKey,
        session: &SessionHandle,
        attachment: &v2::Attachment,
        again: Option<u64>,
    ) -> Option<Outcome> {
        let again = again.and_then(|number| transfer_of(session, number));
        // The name an attachment has is shown to the shell as a suggestion
        // and nothing else: where the file goes is what the user chose there.
        let request = FileRequest::Save {
            name: attachment.name.clone(),
            earlier: again.and_then(|id| failed_at(session, id)),
        };
        let path = self.ask_files(request).await?.into_iter().next()?;
        if let Some(id) = again {
            session.cancel_transfer(id).await;
        }
        let refusal = session.download(attachment, path).await.err();
        refusal.map(|error| refused(chat, false, error))
    }
}
