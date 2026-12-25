//! The files of the phone: what the user attaches, their picture, and where a
//! file of a message is saved.
//!
//! The feed of the window asks on a thread that may block, and gets paths
//! ([`ChooseFiles`](parties_ui::live::ChooseFiles)). What the pickers of iOS
//! hand over ([`crate::question`]) lies in the temporary folder of the
//! application ([`Temporary`]), and a photo is made ready there before it is
//! sent ([`crate::photos`]). A download
//! goes without a question into the folder of the application that Files shows.
//! What came of it, where nothing shows it, is a word to the user.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parties_phone::choices::Choices;
use parties_phone::downloads::Downloads;
use parties_phone::files::{FileService, Wanted, Words, file_not_saved, files_unread};
use parties_ui::live::{FileRequest, files_left_out};

use crate::l10n::msg;
use crate::photos::{Care, Images, Kind, prepared};
use crate::temporary::Temporary;

/// What came of a question to the user. The default is a choice of nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Chosen {
    /// In the order the user chose them.
    pub files: Vec<ChosenFile>,
    /// How many more they chose, which did not come.
    pub missing: usize,
}

/// A file the user chose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChosenFile {
    /// The copy of it that is ours.
    pub path: PathBuf,
    pub kind: Kind,
}

/// The pickers of the system.
pub trait Pickers: Send + Sync {
    /// Has the system ask the user. The answer comes to the [`Choices`] under
    /// `number`, also when the system cannot ask. Never waits.
    fn open(&self, number: i32, wanted: Wanted);
}

/// What the client needs for the files of the phone.
pub struct Access {
    pub pickers: Arc<dyn Pickers>,
    /// Where the answers of the pickers come.
    pub choices: Arc<Choices<Chosen>>,
    pub images: Arc<dyn Images>,
    pub temporary: Arc<Temporary>,
    /// The folder downloads go to; none if iOS named none.
    pub documents: Option<PathBuf>,
}

/// Answers what the feed of the window asks for.
pub struct Files {
    access: Access,
    downloads: Downloads,
    /// The user was told where the files go.
    said_where: AtomicBool,
}

impl Files {
    #[must_use]
    pub fn new(access: Access) -> Self {
        Self {
            access,
            downloads: Downloads::default(),
            said_where: AtomicBool::new(false),
        }
    }

    /// The files the user chooses, each ready to be sent. `is_made` hears that
    /// they chose some.
    fn chosen(&self, wanted: Wanted, words: &Words, is_made: &dyn Fn()) -> Vec<PathBuf> {
        let Access {
            pickers,
            choices,
            temporary,
            ..
        } = &self.access;
        let ask = |number| {
            pickers.open(number, wanted);
            true
        };
        let answer = choices.ask(ask, is_made);
        let Some(chosen) = answer else {
            words.say(true, msg::files_no_choice().to_owned());
            return Vec::new();
        };
        let Chosen {
            files,
            missing: mut unread,
        } = chosen;
        let most = wanted.most();
        let mut paths = Vec::new();
        for file in files.iter().take(most) {
            if choices.has_ended() {
                return Vec::new();
            }
            match self.ready(wanted, file) {
                Some(path) => paths.push(path),
                None => unread += 1,
            }
        }
        // The picker of files knows no limit. The core sees only the ones that
        // are left, and has nothing to say.
        if files.len() > most {
            for file in &files[most..] {
                temporary.forget(&file.path);
            }
            words.say(true, files_left_out(most));
        }
        if unread > 0 {
            words.say(true, files_unread(unread));
        }
        paths
    }

    /// The file to send for a chosen one. The chosen one goes when another was
    /// made of it, and when there is none.
    fn ready(&self, wanted: Wanted, file: &ChosenFile) -> Option<PathBuf> {
        let Access {
            images, temporary, ..
        } = &self.access;
        let ChosenFile { path, kind } = file;
        let care = Care::of(wanted, *kind);
        let ready = prepared(images.as_ref(), temporary, care, path);
        if let Err(error) = &ready {
            tracing::warn!(%error, "a chosen file is left out");
        }
        let ready = ready.ok();
        if ready.as_ref() != Some(path) {
            temporary.forget(path);
        }
        ready
    }

    /// `earlier` is where a try went that failed.
    fn saved_as(&self, name: &str, earlier: Option<&Path>, words: &Words) -> Option<PathBuf> {
        let folder = self.access.documents.as_deref();
        let path = folder.and_then(|folder| self.downloads.path(folder, name, earlier));
        let (failed, says) = match path {
            None => (true, file_not_saved()),
            // Once in a run: the files are where the last ones went.
            Some(_) if self.said_where.swap(true, Ordering::Relaxed) => return path,
            Some(_) => (false, msg::files_go_to_own_folder()),
        };
        words.say(failed, says.to_owned());
        path
    }
}

impl FileService for Files {
    /// Blocks until the user has chosen and the photos are ready, or the client
    /// ends.
    fn paths(&self, request: &FileRequest, words: &Words, chosen: &dyn Fn()) -> Vec<PathBuf> {
        match request {
            FileRequest::Attach { room } => {
                self.chosen(Wanted::Files { most: *room }, words, chosen)
            }
            FileRequest::Picture => self.chosen(Wanted::Picture, words, chosen),
            FileRequest::Save { name, earlier } => {
                Vec::from_iter(self.saved_as(name, earlier.as_deref(), words))
            }
        }
    }

    fn end(&self) {
        self.access.choices.end();
    }
}

#[cfg(test)]
mod tests;
