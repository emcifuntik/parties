//! The world: the single writer of everything a server knows
//! (`docs/rust-rewrite/02-target-architecture.md` section 5,
//! `docs/rust-rewrite/06-server-design.md` section 5).
//!
//! [`World`] is a plain value. It has no thread, no socket and no clock of
//! its own: the task that owns it calls it with the current time, one call
//! at a time, and carries out what the call returns. The interface is in
//! the crate documentation; the modules below hold the parts.
//!
//! | Module | What it holds |
//! |---|---|
//! | `access` | Views for the permission engine, the gate, the proof of authorization |
//! | `view` | Visibility: what each session has been told, every wire form, every event |
//! | `admission` | Whether a verified key is admitted, and its state snapshot |
//! | `session`, `voice`, `chat`, `moderation`, `structure`, `roles`, `server` | The handlers of the request areas |
//! | `bulk` | The requests that read a lot and are answered as pages |
//! | `routes` | Building the routing table and the address bans |
//!
//! Every call that changes something follows the same steps
//! (`docs/rust-rewrite/06-server-design.md` section 5.2): authorize,
//! validate, persist in one transaction together with the audit entry,
//! apply to memory, emit events to the sessions that may see them, publish
//! a new routing table when routing changed. Because the database is
//! written first, a failed write changes nothing and the request is
//! answered with `INTERNAL`.

mod access;
mod admission;
mod bulk;
mod chat;
mod moderation;
mod roles;
mod routes;
mod server;
mod session;
mod structure;
mod view;
mod voice;

use core::net::IpAddr;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use parties_identity::PublicKey;
use parties_identity::handshake::Exporter;
use parties_perm::{ChannelId, Permissions, Role, RoleId, ServerDefaults, Timestamp, UserId};
use parties_proto::bytes::Bytes;
use parties_proto::codes::CloseCode;
use parties_proto::ids::{AttachmentId, AuditEntryId, JoinCodeId, MessageId, SessionId, TrackId};
use parties_proto::limits::{UNSENT_ATTACHMENT_LIFETIME, UPLOAD_IDLE_TIMEOUT};
use parties_proto::text;
use parties_proto::v2::{self, client_frame::Body, response::Payload};
use thiserror::Error;

pub use self::chat::{DownloadTicket, RETENTION_FIELD, UploadTicket};
pub use self::moderation::{BanRequest, HostError};
pub use self::server::{MIN_IDENTITY_LEVEL_UNSUPPORTED, NO_PUBLIC_ADDRESS};
pub use self::session::CONFIGURED_OWNER_KEY;

use self::access::{Authorized, Reject, Reply, field};
use self::view::{Outbox, SessionView};
use crate::audit::{AuditAction, AuditChanges, AuditEntry, AuditTarget};
use crate::bounds::{JOIN_CODE_RETENTION_MS, PRESENCE_OFFLINE_GRACE_MS};
use crate::gate::{is_administrative, requirement, served_by_connection};
use crate::ids::{IdGenerator, TrackIds};
use crate::model::{
    ChannelKind, ChannelState, Durable, JoinCodeStatus, MemberState, PendingUpload,
    PictureCacheKey, PictureHash, RoleState,
};
use crate::outcome::{BulkHandled, Handled, HelloInfo, Outcome, SessionClose};
use crate::routing::{AddressBans, RoutingTable, TrackKind};
use crate::settings::{QueryVisibility, Settings, WorldConfig};
use crate::storage::{OwnerKeyMarks, Storage, StorageError, Tx};

/// The owner of a server that has none: an identifier no member can have,
/// so that nobody passes as the owner.
const NO_OWNER: UserId = UserId(u64::MAX);

/// Why a world could not be opened.
#[derive(Debug, Error)]
pub enum WorldError {
    /// The database could not be read or written.
    #[error(transparent)]
    Storage(#[from] StorageError),
    /// The database holds roles but none at position 0: the built-in role
    /// every member has is missing.
    #[error("the database has no @everyone role")]
    NoEveryoneRole,
    /// The server has no cache key yet, and the operating system gave no
    /// random bytes to make one.
    #[error("the operating system gave no random bytes for the cache key")]
    NoRandomness,
}

/// A voice channel a session is in, with the session's own voice state.
#[derive(Clone, Debug)]
struct Seat {
    channel: ChannelId,
    self_muted: bool,
    self_deafened: bool,
    /// The video codecs the participant can decode, as wire values.
    decode_codecs: Vec<i32>,
}

/// One authenticated connection.
#[derive(Debug)]
struct Session {
    user: UserId,
    /// The key the session signed in with.
    key: PublicKey,
    /// The channel binding of its connection: what a key link is verified
    /// against.
    exporter: Exporter,
    address: IpAddr,
    connected_at: Timestamp,
    /// The presence this session asked to show.
    presence: v2::Presence,
    seat: Option<Seat>,
    /// The tracks the session publishes.
    tracks: BTreeSet<TrackId>,
    /// The video tracks the session is subscribed to.
    subscriptions: BTreeSet<TrackId>,
    /// The picture the server asked this session to upload.
    wanted_picture: Option<PictureHash>,
    /// The session signed in with the local token of this run
    /// (`World::admit_local`): its member is in `World::local` while it
    /// lasts.
    local: bool,
    /// What the session has been told.
    view: SessionView,
}

/// One published media track.
#[derive(Clone, Debug)]
struct Track {
    id: TrackId,
    kind: TrackKind,
    session: SessionId,
    user: UserId,
    channel: ChannelId,
    /// Screen audio: the screen track it belongs to.
    linked: Option<TrackId>,
    /// Video: the codec, as its wire value; 0 while the encoder does not
    /// exist yet.
    codec: i32,
    width: u32,
    height: u32,
    subscribers: BTreeSet<SessionId>,
    /// The subscribers that take the linked audio only
    /// (`Subscribe::audio_only`): no frame of the track goes to them. A
    /// subset of `subscribers`.
    audio_only: BTreeSet<SessionId>,
    /// Video: the latest preview picture its publisher sent
    /// (`docs/rust-rewrite/03-protocol-v2.md` section 6.6). In memory
    /// only, and gone with the track.
    preview: Option<TrackPreview>,
}

/// The preview picture of a video track: a PNG the server stores and
/// hands out, and never decodes.
#[derive(Clone, Debug)]
struct TrackPreview {
    /// Counts the previews the server accepted for the track, from 1.
    version: u32,
    /// The size in pixels the header of the PNG states.
    width: u32,
    height: u32,
    /// The PNG, at most `MAX_TRACK_PREVIEW_LEN` bytes.
    data: Bytes,
    /// When it was accepted: the next one is taken a minimum interval
    /// later.
    at: Timestamp,
}

/// A member who is connected, or was a moment ago.
#[derive(Debug)]
struct Online {
    sessions: Vec<SessionId>,
    /// The presence the directory shows for the member.
    shown: v2::Presence,
    /// After the last session ended: when the member is shown as offline.
    offline_at: Option<Timestamp>,
}

/// Which members or channels a change may have affected.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Scope<T: Ord> {
    All,
    Some(BTreeSet<T>),
}

