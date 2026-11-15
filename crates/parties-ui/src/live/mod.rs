//! The client core behind the window: it feeds a [`ShellModel`] from a
//! `parties_core::Engine` and turns the user's [`Command`]s into requests.
//!
//! [`crate::fixtures::FixtureCore`] answers every command by editing the
//! state in memory. This module answers them with the engine: the data is
//! the engine's, and so is whether a request succeeds. What only the window
//! decides (what opens, what closes, which dialog asks) is the same as with
//! the fixture.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`view`] | [`ViewState`]: what only the window knows. Plain data |
//! | [`source`] | [`Sources`]: the rows of the client database, the state of each session and the audio of the engine, as plain values |
//! | [`mod@project`] | [`project()`]: from the sources and the view state to a [`ShellState`]. Pure |
//! | [`mod@route`] | [`route()`]: from a command to a changed view state and [`Effect`]s; [`settle`]: from the [`Outcome`] of an effect to a changed view state. Pure |
//! | [`effect`] | [`Effect`] and [`Outcome`] |
//! | [`text`] | The sentences: [`text::request_error_text`], [`text::connect_error_text`], dates and spans |
//! | [`target`] | From the join dialog's text to a server to connect to |
//! | [`lists`] | The lists behind the fields: what each offers, and where a choice goes. Pure |
//! | `driver` | [`LiveCore`]: the part that waits. It runs effects and follows the engine |
//! | [`limits`] | Every bound |
//!
//! ```no_run
//! # async fn example(
//! #     engine: parties_core::Engine,
//! #     platform: std::sync::Arc<dyn parties_core::PlatformServices>,
//! # ) -> Result<(), Box<dyn std::error::Error>> {
//! use parties_ui::live::{LiveCore, LiveOptions};
//!
//! // On the runtime the engine runs on.
//! let core = LiveCore::start(engine, platform, LiveOptions::default()).await?;
//! let model = core.model();
//! # #[cfg(feature = "window")]
//! parties_ui::window::run(model);
//! core.stop().await;
//! # Ok(())
//! # }
//! ```
//!
//! # Threads
//!
//! A lurq `Signal` may be set from any thread: its value is behind a lock,
//! its observers are `Send + Sync`, and a write that makes a component
//! dirty off the event loop's thread wakes the loop through the window's
//! own waker (lurq 0.61: `core/signal.rs`, `app/ctx.rs` `BatchState` and
//! `mark_dirty_targets`, `app/window.rs` `off_loop_waker`,
//! `app/winit_shell.rs` the event-loop proxy). So the driver gives the view
//! model its state itself, on a runtime thread, and the window draws again
//! without being asked ([`ApplyOn::Driver`], the default).
//! [`LiveOptions::wake`] is called after every turn for a host that wants
//! to know, such as a test.
//!
//! One thing needs care: the toolkit writes some signals itself, on the
//! window's thread and without a command (the text of an input, a slider,
//! a popup that a press outside closes). Two rules keep those the user's:
//!
//! - A turn first takes what the toolkit changed since the last turn
//!   ([`ViewState::absorb`]), so the projection carries what the user
//!   typed.
//! - A turn that runs off the window's thread applies with
//!   [`ShellModel::apply_over`]: a signal of the toolkit is written only
//!   where the turn changed it on purpose (a draft that is cleared, a
//!   dialog that opens). Where the turn left it alone it is not written at
//!   all, so a keystroke that lands while the turn works stays. A turn of a
//!   command runs on the window's thread and applies with
//!   [`ShellModel::apply`].
//!
//! A slider has no command: what it holds is kept by the next turn,
//! whatever starts it, and by [`LiveCore::stop`]. The sensitivity, the
//! output volume and the volume of a member go to the engine; the bitrate
//! of a share goes to the client database.
//!
//! A host that wants every write of a signal on the window's thread starts
//! the core with [`ApplyOn::Pump`] and calls [`LiveCore::pump`] there
//! whenever `wake` fired.
//!
//! # Audio
//!
//! The Voice and audio page shows the engine's audio, not the rows of the
//! client database: the input mode, the sensitivity, the noise suppression
//! and the output volume are set of the engine
//! ([`Effect::SetAudio`]), which keeps them between runs itself. The
//! window does not write those rows as well. The same holds for the two
//! devices. How loud a member is, and whether they are muted for the user
//! alone, is set of the engine too, which holds it while the session
//! lasts: the client database has no row for it.
//!
//! What the window sets is shown as set at once. The engine is told by an
//! effect, a moment later; until the last such effect ran, a turn that
//! reads the engine's audio keeps what the window set
//! ([`AudioData::keeping_what_was_set`]) and takes from the engine only
//! what the engine alone knows: the devices there are, the ones that run,
//! what went wrong. The turn after the last effect takes the engine's word
//! for everything again, so a value the engine refused goes back.
//!
//! The input meter follows its page: the engine listens to the microphone
//! for it while the page is in view ([`Effect::SetMonitoring`]) and stops
//! when the page is left.
//!
//! The level of the microphone comes up to twenty times a second, and it
//! does not take a turn: nothing is read, nothing is projected, nothing is
//! compared. The task that follows the engine's levels writes the one
//! number into the one slice of the view model that holds it
//! ([`ShellModel::set_input_level`]), and only while the page with the
//! meter is in view; the components that read that slice are the only ones
//! drawn again. A whole projection carries the level that path brought
//! last, so the two never disagree. With [`ApplyOn::Pump`] nothing is
//! written off the window's thread: the number is kept, and the next
//! [`LiveCore::pump`] applies it with the rest of the state.
//!
//! # No source yet
//!
//! What the window shows or asks for that nothing can give or do yet. The
//! projection shows the neutral value named here; the command changes
//! nothing, or only what is the window's own.
//!
//! | Field of [`ShellState`], or command | Shown, or done | Waits for |
//! |---|---|---|
//! | `PartyLink::Reachable`, `JoinServer::Found::online`, `PartyCard::locked` of a party that is not connected | Never; 0; `false` | The server query |
//! | `stream_view`, `share`, `RoomStream::watching`, `RoomStream::preview`, `SelfState::streams` beyond the session's own tracks | `None`, 0, `None` | The video pipeline, capture sources |
//! | `WatchStream`, `SetStreamDiagnostics`, `PopOutStream`, `FullscreenStream`, `ToggleStream`, `ChooseShare` (closes the menu), `SetShareKind`, `SelectShareSource`, `SetShareWithAudio`, `RefreshShareSources`, `StartSharing`, `CancelShare`; the lists `PickerResolution`, `PickerFrameRate`, `PickerCodec`, `PickerAudioScope` | Nothing; the lists do not open | The same |
//! | Chat, the messages: `chat.items`, `chat.has_older`, `chat.highlighted`, `TextChannel::unread` going back to read; `LoadOlderMessages`, `JumpToMessage`, `RetryMessage` | Empty, `false`, `None`; stays unread; nothing | The chat in the engine |
//! | Chat, writing: `chat.replying`, `chat.editing`, `chat.typing`; `SendDraft` (the draft stays), `ReplyTo`, `CancelReply`, `EditMessage`, `CancelEdit` | `None`, empty; nothing | The same |
//! | Chat, acting on a message: `chat.menu`, `chat.can_moderate`; `OpenMessageMenu`, `React`, `ToggleReaction`, `TogglePin`, `CopyMessage`, `AskDeleteMessage`, `ConfirmAction::DeleteMessage` | `None`, `false`; nothing: there is no message to act on | The same |
//! | Chat, the lists of the header: `ChatDrawer::Pinned`, `ChatDrawer::Search::results`; `TogglePinned`, `ToggleSearch`, `RunSearch`, `CloseChatDrawer` | The lists open and close, and the search keeps what was typed: the pinned list is empty, a search has no result (`None`) | The same |
//! | Chat, files: `chat.uploads`, the attachments of a message; `AttachFile`, `RemoveUpload`, `DownloadAttachment`, `CancelDownload` | Empty; nothing | The same, and a file dialog of the shell |
//! | Every `Avatar::picture`, `Profile::picture`, `CreateIdentity::picture`; `RemovePicture`, `AdminCommand::ChangePartyPicture` | `None`; nothing | Pictures in the engine |
//! | `crop`; `ChangePicture` (closes the menu), `ChooseAnotherPicture`, `SaveCrop` | `None`: nothing can choose a file, so the dialog never opens. Were a picture in it, the zoom, the place and `ResetCrop` are the window's own, and `SaveCrop` only closes it | A file dialog of the shell, pictures in the engine |
//! | `MemberRow::key`, `MemberRow::fingerprint`, `ProfileCard::key`, `ProfileCard::fingerprint`, `ProfileCard::joined_with`, "how" of `MemberRow::joined`, `Ban::fingerprint`; `CopyMemberFingerprint` | `Software`, empty; nothing | A member's key on the wire |
//! | `JoinCodeRow::prefix` | Empty | The server keeps a code hashed and sends no part of it |
//! | `ChannelSettings::bitrate`; the list `ChannelBitrate` | Empty; does not open | A voice bitrate of a channel on the wire |
//! | The list `CodeDefaultExpiry` | Does not open | A setting of the party: a code nobody chose a lifetime for lives the protocol's seven days |
//! | `VoiceSettings::echo_cancellation`, `automatic_gain`; `SetEchoCancellation`, `SetAutomaticGain` | Read from and written to the client database; they change nothing that is heard | The audio pipeline of the engine uses neither |
//! | `ProfileCard::volume`, `ProfileCard::muted_for_me` in the next run | Set of the engine and heard at once; a new session starts from the default | A row in the client database |
//! | `TestMicrophone`, `TestOutput` | Nothing | A loopback of the microphone and a test sound in the engine |
//! | The list `NotificationSound` | Does not open | Sounds the engine knows by name |
//! | `VideoSettings::camera`, `encoder`, `camera_preview`; `SetCameraPreview`; the list `Camera` | The stored name or "System default", empty, kept in the view state only; does not open | The video pipeline, cameras in the engine |
//! | `hotkeys`; `CaptureHotkey`, `CancelHotkeyCapture`, `SetHotkey`, `ResetHotkeys` | Kept in the view state only: not read from or written to the client database. A shell that keeps chords sees these commands ([`LiveOptions::observe`]) and sends `SetHotkey` with the text of a chord it captured or read | Nothing in the window: the database keeps chords, the window shows text, and the shell stands between them |
//! | Push to talk: the key itself | No command of the window carries a key going down or up. The input mode is the engine's; the shell calls [`LiveCore::set_talking`] for the key | Nothing: the key is the shell's |
//! | `Keys::keys` beyond what the database lists; `AddPasskey`, `AddHardwareKey`, `KeyDialogAccept`, `RemoveKey`, `CreateIdentity` with a passkey or a hardware key, `RestoreIdentity` by anything but the phrase | The dialog that says it cannot be done | Passkeys and hardware keys in the shell |
//! | `ShowRecoveryPhrase` with an identity behind a passkey or a hardware key | A notice that the phrase cannot be shown | The same |
//! | `update`; `RestartToUpdate`, `ShowWhatsNew` | `None`; nothing | An updater |
//! | `AppSettings::update_state`, `AppSettings::last_checked` | Empty, unless the host gave [`LiveOptions::update`]: then its words | An updater that tells the window while it runs |
//! | `CheckForUpdates`, `OpenLogsFolder`, `ChooseKeyFile`, `SaveRecoveryPhrase` | Nothing in the window. A shell sees them ([`LiveOptions::observe`]), carries them out and says what came of it ([`LiveCore::notice`]) | Nothing: they are the shell's |
//! | `AppSettings::language`; the list `Language` | "English"; the list has that one choice | Translations |
//! | `CopyFingerprint`, `CopyPartyKey`, `CopyRecoveryPhrase`, `AdminCommand::CopyPartyAddress`, `CopyNewJoinCode`, `CopyJoinLink` | Nothing, unless the host gave [`LiveOptions::clipboard`]: then the text is copied and the notice says so | A clipboard in `PlatformServices` |
//! | `PartyStats::storage_*` without `ManageServer` | Empty | Nothing: only who may ask sees them |
//! | Dates and times | UTC, unless the shell gave the time zone ([`text::set_local_offset`]) | Nothing |

