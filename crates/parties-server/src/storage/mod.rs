//! The database (`docs/architecture/06-server-design.md` section 7.1,
//! decision D-06).
//!
//! SQLite through `rusqlite`, compiled in. [`Storage`] owns the one
//! connection that writes. It is synchronous: a call returns when the
//! transaction is committed or rolled back, which is what lets the world
//! change its memory only after the database has taken the change.
//!
//! | Step | Call |
//! |---|---|
//! | Open a file, or a database in memory for tests | [`Storage::open`], [`Storage::open_in_memory`] |
//! | Find out whether the schema is older than this build | [`Storage::pending_migrations`] |
//! | Bring the schema up to date | [`Storage::migrate`] |
//! | Read everything the server remembers | [`Storage::load`] |
//! | Read the audit log | [`Storage::audit_log`], [`Storage::audit_page`] |
//!
//! Writing is not part of the public interface: only the world writes, one
//! transaction per request, through `Storage::write`.
//!
//! A database written by a newer build is refused
//! ([`StorageError::NewerSchema`]): a downgrade across a migration is not
//! supported. Backing the file up before a migration is the step of the
//! executable that owns the data directory; [`Storage::pending_migrations`]
//! tells it whether one is due.

mod chat;
mod schema;
mod search;

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use parties_identity::handshake::PasswordKdfParams;
use parties_identity::{PublicKey, SigningKey, Zeroizing};
use parties_perm::{
    ChannelId, NewMemberPolicy, Overwrite, OverwriteTarget, Permissions, Role, RoleId, Timestamp,
    UserId,
};
use parties_proto::ids::{AuditEntryId, JoinCodeId};
use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, Transaction, params, params_from_iter};
use thiserror::Error;

pub use chat::{
    Anchor, History, Mentions, MessageHead, NewMessage, ReplyRef, SearchQuery, StoredAttachment,
    StoredFile, StoredMessage, StoredReaction, SystemNotice, first_id_at,
};
pub use schema::{MIGRATIONS, Migration, SCHEMA_VERSION};
pub use search::{SearchError, SearchHits, Searcher};

use crate::audit::{AuditAction, AuditEntry, AuditTarget, changes_from_json, changes_to_json};
use crate::bounds::STORAGE_BUSY_TIMEOUT_MS;
use crate::ids::BanId;
use crate::model::{
    AccountKey, Ban, ChannelKind, ChannelState, Durable, JoinCodeRecord, KeyAlgorithm, MemberState,
    OwnerCode, PictureCacheKey, PictureHash, PictureInfo, PictureType, RoleState, limits_from_json,
    limits_to_json,
};
use crate::settings::{JoinPassword, JoinPolicy, QueryVisibility, Settings};

/// Why the database could not be read or written.
#[derive(Debug, Error)]
pub enum StorageError {
    /// SQLite reported an error.
    #[error("the database failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// The database was written by a newer build. Downgrades across a
    /// schema migration are not supported.
    #[error("the database has schema version {found}, this build supports up to {supported}")]
    NewerSchema {
        /// The version the database has.
        found: u32,
        /// The newest version this build knows.
        supported: u32,
    },
    /// The schema is older than this build and has not been migrated.
    #[error("the database has schema version {found} and needs to be migrated to {required}")]
    NotMigrated {
        /// The version the database has.
        found: u32,
        /// The version this build needs.
        required: u32,
    },
    /// An online backup could not finish: the database stayed busy or
    /// locked for longer than the busy timeout.
    #[error("the backup could not finish: the database stayed busy")]
    BackupBusy,
    /// A new database needs the server's identity key, and the operating
    /// system gave no random bytes for it.
    #[error("the operating system gave no random bytes for the server's identity key")]
    NoRandomness,
    /// A row holds a value that the schema allows and this build cannot
    /// read. The text never quotes a secret.
    #[error("the table {table} holds a value that cannot be read: {detail}")]
    Corrupt {
        /// The table of the row.
        table: &'static str,
        /// What is wrong with it.
        detail: String,
    },
}

fn corrupt(table: &'static str, detail: impl Into<String>) -> StorageError {
    StorageError::Corrupt {
        table,
        detail: detail.into(),
    }
}

/// The length of the server's identity key: an Ed25519 seed.
const IDENTITY_SEED_LEN: usize = 32;

// Flags of a role, as `roles.flags` stores them.
const ROLE_EVERYONE: i64 = 1;
const ROLE_HOISTED: i64 = 2;
const ROLE_MENTIONABLE: i64 = 4;
const ROLE_REQUIRES_HARDWARE_KEY: i64 = 16;

// The two values of `overwrites.target_kind`.
const TARGET_ROLE: i64 = 0;
const TARGET_MEMBER: i64 = 1;

/// The key of the row of `server_settings` that holds the server's identity
/// key: the 32-byte Ed25519 seed. It is made in the transaction that
/// creates the database ([`Storage::migrate`]) and never changes, so that
/// no backup, move or restore separates the server from its key
/// (`docs/architecture/12-decisions.md`, D-38).
const IDENTITY_KEY: &str = "identity_key";

/// The key of the row of `server_settings` that records the owner.
const OWNER_KEY: &str = "owner";

/// The key of the row of `server_settings` that holds the hash of the
/// secret of the owner's join code, while one is open.
const OWNER_CODE_KEY: &str = "owner_code_hash";

/// The key of the row of `server_settings` that holds the cache key of
/// the server ([`PictureCacheKey`]): 32 bytes.
const PICTURE_CACHE_KEY: &str = "picture_cache_key";

/// The key of the row of `server_settings` that holds the owner key the
/// configuration named when a world was last opened with one: 32 bytes.
/// `owner reset` reads it, so that it knows the key whatever configuration
/// it was itself run with.
const OWNER_KEY_SEEN: &str = "owner_key_seen";

/// The key of the row of `server_settings` that holds the configured owner
/// key `owner reset` set aside: 32 bytes. While the configuration names
/// this key it names nobody ([`crate::World::open`]).
const OWNER_KEY_SET_ASIDE: &str = "owner_key_set_aside";

/// What `FetchAuditLog` asks for
/// (`docs/architecture/07-server-management.md` section 6).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AuditQuery {
    /// Only entries older than this one. The page is then newest first.
    pub before: Option<AuditEntryId>,
    /// Only entries newer than this one. The page is then oldest first.
    pub after: Option<AuditEntryId>,
    /// Only entries of this actor.
    pub actor: Option<UserId>,
    /// Only entries of this action.
    pub action: Option<AuditAction>,
    /// Only entries about targets of this kind, as its wire number.
    pub target_kind: Option<i32>,
    /// Only entries about the target with this id, of the kind above.
    pub target_id: Option<u64>,
    /// Only entries written at or after this instant.
    pub since: Option<Timestamp>,
    /// Only entries written before this instant.
    pub until: Option<Timestamp>,
    /// How many entries at most.
    pub limit: usize,
}

/// The integer SQLite stores for an unsigned 64-bit value. Identifiers stay
/// below 2^63 until 2095 and masks never set bit 63, so the value is not
/// negative in practice; the cast keeps every bit either way.
const fn stored(value: u64) -> i64 {
    value.cast_signed()
}

const fn loaded(value: i64) -> u64 {
    value.cast_unsigned()
}

const fn stored_time(time: Timestamp) -> i64 {
    stored(time.0)
}

fn stored_opt_time(time: Option<Timestamp>) -> Option<i64> {
    time.map(stored_time)
}

fn loaded_opt_time(value: Option<i64>) -> Option<Timestamp> {
    value.map(|value| Timestamp(loaded(value)))
}

fn loaded_u32(table: &'static str, column: &str, value: i64) -> Result<u32, StorageError> {
    u32::try_from(value).map_err(|_| corrupt(table, format!("{column} is out of range")))
}

fn loaded_permissions(
    table: &'static str,
    column: &str,
    value: i64,
) -> Result<Permissions, StorageError> {
    Permissions::from_i64(value).ok_or_else(|| corrupt(table, format!("{column} is negative")))
}

/// What the database remembers of the owner key of the configuration
/// (`[owner] key`), beside who the owner is. Neither is a setting, and
/// neither is part of [`Durable`]: they say nothing about the server as
/// its members see it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OwnerKeyMarks {
    /// The key the configuration named when a world was last opened with
    /// one. A world opened without a configured key leaves it as it is.
    pub seen: Option<PublicKey>,
    /// The configured key `owner reset` set aside: while the configuration
    /// names this key, it names nobody.
    pub set_aside: Option<PublicKey>,
}

/// The database of one server.
#[derive(Debug)]
pub struct Storage {
    connection: Connection,
}

