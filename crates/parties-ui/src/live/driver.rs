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
//! | Effects from a turn to the driver | [`EFFECT_QUEUE_CAPACITY`](super::limits::EFFECT_QUEUE_CAPACITY); a turn that cannot queue says "Too much is going on" |
//! | Effects running at once | [`MAX_EFFECTS_IN_FLIGHT`](super::limits::MAX_EFFECTS_IN_FLIGHT); the next waits in the queue |
//! | Watchers of sessions | One per session of the engine, which holds at most `parties_core::limits::MAX_SESSIONS` |
//! | Commands sent from inside a turn | [`MAX_DEFERRED_COMMANDS`] |
//! | The chat that is open | One: the newest wish wins, an older one is never queued |
//! | Pictures held for the window | [`MAX_SHOWN_PICTURES`] |
//! | Pictures of the images of messages | Asked for: `MAX_SHOWN_PREVIEWS`, the newest images of the chat on show. Held: `MAX_HELD_PREVIEWS` copies of at most `MAX_PREVIEW_PICTURE_BYTES` each (`PREVIEW_PICTURES_BYTES` together); the ones that were on show longest ago go first. Decoded: one file at a time, on the blocking pool (all in `limits`) |
//! | The stream that is watched | One: the newest wish wins, an older one is never queued |
//! | Stills of the streams on the tiles | Asked for: `MAX_SHOWN_STILLS` (in `limits`), the streams whose tiles are drawn; the newest wish wins. Held: a copy of each still the engine holds for the session, which is bounded there (`parties_core::limits::MAX_HELD_STREAM_PREVIEWS`), and of the one it took the place of: two PNGs a stream, of at most 384 KiB each |
//! | Surfaces of the streams on show | `MAX_SHOWN_STREAMS` (in `limits`): one per stream of the list a turn gives, which is that long at most. Each holds one picture of the toolkit and the buffers it recycles |
//! | Freezes of the watched streams | A window per stream the statistics of a session list, each of `MAX_FREEZE_MARKS` marks at most |
//! | The party the join dialog asks about | One: the newest wish wins, a query for an older one is dropped. How many queries a minute, and how many at once, is the engine's bound |
//!
//! # The address of the join dialog
//!
//! Which party the join dialog asks about is a wish as well
//! ([`keep_lookup`]). The address field is the toolkit's: it changes
//! without a command, so a lurq effect that reads it tells the task, as
//! one tells it that the user types in the chat. No turn runs for a
//! keystroke. The task waits until the field has been left alone for
//! [`LOOKUP_STILL`], lets one turn take its text, and asks the engine
//! about the party the turn then wants; a keystroke meanwhile ends the
//! query. A join link with a code does not wait: its turn runs at once and
//! fills the boxes of the code. Nothing of a query outlives its wish: the
//! future of the query is dropped with it, which closes its socket, and an
//! answer for another text than the field holds is not shown.
//!
//! What the saved parties answered is the engine's state: one task
//! ([`follow_queries`]) starts a turn when it changed, and the engine asks
//! them only while a turn has told it that Home is on show.
//!
//! # The stream on show
//!
//! Which stream is watched is a wish too ([`keep_stream`]), for the reason
//! the chat is one: asking and giving back are two calls that must not
//! overtake each other. The wish has two parts. The stream on show is
//! watched for as long as it is on show, and its sound is played all that
//! time. Its pictures follow what the window shows: for a stream whose
//! room left the middle of the window, or whose window left the screen,
//! the engine is told to take no pictures (it then asks the party for
//! the sound alone), and to take them again when the room is back. The
//! task says which stream it reads pictures of; they are read only while
//! that is the stream, so the last picture from before a pause is never
//! drawn as the first one after it.
//!
//! One second stream is watched next to it, and only one: the camera of
//! the member whose screen is on show, while it is drawn as a small
//! picture in a corner of that screen. It is a wish of its own with a
//! task of its own ([`keep_camera`]): watched while the picture is drawn,
//! given back when it is not. A camera has no sound, so there is nothing
//! to keep of it in between.
//!
//! The pictures of the streams on show have a task of their own
//! ([`keep_pictures`]): it copies each new picture of the engine's slots
//! into the picture the window draws, and no turn runs for a frame: the
//! toolkit draws the window again when a picture it shows has new pixels.
//! The slots do not say when a picture arrives, so while a stream
//! is on show the task looks at them every [`PICTURE_POLL`]; while none
//! is, it sleeps until one comes. A copy runs on the thread of the runtime
//! the task is on, never on the window's, and holds no lock of the core.
//!
//! The camera preview of the Video and sharing page is not a stream of a
//! room, and has a task of its own ([`keep_camera_preview`]): it follows
//! where the engine's preview stands, which is a turn, and copies its
//! pictures into the one picture the page draws, which is none. The
//! encoders the engine finds on this machine come once, as a turn
//! ([`follow_encoders`]).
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
//! # The pictures of images
//!
//! Which images of the chat on show are drawn as pictures is a wish as
//! well ([`keep_previews`]): a turn says which files the window wants, and
//! one task asks the engine for each, newest first. The engine fetches a
//! file once and says when it is there; the task then makes the small copy
//! the window draws ([`preview`]), on the blocking pool because decoding a
//! photograph takes a while, one file at a time, and a turn shows it. No
//! turn waits for a picture, and nothing is asked for while the chat is
//! not what the window draws: asking is what makes the engine fetch.
//!
//! An image the user attaches gets a small copy as well, for its chip in
//! the composer ([`Shared::picture_uploads`]): made from the file on this
//! device with the same bounds, on the blocking pool, one file at a time.
//! Nothing is asked of anybody for it, and it leaves with its upload.
//!
//! No lock is held across an `await`: the lock of the core guards plain
//! data and the view model's `apply`, which does not wait.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use parties_core::{
    CameraPreviewState, Change, ChatError, Connect, ConnectError, DeviceChoice, DeviceId,
    EncoderSurvey, Engine, InlineLookup, MessageKey, NamedKey, NewMessage, NewUpload, PictureHash,
    PictureLookup, PlatformServices, QueryFailure, RequestError, SearchQuery, SessionHandle,
    SessionId, SessionState, ShareKind as VideoKind, TransferId, TrustPrompt, Update,
    VideoDiagnostics, VideoError, VideoFrames,
};
use parties_identity::key_link::LinkStatement;
use parties_identity::{PhraseV2, passkey};
use parties_proto::bytes::Bytes;
use parties_proto::v2;
use parties_store::{IdentitySecret, NewKey, Store, StoreError};
use parties_transport::Refusal;
use tokio::sync::{Notify, Semaphore, mpsc, watch};
use tokio::task::JoinHandle;

use super::authenticator::{
    Answer as KeyAnswer, AskCredential, Attachment, AuthenticatorError, NewCredential,
};
use super::diagnostics::{DiagnosticsBook, DiagnosticsData, Sample, SessionSample, ShownPictures};
use super::effect::{
    Answer, Ask, ChatAsk, ChatCall, ChatDone, ChatKey, Connected, Effect, KeyFailure, Looked,
    Lookup, Outcome, Page, PageKind, PartyRequest, Rows, ShownStream, StreamKey, WantedPreview,
};
use super::limits::{
    AUDIT_PAGE, BAN_PAGE, CODE_PAGE, DIAGNOSTICS_SAMPLE_INTERVAL, DIAGNOSTICS_SETTLE,
    LINK_REPORT_TIMEOUT, LOOKUP_STILL, MAX_DEFERRED_COMMANDS, MAX_HELD_PREVIEWS, MAX_LINK_LINES,
    MAX_PREVIEW_FILE_BYTES, MAX_SHOWN_PICTURES, MAX_UNDRAWN_REMEMBERED, MAX_UPLOAD_PICTURES,
    MEMBER_PAGE, PICTURE_ASK_INTERVAL, PICTURE_POLL, PREVIEW_ASK_INTERVAL, PREVIEW_PICTURES_BYTES,
    QUIET_LOOKS, SLOT_POLL, TYPING_NOTICE_INTERVAL,
};
use super::picture;
use super::preview;
use super::project::{NoteBasis, note_basis, project, stream_source};
use super::route::{
    DiagnosticsWish, StreamWish, audio_changed, camera_preview_changed, camera_wish,
    capture_upkeep, chat_changed, chat_upkeep, devices_upkeep, diagnostics_in_view, full_screen,
    join_upkeep, kept_in_view, meter_effect, route, sessions_changed, settle, shown_streams,
    slider_settings, stats_in_view, stream_upkeep, stream_wish, wanted_chat, wanted_lookup,
    wanted_previews, wanted_stills, watch_effect, watch_steps, write_through,
};
use super::source::{
    AudioData, ClientData, Pictures, Previews, SessionKey, SessionRead, SessionSource, Sources,
    Still, Stills, UploadPictures, VideoData, party_id, reach_of, sessions_of,
};
use super::target::server_ref;
use super::text;
use super::video::{FreezeBook, Look, PictureCounters, PictureSource, Surface, UndecodableBook};
use super::view::{Owned, ViewState};
use super::{ApplyOn, FileRequest, LiveOptions};
use crate::commands::Command;
use crate::model::{
    FileKind, KeyKind, KeyLinkState, KeyStorage, KeyTask, PartyLinkLine, Picture, UpdateState,
    UserId,
};
use crate::view_model::{ShareThumbnail, ShellModel, StreamSurface};
use crate::{l10n, msg};
use lurq::images::ImageData;

mod thumbnails;

pub use self::thumbnails::ThumbnailCounters;
use self::thumbnails::WantedThumbnail;
pub(super) use self::thumbnails::keep_thumbnails;

/// Writes the display name the user typed at the first run.
fn set_display_name(store: &mut Store, name: String) -> Result<(), String> {
    let saved = |error: StoreError| text::store_error_text(&error);
    let mut account = store.account_settings().map_err(saved)?;
    account.display_name = name;
    store
        .set_account_settings(&account)
        .map_err(|error| match error {
            StoreError::Text { .. } => msg::name_not_usable().to_owned(),
            other => saved(other),
        })
}

/// Derives the identity key from what a credential answered and adds it
/// to the keys of this device: stored in the keystore with its recovery
/// phrase for a passkey, held for this run for a hardware key.
fn add_derived_key(
    store: &mut Store,
    platform: &dyn PlatformServices,
    kind: KeyKind,
    answer: &KeyAnswer,
) -> Result<parties_store::KeyId, String> {
    let (phrase, _) = passkey::unlock(answer.prf.expose(), None)
        .map_err(|_| msg::key_not_derived().to_owned())?;
    let secret = IdentitySecret::from_phrase(phrase);
    let label = text::key_label(kind);
    let new = match kind {
        KeyKind::Passkey => NewKey::Passkey {
            secret: &secret,
            credential_id: &answer.credential_id,
            label,
        },
        KeyKind::HardwareKey => NewKey::HardwareKey {
            secret: &secret,
            credential_id: &answer.credential_id,
            label,
        },
    };
    store
        .add_key(platform.keystore(), new, platform.now())
        .map_err(|error| match error {
            StoreError::KeyExists => msg::key_already_added().to_owned(),
            StoreError::Value {
                field: "credential id",
            } => msg::key_bad_credential().to_owned(),
            other => text::store_error_text(&other),
        })
}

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
    /// Whether the engine was told, after the last turn, that somebody
    /// looks at the saved parties.
    pub watching: bool,
    /// Whether the shell was told, after the last turn, that the window
    /// is to fill the screen.
    pub full_screen: bool,
}

/// The stream the engine is asked for on behalf of the window, and which
/// time of asking this is: a stream that was given back and asked for
/// again is the same stream of another round, with another picture slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Asked {
    stream: Option<StreamKey>,
    round: u64,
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
    /// The window is on the screen, or it is not any more.
    Shown(bool),
    /// What the updater of the shell does or found.
    Updates(UpdateState),
    /// The shell put this text into the address field of the join dialog
    /// for a link that was opened outside the window.
    OutsideLink(String),
    /// What the saved parties answered to the server query changed: the
    /// turn reads it, under the lock of the core, as it reads the
    /// sessions.
    Reach,
    /// The diagnostics were sampled, or left the show: what they are
    /// projected from now.
    Diagnostics(Arc<DiagnosticsData>),
    /// Where the engine's camera preview stands now.
    CameraPreview(CameraPreviewState),
    /// The engine has looked for the encoders of this machine.
    Encoders(Arc<EncoderSurvey>),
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

/// The stills of the streams of one session's room, as the window draws
/// them: one copy of each preview picture the engine holds, made once,
/// and with it the one it took the place of, which the tile shows until
/// the new one is decoded. Two pictures a stream at most.
#[derive(Default)]
struct SessionStills {
    /// The file of the engine each copy was made of. The engine hands
    /// out the same buffer for as long as it holds a preview, so a copy
    /// is made again only when the buffer is another one.
    made_of: BTreeMap<u32, Bytes>,
    /// What the window is given.
    ready: Stills,
}

impl SessionStills {
    /// Brings the copies in line with what the engine holds now.
    fn follow(&mut self, state: &SessionState) -> Stills {
        for (track, stream) in state.streams.iter() {
            let Some(preview) = &stream.preview else {
                continue;
            };
            let same = self.made_of.get(&track).is_some_and(|made_of| {
                made_of.as_ptr() == preview.png.as_ptr() && made_of.len() == preview.png.len()
            });
            if !same {
                self.made_of.insert(track, preview.png.clone());
                let ready = Arc::make_mut(&mut self.ready);
                let before = ready.remove(&track).map(|still| still.picture);
                ready.insert(
                    track,
                    Still {
                        picture: Picture::from_bytes(preview.png.to_vec()),
                        before,
                    },
                );
            }
        }
        // What the engine no longer holds is not kept: the stream ended,
        // or its still made room for another.
        let held = |track: &u32| {
            state
                .streams
                .get(*track)
                .is_some_and(|stream| stream.preview.is_some())
        };
        if !self.made_of.keys().all(held) {
            self.made_of.retain(|track, _| held(track));
            Arc::make_mut(&mut self.ready).retain(|track, _| held(track));
        }
        Arc::clone(&self.ready)
    }
}

/// The pictures of the images of messages the driver has made for the
/// window, within two bounds: [`MAX_HELD_PREVIEWS`] of them, and
/// [`PREVIEW_PICTURES_BYTES`] together. What was wanted longest ago goes
/// first; what is wanted now stays.
#[derive(Default)]
struct PreviewBook {
    /// What the window is given: the copy of each image, or `None` for a
    /// file that is no picture the window shows.
    ready: Previews,
    /// When each was last wanted, on the book's own counter.
    used: BTreeMap<PictureHash, u64>,
    clock: u64,
    /// The files the engine could not hand out, and when each is asked
    /// for again. Only files that are wanted now are remembered.
    again: BTreeMap<PictureHash, Instant>,
}

impl PreviewBook {
    /// The bytes of all copies held.
    fn bytes(&self) -> usize {
        self.ready
            .values()
            .flatten()
            .map(|picture| picture.bytes.len())
            .sum()
    }

    /// A new wish: what it wants and the book has is wanted now, a file
    /// whose time to be asked for again has come is forgotten so that it
    /// is, and what is beyond the bounds goes.
    fn keep(&mut self, wanted: &[WantedPreview], now: Instant) {
        self.clock += 1;
        self.again
            .retain(|hash, _| wanted.iter().any(|item| item.hash == *hash));
        let due: Vec<PictureHash> = self
            .again
            .iter()
            .filter(|(_, at)| **at <= now)
            .map(|(hash, _)| *hash)
            .collect();
        for hash in due {
            self.again.remove(&hash);
            self.used.remove(&hash);
            Arc::make_mut(&mut self.ready).remove(&hash);
        }
        for item in wanted {
            if self.ready.contains_key(&item.hash) {
                self.used.insert(item.hash, self.clock);
            }
        }
        self.trim();
    }