impl<T: Ord> Scope<T> {
    fn one(value: T) -> Self {
        Self::Some(BTreeSet::from([value]))
    }

    fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Some(mut a), Self::Some(b)) => {
                a.extend(b);
                Self::Some(a)
            }
            _ => Self::All,
        }
    }

    fn contains(&self, value: &T) -> bool {
        match self {
            Self::All => true,
            Self::Some(set) => set.contains(value),
        }
    }
}

/// What the audit entry of a change of owner says under `by` when the new
/// owner joined with the join code the server printed at its start.
pub const OWNER_BY_JOIN_CODE: &str = "first join code";

/// What [`World::open`] found that the host is told when the server
/// starts, one line each ([`World::start_notices`]). None of them stops the
/// server: each says that something the host set is not in effect, and
/// what to do about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartNotice {
    /// The configuration names the owner key that `owner reset` set aside.
    /// It names nobody until the line names another key.
    OwnerKeySetAside,
    /// The configuration names a key the recorded owner does not hold. The
    /// recorded owner stands.
    OwnerKeyNotTheOwners {
        /// The recorded owner.
        owner: UserId,
    },
    /// The server has no owner, and no account holds the key the
    /// configuration names: that key becomes the owner when it signs in.
    OwnerKeyHasNoAccount,
    /// The database held a minimum identity level above zero, which no
    /// client can meet yet. It was set to zero.
    MinIdentityLevelDropped {
        /// The level the database held.
        stored: u32,
    },
}

impl core::fmt::Display for StartNotice {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::OwnerKeySetAside => f.write_str(
                "`key` under `[owner]` in server.toml (or PARTIES_OWNER_KEY) names the key that \
                 `owner reset` set aside, so it names nobody: remove the line or name another \
                 key. The first join code decides who owns the server",
            ),
            Self::OwnerKeyNotTheOwners { owner } => write!(
                f,
                "`key` under `[owner]` in server.toml (or PARTIES_OWNER_KEY) names a key the \
                 owner (member {}) does not hold: the owner the server recorded stands and the \
                 line changes nothing. `parties-server owner reset` takes the ownership away \
                 first",
                owner.0
            ),
            Self::OwnerKeyHasNoAccount => f.write_str(
                "no account holds the key that `key` under `[owner]` in server.toml (or \
                 PARTIES_OWNER_KEY) names: the server has no owner until that key signs in",
            ),
            Self::MinIdentityLevelDropped { stored } => write!(
                f,
                "the setting min_identity_level was {stored}, and no client can meet a level \
                 above 0 yet: it is 0 now"
            ),
        }
    }
}

/// The single writer of a server's state. See the crate documentation for
/// how the network part uses it.
#[derive(Debug)]
pub struct World {
    config: WorldConfig,
    /// `config.owner_key` while it is in effect: `None` when the
    /// configuration names no key, or names the one `owner reset` set
    /// aside. It decides who the owner is only while the server has none.
    owner_key: Option<PublicKey>,
    /// What the database remembers of the configured owner key.
    owner_key_marks: OwnerKeyMarks,
    /// What [`World::open`] found that the host is told at the start.
    notices: Vec<StartNotice>,
    /// The port the network part was given, once it listens: what a join
    /// code names when the host configured a public address without a port.
    listen_port: Option<u16>,
    storage: Storage,
    ids: IdGenerator,
    /// The latest time any call gave. The world's clock never goes back.
    now: Timestamp,

    /// Everything that is also in the database.
    d: Durable,
    /// The cache key: in the database as well, and not in `d`, which is
    /// printed and compared. A session is given it in its snapshot.
    cache_key: PictureCacheKey,
    /// The id of `@everyone`.
    everyone: RoleId,
    /// Which account holds a key.
    keys: HashMap<PublicKey, UserId>,
    /// Which join code has a hash.
    codes: HashMap<[u8; 32], JoinCodeId>,

    sessions: BTreeMap<SessionId, Session>,
    online: BTreeMap<UserId, Online>,
    /// The members who have a local session right now. Such a member has
    /// local sessions only, and stands where the owner stands while they
    /// last (`access::server_view`). Not in the database: it ends with the
    /// sessions, and a restart starts without any.
    local: access::LocalUsers,
    /// The sessions in each voice channel.
    rooms: BTreeMap<ChannelId, BTreeSet<SessionId>>,
    tracks: BTreeMap<TrackId, Track>,
    track_ids: TrackIds,

    routing: Arc<RoutingTable>,
    address_bans: Arc<AddressBans>,
    /// What `HelloAck` announces, as the network part was last told.
    hello: HelloInfo,

    /// Until when time-driven changes have been carried out.
    advanced_to: Timestamp,
    /// The next instant something becomes due; `None` inside when nothing
    /// is, `None` outside when it has to be computed again.
    deadline: Option<Option<Timestamp>>,
    /// The join codes whose expiry has been announced.
    expiry_announced: BTreeSet<JoinCodeId>,
    /// The newest message of every channel that has one.
    last_messages: BTreeMap<ChannelId, MessageId>,
    /// The uploads an upload stream carries right now, with the session
    /// the stream belongs to. Such an upload does not run out of time.
    carried: BTreeMap<AttachmentId, SessionId>,
    /// When the retention settings are next carried out.
    retention_due: Timestamp,
    /// When this world was opened: the start of the server process, for
    /// the statistics page.
    started_at: Timestamp,

    // What the call in progress has caused so far.
    outbox: Outbox,
    closes: Vec<SessionClose>,
    perm_dirty: Option<(Scope<UserId>, Scope<ChannelId>)>,
    /// Channels whose content changed together with someone's permissions.
    /// Who is told is settled when the views are reconciled.
    changed_channels: Vec<ChannelId>,
    routing_dirty: bool,
    address_bans_dirty: bool,
    new_routing: Option<Arc<RoutingTable>>,
    removed_attachments: Vec<AttachmentId>,
    storage_error: Option<StorageError>,
}

