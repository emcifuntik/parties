//! The driver: the only part of the live core that waits.
//!
//! It owns the engine, runs the effects routing asks for, follows the
//! engine's state and the state of every session, and gives the window a
//! new projection whenever something it shows changed.
//!
//! # Turns
//!
//! Everything that changes the view state or the sources is a *turn*: a
//! command of the user, the outcome of an effect, a change of the sessions,
//! new rows of the client database. A turn takes the one lock of the core,
//! takes what the toolkit changed by itself since the last turn, applies its
//! input, projects and hands the state to the view model, all without
//! waiting for anything. Turns are therefore one after the other, whichever
//! thread they come from, and a state that is applied is never older than
//! one applied before it.
//!
//! Several changes of the engine that arrive before a turn has run are one
//! turn: the driver is woken by a `Notify`, which keeps one wake-up however
//! often it was notified, and a turn reads the latest state of every
//! session.
//!
//! # Queues and tasks
//!
//! | What | Bound |
//! |---|---|
//! | Effects from a turn to the driver | [`EFFECT_QUEUE_CAPACITY`]; a turn that cannot queue says "Too much is going on" |
//! | Effects running at once | [`MAX_EFFECTS_IN_FLIGHT`]; the next waits in the queue |
//! | Watchers of sessions | One per session of the engine, which holds at most `parties_core::limits::MAX_SESSIONS` |
//! | Commands sent from inside a turn | [`MAX_DEFERRED_COMMANDS`] |
//!
//! No lock is held across an `await`: the lock of the core guards plain
//! data and the view model's `apply`, which does not wait.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use parties_core::{
    Connect, ConnectError, DeviceChoice, DeviceId, Engine, PlatformServices, RequestError,
    SessionId, TrustPrompt,
};
use parties_identity::{PhraseV2, PublicKey, import_phrase};
use parties_proto::v2;
use parties_store::{IdentitySecret, NewKey, Store, StoreError};
use parties_transport::Refusal;
use tokio::sync::{Notify, Semaphore, mpsc, watch};
use tokio::task::JoinHandle;

use super::effect::{Answer, Ask, Connected, Effect, Outcome, Page, PageKind, PartyRequest, Rows};
use super::limits::{
    AUDIT_PAGE, BAN_PAGE, CODE_PAGE, EFFECT_QUEUE_CAPACITY, MAX_DEFERRED_COMMANDS,
    MAX_EFFECTS_IN_FLIGHT, MEMBER_PAGE,
};
use super::project::project;
use super::route::{
    audio_changed, meter_effect, route, sessions_changed, settle, slider_settings, write_through,
};
use super::source::{
    AudioData, ClientData, SessionKey, SessionSource, Sources, party_id, sessions_of,
};
use super::target::server_ref;
use super::text;
use super::view::{Owned, ViewState};
use super::{ApplyOn, LiveOptions};
use crate::commands::Command;
use crate::view_model::ShellModel;

/// Takes a lock that guards plain data. A panic while it was held left that
/// data whole, so the lock is taken regardless.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The state every turn works on.
pub(super) struct Core {
    pub view: ViewState,
    pub sources: Sources,
    /// What the toolkit held when the core last looked, or last applied a
    /// state.
    pub seen: Owned,
    /// The number of the newest rows of the client database the core has
    /// taken: rows read earlier do not replace rows read later.
    pub rows: u64,
    /// Whether the input meter was in view after the last turn.
    pub meter: bool,
}

/// What a turn does with the state it made.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Apply {
    /// The turn runs on the window's thread: nothing else writes a signal
    /// meanwhile, and the whole state is written.
    OnWindowThread,
    /// The turn runs on another thread: the signals the toolkit writes
    /// itself are written only where the turn changed them.
    FromAnotherThread,
    /// The window's thread applies it later, in `pump`.
    Later,
}

/// What a turn applies.
pub(super) enum Input {
    Command(Command),
    Outcome(Outcome),
    /// The sessions changed: the turn reads them. It reads them itself,
    /// under the lock of the core, so that a turn that comes later never
    /// brings older sessions.
    Sessions,
    /// The parties and the identity of the client database, read as
    /// number `seq`. With `settings`, the settings too: only what makes or
    /// restores an identity reads them again after the start.
    Rows {
        seq: u64,
        rows: Box<ClientData>,
        settings: bool,
    },
    /// The audio of the engine changed: the turn reads it, under the lock
    /// of the core, as it reads the sessions.
    Audio,
    /// Nothing but a new projection.
    Refresh,
}

/// A trust prompt the engine waits with, and where its answer goes.
struct PendingTrust {
    prompt: Box<TrustPrompt>,
    /// The party of the list the connect was for; `None` for a connect of
    /// the join dialog.
    party: Option<u64>,
}

thread_local! {
    /// The commands that arrived on this thread while a turn of it was
    /// still applying its state; `None` outside a turn.
    static DEFERRED: RefCell<Option<VecDeque<Command>>> = const { RefCell::new(None) };
}