mod driver;
pub mod effect;
pub mod limits;
pub mod lists;
pub mod project;
pub mod route;
pub mod source;
pub mod target;
#[cfg(test)]
mod testing;
pub mod text;
pub mod view;

use std::sync::Arc;

use parties_core::{Engine, PlatformServices};
use parties_store::{Store, StoreError};
use tokio::runtime::Handle;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinHandle;

use self::driver::Shared;
pub use self::effect::{Effect, Outcome};
use self::limits::{EFFECT_QUEUE_CAPACITY, MAX_EFFECTS_IN_FLIGHT, STOP_POLL};
pub use self::project::project;
pub use self::route::{route, settle};
pub use self::source::{AudioData, ClientData, PartyData, SessionKey, SessionSource, Sources};
use self::view::Owned;
pub use self::view::ViewState;
use crate::Command;
#[cfg(doc)]
use crate::ShellState;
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

/// Is shown every command of the user before it is routed, on the thread
/// it was sent from (the window's). It changes nothing of the command.
pub type Observer = Arc<dyn Fn(&Command) + Send + Sync>;

/// What the App and notifications page says about updates, ready to show.
/// The updater is the shell's; the window only shows its words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpdateStatus {
    /// What is known about a newer version: "up to date".
    pub state: String,
    /// When updates were last looked for: "today at 14:02", "never".
    pub last_checked: String,
}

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
    /// What the App and notifications page says about updates. Without it
    /// the two lines are empty.
    pub update: Option<UpdateStatus>,
}