impl World {
    /// Opens the world over a migrated database. An empty database gets
    /// the roles, settings and channels of a new server. A database
    /// without a cache key gets one ([`PictureCacheKey`]): the first
    /// start of a server makes it, and every later one reads it.
    ///
    /// The configuration names the owner once (decision D-27): a server
    /// without an owner takes the account that holds `config.owner_key`
    /// and records it, here or when that key first signs in, which it may
    /// whatever the join policy says. From then on the recorded owner
    /// stands, whatever the configuration names, until `owner reset`
    /// ([`World::reset_owner`]) takes the ownership away. That sets the
    /// configured key aside: while the configuration goes on naming it, it
    /// names nobody, so a reset is not undone by the next start. What of
    /// this the host should know is in [`World::start_notices`].
    ///
    /// A minimum identity level above zero in the database is set to zero:
    /// no client can meet one yet ([`StartNotice::MinIdentityLevelDropped`]).
    ///
    /// # Errors
    ///
    /// [`WorldError::Storage`] when the database cannot be read, was not
    /// migrated or holds a value this build cannot read;
    /// [`WorldError::NoRandomness`] when a cache key has to be made and
    /// the operating system gives no random bytes.
    pub fn open(
        mut storage: Storage,
        config: WorldConfig,
        now: Timestamp,
    ) -> Result<Self, WorldError> {
        // Loading comes first: it is what says that the schema is not the
        // one this build needs.
        let loaded = storage.load()?;
        let mut ids = IdGenerator::resume_after(storage.max_assigned_id()?);
        let d = match loaded {
            Some(d) => d,
            None => seed(&mut storage, &config, &mut ids, now)?,
        };
        let everyone = d.everyone().ok_or(WorldError::NoEveryoneRole)?.role.id;
        let cache_key = match storage.picture_cache_key()? {
            Some(key) => key,
            None => {
                let key = PictureCacheKey::generate().ok_or(WorldError::NoRandomness)?;
                storage.write(|tx| tx.put_picture_cache_key(&key))?;
                key
            }
        };

        let mut keys = HashMap::new();
        for member in d.members.values() {
            for key in &member.keys {
                keys.insert(key.key, member.id);
            }
        }
        let codes = d
            .join_codes
            .values()
            .map(|code| (code.code_hash, code.id))
            .collect();
        // A code that expired while the server was down has nobody left to
        // tell.
        let expiry_announced = d
            .join_codes
            .values()
            .filter(|code| code.status(now) != JoinCodeStatus::Active)
            .map(|code| code.id)
            .collect();
        let last_messages = storage.last_message_ids()?;

        let mut world = Self {
            routing: Arc::new(RoutingTable::empty(d.settings.speaker_limit)),
            address_bans: Arc::new(AddressBans::default()),
            hello: hello_info(&d.settings),
            config,
            owner_key: None,
            owner_key_marks: OwnerKeyMarks::default(),
            notices: Vec::new(),
            listen_port: None,
            storage,
            ids,
            now,
            d,
            cache_key,
            everyone,
            keys,
            codes,
            sessions: BTreeMap::new(),
            online: BTreeMap::new(),
            local: access::LocalUsers::new(),
            rooms: BTreeMap::new(),
            tracks: BTreeMap::new(),
            track_ids: TrackIds::new(),
            advanced_to: Timestamp(0),
            deadline: None,
            expiry_announced,
            last_messages,
            carried: BTreeMap::new(),
            retention_due: now,
            started_at: now,
            outbox: Outbox::default(),
            closes: Vec::new(),
            perm_dirty: None,
            changed_channels: Vec::new(),
            routing_dirty: false,
            address_bans_dirty: false,
            new_routing: None,
            removed_attachments: Vec::new(),
            storage_error: None,
        };
        world.address_bans = Arc::new(world.compute_address_bans());
        world.settle_configured_owner()?;
        world.drop_min_identity_level()?;
        Ok(world)
    }

    /// Settles what the owner key of the configuration means at this
    /// start: nothing when `owner reset` set it aside, nothing when the
    /// server has an owner, and otherwise the owner, now when an account
    /// holds the key or at the first sign-in of the key.
    fn settle_configured_owner(&mut self) -> Result<(), StorageError> {
        // A recorded owner whose account is gone is no owner.
        if self
            .d
            .owner
            .is_some_and(|owner| !self.d.members.contains_key(&owner))
        {
            self.storage.write(|tx| tx.put_owner(None))?;
            self.d.owner = None;
        }

        let stored = self.storage.owner_key_marks()?;
        let mut marks = stored;
        let configured = self.config.owner_key;
        if configured.is_some() {
            // `owner reset` learns the configured key from here, whatever
            // configuration it is run with itself.
            marks.seen = configured;
        }
        self.owner_key = match configured {
            Some(key) if marks.set_aside == Some(key) => {
                self.notices.push(StartNotice::OwnerKeySetAside);
                None
            }
            Some(key) => {
                // The host names another key than the one that was set
                // aside: that is a new decision.
                marks.set_aside = None;
                Some(key)
            }
            // What was set aside stays set aside while the line is gone:
            // a tool run without the configuration must not undo it.
            None => None,
        };
        if marks != stored {
            self.storage.write(|tx| tx.put_owner_key_marks(&marks))?;
        }
        self.owner_key_marks = marks;

        let Some(key) = self.owner_key else {
            return Ok(());
        };
        let holder = self.keys.get(&key).copied();
        match (self.d.owner, holder) {
            (Some(owner), holder) if holder == Some(owner) => {}
            // The recorded owner stands: the configuration names the
            // owner once, and a typing mistake in the line unmakes nobody.
            (Some(owner), _) => self
                .notices
                .push(StartNotice::OwnerKeyNotTheOwners { owner }),
            (None, Some(holder)) => {
                let entry = self.owner_entry(None, Some(holder));
                self.storage.write(|tx| {
                    tx.put_owner(Some(holder))?;
                    // A server with an owner has no join code that makes
                    // one.
                    tx.put_owner_code(None)?;
                    tx.audit(&entry)
                })?;
                self.d.owner = Some(holder);
                self.d.owner_code = None;
            }
            (None, None) => self.notices.push(StartNotice::OwnerKeyHasNoAccount),
        }
        Ok(())
    }

    /// Sets a stored minimum identity level above zero to zero, with an
    /// audit entry of the server. No client computes the counter a level
    /// needs yet, so a level above zero would admit no new identity at all;
    /// `UpdateServerSettings` refuses one for the same reason.
    fn drop_min_identity_level(&mut self) -> Result<(), StorageError> {
        let stored = self.d.settings.min_identity_level;
        if stored == 0 {
            return Ok(());
        }
        let mut next = self.d.settings.clone();
        next.min_identity_level = 0;
        next.revision += 1;
        let mut changes = AuditChanges::new();
        changes.change("min_identity_level", &stored, &0u32);
        let entry = self.audit_entry(
            None,
            AuditAction::ServerUpdated,
            AuditTarget::Server,
            changes,
            "no client can meet an identity level above 0 yet",
        );
        self.storage.write(|tx| {
            tx.put_settings(&next)?;
            tx.audit(&entry)
        })?;
        self.d.settings = next;
        self.hello = hello_info(&self.d.settings);
        self.notices
            .push(StartNotice::MinIdentityLevelDropped { stored });
        Ok(())
    }

    /// What this start found that the host should be told, in the order
    /// it was found. The executable logs one line for each.
    #[must_use]
    pub fn start_notices(&self) -> &[StartNotice] {
        &self.notices
    }

    /// `[owner] key` of the configuration while it is in effect: `None`
    /// when the configuration names no key, or names the one `owner reset`
    /// set aside. While it is `Some` and the server has no owner, no join
    /// code makes one: the key does, when it signs in.
    #[must_use]
    pub const fn owner_key_in_effect(&self) -> Option<PublicKey> {
        self.owner_key
    }