/// What the handler of the view model, the driver and its effects share.
pub(super) struct Shared {
    /// The engine, until the core is stopped. Dropping it ends the
    /// sessions.
    engine: Mutex<Option<Arc<Engine>>>,
    platform: Arc<dyn PlatformServices>,
    options: LiveOptions,
    core: Mutex<Core>,
    effects: mpsc::Sender<Effect>,
    /// The engine or a session has a new state.
    changed: Notify,
    /// The notices changed: the timer looks again at when the next leaves.
    timer: Notify,
    /// A turn changed what the window shows and did not apply it: the
    /// window's thread does, in `pump`.
    unapplied: AtomicBool,
    trust: Mutex<Option<PendingTrust>>,
    /// Counts the reads of the client database, so that their rows are
    /// taken in the order they were read.
    row_reads: AtomicU64,
    /// Whether the input meter is in view: its level is written to the
    /// window only then.
    meter_shown: AtomicBool,
    /// The level of the microphone as last published, as the bits of an
    /// `f32`.
    level: AtomicU32,
    /// How many effects that set something of the engine's audio are
    /// queued and have not run: while there is one, the engine has not
    /// been told everything the window shows as set.
    audio_asked: AtomicU32,
    stop: watch::Sender<bool>,
}

impl Shared {
    pub(super) fn new(
        engine: Engine,
        platform: Arc<dyn PlatformServices>,
        options: LiveOptions,
        view: ViewState,
        sources: Sources,
        seen: Owned,
        effects: mpsc::Sender<Effect>,
    ) -> Self {
        Self {
            engine: Mutex::new(Some(Arc::new(engine))),
            platform,
            options,
            core: Mutex::new(Core {
                view,
                sources,
                seen,
                rows: 0,
                meter: false,
            }),
            effects,
            changed: Notify::new(),
            timer: Notify::new(),
            unapplied: AtomicBool::new(false),
            trust: Mutex::new(None),
            row_reads: AtomicU64::new(0),
            meter_shown: AtomicBool::new(false),
            level: AtomicU32::new(0.0_f32.to_bits()),
            audio_asked: AtomicU32::new(0),
            stop: watch::Sender::new(false),
        }
    }

    fn now_ms(&self) -> i64 {
        self.platform.now().unix_millis()
    }

    /// The engine, unless the core was stopped.
    pub(super) fn engine(&self) -> Option<Arc<Engine>> {
        lock(&self.engine).clone()
    }

    /// The engine's id of a session.
    fn session_id(engine: &Engine, key: SessionKey) -> Option<SessionId> {
        engine.sessions().into_iter().find(|id| id.get() == key.0)
    }

    /// A command of the user. Called on the window's thread by the view
    /// model's handler.
    pub(super) fn command(self: &Arc<Self>, model: &ShellModel, command: Command) {
        // A command sent while this thread is inside a turn (from an
        // observer of a signal the turn is writing) waits for the turn to
        // end: the lock of the core is not taken twice.
        let deferred = DEFERRED.with(|deferred| {
            let mut deferred = deferred.borrow_mut();
            match deferred.as_mut() {
                Some(waiting) => {
                    if waiting.len() < MAX_DEFERRED_COMMANDS {
                        waiting.push_back(command.clone());
                    }
                    true
                }
                None => {
                    *deferred = Some(VecDeque::new());
                    false
                }
            }
        });
        if deferred {
            return;
        }
        let mut next = Some(command);
        while let Some(command) = next {
            // The shell sees the command first: what it sends from here
            // waits its turn like any other command sent inside one.
            if let Some(observe) = &self.options.observe {
                observe(&command);
            }
            self.turn(model, Input::Command(command), Apply::OnWindowThread);
            next = DEFERRED
                .with(|deferred| deferred.borrow_mut().as_mut().and_then(VecDeque::pop_front));
        }
        DEFERRED.with(|deferred| *deferred.borrow_mut() = None);
    }

    /// A turn that does not come from the window's thread.
    fn background(self: &Arc<Self>, model: &ShellModel, input: Input) {
        let apply = match self.options.apply {
            ApplyOn::Driver => Apply::FromAnotherThread,
            ApplyOn::Pump => Apply::Later,
        };
        self.turn(model, input, apply);
    }

    /// A notice of the shell: what it did, or what it could not do.
    pub(super) fn notice(self: &Arc<Self>, model: &ShellModel, failed: bool, text: &str) {
        let outcome = if failed {
            Outcome::NotSaved(text.to_owned())
        } else {
            Outcome::Copied {
                said: text.to_owned(),
            }
        };
        self.background(model, Input::Outcome(outcome));
    }

    /// What the window's thread calls when the core was started with
    /// [`ApplyOn::Pump`] and has woken it: applies what the turns since
    /// changed.
    pub(super) fn pump(self: &Arc<Self>, model: &ShellModel) {
        if self.unapplied.swap(false, Ordering::AcqRel) {
            self.turn(model, Input::Refresh, Apply::OnWindowThread);
        }
    }

