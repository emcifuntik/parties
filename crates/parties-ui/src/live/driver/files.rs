//! The files the shell asks the user about: what they attach to a message, their
//! own picture, and where a file of a message is saved.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parties_core::{NewUpload, SessionHandle, TransferId, TransferStatus};
use parties_proto::v2;

use super::super::effect::{ChatDone, ChatKey, Outcome};
use super::super::files::{FileRequest, files_left_out};
use super::super::picture;
use super::{Input, Shared};
use crate::model::FileKind;
use crate::view_model::ShellModel;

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

/// The files one question of the shell brings for a message. The window hears
/// that they were chosen when the shell says so, and that nothing is on its way
/// any more when this goes: whatever came of them, also when the shell panicked
/// or the session is closed.
struct ComingFiles {
    shared: Arc<Shared>,
    model: ShellModel,
    chat: ChatKey,
    /// The window was told of them. A question that ends without a choice says
    /// nothing, also not of the files of another one.
    were_chosen: AtomicBool,
}

impl ComingFiles {
    fn are_chosen(&self) {
        if !self.were_chosen.swap(true, Ordering::AcqRel) {
            self.tell(ChatDone::FilesChosen);
        }
    }

    fn tell(&self, done: ChatDone) {
        let chat = self.chat;
        let outcome = Outcome::Chat { chat, done };
        self.shared.background(&self.model, Input::Outcome(outcome));
    }
}

impl Drop for ComingFiles {
    fn drop(&mut self) {
        if *self.were_chosen.get_mut() {
            // Their rows first: there is no moment without the one and the
            // other.
            self.shared.refresh_sessions(&self.model);
            self.tell(ChatDone::FilesHere);
        }
    }
}

impl Shared {
    /// Asks the shell for files, which says with `chosen` when they are on
    /// their way. The shell may show a dialog and block for as long as the user
    /// takes: it is called on the blocking pool. `None` when the shell gave the
    /// core no way to ask.
    async fn ask_files(
        &self,
        request: FileRequest,
        chosen: impl Fn() + Send + 'static,
    ) -> Option<Vec<PathBuf>> {
        let files = self.options.files.clone()?;
        tokio::task::spawn_blocking(move || files(&request, &chosen))
            .await
            .ok()
    }

    /// Adds the files the user chooses to the message being written, which
    /// takes `room` more.
    pub(super) async fn attach(
        self: &Arc<Self>,
        model: &ShellModel,
        chat: ChatKey,
        session: &SessionHandle,
        room: usize,
    ) -> Option<Outcome> {
        // It goes once the files have their rows: those take its place.
        let coming = Arc::new(ComingFiles {
            shared: Arc::clone(self),
            model: model.clone(),
            chat,
            were_chosen: AtomicBool::new(false),
        });
        let chosen = {
            let coming = Arc::clone(&coming);
            move || coming.are_chosen()
        };
        // No path is made here: every one is the user's choice.
        let request = FileRequest::Attach { room };
        let paths = self.ask_files(request, chosen).await?;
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

    /// Asks for the picture of the user, which is no file of a message: no chat
    /// waits for it.
    pub(super) async fn choose_picture(&self) -> Option<Outcome> {
        let files = self.options.files.clone()?;
        // The shell's dialog and the read of the file both block.
        let chosen = tokio::task::spawn_blocking(move || {
            match files(&FileRequest::Picture, &|| {}).into_iter().next() {
                Some(path) => picture::read(&path).map(Some),
                None => Ok(None),
            }
        })
        .await
        .ok()?;
        Some(Outcome::PictureChosen(chosen))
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
        let paths = self.ask_files(request, || {}).await?;
        let path = paths.into_iter().next()?;
        if let Some(id) = again {
            session.cancel_transfer(id).await;
        }
        let refusal = session.download(attachment, path).await.err();
        refusal.map(|error| refused(chat, false, error))
    }
}