    /// The audit entry for a change of owner: by the host's configuration
    /// (no actor), or by the owner's join code (the member who joined with
    /// it; the entry then says so).
    fn owner_entry(&mut self, actor: Option<UserId>, owner: Option<UserId>) -> AuditEntry {
        let mut changes = AuditChanges::new();
        changes.change(
            "owner_id",
            &self.d.owner.map_or(0, |owner| owner.0),
            &owner.map_or(0, |owner| owner.0),
        );
        if actor.is_some() {
            changes.set("by", OWNER_BY_JOIN_CODE);
        }
        self.audit_entry(
            actor,
            AuditAction::OwnershipClaimed,
            AuditTarget::Server,
            changes,
            "",
        )
    }

    // ------------------------------------------------------------------
    // Reading
    // ------------------------------------------------------------------

    /// Everything the world holds that is also in the database. After
    /// every call it equals what [`Storage::load`] returns.
    #[must_use]
    pub const fn durable(&self) -> &Durable {
        &self.d
    }

    /// The database, for reading: the audit log, a consistency check.
    #[must_use]
    pub const fn storage(&self) -> &Storage {
        &self.storage
    }

    /// Gives the database back, for a clean shutdown or a restart.
    #[must_use]
    pub fn into_storage(self) -> Storage {
        self.storage
    }

    /// What the host configured.
    #[must_use]
    pub const fn config(&self) -> &WorldConfig {
        &self.config
    }

    /// The current routing table.
    #[must_use]
    pub fn routing(&self) -> Arc<RoutingTable> {
        Arc::clone(&self.routing)
    }

    /// The address bans in force, for the accept loop.
    #[must_use]
    pub fn address_bans(&self) -> Arc<AddressBans> {
        Arc::clone(&self.address_bans)
    }

    /// What `HelloAck` announces: the server name unless hidden, and what a
    /// new identity needs to become a member.
    #[must_use]
    pub fn hello_info(&self) -> HelloInfo {
        hello_info(&self.d.settings)
    }

    /// What the server query may say, before the operator's setting is
    /// applied, and that setting (`docs/rust-rewrite/03-protocol-v2.md`
    /// section 8). The network part caches it and answers queries from the
    /// cache.
    #[must_use]
    pub fn query_facts(&self) -> (parties_proto::query::QueryInfo, v2::QueryVisibility) {
        use parties_proto::query::{MAX_NAME_LEN, QueryFlags, QueryInfo};
        use parties_proto::version::{PROTOCOL_MAJOR, PROTOCOL_MINOR};
        let settings = &self.d.settings;
        let mut flags = QueryFlags::EMPTY;
        if matches!(
            settings.join_policy,
            crate::settings::JoinPolicy::Password | crate::settings::JoinPolicy::JoinCode
        ) {
            flags = flags | QueryFlags::REQUIRES_JOIN_CREDENTIAL;
        }
        let capacity = match settings.max_sessions {
            0 => self.config.max_sessions,
            setting => setting.min(self.config.max_sessions),
        };
        // The name is at most 64 characters; the cut is a guard only.
        let mut name = settings.name.clone();
        while name.len() > MAX_NAME_LEN {
            name.pop();
        }
        let minor = u16::try_from(PROTOCOL_MINOR).unwrap_or(u16::MAX);
        let info = QueryInfo {
            flags,
            protocol_major: u8::try_from(PROTOCOL_MAJOR).unwrap_or(u8::MAX),
            protocol_minor_min: 0,
            protocol_minor_max: minor,
            users: u32::try_from(self.sessions.len()).unwrap_or(u32::MAX),
            capacity,
            name,
        };
        (info, settings.query_visibility.to_wire())
    }

    /// The sequence number of the last event. A snapshot made now is
    /// current as of it.
    #[must_use]
    pub const fn event_seq(&self) -> u64 {
        self.outbox.seq()
    }

    /// Whether the server has an owner. While it has none, the host may
    /// have issued the join code that makes one
    /// ([`World::issue_owner_code`]).
    #[must_use]
    pub const fn has_owner(&self) -> bool {
        self.d.owner.is_some()
    }