    /// One turn: takes what the toolkit changed, applies `input`, queues
    /// the effects, and gives the window its new state as `apply` says.
    fn turn(self: &Arc<Self>, model: &ShellModel, input: Input, apply: Apply) {
        if *self.stop.borrow() {
            return;
        }
        let now_ms = self.now_ms();
        let mut core = lock(&self.core);
        let core = &mut *core;

        let base = model.snapshot();
        let now = Owned::of(&base);
        // What a slider holds is a setting before the input is looked at:
        // a command that changes another setting writes both.
        let mut effects = slider_settings(&core.sources, &core.view, &now);
        write_through(&mut core.sources, &effects);
        core.view.absorb(&mut core.seen, now);
        let asked = match input {
            Input::Command(command) => route(&mut core.view, &core.sources, command, now_ms),
            Input::Outcome(outcome) => settle(&mut core.view, &core.sources, outcome, now_ms),
            Input::Sessions => match self.read_sessions() {
                Some(sessions) => {
                    let before = core::mem::replace(&mut core.sources.sessions, sessions);
                    sessions_changed(&mut core.view, &before, &core.sources, now_ms)
                }
                None => Vec::new(),
            },
            Input::Rows {
                seq,
                rows,
                settings,
            } => {
                if seq > core.rows {
                    core.rows = seq;
                    let ClientData {
                        identity,
                        parties,
                        settings: read,
                    } = *rows;
                    core.sources.client.identity = identity;
                    core.sources.client.parties = parties;
                    if settings {
                        core.sources.client.settings = read;
                    }
                }
                Vec::new()
            }
            Input::Audio => {
                // Read before the engine's state: an effect that runs in
                // between is then counted as not run, and what the window
                // set is kept, which is what the engine has by then.
                let asked = self.audio_asked.load(Ordering::Acquire);
                if let Some(engine) = self.engine() {
                    let mut after =
                        AudioData::of(&engine.audio().state(), core.sources.audio.level);
                    if asked > 0 {
                        // The engine has not been told everything yet: what
                        // it says of the settings is from before. The turn
                        // after the last queued effect takes the engine's
                        // word again.
                        after = after.keeping_what_was_set(&core.sources.audio);
                    }
                    let before = core::mem::replace(&mut core.sources.audio, after);
                    audio_changed(&mut core.view, &before, &core.sources.audio, now_ms);
                }
                Vec::new()
            }
            Input::Refresh => Vec::new(),
        };
        write_through(&mut core.sources, &asked);
        effects.extend(asked);
        // The input meter follows its page: on while the page is in view,
        // off when it is left.
        if let Some(effect) = meter_effect(core.meter, &core.view) {
            core.meter = !core.meter;
            self.meter_shown.store(core.meter, Ordering::Release);
            if !core.meter {
                // What the meter showed last is nothing to come back to.
                self.level.store(0.0_f32.to_bits(), Ordering::Release);
            }
            effects.push(effect);
        }
        // A whole projection carries the level its own path last brought,
        // so that the two agree.
        core.sources.audio.level = f32::from_bits(self.level.load(Ordering::Acquire));
        for effect in effects {
            let sets_audio = effect.sets_audio();
            if sets_audio {
                // Counted before it is queued: the effect may run at once.
                self.audio_asked.fetch_add(1, Ordering::AcqRel);
            }
            if self.effects.try_send(effect).is_err() {
                if sets_audio {
                    self.audio_asked.fetch_sub(1, Ordering::AcqRel);
                }
                // The queue is full, or the driver has stopped: the rest of
                // what the turn asked for is not done, and the window says
                // so.
                let more = settle(&mut core.view, &core.sources, Outcome::Busy, now_ms);
                debug_assert!(more.is_empty());
                break;
            }
        }

        if apply == Apply::Later {
            self.unapplied.store(true, Ordering::Release);
        } else {
            let state = project(&core.sources, &core.view, now_ms);
            // Where the turn left a signal of the toolkit as `base` had it,
            // the signal is not written and may hold something newer: the
            // next turn sees that it differs from this and takes it.
            core.seen = Owned::of(&state);
            if apply == Apply::OnWindowThread {
                model.apply(state);
            } else {
                // The user may type while this turn works: what the turn
                // did not change on purpose is left to them.
                model.apply_over(&base, state);
            }
            self.unapplied.store(false, Ordering::Release);
        }
        self.timer.notify_one();
        if let Some(wake) = &self.options.wake {
            wake();
        }
    }

    /// When the next notice leaves, as a wait from now.
    fn next_expiry(&self) -> Option<Duration> {
        let expires = lock(&self.core).view.next_expiry()?;
        let left = expires.saturating_sub(self.now_ms()).max(0);
        Some(Duration::from_millis(left.unsigned_abs()))
    }

    /// The sessions of the engine with their state, as they are now.
    /// Nothing here waits: the engine hands out what it holds.
    fn read_sessions(&self) -> Option<Vec<SessionSource>> {
        let engine = self.engine()?;
        let state = engine.state().engine();
        Some(sessions_of(&state, |summary| {
            let session = engine.session(summary.id)?;
            Some((session.state(), session.voice_diagnostics().rtt))
        }))
    }

    /// The level of the microphone, on its own path: no turn, no
    /// projection. It is kept for the next whole projection, and written
    /// to the one slice of the view model that shows it, while the meter
    /// is in view. The engine publishes it at most twenty times a second.
    fn level(&self, model: &ShellModel, level: f32) {
        let level = if level.is_nan() {
            0.0
        } else {
            level.clamp(0.0, 1.0)
        };
        if !self.meter_shown.load(Ordering::Acquire) || *self.stop.borrow() {
            return;
        }
        self.level.store(level.to_bits(), Ordering::Release);
        if self.options.apply == ApplyOn::Driver {
            model.set_input_level(level);
            // The page may have been left between the look above and the
            // write: a turn has then written the empty meter, and this
            // write came after it.
            if !self.meter_shown.load(Ordering::Acquire) {
                model.set_input_level(0.0);
            }
        } else {
            // The window's thread writes it with its next state.
            self.unapplied.store(true, Ordering::Release);
            if let Some(wake) = &self.options.wake {
                wake();
            }
        }
    }

