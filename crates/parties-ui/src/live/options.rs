//! What a host gives a live core and asks of it.

use std::path::PathBuf;
use std::sync::Arc;

use super::{authenticator, updates, video};
use crate::Command;
#[cfg(doc)]
use crate::live::LiveCore;
use crate::view_model::Abilities;
#[cfg(doc)]
use crate::view_model::ShellModel;

/// Which thread gives the view model its state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ApplyOn {
    /// The driver, on a thread of the runtime, as soon as something
    /// changed. lurq wakes the window by itself.
    #[default]
    Driver,
    /// The window's thread, in [`LiveCore::pump`]. The driver only calls
    /// [`LiveOptions::wake`].
    Pump,
}

/// What a host is told after every turn.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Puts a text on the clipboard.
pub type Clipboard = Arc<dyn Fn(&str) + Send + Sync>;

/// Makes the window fill the screen it is on (`true`), or brings it back
/// to the place, the size and the state it had (`false`).
pub type FullScreen = Arc<dyn Fn(bool) + Send + Sync>;

/// Is shown every command of the user before it is routed, on the thread
/// it was sent from (the window's). It changes nothing of the command.
pub type Observer = Arc<dyn Fn(&Command) + Send + Sync>;

/// What the core asks the shell's file dialogs for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileRequest {
    /// Files to attach to the message being written: any number.
    Attach,
    /// One picture, to become the user's profile picture.
    Picture,
    /// Where to save a file of a message. `name` is the name the file has
    /// in the party: text of another member, a suggestion for the dialog
    /// to show and nothing to build a path from.
    Save { name: String },
}

/// Asks the user for files, as a file dialog does, and returns the paths
/// they chose: none when they chose nothing. It is called on a thread that
/// may block for as long as the dialog is open.
pub type ChooseFiles = Arc<dyn Fn(&FileRequest) -> Vec<PathBuf> + Send + Sync>;

/// How a live core is set up.
#[derive(Clone, Default)]
pub struct LiveOptions {
    /// Which thread gives the view model its state.
    pub apply: ApplyOn,
    /// Called after every turn, from the thread the turn ran on. With
    /// [`ApplyOn::Pump`] it must make the window's thread call
    /// [`LiveCore::pump`].
    pub wake: Option<Wake>,
    /// Puts a text on the clipboard. The engine's platform has no clipboard
    /// yet; without this the "copy" commands do nothing.
    pub clipboard: Option<Clipboard>,
    /// Sees every command of the user before it is routed. It is how the
    /// shell answers the commands that are its own to carry out: the file
    /// dialogs, the logs folder, the capture of a shortcut, the switch
    /// that starts the client with the system. What it has to say
    /// afterwards it says with [`LiveCore::notice`].
    pub observe: Option<Observer>,
    /// Asks the user for files. The engine's platform has no file dialogs
    /// yet; without this nothing can be attached, saved or chosen as a
    /// picture, and the phone offers none of it
    /// ([`ShellModel::picks_files`]).
    pub files: Option<ChooseFiles>,
    /// Whether the shell shows what happens as notifications of the system.
    /// The core only tells the view of it, which offers no choices about
    /// them where there are none ([`ShellModel::notifies`]).
    pub notifies: bool,
    /// Told when the stream on show is to fill the screen, and when it is
    /// to go back into the window: by the user (the button of the stream,
    /// Escape), or because the stream ended, the user was moved, the room
    /// was left. Only when that changed, never twice the same. The window
    /// on the screen is the shell's; the view model already draws the
    /// stream alone ([`ShellModel::stream_fullscreen`]). Called inside a
    /// turn, from whichever thread ran it: it must not wait, and must not
    /// send a command. Without it the stream fills the window, at the
    /// size the window has.
    pub full_screen: Option<FullScreen>,
    /// The updater of the shell, in a client that has one
    /// ([`LiveCore::set_updater`]).
    pub updater: Option<Arc<dyn updates::Updater>>,
    /// The languages the system asks for, as tags ("de-AT"), best first:
    /// what the window is shown in until the user chooses another. With
    /// none it is English.
    pub languages: Vec<String>,
    /// The passkeys and the security keys of the system
    /// ([`authenticator`]). Without it a key cannot be kept in a passkey
    /// or on a hardware key, and the dialog that is asked for one says
    /// that this build has no way to.
    pub authenticator: Option<Arc<dyn authenticator::Authenticator>>,
    /// Hands the toolkit the textures of a hardware decoder that leaves
    /// its pictures on the graphics card ([`video`]). It takes raw
    /// handles, so it belongs to a host that may be `unsafe`. The default
    /// has watched streams come in memory.
    pub card: video::CardOpener,
}

impl LiveOptions {
    /// What a view may offer with them.
    pub(super) const fn abilities(&self) -> Abilities {
        Abilities {
            copies_texts: self.clipboard.is_some(),
            picks_files: self.files.is_some(),
            notifies: self.notifies,
        }
    }
}

impl core::fmt::Debug for LiveOptions {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LiveOptions")
            .field("apply", &self.apply)
            .field("wake", &self.wake.is_some())
            .field("clipboard", &self.clipboard.is_some())
            .field("observe", &self.observe.is_some())
            .field("files", &self.files.is_some())
            .field("notifies", &self.notifies)
            .field("full_screen", &self.full_screen.is_some())
            .field("updater", &self.updater.is_some())
            .field("authenticator", &self.authenticator.is_some())
            .field("card", &self.card)
            .finish()
    }
}