impl Storage {
    /// Opens the database file at `path`, creating it when it does not
    /// exist. The schema is not touched: see [`Storage::pending_migrations`]
    /// and [`Storage::migrate`].
    ///
    /// # Errors
    ///
    /// [`StorageError::NewerSchema`] when a newer build wrote the file;
    /// [`StorageError::Sqlite`] when it cannot be opened.
    pub fn open(path: &Path) -> Result<Self, StorageError> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_millis(STORAGE_BUSY_TIMEOUT_MS))?;
        // Readers do not block the writer, and a commit costs one write to
        // the log.
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        Self::prepare(connection)
    }

    /// Copies the database at `source` into a new file at `target` with
    /// SQLite's online backup, in one step: the copy is the database as of
    /// one transaction, while a server may go on writing to it (in WAL mode
    /// a reader does not block the writer). `source` is opened for this copy
    /// only and never created; `target` must not exist.
    ///
    /// # Errors
    ///
    /// [`StorageError::Sqlite`] when a file cannot be opened or the copy
    /// fails, [`StorageError::BackupBusy`] when the source stayed locked.
    pub fn backup_file(source: &Path, target: &Path) -> Result<(), StorageError> {
        use rusqlite::OpenFlags;
        use rusqlite::backup::{Backup, StepResult};
        let from = Connection::open_with_flags(
            source,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        from.busy_timeout(Duration::from_millis(STORAGE_BUSY_TIMEOUT_MS))?;
        let mut to = Connection::open_with_flags(
            target,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let step = Backup::new(&from, &mut to)?.step(-1)?;
        match step {
            StepResult::Done => Ok(()),
            _ => Err(StorageError::BackupBusy),
        }
    }

    /// The schema version of the database file at `path`, read over a
    /// read-only connection: `None` when there is no file, 0 for a file
    /// that holds no database yet. Nothing is created or written, so a tool
    /// that must not make a server (and with it a key) asks this first.
    ///
    /// # Errors
    ///
    /// [`StorageError::Sqlite`] when the file cannot be opened or read.
    pub fn schema_version_of(path: &Path) -> Result<Option<u32>, StorageError> {
        use rusqlite::OpenFlags;
        if !path.is_file() {
            return Ok(None);
        }
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        connection.busy_timeout(Duration::from_millis(STORAGE_BUSY_TIMEOUT_MS))?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        Ok(Some(u32::try_from(version).unwrap_or(u32::MAX)))
    }

    /// Opens an empty database in memory, with the schema of this build.
    /// It lives as long as the value.
    ///
    /// # Errors
    ///
    /// [`StorageError::Sqlite`] when SQLite fails.
    pub fn open_in_memory() -> Result<Self, StorageError> {
        let mut storage = Self::prepare(Connection::open_in_memory()?)?;
        storage.migrate()?;
        Ok(storage)
    }

    /// A second connection to the file, for searches on another thread;
    /// `None` for a database in memory, which has no file.
    pub(crate) fn searcher(&self) -> Result<Option<Searcher>, StorageError> {
        self.connection
            .path()
            .filter(|path| !path.is_empty())
            .map(|path| Searcher::open(Path::new(path)))
            .transpose()
    }

    /// Searches on this connection, for as long as it takes.
    pub(crate) fn search(&self, query: &SearchQuery) -> Result<SearchHits, SearchError> {
        search::search_here(&self.connection, query)
    }

    fn prepare(connection: Connection) -> Result<Self, StorageError> {
        connection.pragma_update(None, "foreign_keys", true)?;
        let storage = Self { connection };
        let found = storage.schema_version()?;
        if found > SCHEMA_VERSION {
            return Err(StorageError::NewerSchema {
                found,
                supported: SCHEMA_VERSION,
            });
        }
        Ok(storage)
    }

    /// The schema version of the database: the number of the last migration
    /// applied, 0 for a new file.
    ///
    /// # Errors
    ///
    /// [`StorageError::Sqlite`] when SQLite fails.
    pub fn schema_version(&self) -> Result<u32, StorageError> {
        let version: i64 = self
            .connection
            .pragma_query_value(None, "user_version", |row| row.get(0))?;
        // A version that does not fit is certainly newer than this build.
        Ok(u32::try_from(version).unwrap_or(u32::MAX))
    }

    /// The migrations this build would apply, oldest first. The executable
    /// backs the file up before it calls [`Storage::migrate`] when this is
    /// not empty and the database is not new.
    ///
    /// # Errors
    ///
    /// [`StorageError::Sqlite`] when SQLite fails.
    pub fn pending_migrations(&self) -> Result<&'static [Migration], StorageError> {
        let version = self.schema_version()?;
        let applied = MIGRATIONS
            .iter()
            .take_while(|migration| migration.version <= version)
            .count();
        Ok(&MIGRATIONS[applied..])
    }

    /// Applies the pending migrations, each in a transaction of its own,
    /// and returns the schema version the database has afterwards. A
    /// migration that fails leaves the database as it was before that
    /// migration.
    ///
    /// A new database gets the server's identity key in the transaction
    /// that creates its schema: a database that exists has a key, and the
    /// key is never made anywhere else ([`Storage::identity_key`]).
    ///
    /// # Errors
    ///
    /// [`StorageError::Sqlite`] when a migration fails;
    /// [`StorageError::NoRandomness`] when a new database needs a key and
    /// the operating system gives no random bytes.
    pub fn migrate(&mut self) -> Result<u32, StorageError> {
        let new = self.schema_version()? == 0;
        for (index, migration) in self.pending_migrations()?.iter().enumerate() {
            let transaction = self.connection.transaction()?;
            transaction.execute_batch(migration.sql)?;
            if new && index == 0 {
                let mut seed = Zeroizing::new([0_u8; IDENTITY_SEED_LEN]);
                getrandom::fill(seed.as_mut_slice()).map_err(|_| StorageError::NoRandomness)?;
                transaction.execute(
                    "INSERT INTO server_settings (key, value) VALUES (?1, ?2)",
                    params![IDENTITY_KEY, seed.as_slice()],
                )?;
            }
            transaction.pragma_update(None, "user_version", migration.version)?;
            transaction.commit()?;
        }
        self.schema_version()
    }

    /// The server's identity key, as the database holds it since it was
    /// created ([`Storage::migrate`]). The key is the server to its
    /// members: their clients hold its public half and take nothing else
    /// for this server.
    ///
    /// # Errors
    ///
    /// [`StorageError::NotMigrated`] before [`Storage::migrate`];
    /// [`StorageError::Corrupt`] when the row is missing or does not hold
    /// 32 bytes.
    pub fn identity_key(&self) -> Result<SigningKey, StorageError> {
        self.require_current_schema()?;
        let value: Option<Value> = self
            .connection
            .query_row(
                "SELECT value FROM server_settings WHERE key = ?1",
                [IDENTITY_KEY],
                |row| row.get(0),
            )
            .optional()?;
        let Some(Value::Blob(bytes)) = value else {
            return Err(corrupt(
                SettingRows::TABLE,
                "identity_key is missing or not a blob",
            ));
        };
        let bytes = Zeroizing::new(bytes);
        let seed: &[u8; IDENTITY_SEED_LEN] = bytes
            .as_slice()
            .try_into()
            .map_err(|_| corrupt(SettingRows::TABLE, "identity_key does not have 32 bytes"))?;
        Ok(SigningKey::from_seed(seed))
    }

    fn require_current_schema(&self) -> Result<(), StorageError> {
        let found = self.schema_version()?;
        if found < SCHEMA_VERSION {
            return Err(StorageError::NotMigrated {
                found,
                required: SCHEMA_VERSION,
            });
        }
        Ok(())
    }

    /// Runs `write` in one transaction: committed when it returns `Ok`,
    /// rolled back when it returns an error.
    pub(crate) fn write<T>(
        &mut self,
        write: impl FnOnce(&Tx<'_>) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        let tx = Tx {
            tx: self.connection.transaction()?,
        };
        let value = write(&tx)?;
        tx.tx.commit()?;
        Ok(value)
    }

    /// The largest identifier the database holds, 0 when it holds none. The
    /// world resumes assigning identifiers after it.
    ///
    /// # Errors
    ///
    /// [`StorageError::Sqlite`] when SQLite fails.
    pub fn max_assigned_id(&self) -> Result<u64, StorageError> {
        let mut largest = 0u64;
        for table in [
            "users",
            "roles",
            "channels",
            "join_codes",
            "bans",
            "audit_log",
            "messages",
            "attachments",
        ] {
            let value: Option<i64> =
                self.connection
                    .query_row(&format!("SELECT MAX(id) FROM {table}"), [], |row| {
                        row.get(0)
                    })?;
            largest = largest.max(value.map_or(0, loaded));
        }
        Ok(largest)
    }

    /// The cache key of the server, when the database holds one: a server
    /// makes it at its first start ([`crate::World::open`]).
    ///
    /// # Errors
    ///
    /// [`StorageError::Corrupt`] when the row does not hold 32 bytes.
    pub fn picture_cache_key(&self) -> Result<Option<PictureCacheKey>, StorageError> {
        let value: Option<Value> = self
            .connection
            .query_row(
                "SELECT value FROM server_settings WHERE key = ?1",
                [PICTURE_CACHE_KEY],
                |row| row.get(0),
            )
            .optional()?;
        match value {
            None => Ok(None),
            Some(Value::Blob(bytes)) => {
                PictureCacheKey::from_slice(&bytes)
                    .map(Some)
                    .ok_or_else(|| {
                        corrupt(
                            SettingRows::TABLE,
                            "picture_cache_key does not have 32 bytes",
                        )
                    })
            }
            Some(_) => Err(corrupt(
                SettingRows::TABLE,
                "picture_cache_key is not a blob",
            )),
        }
    }

    /// The owner key the configuration named when a world was last opened
    /// with one, and the configured owner key `owner reset` set aside
    /// ([`crate::World::open`] says what each is for).
    ///
    /// # Errors
    ///
    /// [`StorageError::Corrupt`] when a row does not hold a public key.
    pub fn owner_key_marks(&self) -> Result<OwnerKeyMarks, StorageError> {
        let read = |name: &'static str| -> Result<Option<PublicKey>, StorageError> {
            let value: Option<Value> = self
                .connection
                .query_row(
                    "SELECT value FROM server_settings WHERE key = ?1",
                    [name],
                    |row| row.get(0),
                )
                .optional()?;
            match value {
                None => Ok(None),
                Some(Value::Blob(bytes)) => PublicKey::from_slice(&bytes).map(Some).map_err(|_| {
                    corrupt(SettingRows::TABLE, format!("{name} is not a public key"))
                }),
                Some(_) => Err(corrupt(SettingRows::TABLE, format!("{name} is not a blob"))),
            }
        };
        Ok(OwnerKeyMarks {
            seen: read(OWNER_KEY_SEEN)?,
            set_aside: read(OWNER_KEY_SET_ASIDE)?,
        })
    }

    /// Reads everything the server remembers. `None` for a database that
    /// holds no server yet: the world creates one with its defaults.
    ///
    /// # Errors
    ///
    /// [`StorageError::NotMigrated`] before [`Storage::migrate`];
    /// [`StorageError::Corrupt`] when a row cannot be read.
    pub fn load(&self) -> Result<Option<Durable>, StorageError> {
        self.require_current_schema()?;
        let roles = self.load_roles()?;
        if roles.is_empty() {
            return Ok(None);
        }
        let (settings, owner, owner_code) = self.load_settings()?;
        Ok(Some(Durable {
            settings,
            owner,
            uploads: self.load_uploads()?,
            owner_code,
            roles,
            channels: self.load_channels()?,
            members: self.load_members()?,
            join_codes: self.load_join_codes()?,
            bans: self.load_bans()?,
            pictures: self.load_pictures()?,
        }))
    }

    fn load_roles(&self) -> Result<BTreeMap<RoleId, RoleState>, StorageError> {
        const TABLE: &str = "roles";
        let mut statement = self.connection.prepare_cached(
            "SELECT id, name, color, position, permissions, limits, flags, revision, created_at \
             FROM roles",
        )?;
        let mut rows = statement.query([])?;
        let mut roles = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let id = RoleId(loaded(row.get(0)?));
            let limits: String = row.get(5)?;
            let flags: i64 = row.get(6)?;
            let state = RoleState {
                role: Role {
                    id,
                    position: loaded_u32(TABLE, "position", row.get(3)?)?,
                    permissions: loaded_permissions(TABLE, "permissions", row.get(4)?)?,
                    limits: limits_from_json(&limits, 0)
                        .ok_or_else(|| corrupt(TABLE, "limits is not an object of numbers"))?,
                },
                revision: loaded(row.get(7)?),
                name: row.get(1)?,
                color: loaded_u32(TABLE, "color", row.get(2)?)?,
                hoisted: flags & ROLE_HOISTED != 0,
                mentionable: flags & ROLE_MENTIONABLE != 0,
                requires_hardware_key: flags & ROLE_REQUIRES_HARDWARE_KEY != 0,
                created_at: Timestamp(loaded(row.get(8)?)),
            };
            roles.insert(id, state);
        }
        Ok(roles)
    }

    fn load_channels(&self) -> Result<BTreeMap<ChannelId, ChannelState>, StorageError> {
        const TABLE: &str = "channels";
        let mut statement = self.connection.prepare_cached(
            "SELECT id, kind, parent_id, position, name, topic, user_limit, limit_caps, \
             slow_mode_seconds, revision, created_at FROM channels",
        )?;
        let mut rows = statement.query([])?;
        let mut channels = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let id = ChannelId(loaded(row.get(0)?));
            let caps: String = row.get(7)?;
            let parent: Option<i64> = row.get(2)?;
            let state = ChannelState {
                id,
                revision: loaded(row.get(9)?),
                kind: ChannelKind::from_code(row.get(1)?)
                    .ok_or_else(|| corrupt(TABLE, "kind is unknown"))?,
                parent: parent.map(|parent| ChannelId(loaded(parent))),
                position: loaded_u32(TABLE, "position", row.get(3)?)?,
                name: row.get(4)?,
                topic: row.get(5)?,
                overwrites: Vec::new(),
                user_limit: loaded_u32(TABLE, "user_limit", row.get(6)?)?,
                limit_caps: limits_from_json(&caps, u32::MAX)
                    .ok_or_else(|| corrupt(TABLE, "limit_caps is not an object of numbers"))?,
                slow_mode_seconds: loaded_u32(TABLE, "slow_mode_seconds", row.get(8)?)?,
                created_at: Timestamp(loaded(row.get(10)?)),
            };
            channels.insert(id, state);
        }

        const OVERWRITES: &str = "overwrites";
        let mut statement = self.connection.prepare_cached(
            "SELECT channel_id, target_kind, target_id, allow, deny FROM overwrites \
             ORDER BY channel_id, target_kind, target_id",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let channel = ChannelId(loaded(row.get(0)?));
            let target_id = loaded(row.get(2)?);
            let target = match row.get::<_, i64>(1)? {
                TARGET_ROLE => OverwriteTarget::Role(RoleId(target_id)),
                TARGET_MEMBER => OverwriteTarget::Member(UserId(target_id)),
                _ => return Err(corrupt(OVERWRITES, "target_kind is unknown")),
            };
            let overwrite = Overwrite::new(
                target,
                loaded_permissions(OVERWRITES, "allow", row.get(3)?)?,
                loaded_permissions(OVERWRITES, "deny", row.get(4)?)?,
            )
            .map_err(|_| corrupt(OVERWRITES, "allow and deny overlap"))?;
            // The foreign key makes a row without its channel impossible.
            if let Some(state) = channels.get_mut(&channel) {
                state.overwrites.push(overwrite);
            }
        }
        for channel in channels.values_mut() {
            channel.overwrites.sort_by_key(Overwrite::target);
        }
        Ok(channels)
    }

    fn load_members(&self) -> Result<BTreeMap<UserId, MemberState>, StorageError> {
        const TABLE: &str = "users";
        let mut statement = self.connection.prepare_cached(
            "SELECT id, display_name, nickname, joined_at, last_seen_at, identity_level, \
             picture_hash, timeout_until, server_muted, server_deafened, joined_with_code, \
             invited_by FROM users",
        )?;
        let mut rows = statement.query([])?;
        let mut members = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let id = UserId(loaded(row.get(0)?));
            let picture: Option<Vec<u8>> = row.get(6)?;
            let picture = match picture {
                Some(bytes) => Some(
                    PictureHash::from_slice(&bytes)
                        .ok_or_else(|| corrupt(TABLE, "picture_hash does not have 64 bytes"))?,
                ),
                None => None,
            };
            let code: Option<i64> = row.get(10)?;
            let invited_by: Option<i64> = row.get(11)?;

            let state = MemberState {
                id,
                display_name: row.get(1)?,
                nickname: row.get(2)?,
                roles: Vec::new(),
                picture,
                joined_at: Timestamp(loaded(row.get(3)?)),
                last_seen_at: loaded_opt_time(row.get(4)?),
                timeout_until: loaded_opt_time(row.get(7)?),
                server_muted: row.get(8)?,
                server_deafened: row.get(9)?,
                identity_level: loaded_u32(TABLE, "identity_level", row.get(5)?)?,
                joined_with_code: code.map(|code| JoinCodeId(loaded(code))),
                invited_by: invited_by.map(|user| UserId(loaded(user))),
                keys: Vec::new(),
            };
            members.insert(id, state);
        }

        let mut statement = self.connection.prepare_cached(
            "SELECT user_id, role_id FROM member_roles ORDER BY user_id, role_id",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let user = UserId(loaded(row.get(0)?));
            if let Some(member) = members.get_mut(&user) {
                member.roles.push(RoleId(loaded(row.get(1)?)));
            }
        }

        const KEYS: &str = "user_keys";
        let mut statement = self.connection.prepare_cached(
            "SELECT user_id, algorithm, public_key, label, added_at, last_used_at FROM user_keys \
             ORDER BY user_id, seq",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let user = UserId(loaded(row.get(0)?));
            let bytes: Vec<u8> = row.get(2)?;
            let key = AccountKey {
                algorithm: KeyAlgorithm::from_code(row.get(1)?)
                    .ok_or_else(|| corrupt(KEYS, "algorithm is unknown"))?,
                key: PublicKey::from_slice(&bytes)
                    .map_err(|_| corrupt(KEYS, "public_key is not a valid key"))?,
                label: row.get(3)?,
                added_at: Timestamp(loaded(row.get(4)?)),
                last_used_at: loaded_opt_time(row.get(5)?),
            };
            if let Some(member) = members.get_mut(&user) {
                member.keys.push(key);
            }
        }
        Ok(members)
    }

    fn load_join_codes(&self) -> Result<BTreeMap<JoinCodeId, JoinCodeRecord>, StorageError> {
        const TABLE: &str = "join_codes";
        let mut statement = self.connection.prepare_cached(
            "SELECT id, code_hash, label, creator_id, max_uses, expires_at, revoked_at \
             FROM join_codes",
        )?;
        let mut rows = statement.query([])?;
        let mut codes = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let id = JoinCodeId(loaded(row.get(0)?));
            let hash: Vec<u8> = row.get(1)?;
            let record = JoinCodeRecord {
                id,
                code_hash: <[u8; 32]>::try_from(hash.as_slice())
                    .map_err(|_| corrupt(TABLE, "code_hash does not have 32 bytes"))?,
                label: row.get(2)?,
                creator: UserId(loaded(row.get(3)?)),
                max_uses: loaded_u32(TABLE, "max_uses", row.get(4)?)?,
                expires_at: Timestamp(loaded(row.get(5)?)),
                revoked_at: loaded_opt_time(row.get(6)?),
                roles: Vec::new(),
                redeemed_by: Vec::new(),
            };
            codes.insert(id, record);
        }

        let mut statement = self.connection.prepare_cached(
            "SELECT join_code_id, role_id FROM join_code_roles ORDER BY join_code_id, role_id",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let code = JoinCodeId(loaded(row.get(0)?));
            if let Some(record) = codes.get_mut(&code) {
                record.roles.push(RoleId(loaded(row.get(1)?)));
            }
        }

        let mut statement = self.connection.prepare_cached(
            "SELECT join_code_id, user_id FROM join_code_uses ORDER BY join_code_id, seq",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let code = JoinCodeId(loaded(row.get(0)?));
            if let Some(record) = codes.get_mut(&code) {
                record.redeemed_by.push(UserId(loaded(row.get(1)?)));
            }
        }
        Ok(codes)
    }

    fn load_bans(&self) -> Result<BTreeMap<BanId, Ban>, StorageError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT id, user_id, display_name, reason, actor_id, created_at, expires_at FROM bans",
        )?;
        let mut rows = statement.query([])?;
        let mut bans = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let id = BanId(loaded(row.get(0)?));
            let actor: Option<i64> = row.get(4)?;
            let ban = Ban {
                id,
                user: UserId(loaded(row.get(1)?)),
                display_name: row.get(2)?,
                keys: Vec::new(),
                reason: row.get(3)?,
                actor: actor.map(|actor| UserId(loaded(actor))),
                created_at: Timestamp(loaded(row.get(5)?)),
                expires_at: loaded_opt_time(row.get(6)?),
            };
            bans.insert(id, ban);
        }

        let mut statement = self.connection.prepare_cached(
            "SELECT ban_id, public_key FROM ban_keys ORDER BY ban_id, public_key",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let ban = BanId(loaded(row.get(0)?));
            let bytes: Vec<u8> = row.get(1)?;
            let key = PublicKey::from_slice(&bytes)
                .map_err(|_| corrupt("ban_keys", "public_key is not a valid key"))?;
            if let Some(ban) = bans.get_mut(&ban) {
                ban.keys.push(key);
            }
        }
        for ban in bans.values_mut() {
            ban.keys.sort_unstable();
        }
        Ok(bans)
    }

    fn load_pictures(&self) -> Result<BTreeMap<PictureHash, PictureInfo>, StorageError> {
        const TABLE: &str = "pictures";
        let mut statement = self
            .connection
            .prepare_cached("SELECT hash, size, media_type, added_at FROM pictures")?;
        let mut rows = statement.query([])?;
        let mut pictures = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let hash: Vec<u8> = row.get(0)?;
            let hash = PictureHash::from_slice(&hash)
                .ok_or_else(|| corrupt(TABLE, "hash does not have 64 bytes"))?;
            let info = PictureInfo {
                size: loaded_u32(TABLE, "size", row.get(1)?)?,
                media_type: PictureType::from_code(row.get(2)?)
                    .ok_or_else(|| corrupt(TABLE, "media_type is unknown"))?,
                added_at: Timestamp(loaded(row.get(3)?)),
            };
            pictures.insert(hash, info);
        }
        Ok(pictures)
    }

    fn load_settings(&self) -> Result<(Settings, Option<UserId>, Option<OwnerCode>), StorageError> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT key, value FROM server_settings")?;
        let mut rows = statement.query([])?;
        let mut values: BTreeMap<String, Value> = BTreeMap::new();
        while let Some(row) = rows.next()? {
            values.insert(row.get(0)?, row.get(1)?);
        }
        let rows = SettingRows(values);
        let owner = match rows.integer(OWNER_KEY)? {
            Some(0) | None => None,
            Some(owner) => Some(UserId(loaded(owner))),
        };
        let owner_code = match rows.blob(OWNER_CODE_KEY)? {
            Some(hash) => Some(OwnerCode {
                secret_hash: <[u8; 32]>::try_from(hash).map_err(|_| {
                    corrupt(SettingRows::TABLE, "owner_code_hash does not have 32 bytes")
                })?,
            }),
            None => None,
        };
        Ok((rows.into_settings()?, owner, owner_code))
    }

    /// The newest entries of the audit log, newest first, at most `limit`.
    ///
    /// # Errors
    ///
    /// [`StorageError::Corrupt`] when an entry cannot be read.
    pub fn audit_log(&self, limit: usize) -> Result<Vec<AuditEntry>, StorageError> {
        Ok(self
            .audit_page(&AuditQuery {
                limit,
                ..AuditQuery::default()
            })?
            .0)
    }

    /// A page of the audit log: the entries that match, newest first, or
    /// oldest first after `query.after`; and whether there is no further
    /// entry in that direction.
    ///
    /// # Errors
    ///
    /// [`StorageError::Corrupt`] when an entry cannot be read.
    pub fn audit_page(&self, query: &AuditQuery) -> Result<(Vec<AuditEntry>, bool), StorageError> {
        const TABLE: &str = "audit_log";
        let mut conditions: Vec<String> = Vec::new();
        let mut values: Vec<Value> = Vec::new();
        let mut condition = |text: &str, value: Value| {
            values.push(value);
            conditions.push(text.replace('?', &format!("?{}", values.len())));
        };
        if let Some(before) = query.before {
            condition("id < ?", Value::Integer(stored(before.0)));
        }
        if let Some(after) = query.after {
            condition("id > ?", Value::Integer(stored(after.0)));
        }
        if let Some(actor) = query.actor {
            condition("actor_id = ?", Value::Integer(stored(actor.0)));
        }
        if let Some(action) = query.action {
            condition("action = ?", Value::Integer((action as i32).into()));
        }
        if let Some(kind) = query.target_kind {
            condition("target_kind = ?", Value::Integer(kind.into()));
        }
        if let Some(id) = query.target_id {
            condition("target_id = ?", Value::Integer(stored(id)));
        }
        // An identifier carries the instant it was assigned at.
        if let Some(since) = query.since {
            condition("id >= ?", Value::Integer(stored(first_id_at(since))));
        }
        if let Some(until) = query.until {
            condition("id < ?", Value::Integer(stored(first_id_at(until))));
        }
        let filter = if conditions.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conditions.join(" AND "))
        };
        let order = if query.after.is_some() { "ASC" } else { "DESC" };
        // One more than asked for says whether there is more.
        let limit = i64::try_from(query.limit.saturating_add(1)).unwrap_or(i64::MAX);
        let sql = format!(
            "SELECT id, actor_id, action, target_kind, target_id, target_name, changes, reason \
             FROM audit_log {filter} ORDER BY id {order} LIMIT {limit}"
        );
        let mut statement = self.connection.prepare(&sql)?;
        let mut rows = statement.query(params_from_iter(values))?;
        let mut entries = Vec::new();
        while let Some(row) = rows.next()? {
            let actor: Option<i64> = row.get(1)?;
            let action: i32 = row.get(2)?;
            let kind: i32 = row.get(3)?;
            let changes: String = row.get(6)?;
            entries.push(AuditEntry {
                id: AuditEntryId(loaded(row.get(0)?)),
                actor: actor.map(|actor| UserId(loaded(actor))),
                action: AuditAction::try_from(action)
                    .ok()
                    .filter(|action| *action != AuditAction::Unspecified)
                    .ok_or_else(|| corrupt(TABLE, "action is unknown"))?,
                target: AuditTarget::from_wire(kind, loaded(row.get(4)?))
                    .ok_or_else(|| corrupt(TABLE, "target_kind is unknown"))?,
                target_name: row.get(5)?,
                changes: changes_from_json(&changes)
                    .ok_or_else(|| corrupt(TABLE, "changes is not a list of changes"))?,
                reason: row.get(7)?,
            });
        }
        let reached_end = entries.len() <= query.limit;
        entries.truncate(query.limit);
        Ok((entries, reached_end))
    }

    /// How many entries the audit log has.
    ///
    /// # Errors
    ///
    /// [`StorageError::Sqlite`] when SQLite fails.
    pub fn audit_len(&self) -> Result<u64, StorageError> {
        let count: i64 =
            self.connection
                .query_row("SELECT COUNT(*) FROM audit_log", [], |row| row.get(0))?;
        Ok(loaded(count))
    }

    /// Whether the database passes SQLite's own checks: the integrity check
    /// and the foreign keys. For tests and for the executable's start-up.
    ///
    /// # Errors
    ///
    /// [`StorageError::Sqlite`] when SQLite fails.
    pub fn is_consistent(&self) -> Result<bool, StorageError> {
        let integrity: String = self
            .connection
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        let violation: Option<String> = self
            .connection
            .query_row("PRAGMA foreign_key_check", [], |row| row.get(0))
            .optional()?;
        Ok(integrity == "ok" && violation.is_none())
    }
}

