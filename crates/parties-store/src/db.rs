//! Opening the client database.

use std::fmt;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, ErrorCode, OpenFlags};

use crate::error::StoreError;
use crate::migrations::{MIGRATIONS, SCHEMA_VERSION, migrate, schema_version};

/// SQLite's `application_id` of a client database of Parties 2.0: the
/// letters `PtyC`. A file with another id is not opened.
pub const APPLICATION_ID: i32 = 0x5074_7943;

/// The file name the client gives its database inside the platform's
/// application-data directory. It differs from the names of the 1.x client
/// ([`crate::v1::WINDOWS_DATABASE_NAME`], [`crate::v1::APPLE_DATABASE_NAME`]),
/// so the two never share a file.
pub const DATABASE_FILE_NAME: &str = "client.sqlite";

/// How long a statement waits for a lock another connection holds. The
/// client is the only writer; this covers a backup tool reading the file.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// The client database.
///
/// One value is one SQLite connection. It can move between threads but is
/// used by one at a time (`Send`, not `Sync`); the client core owns it on
/// the task that persists state. Reads take `&self` and writes take
/// `&mut self`; a write of more than one statement is one transaction.
///
/// The modules of this crate add the operations: [`crate::parties`],
/// [`crate::identity`], [`crate::settings`], [`crate::picture`],
/// [`crate::window`].
pub struct Store {
    pub(crate) conn: Connection,
}

impl Store {
    /// Opens the database at `path`, creating it when the file does not
    /// exist, and brings its schema up to [`SCHEMA_VERSION`].
    ///
    /// The directory must exist. Next to the file SQLite keeps a
    /// write-ahead log (`-wal`) and its index (`-shm`) while the database is
    /// open.
    ///
    /// # Errors
    ///
    /// [`StoreError::NewerSchema`] for a database written by a newer client
    /// and [`StoreError::NotAStore`] for a file that is not a client
    /// database of Parties 2.0; neither changes the file.
    /// [`StoreError::Database`] when SQLite cannot open or migrate it.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(path, flags).map_err(foreign_file)?;
        Self::prepare(conn)
    }

    /// Opens a database that lives in memory and is gone when the value is
    /// dropped: for tests and for a client that must leave nothing behind.
    ///
    /// # Errors
    ///
    /// [`StoreError::Database`] when SQLite cannot create it.
    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::prepare(Connection::open_in_memory()?)
    }

    /// The schema version of the open database: always [`SCHEMA_VERSION`].
    #[must_use]
    pub const fn schema_version(&self) -> u32 {
        SCHEMA_VERSION
    }

    fn prepare(mut conn: Connection) -> Result<Self, StoreError> {
        conn.busy_timeout(BUSY_TIMEOUT)?;

        // Decide whose file this is before changing anything in it.
        let application_id: i32 = conn
            .pragma_query_value(None, "application_id", |row| row.get(0))
            .map_err(foreign_file)?;
        let found = schema_version(&conn).map_err(|error| match error {
            StoreError::Database(error) => foreign_file(error),
            other => other,
        })?;
        if application_id != APPLICATION_ID {
            let objects: i64 =
                conn.query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))?;
            let is_new = application_id == 0 && found == 0 && objects == 0;
            if !is_new {
                return Err(StoreError::NotAStore);
            }
        }
        if found > SCHEMA_VERSION {
            return Err(StoreError::NewerSchema {
                found,
                supported: SCHEMA_VERSION,
            });
        }

        conn.pragma_update(None, "application_id", APPLICATION_ID)?;
        // A write-ahead log keeps readers and the writer out of each other's
        // way. A database in memory has no log and answers "memory".
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get::<_, String>(0))?;
        // With a write-ahead log, NORMAL cannot corrupt the file; a power
        // cut may lose the last changes, which here are settings.
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        migrate(&mut conn, MIGRATIONS)?;
        Ok(Self { conn })
    }
}

impl Store {
    /// Merges the write-ahead log into the database file and empties it,
    /// so that the file alone holds everything written so far.
    ///
    /// SQLite does this by itself when the last connection closes. A
    /// client that ends while something still holds its connection
    /// never gets there, so the owner of the store calls this when it
    /// stops. A database in memory has no log; the call does nothing
    /// then.
    ///
    /// # Errors
    ///
    /// What SQLite reports.
    pub fn checkpoint(&mut self) -> Result<(), StoreError> {
        self.conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Store")
            .field("schema_version", &SCHEMA_VERSION)
            .finish_non_exhaustive()
    }
}

/// A file SQLite does not recognise as a database is not a store; every
/// other failure stays what it is.
fn foreign_file(error: rusqlite::Error) -> StoreError {
    match error.sqlite_error_code() {
        Some(ErrorCode::NotADatabase) => StoreError::NotAStore,
        _ => StoreError::Database(error),
    }
}

/// An unsigned 64-bit identifier as SQLite keeps it: the same bits, read as
/// a signed number.
pub(crate) const fn id_to_sql(id: u64) -> i64 {
    i64::from_ne_bytes(id.to_ne_bytes())
}

/// The reverse of [`id_to_sql`].
pub(crate) const fn id_from_sql(value: i64) -> u64 {
    u64::from_ne_bytes(value.to_ne_bytes())
}