    /// How many sessions are connected.
    #[must_use]
    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }

    /// The connected sessions, in ascending order.
    pub fn sessions(&self) -> impl Iterator<Item = SessionId> {
        self.sessions.keys().copied()
    }

    /// The member a session belongs to; `None` when the world does not
    /// know the session (any more).
    #[must_use]
    pub fn session_user(&self, session: SessionId) -> Option<UserId> {
        self.sessions.get(&session).map(|session| session.user)
    }

    /// Whether a session is a local session: one that signed in with the
    /// local token of this run ([`World::admit_local`]).
    #[must_use]
    pub fn session_is_local(&self, session: SessionId) -> bool {
        self.sessions
            .get(&session)
            .is_some_and(|session| session.local)
    }

    /// The address a session is connected from.
    #[must_use]
    pub fn session_address(&self, session: SessionId) -> Option<IpAddr> {
        self.sessions.get(&session).map(|session| session.address)
    }

    /// The voice channel a session is in.
    #[must_use]
    pub fn session_voice_channel(&self, session: SessionId) -> Option<ChannelId> {
        self.sessions
            .get(&session)
            .and_then(|session| session.seat.as_ref())
            .map(|seat| seat.channel)
    }

    /// The channels a session has been told about: exactly the ones its
    /// member may view.
    #[must_use]
    pub fn session_channels(&self, session: SessionId) -> Vec<ChannelId> {
        self.sessions
            .get(&session)
            .map(|session| session.view.channels().collect())
            .unwrap_or_default()
    }

    /// The account that holds a key.
    #[must_use]
    pub fn user_of_key(&self, key: &PublicKey) -> Option<UserId> {
        self.keys.get(key).copied()
    }

    /// The next instant at which something becomes due without a request:
    /// a timeout or a ban ends, a new member stops being new, a join code
    /// expires, a member who disconnected is shown as offline, an upload
    /// runs out of time, the retention settings are carried out. The task
    /// that owns the world calls [`World::tick`] no later than this.
    pub fn next_deadline(&mut self) -> Option<Timestamp> {
        self.cached_deadline()
    }

    // ------------------------------------------------------------------
    // The calls of the network part
    // ------------------------------------------------------------------

    /// Carries out one request of a session and returns its response and
    /// what it caused.
    ///
    /// The network part has decoded the frame and charged it to its rate
    /// class before. A frame without a body, which is what a request of a
    /// later version decodes to, is answered with `UNSUPPORTED`; a bulk
    /// request, which belongs on a stream of its own, with `INVALID`.
    pub fn handle(
        &mut self,
        session: SessionId,
        frame: v2::ClientFrame,
        now: Timestamp,
    ) -> Handled {
        self.begin(now);
        let request_id = frame.request_id;
        let (status, payload) = match self.dispatch(session, frame) {
            Ok(reply) => {
                // The response is made after the views are brought up to
                // date: a request that hid a channel from the member who
                // made it does not get the channel back in its response.
                self.settle();
                (None, self.resolve(session, reply))
            }
            Err(reject) => {
                let (status, payload) = reject.into_parts();
                (Some(status), payload)
            }
        };
        Handled {
            response: v2::Response {
                request_id,
                status,
                payload,
            },
            outcome: self.finish(),
        }
    }

    /// Answers one bulk request of a session: the frames to write to its
    /// bulk stream before the stream is finished
    /// (`docs/rust-rewrite/03-protocol-v2.md` section 7). A request that is
    /// refused gets one frame with the status; a request that does not
    /// travel on a bulk stream is refused with `INVALID`.
    ///
    /// The network part has decoded the frame, charged it to its rate
    /// class and counted the stream against the session's bulk streams.
    pub fn handle_bulk(
        &mut self,
        session: SessionId,
        frame: v2::ClientFrame,
        now: Timestamp,
    ) -> BulkHandled {
        self.begin(now);
        let request_id = frame.request_id;
        let frames = self
            .dispatch_bulk(session, frame)
            .and_then(|page| {
                parties_proto::bulk::split(request_id, page).map_err(|_| Reject::internal())
            })
            .unwrap_or_else(|reject| {
                vec![parties_proto::bulk::failure(
                    request_id,
                    reject.into_status(),
                )]
            });
        BulkHandled {
            frames,
            outcome: self.finish(),
        }
    }

    /// The typed result of a request, as the session that made it may see
    /// it now.
    fn resolve(&self, session: SessionId, reply: Reply) -> Option<Payload> {
        match reply {
            Reply::Empty => None,
            Reply::Payload(payload) => Some(*payload),
            Reply::Channel(channel, result) => Some(result(v2::ChannelResult {
                channel: self.channel_for(session, channel),
            })),
            Reply::Message(message, result) => Some(result(v2::MessageResult {
                message: self.message_for(session, &message),
            })),
            Reply::Settings => Some(Payload::UpdateServerSettings(
                v2::UpdateServerSettingsResult {
                    settings: self.settings_for(session),
                },
            )),
        }
    }

    /// A session ended: its connection closed, for whatever reason. Its
    /// tracks, subscriptions and voice state end with it. Calling this for
    /// a session the world does not know does nothing.
    pub fn session_ended(&mut self, session: SessionId, now: Timestamp) -> Outcome {
        self.begin(now);
        self.drop_session(session);
        self.finish()
    }

    /// The network part refused frames of a video track for a limit of its
    /// publisher's roles (`net::police`): the session that publishes the
    /// track is told with a `FramesRefused` event, and nobody else. A
    /// track that ended meanwhile, or that is not `publisher`'s, tells
    /// nobody.
    pub fn frames_refused(
        &mut self,
        publisher: SessionId,
        track: TrackId,
        reason: v2::FrameRefusalReason,
        count: u32,
        last_frame_seq: u32,
        now: Timestamp,
    ) -> Outcome {
        self.begin(now);
        self.emit_frames_refused(publisher, track, reason, count, last_frame_seq);
        self.finish()
    }

    /// Carries out what became due by `now` without a request. See
    /// [`World::next_deadline`].
    pub fn tick(&mut self, now: Timestamp) -> Outcome {
        self.begin(now);
        self.finish()
    }

    /// The body of a frame with what its request needs, the proof that the
    /// session may make it, and the reason for the audit log.
    ///
    /// The reason of a frame is free text of an administrative request and
    /// is under the rule of every reason; the other requests ignore it.
    fn admit_request(
        &mut self,
        session: SessionId,
        frame: v2::ClientFrame,
        bulk: bool,
    ) -> Result<(Body, Authorized, String), Reject> {
        let Some(mut body) = frame.body else {
            return Err(Reject::unsupported("the server does not know this request"));
        };
        // Naming oneself is asking about oneself: one's own nickname needs
        // no rank.
        if let Body::SetNickname(request) = &mut body
            && self.session_user(session) == Some(UserId(request.user_id))
        {
            request.user_id = 0;
        }
        let requirement = requirement(&body);
        if requirement.kind.is_bulk() != bulk {
            return Err(Reject::invalid(if bulk {
                "this request does not travel on a bulk stream"
            } else {
                "this request travels on a bulk stream"
            }));
        }
        if served_by_connection(requirement.kind) {
            return Err(Reject::unsupported(
                "this request is answered by the connection, not by the world",
            ));
        }
        let auth = self.authorize(session, &requirement)?;
        let reason = if is_administrative(requirement.kind) {
            field("reason", text::reason(&frame.reason))?
        } else {
            String::new()
        };
        Ok((body, auth, reason))
    }

    fn dispatch(&mut self, session: SessionId, frame: v2::ClientFrame) -> Result<Reply, Reject> {
        let (body, auth, reason) = self.admit_request(session, frame, false)?;
        let (auth, reason) = (&auth, reason.as_str());
        match body {
            Body::UpdateProfile(request) => self.update_profile(auth, &request).map(Reply::from),
            Body::SetPresence(request) => self.set_presence(auth, request).map(Reply::from),
            Body::LinkReport(_) => Err(Reject::unsupported("answered by the connection")),
            Body::ListKeys(_) => Ok(self.list_keys(auth).into()),
            Body::LinkKey(request) => self.link_key(auth, &request).map(Reply::from),
            Body::UnlinkKey(request) => self.unlink_key(auth, &request).map(Reply::from),

            Body::JoinVoice(request) => self.join_voice(auth, &request).map(Reply::from),
            Body::LeaveVoice(_) => {
                self.leave_voice(auth.session());
                Ok(Reply::Empty)
            }
            Body::SetVoiceState(request) => self.set_voice_state(auth, request).map(Reply::from),
            Body::PublishTrack(request) => self.publish_track(auth, request).map(Reply::from),
            Body::UpdateTrack(request) => self.update_track(auth, request).map(Reply::from),
            Body::UnpublishTrack(request) => self.unpublish_track(auth, request).map(Reply::from),
            Body::Subscribe(request) => self.subscribe(auth, request).map(Reply::from),
            Body::Unsubscribe(request) => self.unsubscribe(auth, request).map(Reply::from),

            Body::SendMessage(request) => self.send_message(auth, &request),
            Body::EditMessage(request) => self.edit_message(auth, &request),
            Body::DeleteMessage(_) => self.delete_message(auth, reason),
            Body::AddReaction(request) => self.add_reaction(auth, &request),
            Body::RemoveReaction(request) => self.remove_reaction(auth, &request),
            Body::PinMessage(_) => self.set_pinned(auth, true, reason),
            Body::UnpinMessage(_) => self.set_pinned(auth, false, reason),
            Body::AckRead(request) => self.ack_read(auth, request),
            Body::Typing(_) => self.typing(auth),
            Body::BeginUpload(request) => self.begin_upload(auth, &request),

            Body::KickMember(request) => self.kick_member(auth, request, reason),
            Body::BanMember(request) => self.ban_member(auth, &request, reason),
            Body::UnbanMember(request) => self.unban_member(auth, request, reason),
            Body::TimeoutMember(request) => self.timeout_member(auth, request, reason),
            Body::SetNickname(request) => self.set_nickname(auth, &request, reason),
            Body::ServerMute(request) => self.server_mute(auth, request, reason),
            Body::ServerDeafen(request) => self.server_deafen(auth, request, reason),
            Body::MoveMember(request) => self.move_member(auth, request, reason),
            Body::DisconnectMember(request) => self.disconnect_member(auth, request, reason),
            Body::RemovePicture(request) => self.remove_picture(auth, request, reason),

            Body::CreateChannel(request) => self.create_channel(auth, &request, reason),
            Body::UpdateChannel(request) => self.update_channel(auth, &request, reason),
            Body::DeleteChannel(request) => self.delete_channel(auth, request, reason),
            Body::ReorderChannels(request) => self.reorder_channels(auth, &request, reason),
            Body::SetOverwrite(request) => self.set_overwrite(auth, request, reason),
            Body::DeleteOverwrite(request) => self.delete_overwrite(auth, request, reason),
            Body::SyncChannelPermissions(request) => {
                self.sync_channel_permissions(auth, request, reason)
            }

            Body::CreateRole(request) => self.create_role(auth, &request, reason),
            Body::UpdateRole(request) => self.update_role(auth, &request, reason),
            Body::DeleteRole(request) => self.delete_role(auth, request, reason),
            Body::ReorderRoles(request) => self.reorder_roles(auth, &request, reason),
            Body::AssignRole(request) => self.assign_role(auth, request, reason),
            Body::RevokeRole(request) => self.revoke_role(auth, request, reason),

            Body::UpdateServerSettings(request) => {
                self.update_server_settings(auth, &request, reason)
            }
            Body::CreateJoinCode(request) => self.create_join_code(auth, &request, reason),
            Body::RevokeJoinCode(request) => self.revoke_join_code(auth, request, reason),
            Body::FetchServerStats(_) => self.fetch_server_stats(),

            Body::FetchHistory(_)
            | Body::SearchMessages(_)
            | Body::FetchPins(_)
            | Body::ListMembers(_)
            | Body::ListBans(_)
            | Body::ListJoinCodes(_)
            | Body::FetchAuditLog(_)
            | Body::FetchPicture(_)
            | Body::FetchTrackPreview(_) => {
                Err(Reject::invalid("this request travels on a bulk stream"))
            }
        }
    }

    /// The page a bulk request asks for, whole. It is split into frames by
    /// the caller.
    fn dispatch_bulk(
        &mut self,
        session: SessionId,
        frame: v2::ClientFrame,
    ) -> Result<Payload, Reject> {
        let (body, auth, _) = self.admit_request(session, frame, true)?;
        let auth = &auth;
        match body {
            Body::FetchHistory(request) => self.fetch_history(auth, &request),
            Body::SearchMessages(request) => self.search_messages(auth, &request),
            Body::FetchPins(_) => self.fetch_pins(auth),
            Body::ListMembers(request) => self.list_members(&request),
            Body::ListBans(request) => Ok(self.list_bans(&request)),
            Body::ListJoinCodes(request) => Ok(self.list_join_codes(auth, &request)),
            Body::FetchAuditLog(request) => self.fetch_audit_log(&request),
            Body::FetchPicture(request) => self.fetch_picture(&request),
            Body::FetchTrackPreview(request) => self.fetch_track_preview(auth, request),
            _ => Err(Reject::invalid(
                "this request does not travel on a bulk stream",
            )),
        }
    }

    // ------------------------------------------------------------------
    // The frame of every call
    // ------------------------------------------------------------------

    /// Starts a call: takes the time and carries out what became due.
    fn begin(&mut self, now: Timestamp) {
        if now > self.now {
            self.now = now;
        }
        self.advance();
    }

    /// Ends a call: brings what the sessions were told and the routing
    /// table in line with the new state, and hands out what the call
    /// caused.
    fn finish(&mut self) -> Outcome {
        self.settle();
        let address_bans = if self.address_bans_dirty {
            self.address_bans_dirty = false;
            self.address_bans = Arc::new(self.compute_address_bans());
            Some(Arc::clone(&self.address_bans))
        } else {
            None
        };
        let hello = hello_info(&self.d.settings);
        let hello = if hello == self.hello {
            None
        } else {
            self.hello = hello.clone();
            Some(hello)
        };
        Outcome {
            events: self.outbox.take(),
            closes: core::mem::take(&mut self.closes),
            routing: self.new_routing.take(),
            address_bans,
            hello,
            removed_attachments: core::mem::take(&mut self.removed_attachments),
            storage_error: self.storage_error.take(),
        }
    }

    /// Brings what the sessions were told, and the routing table, in line
    /// with the state as it is now.
    fn settle(&mut self) {
        let changed = core::mem::take(&mut self.changed_channels);
        if let Some((members, channels)) = self.perm_dirty.take() {
            self.reconcile(&members, &channels, &changed);
            self.routing_dirty = true;
        } else {
            self.emit_channels_updated(&changed);
        }
        if self.routing_dirty {
            self.routing_dirty = false;
            let table = self.compute_routing(self.routing.epoch() + 1);
            if !table.same_routes(&self.routing) {
                self.routing = Arc::new(table);
                self.new_routing = Some(Arc::clone(&self.routing));
            }
        }
    }

    /// Records that the permissions of these members in these channels may
    /// have changed. The end of the call works out what really did.
    fn touch_perms(&mut self, members: Scope<UserId>, channels: Scope<ChannelId>) {
        self.perm_dirty = Some(match self.perm_dirty.take() {
            Some((known_members, known_channels)) => {
                (known_members.merge(members), known_channels.merge(channels))
            }
            None => (members, channels),
        });
    }

    /// Runs one write transaction. On failure the error is kept for the
    /// outcome and the request is refused with `INTERNAL`; the caller has
    /// not touched memory yet.
    fn persist<T>(
        &mut self,
        write: impl FnOnce(&Tx<'_>) -> Result<T, StorageError>,
    ) -> Result<T, Reject> {
        match self.storage.write(write) {
            Ok(value) => Ok(value),
            Err(error) => {
                // The first failure of a call is the one worth logging.
                self.storage_error.get_or_insert(error);
                Err(Reject::internal())
            }
        }
    }

    /// The next time-sortable identifier.
    fn next_id(&mut self) -> u64 {
        self.ids.next(self.now)
    }

    /// The name a target has now: what an audit entry keeps, so that it
    /// still reads after the target is gone. A handler that creates the
    /// target sets the name itself.
    fn target_name(&self, target: AuditTarget) -> String {
        match target {
            AuditTarget::Server => self.d.settings.name.clone(),
            AuditTarget::Channel(id) => self
                .d
                .channels
                .get(&id)
                .map(|channel| channel.name.clone())
                .unwrap_or_default(),
            AuditTarget::Role(id) => self
                .d
                .roles
                .get(&id)
                .map(|role| role.name.clone())
                .unwrap_or_default(),
            AuditTarget::Member(id) => self
                .d
                .members
                .get(&id)
                .map(|member| member.display_name.clone())
                .unwrap_or_default(),
            AuditTarget::JoinCode(id) => self
                .d
                .join_codes
                .get(&id)
                .map(|code| code.label.clone())
                .unwrap_or_default(),
            AuditTarget::Ban(id) => self
                .d
                .bans
                .get(&id)
                .map(|ban| ban.display_name.clone())
                .unwrap_or_default(),
            AuditTarget::Message(_) => String::new(),
        }
    }

    /// A new audit entry, with its identifier and the name its target has
    /// now.
    ///
    /// Every entry of the world is made here, and so this is where an
    /// action of a local session gets its mark: an actor who has a local
    /// session has no other session (`World::admit_local`), so what they do
    /// now, they do through it.
    fn audit_entry(
        &mut self,
        actor: Option<UserId>,
        action: AuditAction,
        target: AuditTarget,
        changes: AuditChanges,
        reason: &str,
    ) -> AuditEntry {
        let mut entry = AuditEntry {
            id: AuditEntryId(self.next_id()),
            actor,
            action,
            target,
            target_name: self.target_name(target),
            changes: changes.into_vec(),
            reason: reason.to_owned(),
        };
        if actor.is_some_and(|actor| self.local.contains(&actor)) {
            entry.mark_local();
        }
        entry
    }

    /// The audit entry of a request a member made.
    fn audit_by(
        &mut self,
        auth: &Authorized,
        action: AuditAction,
        target: AuditTarget,
        changes: AuditChanges,
        reason: &str,
    ) -> AuditEntry {
        self.audit_entry(Some(auth.user()), action, target, changes, reason)
    }

    /// Writes a member and puts the new value into memory.
    fn store_member(
        &mut self,
        member: MemberState,
        entry: Option<&AuditEntry>,
    ) -> Result<(), Reject> {
        self.persist(|tx| {
            tx.put_member(&member)?;
            entry.map_or(Ok(()), |entry| tx.audit(entry))
        })?;
        self.d.members.insert(member.id, member);
        Ok(())
    }

    // ------------------------------------------------------------------
    // Sessions and presence
    // ------------------------------------------------------------------

    /// Forgets a session: it leaves voice, and its member goes offline
    /// after the grace period when it was the last one.
    fn drop_session(&mut self, id: SessionId) {
        if !self.sessions.contains_key(&id) {
            return;
        }
        // The session that ends is not told how it ended.
        let mark = self.outbox.mark();
        self.leave_voice(id);
        self.outbox.exclude_since(mark, id);
        let Some(session) = self.sessions.remove(&id) else {
            return;
        };
        let user = session.user;
        let now = self.now;
        // The last local session of a member ends what it granted. Nobody
        // is left to tell: a member with a local session had no other.
        if session.local
            && !self
                .sessions
                .values()
                .any(|other| other.local && other.user == user)
            && self.local.remove(&user)
        {
            self.touch_perms(Scope::one(user), Scope::All);
        }
        // The upload streams of the session ended with it.
        let carried: Vec<AttachmentId> = self
            .carried
            .iter()
            .filter(|(_, session)| **session == id)
            .map(|(upload, _)| *upload)
            .collect();
        for upload in carried {
            self.release_upload(upload);
        }
        let Some(online) = self.online.get_mut(&user) else {
            return;
        };
        online.sessions.retain(|held| *held != id);
        if online.sessions.is_empty() {
            online.offline_at = Some(Timestamp(now.0.saturating_add(PRESENCE_OFFLINE_GRACE_MS)));
            self.deadline = None;
            // "Last seen" is the moment the last session ended, not the
            // moment the directory shows it.
            if let Some(mut member) = self.d.members.get(&user).cloned() {
                member.last_seen_at = Some(now);
                // A failure is recorded in the outcome; the session is gone
                // either way.
                let _ = self.store_member(member, None);
            }
        } else {
            self.refresh_presence(user);
        }
    }

    /// Forgets a session and asks the network part to close it.
    fn close_session(&mut self, id: SessionId, code: CloseCode) {
        if self.sessions.contains_key(&id) {
            self.drop_session(id);
            self.closes.push(SessionClose { session: id, code });
        }
    }

    /// The presence the directory shows for a member: the most present of
    /// their sessions. A member whose last session just ended, or whose
    /// first session is being registered, is shown as recorded.
    fn presence_of(&self, user: UserId) -> v2::Presence {
        let Some(online) = self.online.get(&user) else {
            return v2::Presence::Offline;
        };
        let connected = most_present(
            online
                .sessions
                .iter()
                .filter_map(|id| self.sessions.get(id))
                .map(|session| session.presence),
        );
        if connected == v2::Presence::Offline {
            online.shown
        } else {
            connected
        }
    }

    /// Announces a member's presence when it is not what the directory
    /// shows.
    fn refresh_presence(&mut self, user: UserId) {
        let presence = self.presence_of(user);
        if let Some(online) = self.online.get_mut(&user)
            && online.shown != presence
        {
            online.shown = presence;
            self.emit_presence(user);
        }
    }

    // ------------------------------------------------------------------
    // Time
    // ------------------------------------------------------------------

    fn cached_deadline(&mut self) -> Option<Timestamp> {
        match self.deadline {
            Some(deadline) => deadline,
            None => {
                let deadline = self.compute_deadline();
                self.deadline = Some(deadline);
                deadline
            }
        }
    }

    /// The earliest instant after `advanced_to` at which something becomes
    /// due.
    fn compute_deadline(&self) -> Option<Timestamp> {
        let after = self.advanced_to;
        let mut earliest: Option<Timestamp> = None;
        let mut consider = |at: Timestamp| {
            if at > after && earliest.is_none_or(|known| at < known) {
                earliest = Some(at);
            }
        };
        for online in self.online.values() {
            if let Some(at) = online.offline_at {
                consider(at);
            }
        }
        let period = self.d.settings.new_members.period_ms;
        for member in self.d.members.values() {
            if let Some(until) = member.timeout_until {
                consider(until);
            }
            if period > 0 {
                consider(Timestamp(member.joined_at.0.saturating_add(period)));
            }
        }
        for ban in self.d.bans.values() {
            if let Some(until) = ban.expires_at {
                consider(until);
            }
        }
        for code in self.d.join_codes.values() {
            if !self.expiry_announced.contains(&code.id) {
                consider(code.expires_at);
            }
            consider(Timestamp(
                code.expires_at.0.saturating_add(JOIN_CODE_RETENTION_MS),
            ));
        }
        for upload in self.d.uploads.values() {
            if let Some(at) = self.upload_expiry(upload) {
                consider(at);
            }
        }
        if self.has_retention() {
            consider(self.retention_due);
        }
        earliest
    }

    /// When an upload that no message names runs out of time: ten minutes
    /// after a stream last carried it, an hour after it was completed.
    /// `None` while a stream carries it.
    fn upload_expiry(&self, upload: &PendingUpload) -> Option<Timestamp> {
        if self.carried.contains_key(&upload.id) {
            return None;
        }
        let lifetime = if upload.complete {
            UNSENT_ATTACHMENT_LIFETIME
        } else {
            UPLOAD_IDLE_TIMEOUT
        };
        let lifetime = u64::try_from(lifetime.as_millis()).unwrap_or(u64::MAX);
        Some(Timestamp(upload.touched_at.0.saturating_add(lifetime)))
    }

    /// Carries out everything that became due by now.
    fn advance(&mut self) {
        let now = self.now;
        if !self.cached_deadline().is_some_and(|due| due <= now) {
            return;
        }

        // Members whose last session ended a while ago are shown as
        // offline.
        let gone: Vec<UserId> = self
            .online
            .iter()
            .filter(|(_, online)| {
                online.sessions.is_empty() && online.offline_at.is_some_and(|at| at <= now)
            })
            .map(|(user, _)| *user)
            .collect();
        for user in gone {
            self.online.remove(&user);
            self.emit_presence(user);
        }

        // Timeouts that ended.
        let ended: Vec<UserId> = self
            .d
            .members
            .values()
            .filter(|member| member.timeout_until.is_some_and(|until| until <= now))
            .map(|member| member.id)
            .collect();
        for user in ended {
            self.end_timeout(user);
        }

        // Members who stopped being new.
        let period = self.d.settings.new_members.period_ms;
        if period > 0 {
            let since = self.advanced_to;
            let grown: BTreeSet<UserId> = self
                .d
                .members
                .values()
                .filter(|member| {
                    let until = Timestamp(member.joined_at.0.saturating_add(period));
                    until > since && until <= now
                })
                .map(|member| member.id)
                .collect();
            if !grown.is_empty() {
                self.touch_perms(Scope::Some(grown), Scope::All);
            }
        }

        self.expire_bans();
        self.expire_join_codes();
        self.expire_uploads();
        if self.has_retention() && self.retention_due <= now {
            self.run_retention();
        }

        self.advanced_to = now;
        self.deadline = None;
    }

    // ------------------------------------------------------------------
    // Small helpers of the handlers
    // ------------------------------------------------------------------

    /// The channels of one parent, lowest position first.
    fn children(&self, parent: Option<ChannelId>) -> Vec<ChannelId> {
        self.d
            .children(parent)
            .into_iter()
            .map(|channel| channel.id)
            .collect()
    }

    /// The roles except `@everyone`, lowest position first.
    fn ranked_roles(&self) -> Vec<&RoleState> {
        let mut roles: Vec<&RoleState> = self
            .d
            .roles
            .values()
            .filter(|role| role.role.id != self.everyone)
            .collect();
        roles.sort_by_key(|role| role.role.position);
        roles
    }

    /// The sessions of a member.
    fn sessions_of(&self, user: UserId) -> Vec<SessionId> {
        self.online
            .get(&user)
            .map(|online| online.sessions.clone())
            .unwrap_or_default()
    }
}

