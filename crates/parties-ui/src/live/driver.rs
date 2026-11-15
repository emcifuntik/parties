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
//! | The chat that is open | One: the newest wish wins, an older one is never queued |
//! | Pictures held for the window | [`MAX_SHOWN_PICTURES`] |
//!
//! # The chat on show
//!
//! Which chat is open is not an effect in the queue: a turn says which chat
//! the window shows, and one task ([`keep_chat`]) closes the chat that was
//! open and opens that one, always the latest wish. Opening waits for the
//! party; a wish that changes meanwhile is followed at once. The same task
//! tells the engine that the user types: a lurq effect that reads the
//! composer's text wakes it, at most every [`TYPING_NOTICE_INTERVAL`], so
//! nothing is polled and no turn runs for a keystroke.
//!
//! No lock is held across an `await`: the lock of the core guards plain
//! data and the view model's `apply`, which does not wait.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use parties_core::{
    Change, ChatError, Connect, ConnectError, DeviceChoice, DeviceId, Engine, MessageKey,
    NewMessage, NewUpload, PictureHash, PictureLookup, PlatformServices, RequestError, SearchQuery,
    SessionHandle, SessionId, SessionState, TransferId, TrustPrompt, Update,
};
use parties_identity::{PhraseV2, PublicKey, import_phrase};
use parties_proto::bytes::Bytes;
use parties_proto::v2;
use parties_store::{IdentitySecret, NewKey, Store, StoreError};
use parties_transport::Refusal;
use tokio::sync::{Notify, Semaphore, mpsc, watch};
use tokio::task::JoinHandle;

use super::effect::{
    Answer, Ask, ChatAsk, ChatCall, ChatDone, ChatKey, Connected, Effect, Outcome, Page, PageKind,
    PartyRequest, Rows,
};
use super::limits::{
    AUDIT_PAGE, BAN_PAGE, CODE_PAGE, EFFECT_QUEUE_CAPACITY, MAX_DEFERRED_COMMANDS,
    MAX_EFFECTS_IN_FLIGHT, MAX_SHOWN_PICTURES, MEMBER_PAGE, PICTURE_ASK_INTERVAL,
    TYPING_NOTICE_INTERVAL,
};
use super::picture;
use super::project::project;
use super::route::{
    audio_changed, chat_changed, chat_upkeep, meter_effect, route, sessions_changed, settle,
    slider_settings, wanted_chat, write_through,
};
use super::source::{
    AudioData, ClientData, Pictures, SessionKey, SessionSource, Sources, party_id, sessions_of,
};
use super::target::server_ref;
use super::text;
use super::view::{Owned, ViewState};
use super::{ApplyOn, FileRequest, LiveOptions};
use crate::commands::Command;
use crate::model::Picture;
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
    /// Somebody looks at the window, or nobody does any more.
    Attended(bool),
    /// Nothing but a new projection.
    Refresh,
}