    /// Push-to-talk: the key of the shell went down or up.
    pub(super) fn set_talking(&self, talking: bool) {
        if let Some(engine) = self.engine() {
            engine.audio().set_talking(talking);
        }
    }

    /// A turn that reads the state of every session.
    fn refresh_sessions(self: &Arc<Self>, model: &ShellModel) {
        self.background(model, Input::Sessions);
    }

    /// Runs `work` on the client database and reads its rows again
    /// afterwards, in one go, so that the rows are those after the work.
    async fn with_rows<R: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(&mut Store, &dyn PlatformServices) -> R + Send + 'static,
    ) -> Option<(R, u64, Result<ClientData, StoreError>)> {
        let engine = self.engine()?;
        let shared = Arc::clone(self);
        engine
            .with_store(move |store| {
                let result = work(store, &*shared.platform);
                // Counted under the lock of the database: a later number is
                // a later read.
                let seq = shared.row_reads.fetch_add(1, Ordering::AcqRel) + 1;
                (result, seq, ClientData::load(store))
            })
            .await
    }

    /// Reads the parties and the identity again: the engine writes a
    /// party's record itself when a session signs in.
    async fn reload_rows(self: &Arc<Self>, model: &ShellModel, settings: bool) {
        if let Some(((), seq, Ok(rows))) = self.with_rows(|_, _| ()).await {
            self.background(
                model,
                Input::Rows {
                    seq,
                    rows: Box::new(rows),
                    settings,
                },
            );
        }
    }

    /// The id the client database has for a party of the list.
    async fn stored_party(self: &Arc<Self>, party: u64) -> Option<parties_store::PartyId> {
        let engine = self.engine()?;
        engine
            .with_store(move |store| {
                store
                    .parties()
                    .ok()?
                    .into_iter()
                    .map(|record| record.id)
                    .find(|id| party_id(*id) == Some(party))
            })
            .await
            .flatten()
    }

    /// What a connect led to, as the window takes it. A trust prompt is
    /// kept for the user's answer.
    async fn connected(
        self: &Arc<Self>,
        model: &ShellModel,
        result: Result<Connect, ConnectError>,
        party: Option<u64>,
    ) -> Connected {
        let Some(engine) = self.engine() else {
            return Connected::Failed(text::connect_error_text(&ConnectError::ShuttingDown));
        };
        let session = match result {
            Ok(Connect::Connected(session)) => session,
            Err(ConnectError::AlreadyConnected(session)) => session,
            Ok(Connect::TrustNeeded(prompt)) => {
                let shown = Connected::TrustNeeded {
                    words: prompt.words().to_string(),
                    address: prompt.address().to_string(),
                    // An unknown server has said nothing the client would
                    // repeat yet.
                    name: String::new(),
                };
                // A prompt that was still waiting is dropped, which rejects
                // its key.
                *lock(&self.trust) = Some(PendingTrust { prompt, party });
                return shown;
            }
            Err(ConnectError::KeyChanged(change)) => return Connected::KeyChanged(change),
            Err(ConnectError::Refused {
                refusal: Refusal::JoinRequired,
                server,
            }) => {
                return Connected::JoinRequired {
                    server_key: server.server_key,
                    name: server.server_name.clone(),
                };
            }
            Err(error) => return Connected::Failed(text::connect_error_text(&error)),
        };
        // The engine wrote the party's record and has a new session: the
        // window gets both before it is told to enter.
        self.reload_rows(model, false).await;
        self.refresh_sessions(model);
        Connected::Session {
            party: engine
                .state()
                .engine()
                .session(session)
                .and_then(|summary| summary.party)
                .and_then(party_id),
        }
    }

    /// Sends a request and reads what the window keeps of its answer.
    async fn request(engine: &Engine, ask: &Ask) -> Result<Answer, RequestError> {
        let session = Self::session_id(engine, ask.session).ok_or(RequestError::NoSuchSession)?;
        macro_rules! done {
            ($request:expr) => {
                engine
                    .request(session, $request.clone())
                    .await
                    .map(|_| Answer::Done)
            };
        }
        match &ask.request {
            PartyRequest::SetPresence(request) => done!(request),
            PartyRequest::SetNickname(request) => done!(request),
            PartyRequest::UpdateProfile(request) => done!(request),
            PartyRequest::CreateChannel(request) => engine
                .request(session, request.clone())
                .await
                .map(Answer::Channel),
            PartyRequest::UpdateChannel(request) => done!(request),
            PartyRequest::DeleteChannel(request) => done!(request),
            PartyRequest::SetOverwrite(request) => done!(request),
            PartyRequest::DeleteOverwrite(request) => done!(request),
            PartyRequest::CreateRole(request) => engine
                .request(session, request.clone())
                .await
                .map(Answer::Role),
            PartyRequest::UpdateRole(request) => done!(request),
            PartyRequest::DeleteRole(request) => done!(request),
            PartyRequest::RevokeRole(request) => done!(request),
            PartyRequest::AssignRole(request) => done!(request),
            PartyRequest::ReorderRoles(request) => done!(request),
            PartyRequest::ReorderChannels(request) => done!(request),
            PartyRequest::KickMember(request) => done!(request),
            PartyRequest::BanMember(request) => done!(request),
            PartyRequest::UnbanMember(request) => done!(request),
            PartyRequest::ServerMute(request) => done!(request),
            PartyRequest::UpdateServerSettings(request) => engine
                .request(session, (**request).clone())
                .await
                .map(|_| Answer::Done),
            PartyRequest::CreateJoinCode(request) => engine
                .request(session, request.clone())
                .await
                .map(Answer::JoinCode),
            PartyRequest::RevokeJoinCode(request) => done!(request),
            PartyRequest::FetchServerStats(request) => {
                engine.request(session, *request).await.map(Answer::Stats)
            }
        }
    }

    /// Runs a bulk request.
    async fn fetch(engine: &Engine, session: SessionKey, page: Page) -> Result<Rows, RequestError> {
        let session = Self::session_id(engine, session).ok_or(RequestError::NoSuchSession)?;
        match page {
            Page::Members { after } => engine
                .fetch(
                    session,
                    v2::ListMembers {
                        after_id: after,
                        limit: MEMBER_PAGE,
                        ..v2::ListMembers::default()
                    },
                )
                .await
                .map(|page| Rows::Members { after, page }),
            Page::JoinCodes => engine
                .fetch(
                    session,
                    v2::ListJoinCodes {
                        limit: CODE_PAGE,
                        include_inactive: true,
                        ..v2::ListJoinCodes::default()
                    },
                )
                .await
                .map(Rows::JoinCodes),
            Page::Bans => engine
                .fetch(
                    session,
                    v2::ListBans {
                        limit: BAN_PAGE,
                        ..v2::ListBans::default()
                    },
                )
                .await
                .map(Rows::Bans),
            Page::Audit { before } => engine
                .fetch(
                    session,
                    v2::FetchAuditLog {
                        anchor: (before != 0)
                            .then_some(v2::fetch_audit_log::Anchor::BeforeId(before)),
                        limit: AUDIT_PAGE,
                        ..v2::FetchAuditLog::default()
                    },
                )
                .await
                .map(|page| Rows::Audit { before, page }),
        }
    }

    /// Makes an identity on this device, or brings one back: the secret
    /// goes to the keystore, the public half and the name to the database.
    async fn store_identity(
        self: &Arc<Self>,
        model: &ShellModel,
        name: Option<String>,
        phrase: Option<String>,
    ) -> Outcome {
        let restoring = phrase.is_some();
        let stored = self
            .with_rows(move |store, platform| -> Result<Vec<String>, String> {
                let (phrase, words) = match phrase {
                    Some(text) => {
                        // The most likely reading first; the window has no
                        // way to ask which identity a phrase with two
                        // readings stands for.
                        let candidate = import_phrase(&text)
                            .map_err(text::phrase_error_text)?
                            .into_iter()
                            .next()
                            .ok_or_else(|| text::phrase_error_text(parties_identity::PhraseError::Checksum))?;
                        (candidate.phrase, Vec::new())
                    }
                    None => {
                        let phrase = PhraseV2::generate();
                        let words = phrase.expose().split(' ').map(str::to_owned).collect();
                        (phrase.into(), words)
                    }
                };
                let saved = |error: StoreError| text::store_error_text(&error);
                if let Some(name) = name {
                    let mut account = store.account_settings().map_err(saved)?;
                    account.display_name = name;
                    store.set_account_settings(&account).map_err(|error| match error {
                        StoreError::Text { .. } => {
                            "That name cannot be used: it is too long or has a character that is not allowed.".to_owned()
                        }
                        other => saved(other),
                    })?;
                }
                let secret = IdentitySecret::from_phrase(phrase).map_err(|_| {
                    "These words do not make a key. Check their order and spelling.".to_owned()
                })?;
                store
                    .add_key(
                        platform.keystore(),
                        NewKey::Device {
                            secret: &secret,
                            label: "This device",
                        },
                        platform.now(),
                    )
                    .map_err(saved)?;
                Ok(words)
            })
            .await;
        let Some((result, seq, rows)) = stored else {
            return Outcome::IdentityFailed("The client is closing.".to_owned());
        };
        if let Ok(rows) = rows {
            self.background(
                model,
                Input::Rows {
                    seq,
                    rows: Box::new(rows),
                    settings: true,
                },
            );
        }
        match result {
            Ok(_) if restoring => Outcome::IdentityRestored,
            Ok(words) => Outcome::IdentityCreated { words },
            Err(text) => Outcome::IdentityFailed(text),
        }
    }

    /// Runs one effect to its end. Returns what it led to, when the window
    /// has something to do about it.
    async fn run(self: &Arc<Self>, model: &ShellModel, effect: Effect) -> Option<Outcome> {
        let engine = self.engine()?;
        match effect {
            Effect::Connect { party } => {
                let result = match self.stored_party(party).await {
                    Some(id) => {
                        let result = engine.connect(parties_core::ServerRef::party(id)).await;
                        self.connected(model, result, Some(party)).await
                    }
                    None => {
                        Connected::Failed(text::connect_error_text(&ConnectError::UnknownParty))
                    }
                };
                Some(Outcome::Connect { party, result })
            }
            Effect::Join(target) => {
                let result = match server_ref(&target) {
                    Ok(server) => {
                        let result = engine.connect(server).await;
                        self.connected(model, result, None).await
                    }
                    Err(text) => Connected::Failed(text),
                };
                Some(Outcome::Join {
                    result,
                    accepted_key: target.accepted_key,
                })
            }
            Effect::AnswerTrust { accept, remember } => {
                let pending = lock(&self.trust).take();
                let Some(PendingTrust { prompt, party }) = pending else {
                    return accept.then(|| Outcome::Join {
                        result: Connected::Failed(
                            "The party is not waiting for an answer any more. Try again."
                                .to_owned(),
                        ),
                        accepted_key: None,
                    });
                };
                if !accept {
                    prompt.reject();
                    return None;
                }
                let key: PublicKey = *prompt.server_key();
                let result = prompt.accept(remember).await.map(Connect::Connected);
                let result = self.connected(model, result, party).await;
                Some(match party {
                    Some(party) => Outcome::Connect { party, result },
                    None => Outcome::Join {
                        result,
                        accepted_key: Some(key),
                    },
                })
            }
            Effect::Reconnect { session } => {
                if let Some(session) = Self::session_id(&engine, session) {
                    engine.reconnect(session).await;
                }
                None
            }
            Effect::Disconnect { session } => {
                if let Some(session) = Self::session_id(&engine, session) {
                    engine.disconnect(session).await;
                }
                self.refresh_sessions(model);
                None
            }
            Effect::LeaveParty { party, session } => {
                if let Some(session) = session.and_then(|key| Self::session_id(&engine, key)) {
                    engine.disconnect(session).await;
                }
                self.refresh_sessions(model);
                let removed = self
                    .with_rows(move |store, _| {
                        let id = store
                            .parties()?
                            .into_iter()
                            .map(|record| record.id)
                            .find(|id| party_id(*id) == Some(party));
                        match id {
                            Some(id) => store.remove_party(id).map(|_| ()),
                            None => Ok(()),
                        }
                    })
                    .await?;
                let (result, seq, rows) = removed;
                if let Ok(rows) = rows {
                    self.background(
                        model,
                        Input::Rows {
                            seq,
                            rows: Box::new(rows),
                            settings: false,
                        },
                    );
                }
                Some(match result {
                    Ok(()) => Outcome::PartyLeft { party },
                    Err(error) => Outcome::NotSaved(text::store_error_text(&error)),
                })
            }
            Effect::Request(ask) => {
                let ask = *ask;
                let result = Self::request(&engine, &ask).await;
                Some(Outcome::Request {
                    party: ask.party,
                    doing: ask.doing,
                    then: ask.then,
                    result,
                })
            }
            Effect::Fetch {
                session,
                party,
                page,
            } => Some(Outcome::Fetched {
                party,
                kind: match page {
                    Page::Members { .. } => PageKind::Members,
                    Page::JoinCodes => PageKind::JoinCodes,
                    Page::Bans => PageKind::Bans,
                    Page::Audit { .. } => PageKind::Audit,
                },
                result: Self::fetch(&engine, session, page).await,
            }),
            Effect::JoinVoice {
                session, channel, ..
            } => {
                let id = Self::session_id(&engine, session)?;
                // No decoder exists yet, so none is announced.
                // The session takes the microphone by itself once the server
                // has confirmed the join.
                match engine.session(id)?.join_voice(channel, &[]).await {
                    Ok(()) => None,
                    Err(error) => Some(Outcome::VoiceRefused {
                        doing: "join the room".to_owned(),
                        error,
                    }),
                }
            }
            Effect::LeaveVoice { session, .. } => {
                let id = Self::session_id(&engine, session)?;
                match engine.session(id)?.leave_voice().await {
                    Ok(()) => None,
                    Err(error) => Some(Outcome::VoiceRefused {
                        doing: "leave the room".to_owned(),
                        error,
                    }),
                }
            }
            Effect::SetMuted { session, muted, .. } => {
                let id = Self::session_id(&engine, session)?;
                let result = engine.session(id)?.set_muted(muted).await;
                result.err().map(|error| Outcome::VoiceRefused {
                    doing: if muted { "mute you" } else { "unmute you" }.to_owned(),
                    error,
                })
            }
            Effect::SetDeafened {
                session, deafened, ..
            } => {
                let id = Self::session_id(&engine, session)?;
                let result = engine.session(id)?.set_deafened(deafened).await;
                result.err().map(|error| Outcome::VoiceRefused {
                    doing: if deafened {
                        "deafen you"
                    } else {
                        "undeafen you"
                    }
                    .to_owned(),
                    error,
                })
            }
            Effect::SaveSettings(settings) => {
                let saved = engine
                    .with_store(move |store| -> Result<(), StoreError> {
                        store.set_account_settings(&settings.account)?;
                        store.set_video_settings(&settings.video)?;
                        store.set_app_settings(&settings.app)?;
                        store.set_appearance_settings(&settings.appearance)?;
                        // The row of the Voice and audio page is the
                        // engine's to write: the devices, the input mode,
                        // the sensitivity, noise suppression, the output
                        // volume. The window writes into it only the two
                        // switches the engine does not have.
                        let mut voice = store.voice_settings()?;
                        voice.echo_cancellation = settings.voice.echo_cancellation;
                        voice.automatic_gain = settings.voice.automatic_gain;
                        store.set_voice_settings(&voice)
                    })
                    .await?;
                saved
                    .err()
                    .map(|error| Outcome::NotSaved(text::store_error_text(&error)))
            }
            // What is set of the engine's audio waits for nothing: the
            // engine takes what is wanted and its state says when the
            // devices followed.
            Effect::SetAudio(settings) => {
                engine.audio().set_settings(settings);
                None
            }
            Effect::SetDevice { input, device } => {
                let choice = match device {
                    Some(id) => DeviceChoice::Specific(DeviceId::new(id)),
                    None => DeviceChoice::Default,
                };
                if input {
                    engine.audio().set_input_device(choice);
                } else {
                    engine.audio().set_output_device(choice);
                }
                None
            }
            Effect::RefreshDevices => {
                engine.audio().refresh_devices();
                None
            }
            Effect::SetMonitoring(on) => {
                engine.audio().set_monitoring(on);
                None
            }
            Effect::SetUserVolume {
                session,
                user,
                volume,
            } => {
                let id = Self::session_id(&engine, session)?;
                engine
                    .audio()
                    .set_user_volume(id, user, volume)
                    .err()
                    .map(|_| {
                        Outcome::NotSaved(
                            "The volume of this member could not be changed.".to_owned(),
                        )
                    })
            }
            Effect::SetUserMuted {
                session,
                user,
                muted,
            } => {
                let id = Self::session_id(&engine, session)?;
                engine
                    .audio()
                    .set_user_muted(id, user, muted)
                    .err()
                    .map(|_| {
                        Outcome::NotSaved("This member could not be muted for you.".to_owned())
                    })
            }
            Effect::SaveNickname { party, nickname } => {
                let id = self.stored_party(party).await?;
                // The name is the party's already; what may fail here is
                // only the copy for the Profile page, which the party's own
                // record of the member stands in for while it is connected.
                let (_, seq, rows) = self
                    .with_rows(move |store, _| store.set_party_nickname(id, nickname.as_deref()))
                    .await?;
                // The rows as they are after the write: rows that were read
                // before it do not bring the old name back.
                if let Ok(rows) = rows {
                    self.background(
                        model,
                        Input::Rows {
                            seq,
                            rows: Box::new(rows),
                            settings: false,
                        },
                    );
                }
                None
            }
            Effect::SaveLastChannel { party, channel } => {
                let id = self.stored_party(party).await?;
                let _ = engine
                    .with_store(move |store| store.set_last_channel(id, Some(channel)))
                    .await?;
                None
            }
            Effect::CreateIdentity { name } => {
                Some(self.store_identity(model, Some(name), None).await)
            }
            Effect::RestoreIdentity { phrase } => {
                Some(self.store_identity(model, None, Some(phrase)).await)
            }
            Effect::Copy { text, said } => {
                let clipboard = self.options.clipboard.as_ref()?;
                clipboard(&text);
                Some(Outcome::Copied { said })
            }
            Effect::ReadRecoveryPhrase => {
                let platform = Arc::clone(&self.platform);
                // The keystore asks whatever it asks before it hands the
                // secret out; nothing else stands between the user and the
                // words yet.
                let read = engine
                    .with_store(move |store| -> Result<Vec<String>, String> {
                        let none = || {
                            "There is no recovery phrase on this device for your key.".to_owned()
                        };
                        let key = store
                            .identity()
                            .map_err(|error| text::store_error_text(&error))?
                            .ok_or_else(none)?
                            .primary;
                        let phrase = store
                            .recovery_phrase(platform.keystore(), key.id)
                            .map_err(|error| match error {
                                StoreError::NoSecretOnDevice | StoreError::SecretMissing => none(),
                                other => text::store_error_text(&other),
                            })?
                            .ok_or_else(none)?;
                        Ok(phrase
                            .expose()
                            .split_whitespace()
                            .map(str::to_owned)
                            .collect())
                    })
                    .await?;
                Some(Outcome::RecoveryPhrase(read))
            }
        }
    }

    /// Stops the driver: no turn runs after this, and the engine is given
    /// up, which ends its sessions once the effects that still run are
    /// done.
    pub(super) fn stop(&self) {
        self.stop.send_replace(true);
        lock(&self.trust).take();
        lock(&self.engine).take();
    }

    pub(super) fn stopped(&self) -> watch::Receiver<bool> {
        self.stop.subscribe()
    }

    /// Whether no effect waits to be started.
    pub(super) fn queue_is_empty(&self) -> bool {
        self.effects.capacity() == EFFECT_QUEUE_CAPACITY
    }

    /// Whether every effect that was queued has been run.
    pub(super) fn idle(&self, permits: &Semaphore) -> bool {
        self.queue_is_empty() && permits.available_permits() == MAX_EFFECTS_IN_FLIGHT
    }

    /// A turn on the calling thread that only takes what the toolkit holds
    /// and applies the state.
    pub(super) fn flush(self: &Arc<Self>, model: &ShellModel) {
        self.turn(model, Input::Refresh, Apply::FromAnotherThread);
    }
}