    /// Adds the copy of an image, or that its file is no picture.
    fn insert(&mut self, hash: PictureHash, picture: Option<Picture>) {
        Arc::make_mut(&mut self.ready).insert(hash, picture);
        self.used.insert(hash, self.clock);
        self.trim();
    }

    /// The engine could not hand a file out: it is a file card until
    /// `again`, and asked for again then.
    fn unavailable(&mut self, hash: PictureHash, again: Instant) {
        self.insert(hash, None);
        self.again.insert(hash, again);
    }

    /// Drops what was wanted longest ago until the book is within its
    /// bounds. What is wanted now is never dropped: there are fewer of
    /// those than the book holds.
    fn trim(&mut self) {
        while self.ready.len() > MAX_HELD_PREVIEWS || self.bytes() > PREVIEW_PICTURES_BYTES {
            let oldest = self
                .used
                .iter()
                .filter(|(_, used)| **used != self.clock)
                .min_by_key(|(_, used)| **used)
                .map(|(hash, _)| *hash);
            let Some(oldest) = oldest else {
                break;
            };
            self.used.remove(&oldest);
            self.again.remove(&oldest);
            Arc::make_mut(&mut self.ready).remove(&oldest);
        }
    }

    /// When the next file is asked for again.
    fn next_retry(&self) -> Option<Instant> {
        self.again.values().min().copied()
    }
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
    /// A credential the system made for a key of this kind and that was
    /// not read afterwards: the next try reads it instead of making one
    /// more. One at most; gone once it was read, or found useless.
    made_credential: Mutex<Option<(KeyKind, Vec<u8>)>>,
    /// The user closed the wait for the system's dialog since the request
    /// for a key began: a second dialog of the same request is not
    /// opened.
    key_cancelled: AtomicBool,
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
    /// How many effects were queued and have not run to their end: the
    /// ones in the queue, the one the runner holds while it waits for a
    /// place, and the ones that run. Counted here because neither the
    /// queue nor the places know of an effect in the runner's hand.
    effects_owed: AtomicUsize,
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
    /// The pictures of the images of messages.
    previews: Mutex<PreviewBook>,
    /// The images whose pictures the window wants: the newest images of
    /// the chat on show. The latest wish wins.
    previews_wanted: watch::Sender<Vec<WantedPreview>>,
    /// The engine ended the fetch of a file the window wants a picture
    /// of.
    preview_arrived: Notify,
    /// The small copies of the images attached to the message being
    /// written, for their chips: at most [`MAX_UPLOAD_PICTURES`], each
    /// gone with its upload.
    upload_pictures: Mutex<UploadPictures>,
    /// One place: taken while one of those copies is made, so that one
    /// file is decoded at a time, however many were attached.
    upload_decoding: Semaphore,
    /// The stream the window shows full size: the one that is to be
    /// watched in the engine, and whether its pictures are wanted. The
    /// latest wish wins.
    stream_wanted: watch::Sender<Option<StreamWish>>,
    /// The stream whose pictures the engine is asked for right now: set
    /// by the task that follows the wish, once the stream that was
    /// watched before has been given back. The pictures of a watched
    /// stream are read only while it is the one named here, and only
    /// from the picture slot of the round named here: a stream whose
    /// pictures were off and are on again has a new slot.
    stream_asked: watch::Sender<Asked>,
    /// The camera that is to be watched next to the stream on show: the
    /// one of the member whose screen that is, while its small picture is
    /// drawn. The latest wish wins.
    camera_wanted: watch::Sender<Option<StreamKey>>,
    /// The camera the engine is asked for right now, as `stream_asked`
    /// says it for the stream on show.
    camera_asked: watch::Sender<Asked>,
    /// The streams the window draws pictures of right now.
    streams_shown: watch::Sender<Vec<ShownStream>>,
    /// The streams whose tiles show a still right now: the engine is
    /// asked to fetch the preview pictures of these. The latest wish
    /// wins.
    stills_wanted: watch::Sender<Vec<StreamKey>>,
    /// The sources the share dialog wants small pictures of: those of
    /// the tab on show. `None` while the dialog is closed. The latest
    /// wish wins (`thumbnails`).
    thumbnails_wanted: watch::Sender<Option<Vec<WantedThumbnail>>>,
    /// The small pictures a turn off the window's thread left for it.
    thumbnails: Mutex<Option<Vec<ShareThumbnail>>>,
    /// How many small pictures the window was given, how many rounds
    /// over the sources ended, and how often the dialog listed again.
    thumbnail_pictures: AtomicU64,
    thumbnail_rounds: AtomicU64,
    thumbnail_listings: AtomicU64,
    /// The copies of the stills the engine holds, by session.
    stills: Mutex<BTreeMap<u32, SessionStills>>,
    /// Whether the statistics of the video are on show: a new sample of
    /// them starts a turn only then.
    stats_shown: AtomicBool,
    /// Whether what the engine keeps on disk is on show (the Storage
    /// page): a change of it starts a turn only then.
    kept_shown: AtomicBool,
    /// Which of the diagnostics are on show: the engine is sampled for
    /// them once a second while any is, and not at all otherwise. The
    /// latest wish wins.
    diagnostics_wanted: watch::Sender<DiagnosticsWish>,
    /// The samples of the diagnostics and the values of the last minute:
    /// emptied when the diagnostics leave the show.
    diagnostics: Mutex<DiagnosticsBook>,
    /// How many samples of the diagnostics were taken since the core
    /// started: it stands still while none is on show.
    diagnostics_samples: AtomicU64,
    /// How many pictures of each stream on show the window has drawn
    /// since the stream came on show, and where they come from: at most as
    /// many rows as streams are drawn at once.
    shown_counts: Mutex<BTreeMap<StreamKey, ShownPictures>>,
    /// When the freezes of the watched streams were counted.
    freezes: Mutex<FreezeBook>,
    /// What the notes of each session's shares were last made from (a
    /// share that goes out lower than it was set says so on its tile): a
    /// sample that changes it starts a turn, on show or not. A session
    /// without a share has no row, and a session that is gone loses its
    /// row: no more rows than the engine has sessions, of at most two
    /// shares each.
    held: Mutex<BTreeMap<u32, NoteBasis>>,
    /// The watched streams no decoder can be made for, and since when: a
    /// sample that changes them starts a turn, on show or not, as one
    /// that changes a note does, since the stream says so in place of its
    /// picture.
    undecodable: Mutex<UndecodableBook>,
    /// The live pictures a host that applies on its own thread has not
    /// been given yet.
    surfaces: Mutex<Option<Vec<StreamSurface>>>,
    /// The picture of the camera preview a host that applies on its own
    /// thread has not been given yet: `Some(None)` takes the picture
    /// away.
    preview_surface: Mutex<Option<Option<ImageData>>>,
    /// Pictures copied into a surface, pictures handed over as a texture,
    /// and pictures that could not be drawn.
    pictures_copied: AtomicU64,
    pictures_on_card: AtomicU64,
    pictures_undrawable: AtomicU64,
    /// The party the join dialog asks about: the one its address field
    /// names. The latest wish wins.
    lookup_wanted: watch::Sender<Option<Lookup>>,
    /// The address field of the join dialog was written by somebody else
    /// than the driver: the user, or the shell with a link from outside.
    address_changed: Notify,
    /// When that last happened, in milliseconds since `started`, plus one;
    /// 0 before the first time.
    address_at: AtomicU64,
    /// What the address field held when it was last written.
    address_seen: Mutex<String>,
    /// The address field was written and no turn has taken its text yet.
    address_dirty: AtomicBool,
    /// The address field got a join link that carries a code: a turn puts
    /// the code into its boxes without waiting for the field to be still.
    link_arrived: AtomicBool,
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
                watching: false,
                full_screen: false,
            }),
            effects,
            changed: Notify::new(),
            timer: Notify::new(),
            unapplied: AtomicBool::new(false),
            trust: Mutex::new(None),
            made_credential: Mutex::new(None),
            key_cancelled: AtomicBool::new(false),
            row_reads: AtomicU64::new(0),
            meter_shown: AtomicBool::new(false),
            level: AtomicU32::new(0.0_f32.to_bits()),
            audio_asked: AtomicU32::new(0),
            effects_owed: AtomicUsize::new(0),
            chat_wanted: watch::Sender::new(None),
            typing: Notify::new(),
            typed_at: AtomicU64::new(0),
            started: Instant::now(),
            pictures: Mutex::default(),
            previews: Mutex::default(),
            previews_wanted: watch::Sender::new(Vec::new()),
            preview_arrived: Notify::new(),
            upload_pictures: Mutex::default(),
            upload_decoding: Semaphore::new(1),
            stream_wanted: watch::Sender::new(None),
            stream_asked: watch::Sender::new(Asked::default()),
            camera_wanted: watch::Sender::new(None),
            camera_asked: watch::Sender::new(Asked::default()),
            streams_shown: watch::Sender::new(Vec::new()),
            stills_wanted: watch::Sender::new(Vec::new()),
            thumbnails_wanted: watch::Sender::new(None),
            thumbnails: Mutex::new(None),
            thumbnail_pictures: AtomicU64::new(0),
            thumbnail_rounds: AtomicU64::new(0),
            thumbnail_listings: AtomicU64::new(0),
            stills: Mutex::default(),
            stats_shown: AtomicBool::new(false),
            kept_shown: AtomicBool::new(false),
            diagnostics_wanted: watch::Sender::new(DiagnosticsWish::default()),
            diagnostics: Mutex::default(),
            diagnostics_samples: AtomicU64::new(0),
            shown_counts: Mutex::default(),
            freezes: Mutex::default(),
            held: Mutex::default(),
            undecodable: Mutex::default(),
            surfaces: Mutex::new(None),
            preview_surface: Mutex::new(None),
            pictures_copied: AtomicU64::new(0),
            pictures_on_card: AtomicU64::new(0),
            pictures_undrawable: AtomicU64::new(0),
            lookup_wanted: watch::Sender::new(None),
            address_changed: Notify::new(),
            address_at: AtomicU64::new(0),
            address_seen: Mutex::default(),
            address_dirty: AtomicBool::new(false),
            link_arrived: AtomicBool::new(false),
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
        if let Some(surfaces) = lock(&self.surfaces).take() {
            model.set_stream_surfaces(surfaces);
        }
        self.pump_thumbnails(model);
        if let Some(picture) = lock(&self.preview_surface).take() {
            model.set_camera_preview_surface(picture);
        }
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
        let place = (core.view.view, core.view.settings_page);
        let asked = match input {
            Input::Command(command) => route(&mut core.view, &core.sources, command, now_ms),
            Input::Outcome(outcome) => settle(&mut core.view, &core.sources, outcome, now_ms),
            Input::Sessions => self.take_sessions(core, now_ms),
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
            Input::Shown(shown) => {
                core.view.shown = shown;
                Vec::new()
            }
            Input::Updates(state) => {
                core.view.updates = Some(state);
                Vec::new()
            }
            Input::OutsideLink(link) => {
                // The field holds the link from this turn on, whichever
                // of the two the shell did first: the word stands for
                // as long as the field holds that text.
                if let Some(dialog) = &mut core.view.join {
                    link.clone_into(&mut dialog.code);
                    core.view.join_unasked = Some(link.trim().to_owned());
                }
                Vec::new()
            }
            Input::Reach => {
                if let Some(engine) = self.engine() {
                    core.sources.reach = reach_of(&engine.queries().state());
                }
                Vec::new()
            }
            Input::Diagnostics(data) => {
                core.sources.diagnostics = data;
                // The sample is of now, and so is what else the window
                // says of the sessions with it.
                self.take_sessions(core, now_ms)
            }
            Input::CameraPreview(state) => {
                let before = core::mem::replace(&mut core.sources.camera_preview, state);
                camera_preview_changed(
                    &mut core.view,
                    &before,
                    &core.sources.camera_preview,
                    now_ms,
                )
            }
            Input::Encoders(survey) => {
                core.sources.encoders = Some(survey);
                Vec::new()
            }
            Input::Refresh => Vec::new(),
        };
        write_through(&mut core.sources, &asked);
        effects.extend(asked);
        // A capture of a shortcut ends with the page it was started on.
        capture_upkeep(&mut core.view, place);
        // So do the microphone test and the camera preview, each with its
        // page; and the cameras are asked for when theirs comes into view.
        let kept = devices_upkeep(&mut core.view, &core.sources);
        write_through(&mut core.sources, &kept);
        effects.extend(kept);
        // What the engine keeps on disk: read by every turn, which costs
        // two looks at numbers in memory, and never the disk. A change of
        // it starts a turn of its own only while its page is in view.
        if let Some(engine) = self.engine() {
            core.sources.kept = engine.picture_cache().usage();
        }
        self.kept_shown
            .store(kept_in_view(&core.view), Ordering::Release);
        // The chat on show: what the window remembers of it, how far the
        // user has read, and which chat the engine is to have open.
        effects.extend(chat_upkeep(&mut core.view, &core.sources));
        let wanted = wanted_chat(&core.view, &core.sources);
        self.chat_wanted.send_if_modified(|open| {
            let changed = *open != wanted;
            *open = wanted;
            changed
        });
        // The images of the chat on show whose pictures the window draws:
        // the engine fetches a file when it is asked for, so only these
        // are.
        let wanted = wanted_previews(&core.view, &core.sources);
        self.previews_wanted.send_if_modified(|asked| {
            let changed = *asked != wanted;
            if changed {
                *asked = wanted;
            }
            changed
        });
        // The join dialog: a link fills the boxes of its code, the line
        // under its address is about the text the field holds, and the
        // party that text names is the one the engine is asked about.
        join_upkeep(&mut core.view);
        let wanted = wanted_lookup(&core.view);
        self.lookup_wanted.send_if_modified(|asked| {
            let changed = *asked != wanted;
            if changed {
                *asked = wanted;
            }
            changed
        });
        // The stream on show: it leaves with its room, it is the one
        // stream the engine watches for the window, and its pictures are
        // received and copied only while the room is in view. Its sound
        // goes on meanwhile.
        stream_upkeep(&mut core.view, &core.sources);
        let wanted = stream_wish(&core.view, &core.sources);
        self.stream_wanted.send_if_modified(|watched| {
            let changed = *watched != wanted;
            *watched = wanted;
            changed
        });
        // The camera of the member whose screen is on show, while it is a
        // small picture in a corner of the screen: the one second stream
        // the window watches, and only while that picture is drawn.
        let wanted = camera_wish(&core.view, &core.sources);
        self.camera_wanted.send_if_modified(|watched| {
            let changed = *watched != wanted;
            *watched = wanted;
            changed
        });
        // The whole screen is the shell's to give: it is told when the
        // wish changed, and never twice the same.
        let full = full_screen(&core.view, &core.sources);
        if full != core.full_screen {
            core.full_screen = full;
            if let Some(tell) = &self.options.full_screen {
                tell(full);
            }
        }
        let shown = shown_streams(&core.view, &core.sources);
        self.streams_shown.send_if_modified(|drawn| {
            let changed = *drawn != shown;
            if changed {
                *drawn = shown;
            }
            changed
        });
        // The tiles that show a still: the engine fetches the preview
        // pictures of these streams, and of no others.
        let stills = wanted_stills(&core.view, &core.sources);
        self.stills_wanted.send_if_modified(|asked| {
            let changed = *asked != stills;
            if changed {
                *asked = stills;
            }
            changed
        });
        // The small pictures of the share dialog are taken while it is
        // open, of the sources it shows.
        self.want_thumbnails(&core.view);
        // The statistics of the video start a turn only while they are on
        // show. When they come on show, what the engine has is read now.
        let stats = stats_in_view(&core.view, &core.sources);
        if stats && !self.stats_shown.swap(stats, Ordering::AcqRel) {
            self.changed.notify_one();
        } else if !stats {
            self.stats_shown.store(false, Ordering::Release);
        }
        // The diagnostics are sampled while a card or the overlay is on
        // show, and not at all otherwise.
        let wish = diagnostics_in_view(&core.view, &core.sources);
        self.diagnostics_wanted.send_if_modified(|shown| {
            let changed = *shown != wish;
            *shown = wish;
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
        // The saved parties are asked how they are while Home is on show,
        // and at no other time.
        if let Some(effect) = watch_effect(core.watching, &core.view) {
            core.watching = !core.watching;
            effects.push(effect);
        }
        // A whole projection carries the level its own path last brought,
        // so that the two agree.
        core.sources.audio.level = f32::from_bits(self.level.load(Ordering::Acquire));
        let mut effects = effects.into_iter();
        while let Some(effect) = effects.next() {
            let sets_audio = effect.sets_audio();
            if sets_audio {
                // Counted before it is queued: the effect may run at once.
                self.audio_asked.fetch_add(1, Ordering::AcqRel);
            }
            // Owed from before it is queued: the runner may take it at
            // once.
            self.effects_owed.fetch_add(1, Ordering::AcqRel);
            if let Err(refused) = self.effects.try_send(effect) {
                self.effects_owed.fetch_sub(1, Ordering::AcqRel);
                if sets_audio {
                    self.audio_asked.fetch_sub(1, Ordering::AcqRel);
                }
                // The engine was not told whether somebody looks at the
                // saved parties: the next turn tells it. It must not go on
                // asking them because a queue was full.
                let mut unsent = core::iter::once(refused.into_inner()).chain(effects);
                if unsent.any(|effect| matches!(effect, Effect::WatchParties(_))) {
                    core.watching = !core.watching;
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
            self.speak(core);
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

    /// Puts the language of the settings into use, if it is another than the
    /// one that is: the state this turn ends with is made in it.
    fn speak(&self, core: &mut Core) {
        let language = l10n::choose(
            core.sources.client.settings.app.language.as_deref(),
            &self.options.languages,
        );
        if language != parties_l10n::language() {
            parties_l10n::set_language(language);
            core.view.language_changed();
        }
    }

    /// Reads the sessions of the engine into the sources of a turn, and
    /// says what their change asks for.
    fn take_sessions(&self, core: &mut Core, now_ms: i64) -> Vec<Effect> {
        let Some((sessions, microphone)) = self.read_sessions() else {
            return Vec::new();
        };
        core.sources.microphone = microphone;
        let before = core::mem::replace(&mut core.sources.sessions, sessions);
        let effects = sessions_changed(&mut core.view, &before, &core.sources, now_ms);
        chat_changed(&mut core.view, &before, &core.sources, now_ms);
        effects
    }

    /// When the next notice leaves, as a wait from now.
    fn next_expiry(&self) -> Option<Duration> {
        let expires = lock(&self.core).view.next_expiry()?;
        let left = expires.saturating_sub(self.now_ms()).max(0);
        Some(Duration::from_millis(left.unsigned_abs()))
    }

    /// The sessions of the engine with their state, as they are now, and
    /// the one that has the microphone. Nothing here waits: the engine
    /// hands out what it holds.
    fn read_sessions(&self) -> Option<(Vec<SessionSource>, Option<SessionKey>)> {
        let engine = self.engine()?;
        let state = engine.state().engine();
        let now = self.started.elapsed();
        let read: BTreeMap<u32, (SessionHandle, SessionRead)> = {
            let mut freezes = lock(&self.freezes);
            // A session that is gone has no stream whose freezes count.
            freezes.keep_sessions(|key| state.sessions.iter().any(|kept| kept.id.get() == key));
            // Nor a share whose note could change.
            lock(&self.held)
                .retain(|key, _| state.sessions.iter().any(|kept| kept.id.get() == *key));
            // Nor a stream that could be without a decoder.
            lock(&self.undecodable)
                .keep_sessions(|key| state.sessions.iter().any(|kept| kept.id.get() == key));
            // Nor a tile that could show a still.
            let mut stills = lock(&self.stills);
            stills.retain(|key, _| state.sessions.iter().any(|kept| kept.id.get() == *key));
            state
                .sessions
                .iter()
                .filter_map(|summary| {
                    let session = engine.session(summary.id)?;
                    let session_state = session.state();
                    let read = SessionRead {
                        rtt: session.voice_diagnostics().rtt,
                        video: VideoData {
                            diagnostics: session.video_diagnostics(),
                            recent_freezes: freezes.recent(summary.id.get(), now),
                            stills: stills
                                .entry(summary.id.get())
                                .or_default()
                                .follow(&session_state),
                        },
                        state: session_state,
                    };
                    Some((summary.id.get(), (session, read)))
                })
                .collect()
        };
        let pictures = self.pictures(read.values().map(|(session, read)| (session, &*read.state)));
        // What the task that makes them has so far.
        let previews = Arc::clone(&lock(&self.previews).ready);
        // The copy of an attached image leaves with its upload: sent,
        // taken off, or gone with its session.
        let uploads = {
            let mut held = lock(&self.upload_pictures);
            let kept = |(session, upload): &(SessionKey, u64)| {
                read.get(&session.0).is_some_and(|(_, read)| {
                    read.state.transfers.ids().any(|id| id.get() == *upload)
                })
            };
            if !held.keys().all(kept) {
                Arc::make_mut(&mut held).retain(|key, _| kept(key));
            }
            Arc::clone(&held)
        };
        let sessions = sessions_of(&state, (&pictures, &previews), &uploads, |summary| {
            read.get(&summary.id.get()).map(|(_, read)| read.clone())
        });
        let microphone = state.microphone.map(|id| SessionKey(id.get()));
        Some((sessions, microphone))
    }

    /// Makes the small copies of the images that were just attached, for
    /// their chips in the composer: `attached` names each upload and the
    /// file it reads. A copy is made from the file on this device
    /// ([`upload_picture`]), off the threads of the runtime, one file at a
    /// time; a turn then shows it. A file that is no picture the window
    /// shows keeps the sign of its kind, and so does one beyond the copies
    /// the window holds. Nothing is asked of the party.
    fn picture_uploads(self: &Arc<Self>, session: SessionKey, attached: Vec<(u64, PathBuf)>) {
        if attached.is_empty() {
            return;
        }
        let shared = Arc::clone(self);
        tokio::spawn(async move {
            // The place is given back when the task ends.
            let _place = shared.upload_decoding.acquire().await;
            for (upload, path) in attached {
                if *shared.stopped().borrow() {
                    break;
                }
                let made = tokio::task::spawn_blocking(move || upload_picture(&path))
                    .await
                    .ok()
                    .flatten();
                let Some(picture) = made else {
                    continue;
                };
                {
                    let mut held = lock(&shared.upload_pictures);
                    if held.len() >= MAX_UPLOAD_PICTURES {
                        break;
                    }
                    Arc::make_mut(&mut held).insert((session, upload), picture);
                }
                // A turn reads the copies and shows what is new.
                shared.changed.notify_one();
            }
        });
    }

    /// A session published new statistics of its video: the freezes of the
    /// streams it watches are counted from every sample, whether or not
    /// the statistics are on show. Returns whether a turn is worth it:
    /// they are on show, or what a share of the user says about going out
    /// lower than it was set has changed, which stands on the tile of the
    /// share whether or not anybody reads the numbers, or a watched stream
    /// lost its decoder or got one again, which stands in place of its
    /// picture.
    ///
    /// A stream that has been without a decoder for longer than a switch
    /// of its codec takes is given its one notice from here.
    fn video_sampled(
        self: &Arc<Self>,
        model: &ShellModel,
        session: u32,
        sample: &VideoDiagnostics,
    ) -> bool {
        let now = self.started.elapsed();
        lock(&self.freezes).sample(session, sample, now);
        let undecodable = lock(&self.undecodable).sample(session, sample, now);
        for (_, codec) in undecodable.overdue {
            self.background(model, Input::Outcome(Outcome::Undecodable { codec }));
        }
        let basis = note_basis(sample);
        let noted = {
            let mut held = lock(&self.held);
            if basis.is_empty() {
                held.remove(&session).is_some()
            } else if held.get(&session) == Some(&basis) {
                false
            } else {
                held.insert(session, basis);
                true
            }
        };
        noted || undecodable.changed || self.stats_shown.load(Ordering::Acquire)
    }

    /// Where the pictures of a stream are read, once the engine has them:
    /// of a stream that is watched, or of a share of the user that is
    /// live. Never waits.
    fn frames_of(&self, stream: StreamKey) -> Option<VideoFrames> {
        let engine = self.engine()?;
        let session = Self::session_id(&engine, stream.session)?;
        engine.video().frames(session, stream.track)
    }

    /// Gives the window the live pictures there are now. Like the level of
    /// the microphone it takes no turn; a host that applies on its own
    /// thread is given them there.
    fn show_surfaces(&self, model: &ShellModel, surfaces: Vec<StreamSurface>) {
        if self.options.apply == ApplyOn::Driver {
            model.set_stream_surfaces(surfaces);
        } else {
            *lock(&self.surfaces) = Some(surfaces);
            self.unapplied.store(true, Ordering::Release);
            if let Some(wake) = &self.options.wake {
                wake();
            }
        }
    }

    /// Gives the window the picture of the camera preview, or takes it
    /// away. Like the pictures of the streams it takes no turn.
    fn show_preview(&self, model: &ShellModel, picture: Option<ImageData>) {
        if self.options.apply == ApplyOn::Driver {
            model.set_camera_preview_surface(picture);
        } else {
            *lock(&self.preview_surface) = Some(picture);
            self.unapplied.store(true, Ordering::Release);
            if let Some(wake) = &self.options.wake {
                wake();
            }
        }
    }

    /// How many samples of the diagnostics were taken since the core
    /// started.
    pub(super) fn diagnostics_samples(&self) -> u64 {
        self.diagnostics_samples.load(Ordering::Acquire)
    }

    /// One sample of the diagnostics: everything the engine says right
    /// now, and what the minute before it makes of it. `audio` is the
    /// handle the sampler keeps: making one wakes the audio thread.
    ///
    /// The server is asked how it sees the connection only for the
    /// overlay, which is what shows it, and only of the session the
    /// overlay is about; it is given [`LINK_REPORT_TIMEOUT`].
    async fn sample_diagnostics(
        &self,
        audio: &parties_core::AudioControl,
        wish: DiagnosticsWish,
    ) -> DiagnosticsData {
        let Some(engine) = self.engine() else {
            return DiagnosticsData::default();
        };
        let playout = audio.playout();
        // The session the overlay is about: the one whose room is played,
        // else the party in front.
        let front = {
            let core = lock(&self.core);
            core.view
                .front
                .and_then(|party| core.sources.session_of(party))
                .map(|session| session.key.0)
        };
        let asked = wish
            .overlay
            .then(|| playout.session.map(|id| id.get()).or(front))
            .flatten();
        let shown = lock(&self.shown_counts).clone();
        let mut sessions = Vec::new();
        for id in engine.sessions() {
            let Some(session) = engine.session(id) else {
                continue;
            };
            let connected = session.state().connection.is_connected();
            let report = if asked == Some(id.get()) && connected {
                tokio::time::timeout(LINK_REPORT_TIMEOUT, engine.request(id, v2::LinkReport {}))
                    .await
                    .ok()
                    .and_then(Result::ok)
            } else {
                None
            };
            sessions.push(SessionSample {
                key: id.get(),
                link: session.session_diagnostics(),
                voice: session.voice_diagnostics(),
                video: session.video_diagnostics(),
                report,
                shown: shown
                    .iter()
                    .filter(|(stream, _)| stream.session.0 == id.get())
                    .map(|(stream, drawn)| (stream.track, *drawn))
                    .collect(),
            });
        }
        let sample = Sample {
            at: self.started.elapsed(),
            sessions,
            played: playout.session.map(|id| id.get()),
            playout,
            levels: audio.levels(),
            memory: engine.diagnostics().process_memory(),
        };
        self.diagnostics_samples.fetch_add(1, Ordering::AcqRel);
        lock(&self.diagnostics).record(sample)
    }

    /// Counts a picture `surface` has just drawn.
    fn count_picture(&self, surface: &Surface) {
        let counter = if surface.on_card() {
            &self.pictures_on_card
        } else {
            &self.pictures_copied
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    /// What became of the pictures of the streams on show so far.
    pub(super) fn picture_counters(&self) -> PictureCounters {
        PictureCounters {
            copied: self.pictures_copied.load(Ordering::Relaxed),
            on_card: self.pictures_on_card.load(Ordering::Relaxed),
            undrawable: self.pictures_undrawable.load(Ordering::Relaxed),
        }
    }

    /// Starts to watch a stream.
    async fn watch(&self, stream: StreamKey) -> Result<(), VideoError> {
        let engine = self.engine().ok_or(VideoError::NoSuchSession)?;
        let session = Self::session_id(&engine, stream.session).ok_or(VideoError::NoSuchSession)?;
        engine.video().watch(session, stream.track).await
    }

    /// Gives a stream back. One that ended, or whose room or session did,
    /// is given back already: that is no news.
    async fn unwatch(&self, stream: StreamKey) {
        let Some(engine) = self.engine() else {
            return;
        };
        if let Some(session) = Self::session_id(&engine, stream.session) {
            let _ = engine.video().unwatch(session, stream.track).await;
        }
    }

    /// Tells the engine which streams of a session's room have a tile
    /// that shows a still: it fetches the preview pictures of these. A
    /// session that ended meanwhile has none to fetch: that is no news.
    async fn show_stills(&self, session: SessionKey, tracks: &[u32]) {
        let Some(engine) = self.engine() else {
            return;
        };
        if let Some(session) = Self::session_id(&engine, session) {
            let _ = engine.video().show_previews(session, tracks).await;
        }
    }

    /// Turns the pictures of a watched stream off or on. The stream stays
    /// watched, and heard. A stream that ended meanwhile has none to turn:
    /// that is no news.
    async fn set_pictures(&self, stream: StreamKey, pictures: bool) {
        let Some(engine) = self.engine() else {
            return;
        };
        if let Some(session) = Self::session_id(&engine, stream.session) {
            let _ = engine
                .video()
                .set_pictures(session, stream.track, pictures)
                .await;
        }
    }

    /// The profile pictures of the members the sessions mirror and the
    /// pictures of their parties, as far as the engine has them. Nothing here waits: a picture the engine does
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
            // The picture of the party first: the bound on how many are
            // shown is for the members.
            let hashes = core::iter::once(&state.settings.picture_sha512).chain(
                state
                    .members
                    .values()
                    .map(|member| &**member)
                    .chain(core::iter::once(&*state.me))
                    .map(|member| &member.picture_sha512),
            );
            for hash in hashes {
                let Some(hash) = PictureHash::from_slice(hash) else {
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
        // What neither a member nor a party has any more is not kept.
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

    /// The window is on the screen, or it is not any more.
    pub(super) fn set_shown(self: &Arc<Self>, model: &ShellModel, shown: bool) {
        self.background(model, Input::Shown(shown));
    }

    /// What the updater does or found.
    pub(super) fn set_updates(self: &Arc<Self>, model: &ShellModel, state: UpdateState) {
        self.background(model, Input::Updates(state));
    }

    /// The shell put `link` into the address field of the join dialog for
    /// a link that was opened outside the window.
    pub(super) fn outside_link(self: &Arc<Self>, model: &ShellModel, link: &str) {
        self.background(model, Input::OutsideLink(link.to_owned()));
    }

    /// The address field of the join dialog was written. Called by whoever
    /// wrote it, on their thread, so it only compares two texts and looks
    /// at the clock: the task that asks about the address is woken, and no
    /// turn runs here.
    pub(super) fn address_typed(&self, text: &str) {
        {
            let mut seen = lock(&self.address_seen);
            if *seen == text {
                return;
            }
            text.clone_into(&mut seen);
        }
        // A state the driver applies is not the user typing.
        if APPLYING.get() {
            return;
        }
        let now = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX - 1) + 1;
        self.address_at.store(now, Ordering::Release);
        self.address_dirty.store(true, Ordering::Release);
        // What the new text holds is said at once, by a turn that sends
        // nothing: only asking the party waits for the field to be still.
        self.link_arrived.store(true, Ordering::Release);
        self.address_changed.notify_one();
    }

    /// How much longer the address field has to be left alone before the
    /// party it names is asked about; `None` once it has been still for
    /// [`LOOKUP_STILL`].
    fn address_unsettled(&self) -> Option<Duration> {
        let at = self.address_at.load(Ordering::Acquire);
        if at == 0 {
            return None;
        }
        let now = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX - 1) + 1;
        let needed = u64::try_from(LOOKUP_STILL.as_millis()).unwrap_or(u64::MAX);
        let still = now.saturating_sub(at);
        (still < needed).then(|| Duration::from_millis(needed - still))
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
        let refused = |failed: &str, error: ChatError| {
            done(ChatDone::Refused {
                failed: failed.to_owned(),
                error,
            })
        };
        let Some(session) = Self::handle(engine, chat.session) else {
            // The session is gone, and its chat with it: only what the
            // user is waiting for says so.
            let gone = ChatError::Request(RequestError::NoSuchSession);
            return match call {
                ChatCall::Send {
                    draft, reply_to, ..
                } => done(ChatDone::NotSent {
                    draft,
                    reply_to,
                    error: gone,
                }),
                ChatCall::Edit { message, draft, .. } => done(ChatDone::NotEdited {
                    message,
                    draft,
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
                .and_then(|error| refused(msg::failed_load_older(), error)),
            ChatCall::JumpTo(message) => done(ChatDone::Jumped {
                message,
                result: session.jump_to_message(channel, message).await,
            }),
            ChatCall::JumpToLatest => session
                .jump_to_latest(channel)
                .await
                .err()
                .and_then(|error| refused(msg::failed_go_newest(), error)),
            ChatCall::MarkRead(message) => {
                session.mark_read(channel, message).await;
                None
            }
            ChatCall::Send {
                text,
                mentions,
                draft,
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
                    text,
                    reply_to,
                    attachments: uploads.into_iter().filter_map(transfer_of).collect(),
                    // Who the composer's list of names was used for.
                    mentions,
                };
                match session.send_message(channel, message).await {
                    Ok(_) => None,
                    Err(error) => done(ChatDone::NotSent {
                        draft,
                        reply_to,
                        error,
                    }),
                }
            }
            ChatCall::Edit {
                message,
                text,
                mentions,
                draft,
            } => match session
                .edit_message(channel, message, &text, mentions)
                .await
            {
                Ok(()) => None,
                Err(error) => done(ChatDone::NotEdited {
                    message,
                    draft,
                    error,
                }),
            },
            ChatCall::Retry(number) => match key_of(number) {
                Some(key) => session
                    .retry_message(channel, key)
                    .await
                    .err()
                    .and_then(|error| refused(msg::failed_send_again(), error)),
                None => refused(msg::failed_send_again(), ChatError::NoSuchMessage),
            },
            ChatCall::Discard(number) => match key_of(number) {
                Some(key) => session
                    .discard_message(channel, key)
                    .await
                    .err()
                    .and_then(|error| refused(msg::failed_delete_message(), error)),
                // It is gone already.
                None => None,
            },
            ChatCall::Delete(message) => session
                .delete_message(message)
                .await
                .err()
                .and_then(|error| refused(msg::failed_delete_message(), error)),
            ChatCall::React {
                message,
                emoji,
                add,
            } => {
                let result = if add {
                    session.add_reaction(message, &emoji).await
                } else {
                    session.remove_reaction(message, &emoji).await
                };
                result
                    .err()
                    .and_then(|error| refused(msg::failed_react(), error))
            }
            ChatCall::Pin { message, pinned } => match session.set_pinned(message, pinned).await {
                Ok(()) => done(ChatDone::PinSet { pinned }),
                Err(error) => refused(
                    if pinned {
                        msg::failed_pin()
                    } else {
                        msg::failed_unpin()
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
                // The uploads whose file is called an image: each gets a
                // small copy for its chip. What a file is, is read from
                // its bytes when the copy is made.
                let mut pictured = Vec::new();
                for path in paths.into_iter().take(room) {
                    let upload = NewUpload::file(path.clone());
                    let image = FileKind::of(&upload.name, "") == FileKind::Image;
                    match session.upload(channel, upload).await {
                        Ok(id) if image => pictured.push((id.get(), path)),
                        Ok(_) => {}
                        Err(error) => refusal = Some(error),
                    }
                }
                self.picture_uploads(chat.session, pictured);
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
                (
                    result,
                    seq,
                    ClientData::load(store, shared.platform.keystore()),
                )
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
            Err(ConnectError::LinkContradictsPin { pinned, link }) => {
                return Connected::CodeNamesNewKey {
                    known: pinned,
                    named: link,
                };
            }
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
                    Some(text) => (
                        PhraseV2::parse(&text).map_err(text::phrase_error_text)?,
                        Vec::new(),
                    ),
                    None => {
                        let phrase = PhraseV2::generate();
                        let words = phrase.expose().split(' ').map(str::to_owned).collect();
                        (phrase, words)
                    }
                };
                let saved = |error: StoreError| text::store_error_text(&error);
                if let Some(name) = name {
                    set_display_name(store, name)?;
                }
                let secret = IdentitySecret::from_phrase(phrase);
                store
                    .add_key(
                        platform.keystore(),
                        NewKey::Device {
                            secret: &secret,
                            label: msg::key_label_device(),
                        },
                        platform.now(),
                    )
                    .map_err(saved)?;
                Ok(words)
            })
            .await;
        let Some((result, seq, rows)) = stored else {
            return Outcome::IdentityFailed(msg::connect_closing().to_owned());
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

    /// Puts the key of the identity on record back into the keystore from
    /// its recovery phrase: "Enter your recovery phrase". The phrase of
    /// another key is refused, and the step says so.
    async fn restore_secret(self: &Arc<Self>, model: &ShellModel, phrase: String) -> Outcome {
        let stored = self
            .with_rows(move |store, platform| -> Result<(), String> {
                let phrase = PhraseV2::parse(&phrase).map_err(text::phrase_error_text)?;
                let secret = IdentitySecret::from_phrase(phrase);
                let key = store
                    .identity()
                    .map_err(|error| text::store_error_text(&error))?
                    .ok_or_else(|| msg::no_identity_here().to_owned())?
                    .primary;
                store
                    .restore_secret(platform.keystore(), key.id, &secret)
                    .map_err(|error| match error {
                        StoreError::KeyMismatch => msg::phrase_of_another_key().to_owned(),
                        other => text::store_error_text(&other),
                    })
            })
            .await;
        let Some((result, seq, rows)) = stored else {
            return Outcome::IdentityFailed(msg::connect_closing().to_owned());
        };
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
        match result {
            Ok(()) => Outcome::IdentityRestored,
            Err(text) => Outcome::IdentityFailed(text),
        }
    }

    // -----------------------------------------------------------------
    // Passkeys and hardware keys
    // -----------------------------------------------------------------

    /// Asks the system for a new credential and reads its secret: two
    /// dialogs of the system, one after the other. No authenticator hands
    /// the secret out with the credential it has just made, so the second
    /// request is what tells whether the credential can give one at all.
    ///
    /// A credential that was made and then not read (the user closed the
    /// second dialog) is remembered: the next try reads it instead of
    /// making one more.
    async fn make_credential(
        self: &Arc<Self>,
        kind: KeyKind,
        user_name: String,
        exclude: Vec<Vec<u8>>,
    ) -> Result<KeyAnswer, AuthenticatorError> {
        let authenticator = self
            .options
            .authenticator
            .clone()
            .ok_or(AuthenticatorError::Unavailable)?;
        let shared = Arc::clone(self);
        self.key_cancelled.store(false, Ordering::Release);
        tokio::task::spawn_blocking(move || {
            let attachment = Attachment::of(kind);
            let remembered = lock(&shared.made_credential)
                .take()
                .filter(|(made_for, _)| *made_for == kind)
                .map(|(_, id)| id);
            let credential_id = match remembered {
                Some(id) => id,
                None => {
                    authenticator
                        .make(&NewCredential {
                            attachment,
                            user_name,
                            user_handle: passkey::new_user_handle(),
                            exclude,
                        })?
                        .credential_id
                }
            };
            // "Cancel" in the window between the two dialogs ended
            // nothing of the system's: the second is not opened. The
            // credential is there for the next try.
            if shared.key_cancelled.load(Ordering::Acquire) {
                *lock(&shared.made_credential) = Some((kind, credential_id));
                return Err(AuthenticatorError::Cancelled);
            }
            let answer = authenticator.ask(&AskCredential {
                attachment,
                credential: Some(credential_id.clone()),
            });
            match answer {
                // Another credential than the one that was asked is not
                // the one that was made.
                Ok(answer) if answer.credential_id != credential_id => {
                    Err(AuthenticatorError::NoCredential)
                }
                Ok(answer) => Ok(answer),
                Err(error) => {
                    // The credential is still there to be read, unless it
                    // is gone or of no use.
                    if !matches!(
                        error,
                        AuthenticatorError::NoPrf | AuthenticatorError::NoCredential
                    ) {
                        *lock(&shared.made_credential) = Some((kind, credential_id));
                    }
                    Err(error)
                }
            }
        })
        .await
        .unwrap_or(Err(AuthenticatorError::Cancelled))
    }

    /// Asks a credential that exists for its secret: the one on record, or
    /// with `None` whichever the user chooses.
    async fn ask_credential(
        self: &Arc<Self>,
        kind: KeyKind,
        credential: Option<Vec<u8>>,
    ) -> Result<KeyAnswer, AuthenticatorError> {
        let authenticator = self
            .options
            .authenticator
            .clone()
            .ok_or(AuthenticatorError::Unavailable)?;
        tokio::task::spawn_blocking(move || {
            authenticator.ask(&AskCredential {
                attachment: Attachment::of(kind),
                credential,
            })
        })
        .await
        .unwrap_or(Err(AuthenticatorError::Cancelled))
    }

    /// Gives the window the rows a write to the client database left.
    fn rows_changed(
        self: &Arc<Self>,
        model: &ShellModel,
        seq: u64,
        rows: Result<ClientData, StoreError>,
        settings: bool,
    ) {
        if let Ok(rows) = rows {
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

    /// The first run with a key in a passkey or on a hardware key: makes
    /// the credential, derives the identity from its secret and stores it.
    async fn create_key_identity(
        self: &Arc<Self>,
        model: &ShellModel,
        name: String,
        kind: KeyKind,
    ) -> Outcome {
        let failed = |failure| Outcome::KeyFailed {
            kind,
            task: KeyTask::Create,
            failure,
        };
        let answer = match self.make_credential(kind, name.clone(), Vec::new()).await {
            Ok(answer) => answer,
            Err(error) => return failed(KeyFailure::Asked(error)),
        };
        // A key in a passkey has a recovery phrase, which the user writes
        // down next; a key on a hardware key has none (doc 13, 6.7 and
        // 7.2).
        let words = (kind == KeyKind::Passkey).then(|| {
            passkey::recovery_phrase(answer.prf.expose())
                .expose()
                .split(' ')
                .map(str::to_owned)
                .collect()
        });
        let stored = self
            .with_rows(move |store, platform| -> Result<(), String> {
                set_display_name(store, name)?;
                add_derived_key(store, platform, kind, &answer).map(|_| ())
            })
            .await;
        let Some((result, seq, rows)) = stored else {
            return failed(KeyFailure::NotKept(msg::connect_closing().to_owned()));
        };
        self.rows_changed(model, seq, rows, true);
        match result {
            Ok(()) => {
                // It was read and kept: there is nothing to read again.
                *lock(&self.made_credential) = None;
                Outcome::KeyIdentityCreated { words }
            }
            Err(text) => failed(KeyFailure::NotKept(text)),
        }
    }

    /// "I already have a key", with a passkey or a hardware key: the user
    /// chooses the credential in the system's dialog, and the identity it
    /// gives becomes the identity of this device.
    async fn restore_key_identity(self: &Arc<Self>, model: &ShellModel, kind: KeyKind) -> Outcome {
        let failed = |failure| Outcome::KeyFailed {
            kind,
            task: KeyTask::Restore,
            failure,
        };
        let answer = match self.ask_credential(kind, None).await {
            Ok(answer) => answer,
            Err(error) => return failed(KeyFailure::Asked(error)),
        };
        let stored = self
            .with_rows(move |store, platform| {
                add_derived_key(store, platform, kind, &answer).map(|_| ())
            })
            .await;
        let Some((result, seq, rows)) = stored else {
            return failed(KeyFailure::NotKept(msg::connect_closing().to_owned()));
        };
        self.rows_changed(model, seq, rows, false);
        match result {
            Ok(()) => Outcome::IdentityRestored,
            Err(text) => failed(KeyFailure::NotKept(text)),
        }
    }

    /// Asks the passkey or the hardware key on record for the key of the
    /// identity, and gives it back to the keystore: stored for a passkey,
    /// held for this run for a hardware key. A key of another identity is
    /// refused, and nothing is written.
    async fn unlock_key(self: &Arc<Self>, model: &ShellModel, kind: KeyKind) -> Outcome {
        let failed = |failure| Outcome::KeyFailed {
            kind,
            task: KeyTask::Unlock,
            failure,
        };
        let closing = || KeyFailure::NotKept(msg::connect_closing().to_owned());
        let Some(engine) = self.engine() else {
            return failed(closing());
        };
        let Some(record) = engine.with_store(|store| store.identity()).await else {
            return failed(closing());
        };
        let primary = match record {
            Ok(Some(identity)) => identity.primary,
            Ok(None) => {
                return failed(KeyFailure::NotKept(msg::no_identity_here().to_owned()));
            }
            Err(error) => return failed(KeyFailure::NotKept(text::store_error_text(&error))),
        };
        let answer = match self
            .ask_credential(kind, primary.credential_id.clone())
            .await
        {
            Ok(answer) => answer,
            Err(error) => return failed(KeyFailure::Asked(error)),
        };
        let expected = primary.fingerprint();
        let Ok((phrase, _)) = passkey::unlock(answer.prf.expose(), expected.as_ref()) else {
            return failed(KeyFailure::WrongKey);
        };
        let stored = self
            .with_rows(move |store, platform| {
                store.restore_secret(
                    platform.keystore(),
                    primary.id,
                    &IdentitySecret::from_phrase(phrase),
                )
            })
            .await;
        let Some((result, seq, rows)) = stored else {
            return failed(closing());
        };
        self.rows_changed(model, seq, rows, false);
        match result {
            Ok(()) => Outcome::IdentityRestored,
            Err(StoreError::KeyMismatch) => failed(KeyFailure::WrongKey),
            Err(error) => failed(KeyFailure::NotKept(text::store_error_text(&error))),
        }
    }

    /// "Show recovery phrase" of an identity whose key is in a passkey:
    /// the passkey is asked, as at an unlock, and the words are those of
    /// the key it gives, which must be the key of the identity. `None`
    /// when the key of the identity is not in a passkey: the words are
    /// read from this device then.
    async fn reveal_from_passkey(self: &Arc<Self>, engine: &Engine) -> Option<Outcome> {
        let failed = |failure| Outcome::KeyFailed {
            kind: KeyKind::Passkey,
            task: KeyTask::Reveal,
            failure,
        };
        let primary = match engine.with_store(|store| store.identity()).await? {
            Ok(Some(identity)) => identity.primary,
            Ok(None) => return None,
            Err(error) => {
                return Some(failed(KeyFailure::NotKept(text::store_error_text(&error))));
            }
        };
        if primary.home != parties_store::KeyHome::Passkey {
            return None;
        }
        let answer = match self
            .ask_credential(KeyKind::Passkey, primary.credential_id.clone())
            .await
        {
            Ok(answer) => answer,
            Err(error) => return Some(failed(KeyFailure::Asked(error))),
        };
        let expected = primary.fingerprint();
        let Ok((phrase, _)) = passkey::unlock(answer.prf.expose(), expected.as_ref()) else {
            return Some(failed(KeyFailure::WrongKey));
        };
        let words = phrase.expose().split(' ').map(str::to_owned).collect();
        Some(Outcome::RecoveryPhrase(Ok(words)))
    }

    /// "Add a passkey", "Add a hardware key": one more key of the
    /// identity. It is made, stored, and linked to every party that is
    /// connected; the others are linked when they connect.
    async fn add_key(self: &Arc<Self>, model: &ShellModel, kind: KeyKind) -> Outcome {
        let failed = |failure| Outcome::KeyFailed {
            kind,
            task: KeyTask::Add,
            failure,
        };
        let closing = || KeyFailure::NotKept(msg::connect_closing().to_owned());
        let Some(engine) = self.engine() else {
            return failed(closing());
        };
        // An authenticator that holds a key of the identity already makes
        // no second one.
        let read = engine
            .with_store(|store| -> Result<(String, Vec<Vec<u8>>), StoreError> {
                let exclude = store
                    .keys()?
                    .into_iter()
                    .filter_map(|key| key.credential_id)
                    .collect();
                Ok((store.account_settings()?.display_name, exclude))
            })
            .await;
        let (name, exclude) = match read {
            Some(Ok(read)) => read,
            Some(Err(error)) => {
                return failed(KeyFailure::NotKept(text::store_error_text(&error)));
            }
            None => return failed(closing()),
        };
        let answer = match self.make_credential(kind, name, exclude).await {
            Ok(answer) => answer,
            Err(error) => return failed(KeyFailure::Asked(error)),
        };
        let stored = self
            .with_rows(move |store, platform| add_derived_key(store, platform, kind, &answer))
            .await;
        let Some((result, seq, rows)) = stored else {
            return failed(closing());
        };
        self.rows_changed(model, seq, rows, false);
        let key = match result {
            Ok(key) => key,
            Err(text) => return failed(KeyFailure::NotKept(text)),
        };
        *lock(&self.made_credential) = None;
        let links = self.link_everywhere(&engine, key).await;
        // The rows of "Your keys" follow what was linked.
        self.reload_rows(model, false).await;
        Outcome::KeyAdded {
            kind,
            key: u32::try_from(key.get()).unwrap_or(0),
            links,
        }
    }

    /// Links a key to every party of the list that is connected, and says
    /// how far each party is.
    async fn link_everywhere(
        self: &Arc<Self>,
        engine: &Engine,
        key: parties_store::KeyId,
    ) -> Vec<PartyLinkLine> {
        let parties = engine
            .with_store(|store| store.parties())
            .await
            .and_then(Result::ok)
            .unwrap_or_default();
        let summaries = engine.state().engine();
        let mut lines = Vec::new();
        for party in parties {
            let session = summaries
                .sessions
                .iter()
                .find(|session| session.party == Some(party.id))
                .filter(|session| session.connection.is_connected());
            let state = match session {
                Some(session) => {
                    if self.link_key(engine, session.id, party.id, key).await {
                        KeyLinkState::Linked
                    } else {
                        KeyLinkState::Later
                    }
                }
                None => KeyLinkState::Later,
            };
            if lines.len() < MAX_LINK_LINES {
                lines.push(PartyLinkLine {
                    party: party.name,
                    state,
                });
            }
        }
        lines
    }

    /// Links one key of the identity to the account of a session:
    /// `LinkKey`, with the proof the new key makes over this connection
    /// (document 13, section 6.4). Whether the party holds the key now.
    async fn link_key(
        self: &Arc<Self>,
        engine: &Engine,
        session: SessionId,
        party: parties_store::PartyId,
        key: parties_store::KeyId,
    ) -> bool {
        let Some(handle) = engine.session(session) else {
            return false;
        };
        let server_key = handle.reader().snapshot().server_key;
        // The connection the proof is made for. One that was replaced by
        // the time the request arrives makes a proof the party refuses,
        // and the key is linked the next time.
        let Some(exporter) = handle.channel_binding() else {
            return false;
        };
        let platform = Arc::clone(&self.platform);
        let signed = engine
            .with_store(move |store| -> Option<v2::LinkKey> {
                let identity = store.identity().ok()??;
                let record = store.key(key).ok()??;
                let new_key = store.signing_key(platform.keystore(), key).ok()?;
                let account_key = identity.primary.ed25519()?;
                let statement =
                    LinkStatement::new(&exporter, &server_key, &account_key, &new_key.public_key())
                        .ok()?;
                let proof = statement.sign_with_new_key(&new_key).ok()?;
                Some(v2::LinkKey {
                    key: Some(v2::IdentityKey {
                        algorithm: v2::KeyAlgorithm::Ed25519.into(),
                        public_key: Bytes::copy_from_slice(new_key.public_key().as_bytes()),
                    }),
                    proof: Bytes::copy_from_slice(proof.as_bytes()),
                    webauthn: None,
                    label: record.label,
                })
            })
            .await
            .flatten();
        let Some(request) = signed else {
            return false;
        };
        if engine.request(session, request).await.is_err() {
            return false;
        }
        let platform = Arc::clone(&self.platform);
        engine
            .with_store(move |store| store.set_key_linked(key, party, platform.now()))
            .await
            .is_some_and(|linked| linked.is_ok())
    }

    /// A party connected: the keys of the identity it does not hold yet
    /// are linked to it, those whose secret is at hand. Mostly there is
    /// none, and this reads two rows.
    async fn link_pending(self: &Arc<Self>, engine: &Engine, session: SessionId) {
        let Some(party) = engine
            .state()
            .engine()
            .session(session)
            .and_then(|summary| summary.party)
        else {
            return;
        };
        let pending = engine
            .with_store(move |store| -> Option<Vec<parties_store::KeyId>> {
                let identity = store.identity().ok()??;
                Some(
                    identity
                        .linked
                        .iter()
                        // A credential that signs inside its hardware key
                        // has no proof this client could make.
                        .filter(|key| key.ed25519().is_some())
                        .filter(|key| {
                            store
                                .key_links(key.id)
                                .is_ok_and(|links| links.iter().all(|link| link.party != party))
                        })
                        .map(|key| key.id)
                        .collect(),
                )
            })
            .await
            .flatten()
            .unwrap_or_default();
        for key in pending {
            self.link_key(engine, session, party, key).await;
        }
    }

    /// "Remove" of a key: every party that holds it is told to stop
    /// taking it, then this device forgets it. A party that holds it and
    /// is not connected keeps the key from being removed: the client
    /// could never tell that party afterwards.
    async fn remove_key(self: &Arc<Self>, model: &ShellModel, key: u32) -> Result<(), String> {
        let closing = || msg::connect_closing().to_owned();
        let engine = self.engine().ok_or_else(closing)?;
        type Held = (
            parties_store::IdentityKey,
            Vec<(parties_store::PartyId, String)>,
        );
        let held = engine
            .with_store(move |store| -> Result<Held, StoreError> {
                let record = store
                    .keys()?
                    .into_iter()
                    .find(|record| u32::try_from(record.id.get()) == Ok(key))
                    .ok_or(StoreError::UnknownKey)?;
                if record.primary {
                    return Err(if store.keys()?.len() == 1 {
                        StoreError::LastKey
                    } else {
                        StoreError::PrimaryKey
                    });
                }
                let parties = store.parties()?;
                let links = store
                    .key_links(record.id)?
                    .into_iter()
                    .map(|link| {
                        let name = parties
                            .iter()
                            .find(|party| party.id == link.party)
                            .map(|party| party.name.clone())
                            .unwrap_or_default();
                        (link.party, name)
                    })
                    .collect();
                Ok((record, links))
            })
            .await
            .ok_or_else(closing)?
            .map_err(|error| text::remove_key_error_text(&error))?;
        let (record, links) = held;
        let summaries = engine.state().engine();
        let session_of = |party: parties_store::PartyId| {
            summaries
                .sessions
                .iter()
                .find(|session| session.party == Some(party))
                .filter(|session| session.connection.is_connected())
                .map(|session| session.id)
        };
        // Nothing is unlinked anywhere unless it can be unlinked
        // everywhere.
        if let Some((_, name)) = links.iter().find(|(party, _)| session_of(*party).is_none()) {
            return Err(msg::remove_key_connect_first(name));
        }
        for (party, name) in &links {
            let Some(session) = session_of(*party) else {
                continue;
            };
            let request = v2::UnlinkKey {
                key: Some(v2::IdentityKey {
                    algorithm: v2::KeyAlgorithm::Ed25519.into(),
                    public_key: Bytes::copy_from_slice(&record.public_key),
                }),
            };
            match engine.request(session, request).await {
                // A party that does not know the key holds it no longer.
                Ok(()) | Err(RequestError::NotFound { .. }) => {}
                Err(error) => {
                    self.reload_rows(model, false).await;
                    return Err(text::refused(&msg::failed_remove_key(name), &error));
                }
            }
            let party = *party;
            let id = record.id;
            let _ = engine
                .with_store(move |store| store.set_key_unlinked(id, party))
                .await;
        }
        let id = record.id;
        let removed = self
            .with_rows(move |store, platform| store.remove_key(platform.keystore(), id))
            .await
            .ok_or_else(closing)?;
        let (result, seq, rows) = removed;
        self.rows_changed(model, seq, rows, false);
        result.map_err(|error| text::remove_key_error_text(&error))
    }

    /// Disconnects from a party and takes its record out of the list.
    async fn forget(
        self: &Arc<Self>,
        engine: &Engine,
        model: &ShellModel,
        party: u64,
        session: Option<SessionKey>,
    ) -> Option<Outcome> {
        if let Some(session) = session.and_then(|key| Self::session_id(engine, key)) {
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
                Some(Outcome::Join { result })
            }
            Effect::AnswerTrust { accept, remember } => {
                let pending = lock(&self.trust).take();
                let Some(PendingTrust { prompt, party }) = pending else {
                    return accept.then(|| Outcome::Join {
                        result: Connected::Failed(msg::trust_too_late().to_owned()),
                    });
                };
                if !accept {
                    prompt.reject();
                    return None;
                }
                let result = prompt.accept(remember).await.map(Connect::Connected);
                let result = self.connected(model, result, party).await;
                Some(match party {
                    Some(party) => Outcome::Connect { party, result },
                    None => Outcome::Join { result },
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
                // The membership ends first: a refusal (an owner, a party
                // that dropped the connection meanwhile) forgets nothing.
                let left = match Self::session_id(&engine, session) {
                    Some(id) => engine.request(id, v2::LeaveServer {}).await,
                    None => Err(RequestError::NoSuchSession),
                };
                if let Err(error) = left {
                    return Some(Outcome::LeaveRefused { party, error });
                }
                self.forget(&engine, model, party, Some(session)).await
            }
            Effect::ForgetParty { party, session } => {
                self.forget(&engine, model, party, session).await
            }
            Effect::Request(ask) => {
                let ask = *ask;
                let result = Self::request(&engine, &ask).await;
                Some(Outcome::Request {
                    party: ask.party,
                    failed: ask.failed,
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
                // The room is told what this client can decode, so that
                // those who share there pick a codec it can show.
                // The session takes the microphone by itself once the server
                // has confirmed the join.
                let codecs = engine.video().decode_codecs();
                match engine.session(id)?.join_voice(channel, &codecs).await {
                    Ok(()) => None,
                    Err(error) => Some(Outcome::VoiceRefused {
                        failed: msg::failed_join_room().to_owned(),
                        error,
                    }),
                }
            }
            Effect::LeaveVoice { session, .. } => {
                let id = Self::session_id(&engine, session)?;
                match engine.session(id)?.leave_voice().await {
                    Ok(()) => None,
                    Err(error) => Some(Outcome::VoiceRefused {
                        failed: msg::failed_leave_room().to_owned(),
                        error,
                    }),
                }
            }
            Effect::SetMuted { session, muted, .. } => {
                let id = Self::session_id(&engine, session)?;
                let result = engine.session(id)?.set_muted(muted).await;
                result.err().map(|error| Outcome::VoiceRefused {
                    failed: if muted {
                        msg::failed_mute_you()
                    } else {
                        msg::failed_unmute_you()
                    }
                    .to_owned(),
                    error,
                })
            }
            Effect::SetDeafened {
                session, deafened, ..
            } => {
                let id = Self::session_id(&engine, session)?;
                let result = engine.session(id)?.set_deafened(deafened).await;
                result.err().map(|error| Outcome::VoiceRefused {
                    failed: if deafened {
                        msg::failed_deafen_you()
                    } else {
                        msg::failed_undeafen_you()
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
                        // The engine follows this row: when the limit of
                        // the pictures on disk went down, what is over it
                        // is gone by the time the write returns.
                        // The row of the Voice and audio page is the
                        // engine's to write: the window sets what is in it
                        // through the engine's audio.
                        store.set_storage_settings(&settings.storage)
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
            Effect::SetMicrophoneTest(on) => {
                engine.audio().set_microphone_test(on);
                None
            }
            Effect::PlayTestSound => {
                engine.audio().play_test_sound();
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
                    .map(|_| Outcome::NotSaved(msg::volume_member_failed().to_owned()))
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
                    .map(|_| Outcome::NotSaved(msg::mute_member_failed().to_owned()))
            }
            Effect::SetStreamVolume {
                session,
                user,
                volume,
            } => {
                let id = Self::session_id(&engine, session)?;
                engine
                    .audio()
                    .set_stream_volume(id, user, volume)
                    .err()
                    .map(|_| Outcome::NotSaved(msg::volume_stream_failed().to_owned()))
            }
            Effect::SetStreamMuted {
                session,
                user,
                muted,
            } => {
                let id = Self::session_id(&engine, session)?;
                engine
                    .audio()
                    .set_stream_muted(id, user, muted)
                    .err()
                    .map(|_| Outcome::NotSaved(msg::mute_stream_failed().to_owned()))
            }
            Effect::SetMusicVolume {
                session,
                user,
                volume,
            } => {
                let id = Self::session_id(&engine, session)?;
                engine
                    .audio()
                    .set_music_volume(id, user, volume)
                    .err()
                    .map(|_| Outcome::NotSaved(msg::volume_music_failed().to_owned()))
            }
            Effect::SetMusicMuted {
                session,
                user,
                muted,
            } => {
                let id = Self::session_id(&engine, session)?;
                engine
                    .audio()
                    .set_music_muted(id, user, muted)
                    .err()
                    .map(|_| Outcome::NotSaved(msg::mute_music_failed().to_owned()))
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
            Effect::CheckPhrase { phrase } => {
                // The key is derived from the words; nothing is stored.
                let read = tokio::task::spawn_blocking(move || {
                    let words = phrase.split_whitespace().map(str::to_lowercase).collect();
                    let read = PhraseV2::parse(&phrase)
                        .map(|phrase| {
                            text::short_fingerprint(
                                &IdentitySecret::from_phrase(phrase)
                                    .public_key()
                                    .fingerprint(),
                            )
                        })
                        .map_err(text::phrase_error_text);
                    (words, read)
                })
                .await
                .ok()?;
                Some(Outcome::PhraseChecked {
                    words: read.0,
                    read: read.1,
                })
            }
            Effect::RestoreIdentity { phrase } => {
                Some(self.store_identity(model, None, Some(phrase)).await)
            }
            Effect::RestoreSecret { phrase } => Some(self.restore_secret(model, phrase).await),
            Effect::CreateKeyIdentity { name, kind } => {
                Some(self.create_key_identity(model, name, kind).await)
            }
            Effect::RestoreKeyIdentity { kind } => {
                Some(self.restore_key_identity(model, kind).await)
            }
            Effect::UnlockKey { kind } => Some(self.unlock_key(model, kind).await),
            Effect::AddKey { kind } => Some(self.add_key(model, kind).await),
            Effect::CancelKey => {
                // The request that is under way ends by itself, and says
                // that it was cancelled.
                self.key_cancelled.store(true, Ordering::Release);
                if let Some(authenticator) = &self.options.authenticator {
                    authenticator.cancel();
                }
                None
            }
            Effect::LinkKeys { session } => {
                if let Some(session) = Self::session_id(&engine, session) {
                    self.link_pending(&engine, session).await;
                    // "Your keys" says where each key is linked.
                    self.reload_rows(model, false).await;
                }
                None
            }
            Effect::NameKey { key, name } => {
                let named = self
                    .with_rows(move |store, _| {
                        let id = store
                            .keys()?
                            .into_iter()
                            .find(|record| u32::try_from(record.id.get()) == Ok(key))
                            .ok_or(StoreError::UnknownKey)?
                            .id;
                        store.set_key_label(id, &name)
                    })
                    .await?;
                let (result, seq, rows) = named;
                self.rows_changed(model, seq, rows, false);
                Some(match result {
                    Ok(()) => Outcome::Copied {
                        said: msg::key_hardware_added().to_owned(),
                    },
                    Err(error) => Outcome::NotSaved(text::store_error_text(&error)),
                })
            }
            Effect::RemoveKey { key } => {
                Some(Outcome::KeyRemoved(self.remove_key(model, key).await))
            }
            Effect::RestartToUpdate => {
                if let Some(restart) = &self.options.restart_to_update {
                    restart();
                }
                None
            }
            Effect::RemoveIdentity => {
                // No session goes on with a key that is about to be gone.
                for session in engine.sessions() {
                    engine.disconnect(session).await;
                }
                self.refresh_sessions(model);
                let removed = self
                    .with_rows(|store, platform| store.remove_identity(platform.keystore()))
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
                Some(Outcome::IdentityRemoved(
                    result.map_err(|error| text::store_error_text(&error)),
                ))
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
            Effect::SavePartyPicture { session, crop } => {
                let handle = Self::handle(&engine, session)?;
                // Decoding and encoding take a moment: off the runtime.
                let cut = tokio::task::spawn_blocking(move || picture::cut(&crop))
                    .await
                    .ok()?;
                let saved = match cut {
                    Ok(bytes) => handle
                        .set_server_picture(Bytes::from(bytes))
                        .await
                        .map_err(|error| text::picture_error_text(&error)),
                    Err(text) => Err(text),
                };
                Some(Outcome::PartyPictureSaved(saved))
            }
            Effect::RemovePartyPicture { session } => {
                let handle = Self::handle(&engine, session)?;
                let removed = handle
                    .remove_server_picture()
                    .await
                    .map_err(|error| text::picture_error_text(&error));
                Some(Outcome::PartyPictureRemoved(removed))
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
                // A key in a passkey: the words come from the passkey,
                // once it verified its user, never from the copy on this
                // device alone.
                if let Some(outcome) = self.reveal_from_passkey(&engine).await {
                    return Some(outcome);
                }
                let platform = Arc::clone(&self.platform);
                // The keystore asks whatever it asks before it hands the
                // secret out.
                let read = engine
                    .with_store(move |store| -> Result<Vec<String>, String> {
                        let key = store
                            .identity()
                            .map_err(|error| text::store_error_text(&error))?
                            .ok_or_else(|| text::no_phrase_text(KeyStorage::Device).to_owned())?
                            .primary;
                        // The key a hardware key gives has no phrase on
                        // record, and the notice says that, not that one
                        // went missing.
                        let none = || {
                            text::no_phrase_text(match key.home {
                                parties_store::KeyHome::HardwareKey => KeyStorage::HardwareKey,
                                parties_store::KeyHome::Passkey => KeyStorage::Passkey,
                                parties_store::KeyHome::Device => KeyStorage::Device,
                            })
                            .to_owned()
                        };
                        let phrase = store
                            .recovery_phrase(platform.keystore(), key.id)
                            .map_err(|error| match error {
                                StoreError::NoSecretOnDevice
                                | StoreError::SecretMissing
                                | StoreError::KeyLocked => none(),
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
            // The engine lists them on its blocking pool: the system may
            // take its time over its windows and cameras.
            Effect::ListShareTargets => Some(Outcome::ShareTargets(engine.video().targets().await)),
            Effect::ListCameras => Some(Outcome::Cameras(engine.video().cameras().await)),
            // The camera opens on a thread of the engine: where the
            // preview stands, and why it failed, comes with its state
            // ([`keep_camera_preview`]).
            Effect::StartCameraPreview { camera, format } => engine
                .video()
                .start_camera_preview(&camera, format)
                .err()
                .map(Outcome::CameraPreviewRefused),
            Effect::StopCameraPreview => {
                engine.video().stop_camera_preview();
                None
            }
            Effect::Share {
                session,
                source,
                settings,
            } => {
                let failed = match source.kind() {
                    VideoKind::Screen => msg::failed_share_screen(),
                    VideoKind::Camera => msg::failed_turn_on_camera(),
                };
                let id = Self::session_id(&engine, session)?;
                // Returns once the source is open, which may take seconds,
                // or with the reason nothing is shared.
                let shared = engine.video().share(id, source, settings).await;
                shared.err().map(|error| Outcome::VideoRefused {
                    failed: failed.to_owned(),
                    error,
                })
            }
            Effect::ShareActiveWindow { session, settings } => {
                let id = Self::session_id(&engine, session)?;
                let failed = |error| Outcome::VideoRefused {
                    failed: msg::failed_share_window().to_owned(),
                    error,
                };
                match engine.video().active_window().await {
                    Ok(Some(source)) => {
                        let shared = engine.video().share(id, source, settings).await;
                        shared.err().map(failed)
                    }
                    Ok(None) => Some(Outcome::NoActiveWindow),
                    Err(error) => Some(failed(VideoError::Source(error))),
                }
            }
            // The engine takes the word at once: it asks the saved
            // parties while somebody looks, and stops when nobody does.
            Effect::WatchParties(watching) => {
                engine.queries().set_watching(watching);
                None
            }
            // The files are gone when this returns, and the engine has
            // forgotten what it held of them in memory. What the window
            // draws right now stays on show: it is the window's copy.
            // Nothing is said: the page shows that nothing is kept.
            Effect::ClearPictures => {
                engine.picture_cache().clear().await;
                self.background(model, Input::Refresh);
                None
            }
            Effect::ShareMusic { session, source } => {
                let id = Self::session_id(&engine, session)?;
                // Returns once the capture runs and the party gave the
                // track, or with the reason nothing is shared.
                let shared = engine.video().share_music(id, source).await;
                shared.err().map(|error| Outcome::VideoRefused {
                    failed: msg::failed_share_music().to_owned(),
                    error,
                })
            }
            Effect::StopMusic { session } => {
                let id = Self::session_id(&engine, session)?;
                let stopped = engine.video().stop_music(id).await;
                stopped.err().map(|error| Outcome::VideoRefused {
                    failed: msg::failed_stop_music().to_owned(),
                    error,
                })
            }
            Effect::StopShare { session, kind } => {
                let id = Self::session_id(&engine, session)?;
                let stopped = engine.video().stop_share(id, kind).await;
                stopped.err().map(|error| Outcome::VideoRefused {
                    failed: match kind {
                        VideoKind::Screen => msg::failed_stop_screen(),
                        VideoKind::Camera => msg::failed_turn_off_camera(),
                    }
                    .to_owned(),
                    error,
                })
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

    /// Whether every effect that was queued has been run to its end.
    ///
    /// Neither an empty queue nor free places say so: the runner takes an
    /// effect out of the queue and only then waits for a place, and an
    /// effect in its hand is in neither. A stop that went by those two
    /// could take every place first and drop that effect, which at a stop
    /// is the one that saves what a slider held.
    pub(super) fn nothing_owed(&self) -> bool {
        self.effects_owed.load(Ordering::Acquire) == 0
    }

    /// A turn on the calling thread that only takes what the toolkit holds
    /// and applies the state.
    pub(super) fn flush(self: &Arc<Self>, model: &ShellModel) {
        self.turn(model, Input::Refresh, Apply::FromAnotherThread);
    }
}

/// One effect that is owed: it stops being owed when this is dropped,
/// which is when the effect has run to its end or was given up.
struct Owed(Arc<Shared>);

impl Drop for Owed {
    fn drop(&mut self) {
        self.0.effects_owed.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Runs the effects, at most
/// [`MAX_EFFECTS_IN_FLIGHT`](super::limits::MAX_EFFECTS_IN_FLIGHT) at once.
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
        // Owed until it has run to its end, or is given up with the
        // driver.
        let owed = Owed(Arc::clone(&shared));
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
            drop(owed);
            continue;
        }
        let shared = Arc::clone(&shared);
        let model = model.clone();
        tokio::spawn(async move {
            if let Some(outcome) = shared.run(&model, effect).await {
                shared.background(&model, Input::Outcome(outcome));
            }
            drop(permit);
            drop(owed);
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
            // A chat whose draft has files stays open: closing it would
            // cancel them. The engine closes the one used longest ago once
            // more than it keeps are open.
            if let Some(old) = open.take()
                && let Some(session) = handle(old)
                && session
                    .state()
                    .chats
                    .get(old.channel)
                    .is_none_or(|chat| chat.uploads.is_empty())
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

/// The small copy of the image at `path`, a file the user attached, as
/// its chip in the composer shows it: made as the picture of an image in a
/// message is ([`preview::make`]: what the file is, is read from its
/// bytes, and decoding is bounded). `None` for a file that is no picture
/// the window shows, that cannot be read, or that is longer than
/// [`MAX_PREVIEW_FILE_BYTES`]: no more than that is read of any file.
///
/// It reads a file and decodes: for the blocking pool.
fn upload_picture(path: &Path) -> Option<Picture> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_PREVIEW_FILE_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    let fits = u64::try_from(bytes.len()).is_ok_and(|length| length <= MAX_PREVIEW_FILE_BYTES);
    fits.then(|| preview::make(&bytes)).flatten()
}

/// Makes the pictures of the images the window wants, and no others:
/// always for the latest wish, newest image first.
///
/// For each file the engine is asked. A file it holds is decoded, cut and
/// scaled on the blocking pool ([`preview::make`]), one at a time, and a
/// turn then shows the copy. A file the engine is fetching is asked for
/// again when the engine says its fetch ended, and after
/// [`PREVIEW_ASK_INTERVAL`] in case that went unheard: asking for a file
/// that is being fetched fetches nothing. One the engine cannot hand out
/// is a file card, and asked for again after the same time. A file that is
/// no picture is remembered as such and not decoded twice.
///
/// Nothing here holds a lock across an `await`, and nothing is asked of
/// the engine for a file that is not in the wish.
pub(super) async fn keep_previews(shared: Arc<Shared>) {
    let mut wanted = shared.previews_wanted.subscribe();
    let mut stopped = shared.stopped();
    loop {
        if *stopped.borrow() {
            break;
        }
        let wish = wanted.borrow_and_update().clone();
        let missing: Vec<WantedPreview> = {
            let mut book = lock(&shared.previews);
            book.keep(&wish, Instant::now());
            wish.into_iter()
                .filter(|item| !book.ready.contains_key(&item.hash))
                .collect()
        };
        // Whether a file is on its way: the engine says when it is there,
        // and is asked again after a while in case that went unheard.
        let mut on_its_way = false;
        for item in missing {
            // A newer wish goes first: what it no longer wants is not
            // asked for.
            if *stopped.borrow() || wanted.has_changed().unwrap_or(true) {
                break;
            }
            let session = shared
                .engine()
                .and_then(|engine| Shared::handle(&engine, item.session));
            let Some(session) = session else {
                continue;
            };
            match session.inline_attachment(&item.attachment) {
                InlineLookup::Pending => {
                    on_its_way = true;
                    continue;
                }
                InlineLookup::Unavailable => lock(&shared.previews)
                    .unavailable(item.hash, Instant::now() + PREVIEW_ASK_INTERVAL),
                InlineLookup::Ready(bytes) => {
                    // Decoding takes a while: not on a thread of the
                    // runtime, and one file at a time.
                    let made = tokio::task::spawn_blocking(move || preview::make(&bytes))
                        .await
                        .ok()
                        .flatten();
                    lock(&shared.previews).insert(item.hash, made);
                }
            }
            // A turn reads the book and shows what is new in it.
            shared.changed.notify_one();
        }
        let retry = [
            lock(&shared.previews).next_retry(),
            on_its_way.then(|| Instant::now() + PREVIEW_ASK_INTERVAL),
        ]
        .into_iter()
        .flatten()
        .min();
        let wait = retry.map_or(Duration::MAX, |at| {
            at.saturating_duration_since(Instant::now())
        });
        tokio::select! {
            _ = stopped.changed() => break,
            changed = wanted.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            () = shared.preview_arrived.notified() => {}
            () = tokio::time::sleep(wait), if retry.is_some() => {}
        }
    }
}

/// What the line of the join dialog says about `lookup`, as the outcome a
/// turn takes.
fn looked(lookup: &Lookup, found: Looked) -> Input {
    Input::Outcome(Outcome::Looked {
        address: lookup.text.clone(),
        found,
    })
}

/// Asks the engine how the party is that the join dialog names, and no
/// other: always the latest wish, and only once the address field has
/// been left alone for [`LOOKUP_STILL`].
///
/// The field is the toolkit's and changes without a command. Whoever
/// writes it wakes this task ([`Shared::address_typed`]); the task waits
/// for the field to be still, lets one turn take its text, and then asks
/// about what that turn wants. A query that is under way when the field
/// is written again, when the wish changes or when the dialog closes is
/// dropped where it stands: its socket closes, and nothing it would have
/// brought is shown.
pub(super) async fn keep_lookup(shared: Arc<Shared>, model: ShellModel) {
    let Some(engine) = shared.engine() else {
        return;
    };
    // The queries of this window's join dialog: the engine holds them to
    // its budget, whatever is typed.
    let mut lookups = engine.queries().lookups();
    drop(engine);
    let mut wanted = shared.lookup_wanted.subscribe();
    let mut stopped = shared.stopped();
    // The wish that was last asked about, answered or not.
    let mut asked: Option<Lookup> = None;
    loop {
        if *stopped.borrow() {
            break;
        }
        // What a new text in the field holds is read from it at once: a
        // turn, and no query.
        if shared.link_arrived.swap(false, Ordering::AcqRel) {
            shared.background(&model, Input::Refresh);
        }
        // Nothing is asked about a field that is being typed into.
        if let Some(wait) = shared.address_unsettled() {
            tokio::select! {
                _ = stopped.changed() => break,
                () = shared.address_changed.notified() => {}
                () = tokio::time::sleep(wait) => {}
            }
            continue;
        }
        // The field is still: a turn takes its text and says which party
        // it names.
        if shared.address_dirty.swap(false, Ordering::AcqRel) {
            shared.background(&model, Input::Refresh);
        }
        let wish = wanted.borrow_and_update().clone();
        if wish != asked {
            asked.clone_from(&wish);
            if let Some(lookup) = wish {
                shared.background(&model, looked(&lookup, Looked::Looking));
                let answer = tokio::select! {
                    _ = stopped.changed() => break,
                    // Another wish: this one was not asked to its end, and
                    // is not remembered as asked.
                    _ = wanted.changed() => {
                        asked = None;
                        continue;
                    }
                    () = shared.address_changed.notified() => {
                        // The text is being changed: what the field holds
                        // once it is still is asked about anew, also when
                        // it is this text again.
                        asked = None;
                        continue;
                    }
                    answer = lookups.ask(
                        lookup.address.clone(),
                        Some(NamedKey::Hash(lookup.key_hash)),
                    ) => answer,
                };
                // An answer of another key says nothing of the party; why
                // nothing answered is not the user's concern here: the line
                // says that nothing did, and they may still connect.
                let found = match answer {
                    Ok(answer) => Looked::Found(answer),
                    Err(QueryFailure::WrongKey) => Looked::OtherKey,
                    Err(_) => Looked::Nobody,
                };
                shared.background(&model, looked(&lookup, found));
            }
        }
        tokio::select! {
            _ = stopped.changed() => break,
            changed = wanted.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            () = shared.address_changed.notified() => {}
        }
    }
}

/// Follows what the engine keeps of pictures on disk: a turn reads it
/// when it changed, and only while the page that shows it is in view. An
/// engine that keeps nothing on disk has nothing to follow.
pub(super) async fn follow_kept(shared: Arc<Shared>, model: ShellModel) {
    let Some(mut kept) = shared
        .engine()
        .and_then(|engine| engine.picture_cache().watch())
    else {
        return;
    };
    let mut stopped = shared.stopped();
    loop {
        if *stopped.borrow() {
            break;
        }
        tokio::select! {
            _ = stopped.changed() => break,
            changed = kept.changed() => {
                if changed.is_err() {
                    break;
                }
                if shared.kept_shown.load(Ordering::Acquire) {
                    shared.background(&model, Input::Refresh);
                }
            }
        }
    }
}

/// Follows what the saved parties answered to the server query: the
/// engine's state, read by a turn when it changed.
pub(super) async fn follow_queries(shared: Arc<Shared>, model: ShellModel) {
    let Some(engine) = shared.engine() else {
        return;
    };
    let mut queries = engine.queries();
    drop(engine);
    let mut stopped = shared.stopped();
    loop {
        if *stopped.borrow() {
            break;
        }
        tokio::select! {
            _ = stopped.changed() => break,
            _ = queries.changed() => shared.background(&model, Input::Reach),
        }
    }
}

/// Keeps the stream the window shows full size watched in the engine, and
/// no other: it gives back the stream that was watched and asks for the
/// one that is wanted, always the latest wish ([`watch_steps`]). And it
/// keeps the pictures of that stream on only while somebody can see them:
/// off, the stream stays watched and its sound goes on.
pub(super) async fn keep_stream(shared: Arc<Shared>, model: ShellModel) {
    let mut wanted = shared.stream_wanted.subscribe();
    let mut stopped = shared.stopped();
    // The stream that was last asked for, watched or not.
    let mut asked: Option<StreamKey> = None;
    // Whether the engine takes its pictures: it does from the moment a
    // stream is asked for, until it is told otherwise.
    let mut pictures = false;
    'follow: loop {
        if *stopped.borrow() {
            break;
        }
        let wish = *wanted.borrow_and_update();
        // A wish that left and came back before this looked is the stream
        // that is asked for already: nothing is given back and asked for
        // again.
        let (give_back, ask) = watch_steps(asked, wish.map(|wish| wish.stream));
        if let Some(old) = give_back {
            asked = None;
            pictures = false;
            // No picture of it is read from here on: what its slot holds
            // is the last picture of a stream nobody watches.
            shared.stream_asked.send_modify(|asked| asked.stream = None);
            shared.unwatch(old).await;
        }
        // The stream that stays: its pictures go when nobody can see
        // them, and come back in a new slot when somebody can.
        if let (None, Some(stream), Some(wish)) = (ask, asked, wish)
            && wish.pictures != pictures
        {
            pictures = wish.pictures;
            if pictures {
                shared.set_pictures(stream, true).await;
                shared.stream_asked.send_modify(|asked| {
                    asked.stream = Some(stream);
                    asked.round += 1;
                });
            } else {
                // No picture is read from here on: what the slot holds is
                // the last picture from before, and the slot goes.
                shared.stream_asked.send_modify(|asked| asked.stream = None);
                shared.set_pictures(stream, false).await;
            }
        }
        if let Some(stream) = ask {
            asked = Some(stream);
            pictures = true;
            // Given back, the stream that was watched has no slot any
            // more: the pictures read from now on are of this
            // subscription.
            shared.stream_asked.send_modify(|asked| {
                asked.stream = Some(stream);
                asked.round += 1;
            });
            // The party confirms a subscription. A wish that changes
            // meanwhile is not kept waiting: the engine goes on asking,
            // and the next round gives the stream back. A wish that left
            // and is this stream again goes on waiting for its answer.
            let watching = shared.watch(stream);
            tokio::pin!(watching);
            let watched = loop {
                tokio::select! {
                    _ = stopped.changed() => break 'follow,
                    changed = wanted.changed() => {
                        if changed.is_err() {
                            break 'follow;
                        }
                        if wanted.borrow().map(|wish| wish.stream) != Some(stream) {
                            continue 'follow;
                        }
                    }
                    watched = &mut watching => break watched,
                }
            };
            if let Err(error) = watched {
                shared.background(
                    &model,
                    Input::Outcome(Outcome::WatchRefused { stream, error }),
                );
            }
            // A stream that was refused stays asked for until the wish
            // changes: nothing is tried again in a loop.
        }
        // What the wish became while this worked is looked at now: the
        // room may have left the view while the party confirmed.
        let now = *wanted.borrow();
        if now.map(|wish| wish.stream) != asked || now.is_some_and(|wish| wish.pictures != pictures)
        {
            continue;
        }
        tokio::select! {
            _ = stopped.changed() => break,
            changed = wanted.changed() => {
                if changed.is_err() {
                    break;
                }
            }
        }
    }
}

/// Keeps the camera that goes with the stream on show watched in the
/// engine while its small picture is drawn, and not otherwise: the camera
/// of the member whose screen is on show
/// ([`camera_wish`](super::route::camera_wish)). It is the one stream the
/// window watches next to the stream on show.
///
/// The wish is to watch or not: a camera has no sound, so nothing of it
/// is kept while its picture is not drawn, and the engine and the party
/// are told to stop sending it. A camera that cannot be watched (the
/// party refused, the stream just ended) simply has no picture: the
/// screen it belongs to is what the user opened, and stays.
pub(super) async fn keep_camera(shared: Arc<Shared>) {
    let mut wanted = shared.camera_wanted.subscribe();
    let mut stopped = shared.stopped();
    // The camera that was last asked for, watched or not.
    let mut asked: Option<StreamKey> = None;
    'follow: loop {
        if *stopped.borrow() {
            break;
        }
        let wish = *wanted.borrow_and_update();
        let (give_back, ask) = watch_steps(asked, wish);
        if let Some(old) = give_back {
            asked = None;
            // No picture of it is read from here on.
            shared.camera_asked.send_modify(|asked| asked.stream = None);
            shared.unwatch(old).await;
        }
        if let Some(stream) = ask {
            asked = Some(stream);
            shared.camera_asked.send_modify(|asked| {
                asked.stream = Some(stream);
                asked.round += 1;
            });
            // The party confirms a subscription. A wish that changes
            // meanwhile is not kept waiting: the next round gives the
            // camera back.
            let watching = shared.watch(stream);
            tokio::pin!(watching);
            loop {
                tokio::select! {
                    _ = stopped.changed() => break 'follow,
                    changed = wanted.changed() => {
                        if changed.is_err() {
                            break 'follow;
                        }
                        if *wanted.borrow() != Some(stream) {
                            continue 'follow;
                        }
                    }
                    // Refused or not, it stays asked for until the wish
                    // changes: nothing is tried again in a loop, and
                    // nothing is said.
                    _ = &mut watching => break,
                }
            }
        }
        if *wanted.borrow() != asked {
            continue;
        }
        tokio::select! {
            _ = stopped.changed() => break,
            changed = wanted.changed() => {
                if changed.is_err() {
                    break;
                }
            }
        }
    }
}

/// Keeps the engine told which streams have a tile that shows a still
/// ([`wanted_stills`]): the engine fetches the preview picture of a
/// stream only while it is named. A wish, like the stream that is
/// watched: the latest one wins, and a session whose tiles left the
/// window is told so, with an empty list.
///
/// Nothing is waited for beyond the engine taking the list, and nothing
/// comes back here: a still that arrived is in the state of its session,
/// which starts a turn as every change of it does.
pub(super) async fn keep_stills(shared: Arc<Shared>) {
    let mut wanted = shared.stills_wanted.subscribe();
    let mut stopped = shared.stopped();
    // What each session was last told, by session: only sessions that
    // were told a list that is not empty.
    let mut told: BTreeMap<SessionKey, Vec<u32>> = BTreeMap::new();
    loop {
        if *stopped.borrow() {
            break;
        }
        let wish = wanted.borrow_and_update().clone();
        let mut now: BTreeMap<SessionKey, Vec<u32>> = BTreeMap::new();
        for stream in wish {
            now.entry(stream.session).or_default().push(stream.track);
        }
        // The sessions whose tiles are gone, then the ones whose tiles
        // changed.
        let gone: Vec<SessionKey> = told
            .keys()
            .filter(|session| !now.contains_key(session))
            .copied()
            .collect();
        for session in gone {
            told.remove(&session);
            shared.show_stills(session, &[]).await;
        }
        for (session, tracks) in now {
            if told.get(&session) != Some(&tracks) {
                shared.show_stills(session, &tracks).await;
                told.insert(session, tracks);
            }
        }
        tokio::select! {
            _ = stopped.changed() => break,
            changed = wanted.changed() => {
                if changed.is_err() {
                    break;
                }
            }
        }
    }
}

/// One stream on show: where its pictures are drawn, and how long it has
/// had none.
struct Drawn {
    stream: ShownStream,
    /// Which time of asking for the stream its pictures are of; 0 for a
    /// share of the user, which is not asked for.
    round: u64,
    surface: Surface,
    /// Where its pictures come from, as the diagnostics were told last.
    from: Option<PictureSource>,
    /// Looks in a row that found no new picture.
    quiet: u32,
}

/// Takes the pictures of the streams on show from the picture slots of the
/// engine to the pictures the window draws. No turn, no projection: a frame
/// is not state.
///
/// While a stream is on show its slot is looked at every [`PICTURE_POLL`];
/// while none is, nothing runs. A slot says nothing when it gets a picture,
/// so it is looked at; a look that finds nothing costs one comparison.
pub(super) async fn keep_pictures(shared: Arc<Shared>, model: ShellModel) {
    let mut shown = shared.streams_shown.subscribe();
    let mut asked = shared.stream_asked.subscribe();
    let mut camera = shared.camera_asked.subscribe();
    let mut stopped = shared.stopped();
    // At most `MAX_SHOWN_STREAMS`: the list of the streams on show is.
    let mut drawn: Vec<Drawn> = Vec::new();
    // The streams it was said of that their pictures cannot be drawn.
    let mut undrawn: VecDeque<StreamKey> = VecDeque::new();
    loop {
        if *stopped.borrow() {
            break;
        }
        // The user's own shares, and of the streams of others the ones
        // the engine is asked for right now (the stream on show, and the
        // camera in its corner): a stream that was given back and is not
        // asked for again yet has only its last picture to show.
        let watched = [*asked.borrow_and_update(), *camera.borrow_and_update()];
        // Which time of asking for a stream its pictures are of; `None`
        // for one that is not asked for.
        let round = |stream: &ShownStream| {
            if stream.own {
                return Some(0);
            }
            watched
                .iter()
                .find(|asked| asked.stream == Some(stream.stream))
                .map(|asked| asked.round)
        };
        let wanted: Vec<ShownStream> = shown
            .borrow_and_update()
            .iter()
            .filter(|stream| round(stream).is_some())
            .copied()
            .collect();
        // A stream that left the show gives its surface up: the last
        // picture of a stream does not outlive its place in the window.
        // So does a stream that was given back and asked for again,
        // however quickly: its surface held the pictures of the
        // subscription before.
        let before = drawn.len();
        drawn.retain(|entry| {
            wanted.contains(&entry.stream) && Some(entry.round) == round(&entry.stream)
        });
        let mut changed = drawn.len() != before;
        if changed {
            // The count of a stream leaves with its surface.
            lock(&shared.shown_counts)
                .retain(|stream, _| drawn.iter().any(|entry| entry.stream.stream == *stream));
        }
        // A stream that came gets one once the engine has its pictures.
        for stream in &wanted {
            if drawn.iter().any(|entry| entry.stream == *stream) {
                continue;
            }
            if let (Some(round), Some(frames)) = (round(stream), shared.frames_of(stream.stream)) {
                drawn.push(Drawn {
                    stream: *stream,
                    round,
                    surface: Surface::new(frames, &shared.options.card),
                    from: None,
                    quiet: 0,
                });
            }
        }
        let mut gone = Vec::new();
        for (index, entry) in drawn.iter_mut().enumerate() {
            match entry.surface.look() {
                Look::Nothing => entry.quiet += 1,
                look @ (Look::Drawn | Look::Remade) => {
                    entry.quiet = 0;
                    changed |= look == Look::Remade;
                    shared.count_picture(&entry.surface);
                    lock(&shared.shown_counts)
                        .entry(entry.stream.stream)
                        .or_default()
                        .drawn += 1;
                }
                Look::Left => {
                    entry.quiet = 0;
                    changed = true;
                }
                Look::Undrawable { news } => {
                    entry.quiet = 0;
                    shared.pictures_undrawable.fetch_add(1, Ordering::Relaxed);
                    // Said once for a stream, however often it comes on
                    // show.
                    if news && !undrawn.contains(&entry.stream.stream) {
                        undrawn.push_back(entry.stream.stream);
                        if undrawn.len() > MAX_UNDRAWN_REMEMBERED {
                            undrawn.pop_front();
                        }
                        shared.background(
                            &model,
                            Input::Outcome(Outcome::Undrawable {
                                own: entry.stream.own,
                            }),
                        );
                    }
                }
            }
            // The toolkit says how it draws a picture after it was given
            // one: with the last picture of a stream that stands still too.
            let from = entry.surface.source();
            if from != entry.from {
                entry.from = from;
                if let Some(shown) = lock(&shared.shown_counts).get_mut(&entry.stream.stream) {
                    shown.from = from;
                }
            }
            // A stream that has been quiet for a while may have another
            // slot by now (it was given back and asked for again), or
            // none: the engine is asked.
            if entry.quiet >= QUIET_LOOKS {
                entry.quiet = 0;
                match shared.frames_of(entry.stream.stream) {
                    Some(frames) if entry.surface.reads(&frames) => {}
                    Some(frames) => {
                        entry.surface = Surface::new(frames, &shared.options.card);
                        changed = true;
                    }
                    None => gone.push(index),
                }
            }
        }
        for index in gone.into_iter().rev() {
            drawn.remove(index);
            changed = true;
        }
        if changed {
            shared.show_surfaces(
                &model,
                drawn
                    .iter()
                    .filter_map(|entry| {
                        Some(StreamSurface {
                            owner: UserId(entry.stream.owner),
                            source: stream_source(entry.stream.kind),
                            image: entry.surface.image()?,
                        })
                    })
                    .collect(),
            );
        }
        // Nothing on show: nothing looks until something comes on show.
        // Something on show whose pictures the engine does not have yet:
        // it is asked again, less often.
        let wait = match (wanted.is_empty(), drawn.is_empty()) {
            (true, _) => None,
            (false, true) => Some(SLOT_POLL),
            (false, false) => Some(PICTURE_POLL),
        };
        tokio::select! {
            _ = stopped.changed() => break,
            changed = shown.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            changed = asked.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            changed = camera.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            () = tokio::time::sleep(wait.unwrap_or(Duration::MAX)), if wait.is_some() => {}
        }
    }
    // The pictures leave the window with the core.
    shared.show_surfaces(&model, Vec::new());
}

/// Follows the camera preview of the engine: where it stands is a turn,
/// and its pictures are copied into the picture the Video and sharing
/// page draws, as the pictures of a stream are ([`keep_pictures`]).
///
/// While a preview runs its slot is looked at every [`PICTURE_POLL`];
/// while none does, the task waits for the engine to say that one was
/// started. The picture leaves the window when the preview ends, and when
/// another one takes its place: the last picture of a camera is never
/// shown as the first of the next.
pub(super) async fn keep_camera_preview(shared: Arc<Shared>, model: ShellModel) {
    let Some(engine) = shared.engine() else {
        return;
    };
    let mut state = engine.video().camera_preview();
    drop(engine);
    let mut stopped = shared.stopped();
    let mut surface: Option<Surface> = None;
    // Whether the window has a picture of the preview.
    let mut shown = false;
    // Whether the engine said something since its word was last read:
    // what it says before anything changed is read too.
    let mut told = true;
    loop {
        if *stopped.borrow() {
            break;
        }
        // Looked at when the engine said something, and never for a
        // frame: every start says so, a start in place of another too.
        if told {
            told = false;
            let now = state.borrow_and_update().clone();
            let frames = now
                .active()
                .then(|| shared.engine()?.video().camera_preview_frames())
                .flatten();
            let same = match (&surface, &frames) {
                (Some(surface), Some(frames)) => surface.reads(frames),
                (None, None) => true,
                _ => false,
            };
            if !same {
                surface = frames.map(|frames| Surface::new(frames, &shared.options.card));
                if shown {
                    shown = false;
                    shared.show_preview(&model, None);
                }
            }
            shared.background(&model, Input::CameraPreview(now));
        }
        if let Some(surface) = &mut surface {
            match surface.look() {
                Look::Remade => {
                    shown = true;
                    shared.count_picture(surface);
                    shared.show_preview(&model, surface.image());
                }
                Look::Drawn => shared.count_picture(surface),
                // A camera's pictures are in memory; one that cannot be
                // drawn is skipped, and the next one is looked at.
                Look::Nothing | Look::Undrawable { .. } | Look::Left => {}
            }
        }
        tokio::select! {
            _ = stopped.changed() => break,
            changed = state.changed() => {
                if changed.is_err() {
                    break;
                }
                told = true;
            }
            () = tokio::time::sleep(PICTURE_POLL), if surface.is_some() => {}
        }
    }
    // The picture leaves the window with the core.
    shared.show_preview(&model, None);
}

/// Asks the engine once which encoders this machine has, and gives the
/// window what it found: the engine looks on its blocking pool, which may
/// take a moment on a machine with hardware encoders.
pub(super) async fn follow_encoders(shared: Arc<Shared>, model: ShellModel) {
    let Some(engine) = shared.engine() else {
        return;
    };
    let mut encoders = engine.video().encoders();
    drop(engine);
    let mut stopped = shared.stopped();
    let found = tokio::select! {
        _ = stopped.changed() => return,
        found = encoders.wait_for(Option::is_some) => match found {
            Ok(found) => found.clone(),
            Err(_) => return,
        },
    };
    if let Some(survey) = found {
        shared.background(&model, Input::Encoders(survey));
    }
}

/// Samples the engine for the diagnostics while a card or the overlay is
/// on show: once every [`DIAGNOSTICS_SAMPLE_INTERVAL`], each sample one
/// turn. While nothing of the diagnostics is on show this task waits for
/// the wish to change and does nothing else, and the engine is told that
/// nobody looks, so that it samples nothing for them either.
pub(super) async fn keep_diagnostics(shared: Arc<Shared>, model: ShellModel) {
    let Some(engine) = shared.engine() else {
        return;
    };
    // One handle for all samples: making one wakes the audio thread.
    let audio = engine.audio();
    let control = engine.diagnostics();
    drop(engine);
    let mut wanted = shared.diagnostics_wanted.subscribe();
    let mut stopped = shared.stopped();
    // When the next sample is due; `None` while nothing is on show.
    let mut due: Option<tokio::time::Instant> = None;
    loop {
        if *stopped.borrow() {
            break;
        }
        let wish = *wanted.borrow_and_update();
        match (wish.any(), due) {
            (true, None) => {
                // The engine samples for a view from now on; the first
                // sample is taken once it has.
                control.set_on_show(true);
                due = Some(tokio::time::Instant::now() + DIAGNOSTICS_SETTLE);
            }
            (false, Some(_)) => {
                control.set_on_show(false);
                due = None;
                // What was sampled is nothing to come back to.
                lock(&shared.diagnostics).clear();
                shared.background(&model, Input::Diagnostics(Arc::default()));
            }
            _ => {}
        }
        if let Some(at) = due
            && tokio::time::Instant::now() >= at
        {
            let data = shared.sample_diagnostics(&audio, wish).await;
            due = Some(
                at.max(tokio::time::Instant::now() - DIAGNOSTICS_SAMPLE_INTERVAL / 2)
                    + DIAGNOSTICS_SAMPLE_INTERVAL,
            );
            // The wish may have gone while the server was asked: a sample
            // of something that left the show is not shown.
            if wanted.borrow().any() {
                shared.background(&model, Input::Diagnostics(Arc::new(data)));
            }
            continue;
        }
        tokio::select! {
            _ = stopped.changed() => break,
            changed = wanted.changed() => {
                if changed.is_err() {
                    break;
                }
            }
            () = tokio::time::sleep_until(due.unwrap_or_else(tokio::time::Instant::now)), if due.is_some() => {}
        }
    }
    // The engine is not left sampling for a window that is gone.
    control.set_on_show(false);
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
            let model = model.clone();
            let key = id.get();
            watchers.insert(
                key,
                tokio::spawn(async move {
                    // The round-trip time is not part of the state: it
                    // has its own, slower, news.
                    let mut diagnostics = session.clone();
                    // So have the statistics of the video.
                    let mut video = session.clone();
                    // A picture that arrived is not part of the state
                    // either, and neither is why a share ended: the
                    // changes name both.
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
                            sample = video.video_diagnostics_changed() => match sample {
                                // A turn only while somebody reads them.
                                Some(sample) => {
                                    if !shared.video_sampled(&model, key, &sample) {
                                        continue;
                                    }
                                }
                                None => break,
                            },
                            update = changes.next() => match update {
                                Some(Update::Batch(batch)) => {
                                    let mut arrived = false;
                                    for change in batch.changes.iter() {
                                        match change {
                                            Change::Picture(hash) => {
                                                shared.picture_arrived(hash);
                                                arrived = true;
                                            }
                                            // The task that makes the
                                            // pictures of images asks for
                                            // the file again.
                                            Change::Inline(_) => {
                                                shared.preview_arrived.notify_one();
                                            }
                                            // Said once, here: the state
                                            // only says that it is gone.
                                            Change::ShareEnded { kind, reason } => {
                                                shared.background(
                                                    &model,
                                                    Input::Outcome(Outcome::ShareEnded {
                                                        kind: *kind,
                                                        reason: reason.clone(),
                                                    }),
                                                );
                                            }
                                            Change::MusicEnded { reason } => {
                                                shared.background(
                                                    &model,
                                                    Input::Outcome(Outcome::MusicEnded {
                                                        reason: reason.clone(),
                                                    }),
                                                );
                                            }
                                            // So is who took the user out
                                            // of their room.
                                            Change::LeftRoom {
                                                name,
                                                to,
                                                cause,
                                                shares,
                                                ..
                                            } => {
                                                shared.background(
                                                    &model,
                                                    Input::Outcome(Outcome::LeftRoom {
                                                        session: SessionKey(key),
                                                        room: name.clone(),
                                                        to: *to,
                                                        cause: *cause,
                                                        shares: shares.clone(),
                                                    }),
                                                );
                                            }
                                            _ => {}
                                        }
                                    }
                                    // Everything else of a batch is in the
                                    // state, which has its own news.
                                    if !arrived {
                                        continue;
                                    }
                                }
                                Some(Update::Resync) => {
                                    shared.pictures_missed();
                                    // A file may have arrived unheard.
                                    shared.preview_arrived.notify_one();
                                }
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

#[cfg(test)]
mod preview_book_tests {
    use super::super::limits::MAX_PREVIEW_PICTURE_BYTES;
    use super::*;

    /// An image the window wants, known by `mark`.
    fn wanted(mark: u16) -> WantedPreview {
        let mut hash = [0_u8; 64];
        hash[..2].copy_from_slice(&mark.to_be_bytes());
        WantedPreview {
            session: SessionKey(1),
            hash: PictureHash::from_slice(&hash).expect("a hash"),
            attachment: v2::Attachment::default(),
        }
    }

    /// A copy of `len` bytes.
    fn copy(len: usize, mark: u16) -> Option<Picture> {
        let mut bytes = vec![0_u8; len];
        bytes[..2].copy_from_slice(&mark.to_be_bytes());
        Some(Picture::from_bytes(bytes))
    }

    #[test]
    fn the_book_keeps_what_is_wanted_and_drops_what_was_wanted_longest_ago() {
        let start = Instant::now();
        let mut book = PreviewBook::default();
        // Three chats were on show, one after the other, each with as
        // many images as the window draws.
        let per_chat = u16::try_from(MAX_HELD_PREVIEWS / 2).unwrap();
        let chat = |number: u16| -> Vec<WantedPreview> {
            (0..per_chat)
                .map(|image| wanted(number * 1000 + image))
                .collect()
        };
        for number in 1..=3 {
            let wish = chat(number);
            book.keep(&wish, start);
            for item in &wish {
                book.insert(item.hash, copy(100, 1));
            }
            assert!(book.ready.len() <= MAX_HELD_PREVIEWS);
        }
        // The first chat made room; the last two are held.
        assert_eq!(book.ready.len(), MAX_HELD_PREVIEWS);
        assert!(
            chat(1)
                .iter()
                .all(|item| !book.ready.contains_key(&item.hash))
        );
        assert!(
            chat(2)
                .iter()
                .all(|item| book.ready.contains_key(&item.hash))
        );
        assert!(
            chat(3)
                .iter()
                .all(|item| book.ready.contains_key(&item.hash))
        );
        // Coming back to the second keeps it wanted: the third goes first
        // when a fourth arrives.
        book.keep(&chat(2), start);
        let fourth = chat(4);
        book.keep(&fourth, start);
        for item in &fourth {
            book.insert(item.hash, copy(100, 1));
        }
        assert!(
            chat(2)
                .iter()
                .all(|item| book.ready.contains_key(&item.hash))
        );
        assert!(
            chat(3)
                .iter()
                .all(|item| !book.ready.contains_key(&item.hash))
        );
        assert_eq!(book.used.len(), book.ready.len());
    }

    #[test]
    fn the_book_stays_within_its_bytes_and_never_drops_what_is_wanted_now() {
        let start = Instant::now();
        let mut book = PreviewBook::default();
        // Copies at their largest, twice as many as fit, of chats that
        // were on show before.
        let many = u16::try_from(MAX_HELD_PREVIEWS).unwrap();
        for image in 0..many {
            book.keep(&[wanted(image)], start);
            book.insert(wanted(image).hash, copy(MAX_PREVIEW_PICTURE_BYTES, image));
            assert!(book.bytes() <= PREVIEW_PICTURES_BYTES);
            assert!(book.ready.len() <= MAX_HELD_PREVIEWS);
        }
        // What is wanted now is there, whatever else had to go.
        let now: Vec<WantedPreview> = (5000..5010).map(wanted).collect();
        book.keep(&now, start);
        for item in &now {
            book.insert(item.hash, copy(MAX_PREVIEW_PICTURE_BYTES, 7));
        }
        assert!(now.iter().all(|item| book.ready.contains_key(&item.hash)));
        assert!(book.bytes() <= PREVIEW_PICTURES_BYTES);
        // A file that is no picture is remembered, and weighs nothing.
        book.insert(wanted(9999).hash, None);
        assert_eq!(book.ready.get(&wanted(9999).hash), Some(&None));
    }

    #[test]
    fn a_file_the_engine_could_not_hand_out_is_asked_for_again_later() {
        let start = Instant::now();
        let later = start + Duration::from_secs(5);
        let mut book = PreviewBook::default();
        let wish = [wanted(1), wanted(2)];
        book.keep(&wish, start);
        assert_eq!(book.next_retry(), None);
        book.unavailable(wish[0].hash, later);
        book.insert(wish[1].hash, copy(10, 2));
        // A file card meanwhile.
        assert_eq!(book.ready.get(&wish[0].hash), Some(&None));
        assert_eq!(book.next_retry(), Some(later));
        // Not yet.
        book.keep(&wish, start + Duration::from_secs(1));
        assert!(book.ready.contains_key(&wish[0].hash));
        // Its time has come: it is forgotten, so that it is asked for.
        book.keep(&wish, later);
        assert!(!book.ready.contains_key(&wish[0].hash));
        assert!(book.ready.contains_key(&wish[1].hash));
        assert_eq!(book.next_retry(), None);
        // A file nobody wants any more is not asked for again.
        book.unavailable(wish[0].hash, later);
        book.keep(&wish[1..], start);
        assert_eq!(book.next_retry(), None);
    }
}