/// The rows of `server_settings`, by key.
struct SettingRows(BTreeMap<String, Value>);

impl SettingRows {
    const TABLE: &'static str = "server_settings";

    fn integer(&self, key: &str) -> Result<Option<i64>, StorageError> {
        match self.0.get(key) {
            None => Ok(None),
            Some(Value::Integer(value)) => Ok(Some(*value)),
            Some(_) => Err(corrupt(Self::TABLE, format!("{key} is not an integer"))),
        }
    }

    fn u32_or(&self, key: &str, default: u32) -> Result<u32, StorageError> {
        match self.integer(key)? {
            None => Ok(default),
            Some(value) => u32::try_from(value)
                .map_err(|_| corrupt(Self::TABLE, format!("{key} is out of range"))),
        }
    }

    fn bool_or(&self, key: &str, default: bool) -> Result<bool, StorageError> {
        Ok(self.integer(key)?.map_or(default, |value| value != 0))
    }

    fn text_or(&self, key: &str, default: &str) -> Result<String, StorageError> {
        match self.0.get(key) {
            None => Ok(default.to_owned()),
            Some(Value::Text(value)) => Ok(value.clone()),
            Some(_) => Err(corrupt(Self::TABLE, format!("{key} is not a text"))),
        }
    }

    fn blob(&self, key: &str) -> Result<Option<&[u8]>, StorageError> {
        match self.0.get(key) {
            None => Ok(None),
            Some(Value::Blob(value)) => Ok(Some(value)),
            Some(_) => Err(corrupt(Self::TABLE, format!("{key} is not a blob"))),
        }
    }