impl core::fmt::Debug for LiveOptions {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LiveOptions")
            .field("apply", &self.apply)
            .field("wake", &self.wake.is_some())
            .field("clipboard", &self.clipboard.is_some())
            .field("observe", &self.observe.is_some())
            .field("update", &self.update)
            .finish()
    }
}

/// Why a live core could not be started.
#[derive(Debug)]
pub enum LiveError {
    /// The client database could not be read.
    Store(StoreError),
    /// The runtime of the engine is shutting down.
    ShuttingDown,
}

impl core::fmt::Display for LiveError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Store(error) => write!(f, "the client database could not be read: {error}"),
            Self::ShuttingDown => f.write_str("the runtime is shutting down"),
        }
    }
}

impl std::error::Error for LiveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(error) => Some(error),
            Self::ShuttingDown => None,
        }
    }
}

/// A running live core: the view model it feeds, and the way to stop it.
///
/// The engine lives as long as the core runs. [`LiveCore::stop`] ends the
/// driver and gives the engine up, which closes its sessions.
pub struct LiveCore {
    shared: Arc<Shared>,
    model: ShellModel,
    permits: Arc<Semaphore>,
    tasks: Vec<JoinHandle<()>>,
}

impl core::fmt::Debug for LiveCore {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("LiveCore").finish_non_exhaustive()
    }
}

