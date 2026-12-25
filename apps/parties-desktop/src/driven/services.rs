//! What the client asks of the system, as [`Driven`] answers it: kept, and
//! nothing done.

use std::path::{Path, PathBuf};

use super::{Dialog, Driven, remember};
use crate::services::{
    Browser, Clipboard, FileDialogs, FileManager, Notification, Notifier, ServiceError,
};

impl Clipboard for Driven {
    fn set_text(&self, text: &str) -> Result<(), ServiceError> {
        let mut record = self.record();
        record.clipboard = Some(text.to_owned());
        record.copies = record.copies.saturating_add(1);
        Ok(())
    }
}

impl FileDialogs for Driven {
    fn open_key_file(&self) -> Option<PathBuf> {
        self.ask(Dialog::OpenKeyFile, None).into_iter().next()
    }

    fn save_recovery_phrase(&self, suggested: &str) -> Option<PathBuf> {
        self.ask(Dialog::SaveRecoveryPhrase, Some(suggested))
            .into_iter()
            .next()
    }

    fn open_picture(&self) -> Option<PathBuf> {
        self.ask(Dialog::OpenPicture, None).into_iter().next()
    }

    fn open_attachments(&self) -> Vec<PathBuf> {
        self.ask(Dialog::OpenAttachments, None)
    }

    fn save_download(&self, suggested: &str) -> Option<PathBuf> {
        self.ask(Dialog::SaveDownload, Some(suggested))
            .into_iter()
            .next()
    }
}

impl FileManager for Driven {
    fn open_folder(&self, path: &Path) -> Result<(), ServiceError> {
        remember(&mut self.record().folders, path.to_path_buf());
        Ok(())
    }
}

impl Browser for Driven {
    fn open(&self, address: &str) -> Result<(), ServiceError> {
        remember(&mut self.record().links, address.to_owned());
        Ok(())
    }
}

impl Notifier for Driven {
    fn notify(&self, notification: &Notification) -> Result<(), ServiceError> {
        remember(&mut self.record().notifications, notification.clone());
        Ok(())
    }
}