    fn channel(&self, key: &str) -> Result<Option<ChannelId>, StorageError> {
        Ok(match self.integer(key)? {
            Some(0) | None => None,
            Some(id) => Some(ChannelId(loaded(id))),
        })
    }

    fn into_settings(self) -> Result<Settings, StorageError> {
        let defaults = Settings::new_server(NewMemberPolicy::OFF);
        let join_policy = match self.integer("join_policy")? {
            None => defaults.join_policy,
            Some(value) => i32::try_from(value)
                .ok()
                .and_then(JoinPolicy::from_wire)
                .ok_or_else(|| corrupt(Self::TABLE, "join_policy is unknown"))?,
        };
        let query_visibility = match self.integer("query_visibility")? {
            None => defaults.query_visibility,
            Some(value) => i32::try_from(value)
                .ok()
                .and_then(QueryVisibility::from_wire)
                .ok_or_else(|| corrupt(Self::TABLE, "query_visibility is unknown"))?,
        };
        let join_password = match self.blob("join_password_key")? {
            None => None,
            Some(key) => {
                let key = <[u8; 32]>::try_from(key).map_err(|_| {
                    corrupt(Self::TABLE, "join_password_key does not have 32 bytes")
                })?;
                let params = PasswordKdfParams::new(
                    self.u32_or("join_password_memory_kib", 0)?,
                    self.u32_or("join_password_iterations", 0)?,
                    self.u32_or("join_password_parallelism", 0)?,
                    self.blob("join_password_salt")?.unwrap_or_default(),
                )
                .map_err(|_| {
                    corrupt(Self::TABLE, "the join password parameters are out of range")
                })?;
                Some(JoinPassword::new(params, key))
            }
        };
        let restricted = match self.integer("new_member_restricted")? {
            None => defaults.new_members.restricted,
            Some(value) => loaded_permissions(Self::TABLE, "new_member_restricted", value)?,
        };
        let limit_caps = match self.0.get("limit_caps") {
            None => defaults.limit_caps,
            Some(Value::Text(text)) => limits_from_json(text, u32::MAX)
                .ok_or_else(|| corrupt(Self::TABLE, "limit_caps is not an object of numbers"))?,
            Some(_) => return Err(corrupt(Self::TABLE, "limit_caps is not a text")),
        };
        Ok(Settings {
            revision: self.integer("revision")?.map_or(defaults.revision, loaded),
            name: self.text_or("name", &defaults.name)?,
            description: self.text_or("description", &defaults.description)?,
            default_channel: self.channel("default_channel")?,
            join_policy,
            join_password,
            min_identity_level: self.u32_or("min_identity_level", defaults.min_identity_level)?,
            new_members: NewMemberPolicy {
                period_ms: self
                    .integer("new_member_period_ms")?
                    .map_or(defaults.new_members.period_ms, loaded),
                require_role: self
                    .bool_or("new_member_require_role", defaults.new_members.require_role)?,
                restricted,
            },
            max_members: self.u32_or("max_members", defaults.max_members)?,
            max_sessions: self.u32_or("max_sessions", defaults.max_sessions)?,
            max_sessions_per_member: self
                .u32_or("max_sessions_per_member", defaults.max_sessions_per_member)?,
            query_visibility,
            limit_caps,
            speaker_limit: self.u32_or("speaker_limit", defaults.speaker_limit)?,
            pictures_enabled: self.bool_or("pictures_enabled", defaults.pictures_enabled)?,
            picture: match self.blob("picture")? {
                None => None,
                Some(bytes) => Some(
                    PictureHash::from_slice(bytes)
                        .ok_or_else(|| corrupt(Self::TABLE, "picture does not have 64 bytes"))?,
                ),
            },
            show_last_seen: self.bool_or("show_last_seen", defaults.show_last_seen)?,
            max_join_code_lifetime_seconds: self.u32_or(
                "max_join_code_lifetime_seconds",
                defaults.max_join_code_lifetime_seconds,
            )?,
            max_unused_join_codes_per_member: self.u32_or(
                "max_unused_join_codes_per_member",
                defaults.max_unused_join_codes_per_member,
            )?,
            max_message_chars: self.u32_or("max_message_chars", defaults.max_message_chars)?,
            default_slow_mode_seconds: self.u32_or(
                "default_slow_mode_seconds",
                defaults.default_slow_mode_seconds,
            )?,
            message_retention_days: self
                .u32_or("message_retention_days", defaults.message_retention_days)?,
            file_retention_days: self
                .u32_or("file_retention_days", defaults.file_retention_days)?,
            file_storage_quota: self.u32_or("file_storage_quota", defaults.file_storage_quota)?,
            audit_retention_days: self
                .u32_or("audit_retention_days", defaults.audit_retention_days)?,
        })
    }
}