impl LiveCore {
    /// Starts a live core on the runtime this is called in: reads the
    /// client database, builds the view model with the first projection
    /// and starts the driver.
    ///
    /// `platform` is the one the engine was made with: the engine does not
    /// hand out its keystore, which a new identity needs.
    ///
    /// # Errors
    ///
    /// [`LiveError::Store`] when the client database cannot be read.
    pub async fn start(
        engine: Engine,
        platform: Arc<dyn PlatformServices>,
        options: LiveOptions,
    ) -> Result<Self, LiveError> {
        let client = engine
            .with_store(|store| ClientData::load(store))
            .await
            .ok_or(LiveError::ShuttingDown)?
            .map_err(LiveError::Store)?;
        let mut view = ViewState::new(
            client.identity.is_some(),
            &client.settings.account.display_name,
        );
        view.update = options.update.clone().unwrap_or_default();
        // The first use of the engine's audio lists the devices; none is
        // opened for it.
        let audio = AudioData::of(&engine.audio().state(), 0.0);
        let sources = Sources {
            client,
            sessions: Vec::new(),
            audio,
        };
        let first = project(&sources, &view, platform.now().unix_millis());
        let (effects, queue) = mpsc::channel(EFFECT_QUEUE_CAPACITY);
        let shared = Arc::new(Shared::new(
            engine,
            platform,
            options,
            view,
            sources,
            Owned::of(&first),
            effects,
        ));
        let model = ShellModel::with_handler(first, {
            let shared = Arc::clone(&shared);
            Arc::new(move |model: &ShellModel, command| shared.command(model, command))
        });
        let permits = Arc::new(Semaphore::new(MAX_EFFECTS_IN_FLIGHT));
        let tasks = vec![
            tokio::spawn(driver::run_effects(
                Arc::clone(&shared),
                model.clone(),
                queue,
                Arc::clone(&permits),
            )),
            tokio::spawn(driver::follow(Arc::clone(&shared), model.clone())),
            tokio::spawn(driver::follow_audio(Arc::clone(&shared), model.clone())),
        ];
        Ok(Self {
            shared,
            model,
            permits,
            tasks,
        })
    }