/// The most present of several presences: online before idle before do not
/// disturb. A member without a session is offline.
fn most_present(presences: impl Iterator<Item = v2::Presence>) -> v2::Presence {
    let rank = |presence: v2::Presence| match presence {
        v2::Presence::Online => 3,
        v2::Presence::Idle => 2,
        v2::Presence::DoNotDisturb => 1,
        v2::Presence::Offline | v2::Presence::Unspecified => 0,
    };
    presences
        .max_by_key(|presence| rank(*presence))
        .unwrap_or(v2::Presence::Offline)
}

/// What `HelloAck` announces under these settings.
fn hello_info(settings: &Settings) -> HelloInfo {
    HelloInfo {
        server_name: match settings.query_visibility {
            QueryVisibility::Off => String::new(),
            QueryVisibility::Basic | QueryVisibility::Full => settings.name.clone(),
        },
        join: settings.join_requirements(),
    }
}

/// Creates a new server in an empty database: the roles and the new-member
/// policy of the preset
/// (`docs/rust-rewrite/05-permissions-and-roles.md` section 9), the default
/// settings, and one text and one voice channel, as 1.x starts with.
fn seed(
    storage: &mut Storage,
    config: &WorldConfig,
    ids: &mut IdGenerator,
    now: Timestamp,
) -> Result<Durable, StorageError> {
    let defaults = ServerDefaults::new(config.preset);
    let mut roles = BTreeMap::new();
    for template in defaults.roles() {
        let id = RoleId(ids.next(now));
        roles.insert(
            id,
            RoleState {
                role: Role {
                    id,
                    position: template.position,
                    permissions: template.permissions,
                    limits: template.limits,
                },
                revision: 1,
                name: template.name.to_owned(),
                color: 0,
                hoisted: template.position != 0,
                mentionable: false,
                requires_hardware_key: false,
                created_at: now,
            },
        );
    }
    let mut channels = BTreeMap::new();
    for (position, (kind, name)) in [
        (ChannelKind::Text, "general"),
        (ChannelKind::Voice, "General"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = ChannelId(ids.next(now));
        channels.insert(
            id,
            ChannelState {
                id,
                revision: 1,
                kind,
                parent: None,
                position: u32::try_from(position).unwrap_or(0),
                name: name.to_owned(),
                topic: String::new(),
                overwrites: Vec::new(),
                user_limit: 0,
                limit_caps: parties_perm::RoleLimits::UNLIMITED,
                slow_mode_seconds: 0,
                created_at: now,
            },
        );
    }
    let mut settings = Settings::new_server(defaults.new_members);
    // The text channel is where a new member lands, and where the server
    // says that they joined.
    settings.default_channel = channels
        .values()
        .find(|channel| channel.kind == ChannelKind::Text)
        .map(|channel| channel.id);
    let d = Durable {
        settings,
        owner: None,
        roles,
        channels,
        members: BTreeMap::new(),
        join_codes: BTreeMap::new(),
        bans: BTreeMap::new(),
        pictures: BTreeMap::new(),
        uploads: BTreeMap::new(),
        owner_code: None,
    };
    storage.write(|tx| {
        tx.put_settings(&d.settings)?;
        tx.put_owner(None)?;
        let roles: Vec<&RoleState> = d.roles.values().collect();
        tx.put_roles(&roles)?;
        for channel in d.channels.values() {
            tx.put_channel(channel)?;
        }
        Ok(())
    })?;
    Ok(d)
}

/// Whether a mask a peer sent is a permission mask: bit 63 is never set.
fn mask(bits: u64) -> Result<Permissions, Reject> {
    Permissions::from_bits(bits).ok_or_else(|| Reject::invalid("a permission mask has bit 63 set"))
}