/// The profile pictures the driver has for the window, and the ones it
/// waits for.
#[derive(Default)]
struct PictureBook {
    /// What the engine handed out, as the window draws it.
    ready: Pictures,
    /// When each picture that was not there was last asked for.
    asked: BTreeMap<PictureHash, Instant>,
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
    /// Whether this thread is giving the view model a state right now:
    /// what is written to the composer then is not the user typing.
    static APPLYING: Cell<bool> = const { Cell::new(false) };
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
    /// The chat the window shows: the one that is to be open in the
    /// engine. The latest wish wins.
    chat_wanted: watch::Sender<Option<ChatKey>>,
    /// The user typed, and the engine has not been told for a while.
    typing: Notify,
    /// When the engine was last told that the user types, in milliseconds
    /// since `started`, plus one; 0 when the composer was empty since.
    typed_at: AtomicU64,
    started: Instant,
    pictures: Mutex<PictureBook>,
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
            chat_wanted: watch::Sender::new(None),
            typing: Notify::new(),
            typed_at: AtomicU64::new(0),
            started: Instant::now(),
            pictures: Mutex::default(),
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
                    let effects = sessions_changed(&mut core.view, &before, &core.sources, now_ms);
                    chat_changed(&mut core.view, &before, &core.sources, now_ms);
                    effects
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
                        picture,
                    } = *rows;
                    core.sources.client.identity = identity;
                    core.sources.client.parties = parties;
                    core.sources.client.picture = picture;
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
            Input::Attended(attended) => {
                core.view.attended = attended;
                Vec::new()
            }
            Input::Refresh => Vec::new(),
        };
        write_through(&mut core.sources, &asked);
        effects.extend(asked);
        // The chat on show: what the window remembers of it, how far the
        // user has read, and which chat the engine is to have open.
        effects.extend(chat_upkeep(&mut core.view, &core.sources));
        let wanted = wanted_chat(&core.view, &core.sources);
        self.chat_wanted.send_if_modified(|open| {
            let changed = *open != wanted;
            *open = wanted;
            changed
        });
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
            APPLYING.set(true);
            if apply == Apply::OnWindowThread {
                model.apply(state);
            } else {
                // The user may type while this turn works: what the turn
                // did not change on purpose is left to them.
                model.apply_over(&base, state);
            }
            APPLYING.set(false);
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
        let read: BTreeMap<u32, (SessionHandle, Arc<SessionState>, Option<Duration>)> = state
            .sessions
            .iter()
            .filter_map(|summary| {
                let session = engine.session(summary.id)?;
                let (state, rtt) = (session.state(), session.voice_diagnostics().rtt);
                Some((summary.id.get(), (session, state, rtt)))
            })
            .collect();
        let pictures = self.pictures(read.values().map(|(session, state, _)| (session, &**state)));
        Some(sessions_of(&state, &pictures, |summary| {
            read.get(&summary.id.get())
                .map(|(_, state, rtt)| (Arc::clone(state), *rtt))
        }))
    }

    /// The profile pictures of the members the sessions mirror, as far as
    /// the engine has them. Nothing here waits: a picture the engine does
    /// not hold yet is asked for, and the engine says when it arrived
    /// ([`Shared::picture_arrived`]).
    fn pictures<'a>(
        &self,
        sessions: impl Iterator<Item = (&'a SessionHandle, &'a SessionState)>,
    ) -> Pictures {
        let now = Instant::now();
        let mut book = lock(&self.pictures);
        let book = &mut *book;
        let mut wanted = BTreeSet::new();
        for (session, state) in sessions {
            let members = state
                .members
                .values()
                .map(|member| &**member)
                .chain(core::iter::once(&*state.me));
            for member in members {
                let Some(hash) = PictureHash::from_slice(&member.picture_sha512) else {
                    continue;
                };
                // Beyond the bound a member is drawn with their initials.
                if wanted.len() >= MAX_SHOWN_PICTURES || !wanted.insert(hash) {
                    continue;
                }
                let asked_lately = book
                    .asked
                    .get(&hash)
                    .is_some_and(|asked| now.duration_since(*asked) < PICTURE_ASK_INTERVAL);
                if book.ready.contains_key(&hash) || asked_lately {
                    continue;
                }
                match session.picture(hash) {
                    PictureLookup::Ready(picture) => {
                        book.asked.remove(&hash);
                        Arc::make_mut(&mut book.ready)
                            .insert(hash, Picture::from_bytes(picture.bytes.to_vec()));
                    }
                    PictureLookup::Pending | PictureLookup::Unavailable => {
                        book.asked.insert(hash, now);
                    }
                    PictureLookup::None => {}
                }
            }
        }
        // What no member has any more is not kept.
        if book.ready.keys().any(|hash| !wanted.contains(hash)) {
            Arc::make_mut(&mut book.ready).retain(|hash, _| wanted.contains(hash));
        }
        book.asked.retain(|hash, _| wanted.contains(hash));
        Arc::clone(&book.ready)
    }

    /// The engine ended the fetch of a picture: the next turn asks for it.
    fn picture_arrived(&self, hash: &PictureHash) {
        lock(&self.pictures).asked.remove(hash);
    }

    /// The driver fell behind the changes of a session: every picture it
    /// waits for is asked for again.
    fn pictures_missed(&self) {
        lock(&self.pictures).asked.clear();
    }

    /// The text of the composer changed. Called by whoever wrote it, on
    /// their thread, so it only looks at the clock: when the user typed and
    /// the engine was not told lately, the task that keeps the chat is
    /// woken to tell it.
    pub(super) fn typed(&self, empty: bool) {
        // A state the driver applies is not the user typing.
        if APPLYING.get() {
            if empty {
                self.typed_at.store(0, Ordering::Release);
            }
            return;
        }
        if empty {
            self.typed_at.store(0, Ordering::Release);
            return;
        }
        let now = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX - 1) + 1;
        let last = self.typed_at.load(Ordering::Acquire);
        let interval = u64::try_from(TYPING_NOTICE_INTERVAL.as_millis()).unwrap_or(u64::MAX);
        if last != 0 && now.saturating_sub(last) < interval {
            return;
        }
        self.typed_at.store(now, Ordering::Release);
        self.typing.notify_one();
    }

    /// Somebody looks at the window, or nobody does any more.
    pub(super) fn set_attended(self: &Arc<Self>, model: &ShellModel, attended: bool) {
        self.background(model, Input::Attended(attended));
    }

    /// The handle of a session.
    fn handle(engine: &Engine, session: SessionKey) -> Option<SessionHandle> {
        engine.session(Self::session_id(engine, session)?)
    }

    /// Asks the shell for files. The shell may show a dialog and block for
    /// as long as the user takes: it is called on the blocking pool.
    /// `None` when the shell gave the core no way to ask.
    async fn ask_files(&self, request: FileRequest) -> Option<Vec<PathBuf>> {
        let files = self.options.files.clone()?;
        tokio::task::spawn_blocking(move || files(&request))
            .await
            .ok()
    }

    /// Runs one call of a chat. Returns what it led to, when the window
    /// has something to do about it: what a call changes in the chat
    /// arrives as state.
    async fn chat(self: &Arc<Self>, engine: &Engine, ask: ChatAsk) -> Option<Outcome> {
        let ChatAsk { chat, call } = ask;
        let channel = chat.channel;
        let done = |done: ChatDone| Some(Outcome::Chat { chat, done });
        let refused = |doing: &str, error: ChatError| {
            done(ChatDone::Refused {
                doing: doing.to_owned(),
                error,
            })
        };
        let Some(session) = Self::handle(engine, chat.session) else {
            // The session is gone, and its chat with it: only what the
            // user is waiting for says so.
            let gone = ChatError::Request(RequestError::NoSuchSession);
            return match call {
                ChatCall::Send { text, reply_to, .. } => done(ChatDone::NotSent {
                    text,
                    reply_to,
                    error: gone,
                }),
                ChatCall::Edit { message, text, .. } => done(ChatDone::NotEdited {
                    message,
                    text,
                    error: gone,
                }),
                _ => None,
            };
        };
        // The engine's key of a row, from the number the window knows it
        // by.
        let key_of = |number: u64| -> Option<MessageKey> {
            let state = session.state();
            let window = state.chats.get(channel)?;
            window
                .messages
                .ids_in(..)
                .rev()
                .find(|key| key.get() == number)
        };
        let transfer_of = |number: u64| -> Option<TransferId> {
            session
                .state()
                .transfers
                .ids()
                .find(|id| id.get() == number)
        };
        match call {
            ChatCall::LoadOlder => session
                .load_older(channel)
                .await
                .err()
                .and_then(|error| refused("load older messages", error)),
            ChatCall::JumpTo(message) => done(ChatDone::Jumped {
                message,
                result: session.jump_to_message(channel, message).await,
            }),
            ChatCall::JumpToLatest => session
                .jump_to_latest(channel)
                .await
                .err()
                .and_then(|error| refused("go to the newest messages", error)),
            ChatCall::MarkRead(message) => {
                session.mark_read(channel, message).await;
                None
            }
            ChatCall::Send {
                text,
                reply_to,
                uploads,
                latest_first,
            } => {
                if latest_first {
                    // A window that stays where it was still takes the
                    // user's message at its end.
                    let _ = session.jump_to_latest(channel).await;
                }
                let message = NewMessage {
                    text: text.clone(),
                    reply_to,
                    attachments: uploads.into_iter().filter_map(transfer_of).collect(),
                    // The composer has no way to mention somebody.
                    mentions: v2::Mentions::default(),
                };
                match session.send_message(channel, message).await {
                    Ok(_) => None,
                    Err(error) => done(ChatDone::NotSent {
                        text,
                        reply_to,
                        error,
                    }),
                }
            }
            ChatCall::Edit {
                message,
                text,
                mentions,
            } => match session
                .edit_message(channel, message, &text, mentions)
                .await
            {
                Ok(()) => None,
                Err(error) => done(ChatDone::NotEdited {
                    message,
                    text,
                    error,
                }),
            },
            ChatCall::Retry(number) => match key_of(number) {
                Some(key) => session
                    .retry_message(channel, key)
                    .await
                    .err()
                    .and_then(|error| refused("send the message again", error)),
                None => refused("send the message again", ChatError::NoSuchMessage),
            },
            ChatCall::Discard(number) => match key_of(number) {
                Some(key) => session
                    .discard_message(channel, key)
                    .await
                    .err()
                    .and_then(|error| refused("delete the message", error)),
                // It is gone already.
                None => None,
            },
            ChatCall::Delete(message) => session
                .delete_message(message)
                .await
                .err()
                .and_then(|error| refused("delete the message", error)),
            ChatCall::React {
                message,
                emoji,
                add,
            } => {
                let result = if add {
                    session.add_reaction(message, emoji).await
                } else {
                    session.remove_reaction(message, emoji).await
                };
                result
                    .err()
                    .and_then(|error| refused("react to the message", error))
            }
            ChatCall::Pin { message, pinned } => match session.set_pinned(message, pinned).await {
                Ok(()) => done(ChatDone::PinSet { pinned }),
                Err(error) => refused(
                    if pinned {
                        "pin the message"
                    } else {
                        "unpin the message"
                    },
                    error,
                ),
            },
            ChatCall::Pinned => done(ChatDone::Pins(session.pinned_messages(channel).await)),
            ChatCall::Search(query) => {
                let result = session
                    .search_messages(SearchQuery {
                        text: query.clone(),
                        channel_id: Some(channel),
                        ..SearchQuery::default()
                    })
                    .await
                    .map(|found| found.messages);
                done(ChatDone::Found { query, result })
            }
            ChatCall::Attach { room } => {
                // No path is made here: every one is the user's choice.
                let paths = self.ask_files(FileRequest::Attach).await?;
                let mut refusal = None;
                for path in paths.into_iter().take(room) {
                    if let Err(error) = session.upload(channel, NewUpload::file(path)).await {
                        refusal = Some(error);
                    }
                }
                refusal.and_then(|error| {
                    done(ChatDone::FileRefused {
                        upload: true,
                        error,
                    })
                })
            }
            ChatCall::CancelTransfer(number) => {
                if let Some(id) = transfer_of(number) {
                    session.cancel_transfer(id).await;
                }
                None
            }
            ChatCall::Download { attachment, again } => {
                // The name an attachment has is shown to the shell as a
                // suggestion and nothing else: where the file goes is what
                // the user chose there.
                let request = FileRequest::Save {
                    name: attachment.name.clone(),
                };
                let path = self.ask_files(request).await?.into_iter().next()?;
                if let Some(id) = again.and_then(transfer_of) {
                    session.cancel_transfer(id).await;
                }
                session
                    .download(&attachment, path)
                    .await
                    .err()
                    .and_then(|error| {
                        done(ChatDone::FileRefused {
                            upload: false,
                            error,
                        })
                    })
            }
        }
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
            Effect::Chat(ask) => self.chat(&engine, *ask).await,
            Effect::ChoosePicture => {
                let files = self.options.files.clone()?;
                // The shell's dialog and the read of the file both block.
                let chosen = tokio::task::spawn_blocking(move || {
                    match files(&FileRequest::Picture).into_iter().next() {
                        Some(path) => picture::read(&path).map(Some),
                        None => Ok(None),
                    }
                })
                .await
                .ok()?;
                Some(Outcome::PictureChosen(chosen))
            }
            Effect::SavePicture(crop) => {
                // Decoding and encoding take a moment: off the runtime.
                let cut = tokio::task::spawn_blocking(move || picture::cut(&crop))
                    .await
                    .ok()?;
                let saved = match cut {
                    Ok(bytes) => match engine.set_picture(Bytes::from(bytes)).await {
                        Ok(update) => Ok(update
                            .sessions
                            .iter()
                            .filter(|(_, taken)| taken.is_err())
                            .count()),
                        Err(error) => Err(text::picture_error_text(&error)),
                    },
                    Err(text) => Err(text),
                };
                if saved.is_ok() {
                    self.reload_rows(model, false).await;
                }
                Some(Outcome::PictureSaved(saved))
            }
            Effect::RemovePicture => {
                let removed = engine
                    .remove_picture()
                    .await
                    .map(|_| ())
                    .map_err(|error| text::picture_error_text(&error));
                if removed.is_ok() {
                    self.reload_rows(model, false).await;
                }
                Some(Outcome::PictureRemoved(removed))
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
    /// done. The engine is returned for a caller that waits for that
    /// ([`Engine::close`]).
    pub(super) fn stop(&self) -> Option<Arc<Engine>> {
        self.stop.send_replace(true);
        lock(&self.trust).take();
        lock(&self.engine).take()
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

/// Keeps the chat the window shows open in the engine, and no other: it
/// closes the chat that was open and opens the one that is wanted, always
/// the latest wish. It also tells the engine that the user types there.
pub(super) async fn keep_chat(shared: Arc<Shared>, model: ShellModel) {
    let mut wanted = shared.chat_wanted.subscribe();
    let mut stopped = shared.stopped();
    let mut open: Option<ChatKey> = None;
    let handle = |chat: ChatKey| {
        shared
            .engine()
            .and_then(|engine| Shared::handle(&engine, chat.session))
    };
    loop {
        if *stopped.borrow() {
            break;
        }
        let wish = *wanted.borrow_and_update();
        if wish != open {
            if let Some(old) = open.take()
                && let Some(session) = handle(old)
            {
                session.close_chat(old.channel).await;
            }
            if let Some(chat) = wish
                && let Some(session) = handle(chat)
            {
                open = Some(chat);
                // Opening waits for the first page. A wish that changes
                // meanwhile is not kept waiting: the engine goes on opening
                // this chat, and the next round closes it.
                let opened = tokio::select! {
                    _ = stopped.changed() => break,
                    _ = wanted.changed() => continue,
                    opened = session.open_chat(chat.channel) => opened,
                };
                shared.background(
                    &model,
                    Input::Outcome(Outcome::Chat {
                        chat,
                        done: ChatDone::Opened(opened),
                    }),
                );
            }
            // A chat whose session is not there stays closed until the
            // wish changes: nothing is tried again in a loop.
        }
        tokio::select! {
            _ = stopped.changed() => break,
            changed = wanted.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            () = shared.typing.notified() => {
                if let Some(chat) = open
                    && let Some(session) = handle(chat)
                {
                    session.typing(chat.channel).await;
                }
            }
        }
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
                    // A picture that arrived is not part of the state
                    // either: the changes name it.
                    let mut changes = session.changes();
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
                            update = changes.next() => match update {
                                Some(Update::Batch(batch)) => {
                                    let mut arrived = false;
                                    for change in batch.changes.iter() {
                                        if let Change::Picture(hash) = change {
                                            shared.picture_arrived(hash);
                                            arrived = true;
                                        }
                                    }
                                    // Everything else of a batch is in the
                                    // state, which has its own news.
                                    if !arrived {
                                        continue;
                                    }
                                }
                                Some(Update::Resync) => shared.pictures_missed(),
                                None => break,
                            },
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