    /// [`LiveCore::start`] for a caller outside the runtime, such as the
    /// thread of the window before its event loop runs.
    ///
    /// # Errors
    ///
    /// As [`LiveCore::start`].
    pub fn start_blocking(
        engine: Engine,
        platform: Arc<dyn PlatformServices>,
        runtime: &Handle,
        options: LiveOptions,
    ) -> Result<Self, LiveError> {
        runtime.block_on(Self::start(engine, platform, options))
    }

    /// The view model the core feeds. Its `dispatch` reaches the core.
    #[must_use]
    pub fn model(&self) -> ShellModel {
        self.model.clone()
    }

    /// Applies, on the calling thread, what changed since the last call.
    /// For a core started with [`ApplyOn::Pump`]: the window's thread calls
    /// this when [`LiveOptions::wake`] fired. It does nothing otherwise.
    pub fn pump(&self) {
        self.shared.pump(&self.model);
    }

    /// Push-to-talk: the key went down or up. The key is the shell's; this
    /// is what it calls. With voice activity as the input mode it changes
    /// nothing.
    pub fn set_talking(&self, talking: bool) {
        self.shared.set_talking(talking);
    }

    /// Shows a short notice: what the shell did outside the window (a file
    /// it saved), or with `failed` what it could not do (a folder it could
    /// not open). From any thread.
    pub fn notice(&self, failed: bool, text: &str) {
        self.shared.notice(&self.model, failed, text);
    }

    /// Runs `work` on the client database the engine owns, as
    /// `parties_core::Engine::with_store` does: for what the host keeps
    /// there itself, such as the place of its window. `None` once the core
    /// was stopped.
    pub async fn with_store<R: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Store) -> R + Send + 'static,
    ) -> Option<R> {
        self.shared.engine()?.with_store(work).await
    }

    /// Whether every effect a command asked for has been run to its end.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.shared.idle(&self.permits)
    }

    /// Stops the core: what the sliders hold is saved, the effects that
    /// are under way are waited for, the driver ends, and the engine is
    /// given up, which closes its sessions. Commands sent to the view
    /// model afterwards do nothing.
    pub async fn stop(mut self) {
        // A slider writes its value without a command: the last value is
        // taken now.
        self.shared.flush(&self.model);
        let all = u32::try_from(MAX_EFFECTS_IN_FLIGHT).unwrap_or(u32::MAX);
        loop {
            // Nothing new starts while all permits are held; the queue is
            // empty when nothing waits to start either.
            let held = self.permits.acquire_many(all).await;
            if self.shared.queue_is_empty() {
                self.shared.stop();
                drop(held);
                break;
            }
            drop(held);
            tokio::time::sleep(STOP_POLL).await;
        }
        for task in core::mem::take(&mut self.tasks) {
            let _ = task.await;
        }
    }
}

/// A core that is dropped without [`LiveCore::stop`] stops at once: what is
/// under way is given up, and the engine with it.
impl Drop for LiveCore {
    fn drop(&mut self) {
        self.shared.stop();
        for task in &self.tasks {
            task.abort();
        }
    }
}
