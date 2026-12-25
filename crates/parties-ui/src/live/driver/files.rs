//! The files the shell asks the user about: what they attach to a message, their
//! own picture, and where a file of a message is saved. What becomes of files for
//! a message is in [`super::attach`].

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parties_core::{SessionHandle, TransferId, TransferStatus};
use parties_proto::v2;

use super::super::effect::{ChatDone, ChatKey, Outcome};
use super::super::files::FileRequest;
use super::super::picture;
use super::{Input, Shared};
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

    /// The files the user chooses for the message being written in `chat`,
    /// which takes `room` more. They are said to be here before nothing is on
    /// its way any more: their row takes the place of that.
    pub(super) async fn choose_for_message(
        self: &Arc<Self>,
        model: &ShellModel,
        chat: ChatKey,
        room: usize,
    ) {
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
        let request = FileRequest::Attach { room };
        if let Some(files) = self.ask_files(request, chosen).await {
            coming.tell(ChatDone::Chosen(files));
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
        refusal.map(|error| Outcome::Chat {
            chat,
            done: ChatDone::NotSaved(error),
        })
    }
}