/// Runs the effects, at most [`MAX_EFFECTS_IN_FLIGHT`] at once.
pub(super) async fn run_effects(
    shared: Arc<Shared>,
    model: ShellModel,
    mut effects: mpsc::Receiver<Effect>,
    permits: Arc<Semaphore>,
) {
    let mut stopped = shared.stopped();
    loop {
        if *stopped.borrow() {
            return;
        }
        let effect = tokio::select! {
            _ = stopped.changed() => return,
            effect = effects.recv() => match effect {
                Some(effect) => effect,
                None => return,
            },
        };
        let permit = tokio::select! {
            _ = stopped.changed() => return,
            permit = Arc::clone(&permits).acquire_owned() => match permit {
                Ok(permit) => permit,
                Err(_) => return,
            },
        };
        // What the window writes to the client database, and what it sets
        // of the engine's audio, is done in the order it was asked for:
        // each is the whole of what it sets, so the last one asked for
        // must be the last one made. Both are short; the queue waits.
        if effect.in_order() {
            let sets_audio = effect.sets_audio();
            if let Some(outcome) = shared.run(&model, effect).await {
                shared.background(&model, Input::Outcome(outcome));
            }
            // The engine has what the last queued effect set: the window
            // takes the engine's word for its audio again.
            if sets_audio && shared.audio_asked.fetch_sub(1, Ordering::AcqRel) == 1 {
                shared.background(&model, Input::Audio);
            }
            drop(permit);
            continue;
        }
        let shared = Arc::clone(&shared);
        let model = model.clone();
        tokio::spawn(async move {
            if let Some(outcome) = shared.run(&model, effect).await {
                shared.background(&model, Input::Outcome(outcome));
            }
            drop(permit);
        });
    }
}

