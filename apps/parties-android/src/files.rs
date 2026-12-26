//! The files of the phone: what the user attaches, their picture, and where a
//! file of a message is saved.
//!
//! The feed of the window asks on a thread that may block, and gets paths
//! ([`ChooseFiles`](parties_ui::live::ChooseFiles)). What is chosen is copied
//! first ([`crate::copies`]), and a download goes into a folder of the phone
//! without a question ([`Downloads`]). What came of it, where nothing
//! shows it, is a word to the user.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parties_phone::choices::Choices;
use parties_phone::downloads::Downloads;
use parties_phone::files::{FileService, Wanted, Words, file_not_saved, files_unread};
use parties_ui::live::{FileRequest, files_left_out};

use crate::copies::{Copies, NotCopied, Provider};
use crate::l10n::msg;

/// The one kind of address that is read. The answer of a choice comes from
/// another application, and `file:` could name what is only ours to read.
const ADDRESS: &str = "content://";

/// The folder of the downloads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    pub path: PathBuf,
    /// It is the one all applications share. The other one belongs to this
    /// application, and goes with it.
    pub shared: bool,
}

/// The files of the phone, as the system has them.
pub trait FilesOfPhone: Provider {
    /// Has the system ask the user for files. The answer comes to the
    /// [`Choices`] under `number`. Whether it was asked to; never waits.
    fn choose(&self, number: i32, wanted: Wanted) -> bool;

    /// The folder downloads go to; none while the storage is away.
    fn downloads(&self) -> Option<Folder>;
}

/// What the client needs for the files of a phone.
#[derive(Clone)]
pub struct Access {
    pub phone: Arc<dyn FilesOfPhone>,
    /// Where the answers of the system come.
    pub choices: Arc<Choices>,
    /// The directory of the copies, which is theirs alone.
    pub copies: PathBuf,
}

/// Answers what the feed of the window asks for.
pub struct Files {
    phone: Arc<dyn FilesOfPhone>,
    choices: Arc<Choices>,
    copies: Copies,
    downloads: Downloads,
    /// The user was told where the files go.
    said_where: AtomicBool,
}

impl Files {
    /// Deletes the copies an earlier run left.
    #[must_use]
    pub fn new(access: Access) -> Self {
        let Access {
            phone,
            choices,
            copies,
        } = access;
        Self {
            phone,
            choices,
            copies: Copies::empty(copies),
            downloads: Downloads::default(),
            said_where: AtomicBool::new(false),
        }
    }

    fn chosen(&self, wanted: Wanted, words: &Words, chosen: &dyn Fn()) -> Vec<PathBuf> {
        let ask = |number| self.phone.choose(number, wanted);
        let answer = self.choices.ask(ask, chosen);
        let Some(addresses) = answer else {
            words.say(true, msg::files_no_choice().to_owned());
            return Vec::new();
        };
        let most = wanted.most();
        let provider = Arc::clone(&self.phone) as Arc<dyn Provider>;
        let mut paths = Vec::new();
        let (mut unread, mut no_room) = (0_usize, false);
        for address in addresses.iter().take(most) {
            let copied = if address.starts_with(ADDRESS) {
                let has_ended = || self.choices.has_ended();
                self.copies.take(&provider, address, has_ended)
            } else {
                Err(NotCopied::Unreadable)
            };
            match copied {
                Ok(path) => paths.push(path),
                Err(NotCopied::Ended) => return Vec::new(),
                Err(NotCopied::NoRoom) => no_room = true,
                Err(error @ (NotCopied::Unreadable | NotCopied::Silent)) => {
                    tracing::warn!(%error, "a chosen file is left out");
                    unread += 1;
                }
            }
        }
        // The core sees only those that were copied, and has nothing to say.
        if matches!(wanted, Wanted::Files { .. }) && addresses.len() > most {
            words.say(true, files_left_out(most));
        }
        if unread > 0 {
            words.say(true, files_unread(unread));
        }
        if no_room {
            words.say(true, msg::files_no_room().to_owned());
        }
        paths
    }

    /// `earlier` is where a try went that failed.
    fn saved_as(&self, name: &str, earlier: Option<&Path>, words: &Words) -> Option<PathBuf> {
        let folder = self.phone.downloads();
        let place = folder.as_ref().and_then(|folder| {
            let path = self.downloads.path(&folder.path, name, earlier)?;
            Some((folder, path))
        });
        let Some((folder, path)) = place else {
            words.say(true, file_not_saved().to_owned());
            return None;
        };
        // Once in a run: the files are where the last ones went.
        if !self.said_where.swap(true, Ordering::Relaxed) {
            words.say(
                false,
                if folder.shared {
                    msg::files_go_to_downloads().to_owned()
                } else {
                    msg::files_go_to_own_folder().to_owned()
                },
            );
        }
        Some(path)
    }
}

impl FileService for Files {
    /// Blocks until the user has chosen and the files are copied, or the client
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
        self.choices.end();
    }
}

#[cfg(test)]
mod tests;