/// One write transaction. Every method writes a whole entity as it is to be
/// from now on, so the world persists exactly the value it then puts into
/// its memory.
pub(crate) struct Tx<'a> {
    tx: Transaction<'a>,
}

impl Tx<'_> {
    /// Writes all runtime settings.
    pub(crate) fn put_settings(&self, settings: &Settings) -> Result<(), StorageError> {
        // The server's identity key, the owner, the owner's join code, the
        // cache key and what is remembered of the configured owner key share
        // the table and are not settings.
        self.tx.execute(
            "DELETE FROM server_settings WHERE key NOT IN (?1, ?2, ?3, ?4, ?5, ?6)",
            [
                IDENTITY_KEY,
                OWNER_KEY,
                OWNER_CODE_KEY,
                PICTURE_CACHE_KEY,
                OWNER_KEY_SEEN,
                OWNER_KEY_SET_ASIDE,
            ],
        )?;
        let mut rows: Vec<(&str, Value)> = vec![
            ("revision", Value::Integer(stored(settings.revision))),
            ("name", Value::Text(settings.name.clone())),
            ("description", Value::Text(settings.description.clone())),
            (
                "default_channel",
                Value::Integer(stored(settings.default_channel.map_or(0, |id| id.0))),
            ),
            (
                "join_policy",
                Value::Integer((settings.join_policy.to_wire() as i32).into()),
            ),
            (
                "min_identity_level",
                Value::Integer(settings.min_identity_level.into()),
            ),
            (
                "new_member_period_ms",
                Value::Integer(stored(settings.new_members.period_ms)),
            ),
            (
                "new_member_require_role",
                Value::Integer(settings.new_members.require_role.into()),
            ),
            (
                "new_member_restricted",
                Value::Integer(settings.new_members.restricted.to_i64()),
            ),
            ("max_members", Value::Integer(settings.max_members.into())),
            ("max_sessions", Value::Integer(settings.max_sessions.into())),
            (
                "max_sessions_per_member",
                Value::Integer(settings.max_sessions_per_member.into()),
            ),
            (
                "query_visibility",
                Value::Integer((settings.query_visibility.to_wire() as i32).into()),
            ),
            (
                "limit_caps",
                Value::Text(limits_to_json(&settings.limit_caps, u32::MAX)),
            ),
            (
                "speaker_limit",
                Value::Integer(settings.speaker_limit.into()),
            ),
            (
                "pictures_enabled",
                Value::Integer(settings.pictures_enabled.into()),
            ),
            (
                "show_last_seen",
                Value::Integer(settings.show_last_seen.into()),
            ),
            (
                "max_join_code_lifetime_seconds",
                Value::Integer(settings.max_join_code_lifetime_seconds.into()),
            ),
            (
                "max_unused_join_codes_per_member",
                Value::Integer(settings.max_unused_join_codes_per_member.into()),
            ),
            (
                "max_message_chars",
                Value::Integer(settings.max_message_chars.into()),
            ),
            (
                "default_slow_mode_seconds",
                Value::Integer(settings.default_slow_mode_seconds.into()),
            ),
            (
                "message_retention_days",
                Value::Integer(settings.message_retention_days.into()),
            ),
            (
                "file_retention_days",
                Value::Integer(settings.file_retention_days.into()),
            ),
            (
                "file_storage_quota",
                Value::Integer(settings.file_storage_quota.into()),
            ),
            (
                "audit_retention_days",
                Value::Integer(settings.audit_retention_days.into()),
            ),
        ];
        if let Some(picture) = &settings.picture {
            rows.push(("picture", Value::Blob(picture.as_bytes().to_vec())));
        }
        if let Some(password) = &settings.join_password {
            let params = password.params();
            rows.extend([
                (
                    "join_password_key",
                    Value::Blob(password.expose_key().to_vec()),
                ),
                ("join_password_salt", Value::Blob(params.salt().to_vec())),
                (
                    "join_password_memory_kib",
                    Value::Integer(params.memory_kib().into()),
                ),
                (
                    "join_password_iterations",
                    Value::Integer(params.iterations().into()),
                ),
                (
                    "join_password_parallelism",
                    Value::Integer(params.parallelism().into()),
                ),
            ]);
        }
        let mut statement = self
            .tx
            .prepare_cached("INSERT INTO server_settings (key, value) VALUES (?1, ?2)")?;
        for (key, value) in rows {
            statement.execute(params![key, value])?;
        }
        Ok(())
    }

    /// Records who the owner is.
    pub(crate) fn put_owner(&self, owner: Option<UserId>) -> Result<(), StorageError> {
        self.tx.execute(
            "INSERT INTO server_settings (key, value) VALUES (?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![OWNER_KEY, stored(owner.map_or(0, |owner| owner.0))],
        )?;
        Ok(())
    }

    /// Records the cache key of the server. It is written once, at the
    /// first start, and never changed.
    pub(crate) fn put_picture_cache_key(&self, key: &PictureCacheKey) -> Result<(), StorageError> {
        self.tx.execute(
            "INSERT INTO server_settings (key, value) VALUES (?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![PICTURE_CACHE_KEY, key.expose().as_slice()],
        )?;
        Ok(())
    }

    /// Records what is remembered of the configured owner key
    /// ([`Storage::owner_key_marks`]).
    pub(crate) fn put_owner_key_marks(&self, marks: &OwnerKeyMarks) -> Result<(), StorageError> {
        for (name, key) in [
            (OWNER_KEY_SEEN, marks.seen),
            (OWNER_KEY_SET_ASIDE, marks.set_aside),
        ] {
            self.tx
                .execute("DELETE FROM server_settings WHERE key = ?1", [name])?;
            if let Some(key) = key {
                self.tx.execute(
                    "INSERT INTO server_settings (key, value) VALUES (?1, ?2)",
                    params![name, key.as_bytes().as_slice()],
                )?;
            }
        }
        Ok(())
    }

    /// Records the join code that makes its bearer the owner, or that
    /// there is none.
    pub(crate) fn put_owner_code(&self, code: Option<&OwnerCode>) -> Result<(), StorageError> {
        self.tx.execute(
            "DELETE FROM server_settings WHERE key = ?1",
            [OWNER_CODE_KEY],
        )?;
        if let Some(code) = code {
            self.tx.execute(
                "INSERT INTO server_settings (key, value) VALUES (?1, ?2)",
                params![OWNER_CODE_KEY, code.secret_hash.as_slice()],
            )?;
        }
        Ok(())
    }

    /// Writes roles, new or changed. Every role whose position changes must
    /// be in `roles`: positions are unique, and the roles of one call take
    /// their new positions together.
    pub(crate) fn put_roles(&self, roles: &[&RoleState]) -> Result<(), StorageError> {
        // Park the rows that exist at positions no role can have, so that
        // the new positions cannot collide with the old ones on the way.
        let mut park = self
            .tx
            .prepare_cached("UPDATE roles SET position = -1 - position WHERE id = ?1")?;
        for role in roles {
            park.execute([stored(role.role.id.0)])?;
        }
        let mut put = self.tx.prepare_cached(
            "INSERT INTO roles (id, name, color, position, permissions, limits, flags, revision, \
             created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, color = excluded.color, \
             position = excluded.position, permissions = excluded.permissions, \
             limits = excluded.limits, flags = excluded.flags, revision = excluded.revision",
        )?;
        for role in roles {
            let mut flags = 0;
            if role.role.position == 0 {
                flags |= ROLE_EVERYONE;
            }
            if role.hoisted {
                flags |= ROLE_HOISTED;
            }
            if role.mentionable {
                flags |= ROLE_MENTIONABLE;
            }
            if role.requires_hardware_key {
                flags |= ROLE_REQUIRES_HARDWARE_KEY;
            }
            put.execute(params![
                stored(role.role.id.0),
                role.name,
                role.color,
                role.role.position,
                role.role.permissions.to_i64(),
                limits_to_json(&role.role.limits, 0),
                flags,
                stored(role.revision),
                stored_time(role.created_at),
            ])?;
        }
        Ok(())
    }

    /// Deletes a role, with the rows that say who has it, the overwrites
    /// that name it and its place in join codes.
    pub(crate) fn delete_role(&self, role: RoleId) -> Result<(), StorageError> {
        self.tx.execute(
            "DELETE FROM overwrites WHERE target_kind = ?1 AND target_id = ?2",
            params![TARGET_ROLE, stored(role.0)],
        )?;
        self.tx
            .execute("DELETE FROM roles WHERE id = ?1", [stored(role.0)])?;
        Ok(())
    }

    /// Writes a channel, new or changed, with its overwrites.
    pub(crate) fn put_channel(&self, channel: &ChannelState) -> Result<(), StorageError> {
        self.tx
            .prepare_cached(
                "INSERT INTO channels (id, kind, parent_id, position, name, topic, user_limit, \
                 limit_caps, slow_mode_seconds, revision, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) \
                 ON CONFLICT(id) DO UPDATE SET kind = excluded.kind, \
                 parent_id = excluded.parent_id, position = excluded.position, \
                 name = excluded.name, topic = excluded.topic, user_limit = excluded.user_limit, \
                 limit_caps = excluded.limit_caps, \
                 slow_mode_seconds = excluded.slow_mode_seconds, revision = excluded.revision",
            )?
            .execute(params![
                stored(channel.id.0),
                channel.kind.code(),
                channel.parent.map(|parent| stored(parent.0)),
                channel.position,
                channel.name,
                channel.topic,
                channel.user_limit,
                limits_to_json(&channel.limit_caps, u32::MAX),
                channel.slow_mode_seconds,
                stored(channel.revision),
                stored_time(channel.created_at),
            ])?;
        self.tx.execute(
            "DELETE FROM overwrites WHERE channel_id = ?1",
            [stored(channel.id.0)],
        )?;
        let mut insert = self.tx.prepare_cached(
            "INSERT INTO overwrites (channel_id, target_kind, target_id, allow, deny) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for overwrite in &channel.overwrites {
            let (kind, target) = match overwrite.target() {
                OverwriteTarget::Role(role) => (TARGET_ROLE, role.0),
                OverwriteTarget::Member(user) => (TARGET_MEMBER, user.0),
            };
            insert.execute(params![
                stored(channel.id.0),
                kind,
                stored(target),
                overwrite.allow().to_i64(),
                overwrite.deny().to_i64(),
            ])?;
        }
        Ok(())
    }

    /// Deletes a channel with its overwrites. Channels inside it must have
    /// been written with their new parent before.
    pub(crate) fn delete_channel(&self, channel: ChannelId) -> Result<(), StorageError> {
        self.tx
            .execute("DELETE FROM channels WHERE id = ?1", [stored(channel.0)])?;
        Ok(())
    }

    /// Writes a member, new or changed, with their roles and keys.
    pub(crate) fn put_member(&self, member: &MemberState) -> Result<(), StorageError> {
        let id = stored(member.id.0);
        self.tx
            .prepare_cached(
                "INSERT INTO users (id, display_name, nickname, joined_at, last_seen_at, \
                 identity_level, picture_hash, timeout_until, server_muted, server_deafened, \
                 joined_with_code, invited_by) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12) \
                 ON CONFLICT(id) DO UPDATE SET display_name = excluded.display_name, \
                 nickname = excluded.nickname, joined_at = excluded.joined_at, \
                 last_seen_at = excluded.last_seen_at, identity_level = excluded.identity_level, \
                 picture_hash = excluded.picture_hash, timeout_until = excluded.timeout_until, \
                 server_muted = excluded.server_muted, \
                 server_deafened = excluded.server_deafened, \
                 joined_with_code = excluded.joined_with_code, invited_by = excluded.invited_by",
            )?
            .execute(params![
                id,
                member.display_name,
                member.nickname,
                stored_time(member.joined_at),
                stored_opt_time(member.last_seen_at),
                member.identity_level,
                member
                    .picture
                    .as_ref()
                    .map(|hash| hash.as_bytes().as_slice()),
                stored_opt_time(member.timeout_until),
                member.server_muted,
                member.server_deafened,
                member.joined_with_code.map(|code| stored(code.0)),
                member.invited_by.map(|user| stored(user.0)),
            ])?;

        self.tx
            .execute("DELETE FROM member_roles WHERE user_id = ?1", [id])?;
        let mut insert = self
            .tx
            .prepare_cached("INSERT INTO member_roles (user_id, role_id) VALUES (?1, ?2)")?;
        for role in &member.roles {
            insert.execute(params![id, stored(role.0)])?;
        }

        self.tx
            .execute("DELETE FROM user_keys WHERE user_id = ?1", [id])?;
        let mut insert = self.tx.prepare_cached(
            "INSERT INTO user_keys (algorithm, public_key, user_id, seq, label, added_at, \
             last_used_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;
        for (seq, key) in member.keys.iter().enumerate() {
            insert.execute(params![
                key.algorithm.code(),
                key.key.as_bytes().as_slice(),
                id,
                i64::try_from(seq).unwrap_or(i64::MAX),
                key.label,
                stored_time(key.added_at),
                stored_opt_time(key.last_used_at),
            ])?;
        }
        Ok(())
    }

    /// Deletes a member: the account with its keys, roles and unread
    /// markers, the overwrites that name the member, and the uploads of
    /// theirs that no message names. Their messages stay.
    pub(crate) fn delete_member(&self, user: UserId) -> Result<(), StorageError> {
        let id = stored(user.0);
        self.tx.execute(
            "DELETE FROM overwrites WHERE target_kind = ?1 AND target_id = ?2",
            params![TARGET_MEMBER, id],
        )?;
        self.tx.execute(
            "DELETE FROM attachments WHERE uploader_id = ?1 AND message_id IS NULL",
            [id],
        )?;
        self.tx.execute("DELETE FROM users WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Writes a join code, new or changed, with its roles and its uses.
    pub(crate) fn put_join_code(&self, code: &JoinCodeRecord) -> Result<(), StorageError> {
        let id = stored(code.id.0);
        self.tx
            .prepare_cached(
                "INSERT INTO join_codes (id, code_hash, label, creator_id, max_uses, expires_at, \
                 revoked_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
                 ON CONFLICT(id) DO UPDATE SET label = excluded.label, \
                 max_uses = excluded.max_uses, expires_at = excluded.expires_at, \
                 revoked_at = excluded.revoked_at",
            )?
            .execute(params![
                id,
                code.code_hash.as_slice(),
                code.label,
                stored(code.creator.0),
                code.max_uses,
                stored_time(code.expires_at),
                stored_opt_time(code.revoked_at),
            ])?;
        self.tx
            .execute("DELETE FROM join_code_roles WHERE join_code_id = ?1", [id])?;
        let mut insert = self.tx.prepare_cached(
            "INSERT INTO join_code_roles (join_code_id, role_id) VALUES (?1, ?2)",
        )?;
        for role in &code.roles {
            insert.execute(params![id, stored(role.0)])?;
        }
        self.tx
            .execute("DELETE FROM join_code_uses WHERE join_code_id = ?1", [id])?;
        let mut insert = self.tx.prepare_cached(
            "INSERT INTO join_code_uses (join_code_id, seq, user_id) VALUES (?1, ?2, ?3)",
        )?;
        for (seq, user) in code.redeemed_by.iter().enumerate() {
            insert.execute(params![
                id,
                i64::try_from(seq).unwrap_or(i64::MAX),
                stored(user.0)
            ])?;
        }
        Ok(())
    }

    /// Deletes a join code.
    pub(crate) fn delete_join_code(&self, code: JoinCodeId) -> Result<(), StorageError> {
        self.tx
            .execute("DELETE FROM join_codes WHERE id = ?1", [stored(code.0)])?;
        Ok(())
    }

    /// Writes a new ban, with the keys it refuses.
    pub(crate) fn put_ban(&self, ban: &Ban) -> Result<(), StorageError> {
        self.tx
            .prepare_cached(
                "INSERT INTO bans (id, user_id, display_name, reason, actor_id, created_at, \
                 expires_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?
            .execute(params![
                stored(ban.id.0),
                stored(ban.user.0),
                ban.display_name,
                ban.reason,
                ban.actor.map(|actor| stored(actor.0)),
                stored_time(ban.created_at),
                stored_opt_time(ban.expires_at),
            ])?;
        let mut insert = self
            .tx
            .prepare_cached("INSERT INTO ban_keys (ban_id, public_key) VALUES (?1, ?2)")?;
        for key in &ban.keys {
            insert.execute(params![stored(ban.id.0), key.as_bytes().as_slice()])?;
        }
        Ok(())
    }

    /// Deletes a ban.
    pub(crate) fn delete_ban(&self, ban: BanId) -> Result<(), StorageError> {
        self.tx
            .execute("DELETE FROM bans WHERE id = ?1", [stored(ban.0)])?;
        Ok(())
    }

    /// Stores a picture: its record and its bytes.
    pub(crate) fn put_picture(
        &self,
        hash: &PictureHash,
        info: &PictureInfo,
        data: &[u8],
    ) -> Result<(), StorageError> {
        self.tx
            .prepare_cached(
                "INSERT INTO pictures (hash, size, media_type, added_at, data) \
                 VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(hash) DO UPDATE SET size = excluded.size, \
                 media_type = excluded.media_type, added_at = excluded.added_at, \
                 data = excluded.data",
            )?
            .execute(params![
                hash.as_bytes().as_slice(),
                info.size,
                info.media_type.code(),
                stored_time(info.added_at),
                data,
            ])?;
        Ok(())
    }

    /// Forgets a picture no member refers to any more.
    pub(crate) fn delete_picture(&self, hash: &PictureHash) -> Result<(), StorageError> {
        self.tx.execute(
            "DELETE FROM pictures WHERE hash = ?1",
            [hash.as_bytes().as_slice()],
        )?;
        Ok(())
    }

    /// Appends an entry to the audit log.
    pub(crate) fn audit(&self, entry: &AuditEntry) -> Result<(), StorageError> {
        let (kind, target) = entry.target.to_wire();
        self.tx
            .prepare_cached(
                "INSERT INTO audit_log (id, actor_id, action, target_kind, target_id, \
                 target_name, changes, reason) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?
            .execute(params![
                stored(entry.id.0),
                entry.actor.map(|actor| stored(actor.0)),
                entry.action as i32,
                kind as i32,
                stored(target),
                entry.target_name,
                changes_to_json(&entry.changes),
                entry.reason,
            ])?;
        Ok(())
    }

    /// Removes the audit entries older than `before`, at most `limit`, the
    /// oldest first: the retention setting, the only thing that ever
    /// removes one. Says how many went.
    pub(crate) fn delete_audit_before(
        &self,
        before: u64,
        limit: usize,
    ) -> Result<usize, StorageError> {
        let sql = format!(
            "DELETE FROM audit_log WHERE id IN \
             (SELECT id FROM audit_log WHERE id < ?1 ORDER BY id LIMIT {limit})"
        );
        Ok(self.tx.execute(&sql, [stored(before)])?)
    }
}

#[cfg(test)]
mod tests {
    use parties_perm::RoleLimits;

    use super::*;

    #[test]
    fn a_new_database_holds_no_server() {
        let storage = Storage::open_in_memory().expect("database");
        assert_eq!(storage.schema_version().expect("version"), SCHEMA_VERSION);
        assert!(storage.pending_migrations().expect("pending").is_empty());
        assert_eq!(storage.load().expect("load"), None);
        assert_eq!(storage.max_assigned_id().expect("ids"), 0);
        assert!(storage.is_consistent().expect("check"));
    }

    #[test]
    fn a_database_of_a_newer_build_is_refused() {
        let connection = Connection::open_in_memory().expect("database");
        connection
            .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .expect("version");
        match Storage::prepare(connection) {
            Err(StorageError::NewerSchema { found, supported }) => {
                assert_eq!(found, SCHEMA_VERSION + 1);
                assert_eq!(supported, SCHEMA_VERSION);
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn a_database_that_was_not_migrated_cannot_be_loaded() {
        let mut storage =
            Storage::prepare(Connection::open_in_memory().expect("database")).expect("storage");
        assert_eq!(
            storage.pending_migrations().expect("pending").len(),
            MIGRATIONS.len()
        );
        assert!(matches!(
            storage.load(),
            Err(StorageError::NotMigrated { found: 0, .. })
        ));
        assert_eq!(storage.migrate().expect("migrate"), SCHEMA_VERSION);
        assert_eq!(storage.load().expect("load"), None);
        // A second run has nothing to do.
        assert_eq!(storage.migrate().expect("migrate"), SCHEMA_VERSION);
    }

    #[test]
    fn a_failed_write_changes_nothing() {
        let mut storage = Storage::open_in_memory().expect("database");
        let role = RoleState {
            role: Role {
                id: RoleId(1),
                position: 0,
                permissions: Permissions::VIEW_CHANNEL,
                limits: RoleLimits::EVERYONE_DEFAULT,
            },
            revision: 1,
            name: "@everyone".to_owned(),
            color: 0,
            hoisted: false,
            mentionable: false,
            requires_hardware_key: false,
            created_at: Timestamp(5),
        };
        let result: Result<(), StorageError> = storage.write(|tx| {
            tx.put_roles(&[&role])?;
            Err(corrupt("roles", "stop"))
        });
        assert!(result.is_err());
        assert_eq!(storage.load().expect("load"), None);

        storage
            .write(|tx| {
                tx.put_roles(&[&role])?;
                tx.put_settings(&Settings::new_server(NewMemberPolicy::OFF))
            })
            .expect("write");
        let loaded = storage.load().expect("load").expect("a server");
        assert_eq!(loaded.roles.get(&RoleId(1)), Some(&role));
        assert_eq!(loaded.settings, Settings::new_server(NewMemberPolicy::OFF));
        assert_eq!(loaded.owner, None);
    }

    #[test]
    fn a_row_this_build_cannot_read_is_an_error_not_a_guess() {
        let seeded = || {
            let mut storage = Storage::open_in_memory().expect("database");
            let role = RoleState {
                role: Role {
                    id: RoleId(1),
                    position: 0,
                    permissions: Permissions::EMPTY,
                    limits: RoleLimits::NONE,
                },
                revision: 1,
                name: "@everyone".to_owned(),
                color: 0,
                hoisted: false,
                mentionable: false,
                requires_hardware_key: false,
                created_at: Timestamp(0),
            };
            storage.write(|tx| tx.put_roles(&[&role])).expect("write");
            storage
        };
        let table_of = |statement: &str| {
            let storage = seeded();
            storage
                .connection
                .execute_batch(statement)
                .expect("the row is written");
            match storage.load() {
                Err(StorageError::Corrupt { table, .. }) => table,
                other => panic!("expected a corrupt row, got {other:?}"),
            }
        };
        assert_eq!(table_of("UPDATE roles SET permissions = -1"), "roles");
        assert_eq!(table_of("UPDATE roles SET limits = 'none'"), "roles");
        assert_eq!(
            table_of(
                "INSERT INTO channels (id, kind, position, name, created_at) \
                 VALUES (5, 9, 0, 'x', 0)"
            ),
            "channels"
        );
        assert_eq!(
            table_of("INSERT INTO server_settings (key, value) VALUES ('join_policy', 99)"),
            "server_settings"
        );
        assert_eq!(
            table_of("INSERT INTO server_settings (key, value) VALUES ('name', 7)"),
            "server_settings"
        );
        assert_eq!(
            table_of(
                "INSERT INTO users (id, display_name, joined_at) VALUES (9, 'x', 0); \
                 INSERT INTO user_keys (algorithm, public_key, user_id, seq, added_at) \
                 VALUES (1, x'00', 9, 0, 0)"
            ),
            "user_keys"
        );
        assert_eq!(
            table_of(
                "INSERT INTO audit_log (id, action, target_kind) VALUES (1, 20, 3); \
                 UPDATE roles SET color = -5"
            ),
            "roles"
        );
        // The schema itself refuses what it can: an overwrite that allows
        // and denies the same bit never gets in.
        let storage = seeded();
        assert!(
            storage
                .connection
                .execute_batch(
                    "INSERT INTO channels (id, kind, position, name, created_at) \
                     VALUES (5, 3, 0, 'x', 0); \
                     INSERT INTO overwrites (channel_id, target_kind, target_id, allow, deny) \
                     VALUES (5, 0, 1, 3, 1)"
                )
                .is_err()
        );
    }

    #[test]
    fn roles_swap_positions_in_one_write() {
        let mut storage = Storage::open_in_memory().expect("database");
        let role = |id, position| RoleState {
            role: Role {
                id: RoleId(id),
                position,
                permissions: Permissions::EMPTY,
                limits: RoleLimits::NONE,
            },
            revision: 1,
            name: format!("role {id}"),
            color: 0,
            hoisted: true,
            mentionable: true,
            requires_hardware_key: false,
            created_at: Timestamp(0),
        };
        let (everyone, a, b) = (role(1, 0), role(2, 1), role(3, 2));
        storage
            .write(|tx| tx.put_roles(&[&everyone, &a, &b]))
            .expect("write");
        let (a, b) = (role(2, 2), role(3, 1));
        storage.write(|tx| tx.put_roles(&[&a, &b])).expect("swap");
        let loaded = storage.load().expect("load").expect("a server");
        assert_eq!(loaded.roles[&RoleId(2)].role.position, 2);
        assert_eq!(loaded.roles[&RoleId(3)].role.position, 1);
        assert!(loaded.roles[&RoleId(2)].hoisted && loaded.roles[&RoleId(2)].mentionable);
    }
}