/// Follows the audio of the engine: its state through a turn, its level
/// on the level's own path.
pub(super) async fn follow_audio(shared: Arc<Shared>, model: ShellModel) {
    let Some(engine) = shared.engine() else {
        return;
    };
    let mut state = engine.audio();
    let mut meter = engine.audio();
    drop(engine);
    let mut stopped = shared.stopped();
    // What the audio is before anything changed.
    shared.background(&model, Input::Audio);
    loop {
        if *stopped.borrow() {
            break;
        }
        tokio::select! {
            _ = stopped.changed() => break,
            _ = state.changed() => shared.background(&model, Input::Audio),
            levels = meter.levels_changed() => shared.level(&model, levels.input),
        }
    }
}

/// Follows the engine and its sessions, and the clock of the notices.
pub(super) async fn follow(shared: Arc<Shared>, model: ShellModel) {
    let Some(engine) = shared.engine() else {
        return;
    };
    let mut reader = engine.state();
    drop(engine);
    let mut stopped = shared.stopped();
    // One watcher per session: it wakes the driver when the session has a
    // new state, and ends with the session.
    let mut watchers: BTreeMap<u32, JoinHandle<()>> = BTreeMap::new();
    let sync_watchers = |watchers: &mut BTreeMap<u32, JoinHandle<()>>| {
        let Some(engine) = shared.engine() else {
            return;
        };
        let reader = engine.state();
        let sessions = engine.sessions();
        watchers.retain(|key, watcher| {
            let alive = sessions.iter().any(|id| id.get() == *key) && !watcher.is_finished();
            if !alive {
                watcher.abort();
            }
            alive
        });
        for id in sessions {
            if watchers.contains_key(&id.get()) {
                continue;
            }
            let Some(mut session) = reader.session(id) else {
                continue;
            };
            let shared = Arc::clone(&shared);
            watchers.insert(
                id.get(),
                tokio::spawn(async move {
                    // The round-trip time is not part of the state: it
                    // has its own, slower, news.
                    let mut diagnostics = session.clone();
                    loop {
                        tokio::select! {
                            state = session.changed() => {
                                if state.is_none() {
                                    break;
                                }
                            }
                            measured = diagnostics.voice_diagnostics_changed() => {
                                if measured.is_none() {
                                    break;
                                }
                            }
                        }
                        shared.changed.notify_one();
                    }
                    // The last state of a session that ended is news too.
                    shared.changed.notify_one();
                }),
            );
        }
    };

    sync_watchers(&mut watchers);
    shared.refresh_sessions(&model);
    loop {
        if *stopped.borrow() {
            break;
        }
        let expiry = shared.next_expiry();
        tokio::select! {
            _ = stopped.changed() => break,
            _ = reader.engine_changed() => {
                sync_watchers(&mut watchers);
                // The engine writes a party's record when a session signs
                // in, and its name when the server changes it.
                shared.reload_rows(&model, false).await;
                shared.refresh_sessions(&model);
            }
            () = shared.changed.notified() => shared.refresh_sessions(&model),
            () = shared.timer.notified() => {}
            () = tokio::time::sleep(expiry.unwrap_or(Duration::MAX)), if expiry.is_some() => {
                shared.background(&model, Input::Outcome(Outcome::Tick));
            }
        }
    }
    for watcher in watchers.into_values() {
        watcher.abort();
    }
}
