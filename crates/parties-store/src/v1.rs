//! Import from the 1.x client
//! (`docs/rust-rewrite/08-client-design.md` section 3,
//! `docs/rust-rewrite/10-migration-plan.md` section 5).
//!
//! The C++ client keeps everything in one SQLite file
//! (`client/src/settings.cpp`): the identity with its seed phrase and secret
//! key in plain text, the saved servers with their passwords, the pinned
//! certificate fingerprints, resumption tickets and a table of preferences.
//!
//! [`read`] opens that file read-only and works out what goes where. The
//! result, a [`V1Import`], changes nothing yet: its [`ImportReport`] is the
//! dry run. [`V1Import::apply`] then writes the identity key to the
//! keystore and everything else to the database, in one transaction.
//!
//! | 1.x | 2.0 |
//! |---|---|
//! | Identity: seed phrase and key | The keystore, marked as derivation version 1, so the public key and with it every membership stays the same. A key that was imported bare has no phrase and is carried as it is |
//! | Saved servers: name, address, last user name | Parties without a pin; the user name becomes the nickname when it differs from the display name |
//! | Preferences | The settings they correspond to; the report names the ones that have no counterpart |
//! | Pinned certificates (`tofu_certs`, `saved_servers.fingerprint`) | **Not migrated.** A 2.0 server has a new identity key, so every party goes through the pinning flow on its first connection: a 2.0 join link pins the key, or the user confirms the server's six words |
//! | Saved passwords | Dropped: 2.0 does not store join passwords, membership replaces them |
//! | Resumption tickets | Dropped: 2.0 does not resume sessions |
//!
//! # The old file afterwards
//!
//! The import does not change the 1.x file, because a user may still need
//! the 1.x client for servers that have not moved. Until that file is
//! deleted or [`erase_secrets`] is run on it, the recovery phrase and the
//! key are still on disk in plain text, exactly as before the import; the
//! report says so.
//!
//! # What the report never contains
//!
//! The phrase, the key, a saved password, or the value of any preference.

use core::fmt;
use std::collections::BTreeMap;
use std::path::Path;

use parties_identity::{Host, PhraseV1, PublicKey, SigningKey};
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use zeroize::Zeroizing;

use crate::db::{APPLICATION_ID, Store};
use crate::error::StoreError;
use crate::identity::{KeyRow, check_new_key, insert_key};
use crate::keystore::Keystore;
use crate::limits::{
    MAX_DISPLAY_NAME_CHARS, MAX_PARTIES, MAX_PARTY_NAME_CHARS, MAX_SETTING_TEXT_CHARS,
    MAX_V1_PHRASE_LEN, MAX_V1_PREFERENCES, MAX_V1_SERVERS, MAX_V1_TEXT_LEN,
};
use crate::parties::{NewParty, PartyAddress, insert_party};
use crate::secret::{IdentitySecret, entry_name};
use crate::settings::{
    self, CameraResolution, Chord, CodecChoice, FrameRate, HotkeyAction, HotkeyBinding, InputMode,
    Key, Modifiers, SENSITIVITY_RANGE, SHARE_BITRATE_RANGE, Settings, ShareScale, VOLUME_RANGE,
};
use crate::text::clean_name;
use crate::time::Timestamp;

/// The file name of the 1.x database on Windows. The client opens it
/// relative to its working directory.
pub const WINDOWS_DATABASE_NAME: &str = "parties_client.db";

/// The file name of the 1.x database on macOS (in `Application
/// Support/Parties`) and on iOS (in the documents directory).
pub const APPLE_DATABASE_NAME: &str = "parties.db";

/// The label the imported key gets on the Keys page.
pub const IMPORTED_KEY_LABEL: &str = "This device";

/// The row of `settings` that records when the import ran.
const MARKER_KEY: &str = "import.v1.at";

/// Why a 1.x database could not be read or changed.
#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    /// The file is not a database of the 1.x client.
    #[error("the file is not a database of the 1.x client")]
    NotV1,
    /// SQLite reported an error.
    #[error("database: {0}")]
    Database(#[from] rusqlite::Error),
}

/// How [`read`] treats what depends on the platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImportOptions {
    /// Carry the shortcuts over. They are Windows virtual-key codes, which
    /// mean something only to the Windows shell. The default is `true` on
    /// Windows and `false` elsewhere.
    pub windows_hotkeys: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            windows_hotkeys: cfg!(windows),
        }
    }
}

/// What happened, or will happen, to one thing of the 1.x database.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Outcome {
    /// Carried over as it was.
    Carried,
    /// Carried over in another form; the note says how.
    Changed,
    /// Not carried over; the note says why.
    Dropped,
    /// Still where it was after the import; the note says what that means.
    Remains,
}

/// One thing of the 1.x database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportItem {
    /// The identity: seed phrase and key.
    Identity,
    /// A saved server.
    Server {
        /// Its name, cleaned.
        name: String,
        /// Its host and port as 1.x stored them, cleaned.
        address: String,
    },
    /// One row of the preferences table, by its 1.x key.
    Preference {
        /// The key, for example `audio.denoise`.
        key: String,
    },
    /// The per-user volumes and compression settings (`user.<id>.*`).
    PerUserAudio,
    /// The pinned certificate fingerprints.
    ServerTrust,
    /// The saved server passwords.
    SavedPasswords,
    /// The stored resumption tickets.
    ResumptionTickets,
    /// The 1.x database file itself.
    OldDatabase,
}

impl fmt::Display for ImportItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Identity => f.write_str("identity"),
            Self::Server { name, address } => write!(f, "server \"{name}\" ({address})"),
            Self::Preference { key } => write!(f, "preference {key}"),
            Self::PerUserAudio => f.write_str("per-user volumes"),
            Self::ServerTrust => f.write_str("server trust"),
            Self::SavedPasswords => f.write_str("saved passwords"),
            Self::ResumptionTickets => f.write_str("resumption tickets"),
            Self::OldDatabase => f.write_str("the 1.x database"),
        }
    }
}

/// One line of the report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportEntry {
    /// What the line is about.
    pub item: ImportItem,
    /// What happened to it.
    pub outcome: Outcome,
    /// Why, or in which form.
    pub note: String,
}

/// What was and was not carried over from a 1.x database.
///
/// `Display` writes one line per entry, ready to show or to log: it holds
/// no secret and no value of a preference.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    entries: Vec<ReportEntry>,
}

impl ImportReport {
    /// Every line, in the order of the 1.x database: identity, servers,
    /// preferences, then what is dropped as a whole.
    #[must_use]
    pub fn entries(&self) -> &[ReportEntry] {
        &self.entries
    }

    /// The lines with one outcome.
    pub fn with_outcome(&self, outcome: Outcome) -> impl Iterator<Item = &ReportEntry> {
        self.entries
            .iter()
            .filter(move |entry| entry.outcome == outcome)
    }

    /// The line about one item, if the report has it.
    #[must_use]
    pub fn entry(&self, item: &ImportItem) -> Option<&ReportEntry> {
        self.entries.iter().find(|entry| entry.item == *item)
    }

    /// The line about one preference.
    #[must_use]
    pub fn preference(&self, key: &str) -> Option<&ReportEntry> {
        self.entries.iter().find(
            |entry| matches!(&entry.item, ImportItem::Preference { key: found } if found == key),
        )
    }

    fn push(&mut self, item: ImportItem, outcome: Outcome, note: impl Into<String>) -> usize {
        self.entries.push(ReportEntry {
            item,
            outcome,
            note: note.into(),
        });
        self.entries.len() - 1
    }

    fn revise(&mut self, index: usize, outcome: Outcome, note: impl Into<String>) {
        if let Some(entry) = self.entries.get_mut(index) {
            entry.outcome = outcome;
            entry.note = note.into();
        }
    }
}

impl fmt::Display for ImportReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for entry in &self.entries {
            let outcome = match entry.outcome {
                Outcome::Carried => "carried",
                Outcome::Changed => "changed",
                Outcome::Dropped => "dropped",
                Outcome::Remains => "remains",
            };
            writeln!(f, "{outcome:<8}{}: {}", entry.item, entry.note)?;
        }
        Ok(())
    }
}

/// A change to the settings that one 1.x preference asks for.
type Patch = Box<dyn Fn(&mut Settings) + Send>;

/// Picks the field of the settings a 1.x preference goes to.
type Field<T> = fn(&mut Settings) -> &mut T;

/// Puts a text of a 1.x preference into its field of the settings.
type SetText = fn(&mut Settings, String);

/// What [`read`] found in a 1.x database and what it will do with it.
///
/// `Debug` shows the report, never the key or the phrase.
pub struct V1Import {
    /// The identity and the index of its line in the report.
    identity: Option<(IdentitySecret, usize)>,
    /// The parties and the indices of their lines in the report.
    parties: Vec<(NewParty, usize)>,
    patches: Vec<Patch>,
    report: ImportReport,
}

impl fmt::Debug for V1Import {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("V1Import")
            .field("report", &self.report)
            .finish_non_exhaustive()
    }
}

impl V1Import {
    /// The report of a dry run: what [`V1Import::apply`] will do on a new
    /// database.
    #[must_use]
    pub const fn report(&self) -> &ImportReport {
        &self.report
    }

    /// The identity that will go to the keystore, if the database had one.
    #[must_use]
    pub fn identity(&self) -> Option<&IdentitySecret> {
        self.identity.as_ref().map(|(secret, _)| secret)
    }

    /// The parties that will be added, in the order 1.x listed its servers.
    pub fn parties(&self) -> impl Iterator<Item = &NewParty> {
        self.parties.iter().map(|(party, _)| party)
    }

    /// The settings after the import, starting from `base`: what the user
    /// had set in 1.x replaces the value in `base`, everything else stays.
    #[must_use]
    pub fn settings(&self, mut base: Settings) -> Settings {
        for patch in &self.patches {
            patch(&mut base);
        }
        base
    }

    /// Writes the import: the identity key to the keystore, its public
    /// half, the parties and the settings to the database, in one
    /// transaction. Returns the report of what was done.
    ///
    /// On a database that already has content the import adds and never
    /// replaces: an existing identity stays and the imported one is
    /// dropped, a party whose address is already in the list is dropped,
    /// and only the settings the 1.x user had set are written. The report
    /// says which.
    ///
    /// # Errors
    ///
    /// [`StoreError::Keystore`] when the key cannot be stored, and
    /// [`StoreError::Database`]; in both cases the database is unchanged
    /// and the keystore entry is taken back.
    pub fn apply(
        self,
        store: &mut Store,
        keystore: &dyn Keystore,
        now: Timestamp,
    ) -> Result<ImportReport, StoreError> {
        let Self {
            identity,
            parties,
            patches,
            mut report,
        } = self;
        let transaction = store.conn.transaction()?;

        let mut entry = None;
        if let Some((secret, line)) = &identity {
            let has_identity = transaction
                .query_row("SELECT 1 FROM identity_keys LIMIT 1", [], |_| Ok(()))
                .optional()?
                .is_some();
            if has_identity {
                report.revise(
                    *line,
                    Outcome::Dropped,
                    "this device already has an identity; the 1.x identity can still be added \
                     from its recovery phrase",
                );
            } else {
                let public_key = secret.public_key();
                let row = KeyRow::device(&public_key, secret, IMPORTED_KEY_LABEL);
                check_new_key(&transaction, &row)?;
                let name = entry_name(&public_key);
                keystore.put(&name, &secret.encode())?;
                entry = Some(name);
                // From here on a failure takes the entry back.
            }
        }

        let written = (|| {
            if let (Some((secret, _)), Some(_)) = (&identity, &entry) {
                let public_key = secret.public_key();
                let row = KeyRow::device(&public_key, secret, IMPORTED_KEY_LABEL);
                insert_key(&transaction, &row, now)?;
            }
            for (party, line) in &parties {
                match insert_party(&transaction, party, now) {
                    Ok(_) => {}
                    Err(StoreError::AddressInUse) => {
                        report.revise(*line, Outcome::Dropped, "already in the list of parties");
                    }
                    Err(StoreError::Full { .. }) => {
                        report.revise(*line, Outcome::Dropped, "the list of parties is full");
                    }
                    Err(error) => return Err(error),
                }
            }
            let mut merged = settings::load_all(&transaction)?;
            for patch in &patches {
                patch(&mut merged);
            }
            settings::save_all(&transaction, &merged)?;
            transaction.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2) \
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                rusqlite::params![MARKER_KEY, now.unix_millis()],
            )?;
            transaction.commit()?;
            Ok::<(), StoreError>(())
        })();

        match written {
            Ok(()) => Ok(report),
            Err(error) => {
                if let Some(name) = &entry {
                    // If this fails as well, the entry stays until the key
                    // is added again; it is the user's own key either way.
                    let _ = keystore.remove(name);
                }
                Err(error)
            }
        }
    }
}

impl Store {
    /// When the import from 1.x ran on this database; `None` if it never
    /// did. The client imports on its first run only.
    ///
    /// # Errors
    ///
    /// [`StoreError::Database`].
    pub fn v1_import_time(&self) -> Result<Option<Timestamp>, StoreError> {
        let time: Option<i64> = self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1 AND typeof(value) = 'integer'",
                [MARKER_KEY],
                |row| row.get(0),
            )
            .optional()?;
        Ok(time.map(Timestamp::from_unix_millis))
    }
}

/// Reads a 1.x database with the options of this platform. Nothing is
/// written, neither to that file nor anywhere else.
///
/// # Errors
///
/// [`ImportError::NotV1`] if the file is not a 1.x database,
/// [`ImportError::Database`] if SQLite cannot read it.
pub fn read(path: impl AsRef<Path>) -> Result<V1Import, ImportError> {
    read_with(path, ImportOptions::default())
}

/// Reads a 1.x database. Nothing is written.
///
/// # Errors
///
/// As [`read`].
pub fn read_with(path: impl AsRef<Path>, options: ImportOptions) -> Result<V1Import, ImportError> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)?;
    check_is_v1(&conn)?;

    let mut import = V1Import {
        identity: None,
        parties: Vec::new(),
        patches: Vec::new(),
        report: ImportReport::default(),
    };
    let preferences = read_preferences(&conn)?;
    let display_name = preferences
        .get("profile.global_name")
        .and_then(|name| clean_name(name, MAX_DISPLAY_NAME_CHARS));

    read_identity(&conn, &mut import)?;
    read_servers(&conn, display_name.as_deref(), &mut import)?;
    convert_preferences(&preferences, options, &mut import);
    report_dropped(&conn, &mut import)?;
    Ok(import)
}

/// Removes what is secret from a 1.x database: the identity row with its
/// seed phrase and key, the saved passwords and the resumption tickets.
/// The freed pages are overwritten and the file is rebuilt, so the values
/// are no longer in the file or in its write-ahead log.
///
/// Run it only after [`V1Import::apply`] succeeded and the user no longer
/// needs the 1.x client with this identity: 1.x will ask for a new identity
/// or the recovery phrase the next time it starts. What the file system or
/// the disk keeps of freed blocks is beyond the reach of this function.
///
/// # Errors
///
/// [`ImportError::NotV1`], [`ImportError::Database`].
pub fn erase_secrets(path: impl AsRef<Path>) -> Result<(), ImportError> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut conn = Connection::open_with_flags(path, flags)?;
    check_is_v1(&conn)?;
    // Deleted content is overwritten with zeros instead of being left in
    // free pages.
    conn.pragma_update_and_check(None, "secure_delete", true, |_| Ok(()))?;

    let transaction = conn.transaction()?;
    if has_table(&transaction, "identity")? {
        transaction.execute("DELETE FROM identity", [])?;
    }
    if has_column(&transaction, "saved_servers", "password")? {
        transaction.execute("UPDATE saved_servers SET password = ''", [])?;
    }
    if has_table(&transaction, "resumption_tickets")? {
        transaction.execute("DELETE FROM resumption_tickets", [])?;
    }
    transaction.commit()?;

    // Move the change out of the write-ahead log, rebuild the file without
    // the old pages, and empty the log again.
    checkpoint(&conn)?;
    conn.execute_batch("VACUUM")?;
    checkpoint(&conn)?;
    Ok(())
}

fn checkpoint(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
}

fn has_table(conn: &Connection, table: &str) -> Result<bool, rusqlite::Error> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool, rusqlite::Error> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2",
            [table, column],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// A 1.x database has the tables of `Settings::create_schema` and is not a
/// 2.0 database.
fn check_is_v1(conn: &Connection) -> Result<(), ImportError> {
    let not_a_database = |error: rusqlite::Error| match error.sqlite_error_code() {
        Some(rusqlite::ErrorCode::NotADatabase) => ImportError::NotV1,
        _ => ImportError::Database(error),
    };
    let application_id: i32 = conn
        .pragma_query_value(None, "application_id", |row| row.get(0))
        .map_err(not_a_database)?;
    let is_v1 = application_id != APPLICATION_ID
        && has_table(conn, "saved_servers").map_err(not_a_database)?
        && has_table(conn, "preferences")?
        && has_table(conn, "identity")?;
    if is_v1 {
        Ok(())
    } else {
        Err(ImportError::NotV1)
    }
}

/// A text column, if it holds text of a usable length.
fn text(value: ValueRef<'_>) -> Option<&str> {
    match value {
        ValueRef::Text(bytes) if bytes.len() <= MAX_V1_TEXT_LEN => core::str::from_utf8(bytes).ok(),
        _ => None,
    }
}

/// The preferences table, by key. Rows that are not short texts are left
/// out.
fn read_preferences(conn: &Connection) -> Result<BTreeMap<String, String>, ImportError> {
    let limit = i64::try_from(MAX_V1_PREFERENCES).unwrap_or(i64::MAX);
    let mut statement = conn.prepare("SELECT key, value FROM preferences ORDER BY key LIMIT ?1")?;
    let mut rows = statement.query([limit])?;
    let mut preferences = BTreeMap::new();
    while let Some(row) = rows.next()? {
        if let (Some(key), Some(value)) = (text(row.get_ref(0)?), text(row.get_ref(1)?)) {
            preferences.insert(key.to_owned(), value.to_owned());
        }
    }
    Ok(preferences)
}

fn read_identity(conn: &Connection, import: &mut V1Import) -> Result<(), ImportError> {
    let mut statement =
        conn.prepare("SELECT seed_phrase, public_key, secret_key FROM identity WHERE id = 1")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Ok(());
    };

    // The phrase and the key are copied into buffers that are wiped.
    let phrase_text: Option<Zeroizing<String>> = match row.get_ref(0)? {
        ValueRef::Text(bytes) if !bytes.is_empty() => Some(Zeroizing::new(
            // A phrase is ASCII; anything else cannot be one.
            core::str::from_utf8(bytes).unwrap_or_default().to_owned(),
        )),
        _ => None,
    };
    let stored_public: Option<PublicKey> = match row.get_ref(1)? {
        ValueRef::Blob(bytes) => PublicKey::from_slice(bytes).ok(),
        _ => None,
    };
    let stored_key: Option<SigningKey> = match row.get_ref(2)? {
        ValueRef::Blob(bytes) => <&[u8; 32]>::try_from(bytes).ok().map(SigningKey::from_seed),
        _ => None,
    };
    let had_phrase = phrase_text.is_some();
    let phrase: Option<PhraseV1> = phrase_text
        .filter(|text| text.len() <= MAX_V1_PHRASE_LEN)
        .and_then(|text| PhraseV1::parse(&text).ok());

    let (secret, outcome, mut note) = match (stored_key, phrase) {
        (Some(key), Some(phrase)) if phrase.signing_key().public_key() == key.public_key() => {
            match IdentitySecret::from_phrase(phrase.into()) {
                Ok(secret) => (
                    secret,
                    Outcome::Carried,
                    "the key and its recovery phrase move to the keystore, as derivation \
                     version 1: the public key stays the same"
                        .to_owned(),
                ),
                // The length was checked above.
                Err(_) => (
                    IdentitySecret::from_key(key),
                    Outcome::Changed,
                    "the key moves to the keystore; its phrase could not be kept".to_owned(),
                ),
            }
        }
        (Some(key), _) if had_phrase => (
            IdentitySecret::from_key(key),
            Outcome::Changed,
            "the key moves to the keystore and the public key stays the same; the stored \
             phrase is not kept, because it is not a phrase that gives this key"
                .to_owned(),
        ),
        (Some(key), _) => (
            IdentitySecret::from_key(key),
            Outcome::Carried,
            "the key moves to the keystore and the public key stays the same; it was \
             imported as a bare key and has no recovery phrase"
                .to_owned(),
        ),
        (None, Some(phrase)) => match IdentitySecret::from_phrase(phrase.into()) {
            Ok(secret) => (
                secret,
                Outcome::Changed,
                "no usable key was stored; the key is derived from the recovery phrase \
                 (derivation version 1) and moves to the keystore with it"
                    .to_owned(),
            ),
            Err(_) => {
                import.report.push(
                    ImportItem::Identity,
                    Outcome::Dropped,
                    "neither the stored key nor the stored phrase is usable",
                );
                return Ok(());
            }
        },
        (None, None) => {
            import.report.push(
                ImportItem::Identity,
                Outcome::Dropped,
                "neither the stored key nor the stored phrase is usable",
            );
            return Ok(());
        }
    };
    if stored_public.is_some_and(|stored| stored != secret.public_key()) {
        note.push_str("; the stored public key did not belong to the key and is ignored");
    }
    note.push_str(&format!(
        "; fingerprint {}",
        secret.public_key().fingerprint()
    ));
    let line = import.report.push(ImportItem::Identity, outcome, note);
    import.identity = Some((secret, line));
    Ok(())
}

/// A host as 1.x stored it: what a join link accepts, or an IPv6 address
/// without its brackets.
fn parse_host(text: &str) -> Option<Host> {
    let text = text.trim();
    Host::parse(text)
        .ok()
        .or_else(|| text.parse().ok().and_then(|ip| Host::from_ip(ip).ok()))
}

fn read_servers(
    conn: &Connection,
    display_name: Option<&str>,
    import: &mut V1Import,
) -> Result<(), ImportError> {
    let limit = i64::try_from(MAX_V1_SERVERS).unwrap_or(i64::MAX);
    // The order of the 1.x server list. The password and the fingerprint
    // are not read at all.
    let mut statement = conn.prepare(
        "SELECT name, host, port, last_username FROM saved_servers ORDER BY name, id LIMIT ?1",
    )?;
    let mut rows = statement.query([limit])?;
    while let Some(row) = rows.next()? {
        let host_text = text(row.get_ref(1)?).unwrap_or_default().to_owned();
        let port = match row.get_ref(2)? {
            ValueRef::Integer(port) => port,
            _ => 0,
        };
        let name = text(row.get_ref(0)?).and_then(|name| clean_name(name, MAX_PARTY_NAME_CHARS));
        let nickname = text(row.get_ref(3)?)
            .and_then(|name| clean_name(name, MAX_DISPLAY_NAME_CHARS))
            .filter(|name| Some(name.as_str()) != display_name);

        // What the report calls the server, whatever becomes of it.
        let shown_host = clean_name(&host_text, 80).unwrap_or_else(|| "?".to_owned());
        let item = |name: &str| ImportItem::Server {
            name: name.to_owned(),
            address: format!("{shown_host}:{port}"),
        };

        let address = parse_host(&host_text).and_then(|host| {
            let port = u16::try_from(port).ok()?;
            PartyAddress::new(host, port).ok()
        });
        let Some(address) = address else {
            import.report.push(
                item(name.as_deref().unwrap_or("?")),
                Outcome::Dropped,
                "its address is not a host name or address with a port from 1 to 65535",
            );
            continue;
        };
        if import
            .parties
            .iter()
            .any(|(party, _)| party.address == address)
        {
            import.report.push(
                item(name.as_deref().unwrap_or("?")),
                Outcome::Dropped,
                "another saved server has the same address",
            );
            continue;
        }
        let (name, renamed) = match name {
            Some(name) => (name, false),
            None => (address.host().to_string(), true),
        };
        let mut party = NewParty::new(address, name.clone());
        party.nickname = nickname;
        let (outcome, note) = if renamed {
            (
                Outcome::Changed,
                "added without a pinned key; it had no usable name and is named after its host",
            )
        } else {
            (Outcome::Carried, "added without a pinned key")
        };
        let line = import.report.push(item(&name), outcome, note);
        import.parties.push((party, line));
    }
    Ok(())
}

/// The 1.x form of a switch: "0" is off, everything else is on.
fn switch(value: &str) -> bool {
    value != "0"
}

/// A number as `std::to_string` wrote it.
fn number(value: &str) -> Option<f64> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}

/// A 1.x volume, where 1.0 is unchanged, as a percentage within the range.
fn volume(value: &str) -> Option<u16> {
    let percent = (number(value)? * 100.0).round();
    let bounded = percent.clamp(
        f64::from(*VOLUME_RANGE.start()),
        f64::from(*VOLUME_RANGE.end()),
    );
    // Within 0 to 200 after the clamp.
    Some(bounded as u16)
}

/// One of the choices of a 1.x list, by the index 1.x stored.
fn pick<T: Copy>(value: &str, choices: &[T]) -> Option<T> {
    let index = number(value).filter(|index| index.fract() == 0.0 && *index >= 0.0)?;
    // A whole number that is not negative; one past the list finds nothing.
    choices.get(index as usize).copied()
}

/// A Windows virtual-key code as a key of a chord. The codes of the mouse
/// buttons become buttons.
fn windows_key(code: i64) -> Option<Key> {
    match code {
        1 => Some(Key::Mouse(1)),
        2 => Some(Key::Mouse(2)),
        4 => Some(Key::Mouse(3)),
        5 => Some(Key::Mouse(4)),
        6 => Some(Key::Mouse(5)),
        7..=254 => u32::try_from(code).ok().map(Key::Code),
        _ => None,
    }
}

/// Turns the preferences into changes of the settings and lines of the
/// report.
fn convert_preferences(
    preferences: &BTreeMap<String, String>,
    options: ImportOptions,
    import: &mut V1Import,
) {
    const CARRIED: &str = "carried over";

    // What is left at the end has no counterpart.
    let mut rest: BTreeMap<&str, &str> = preferences
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let V1Import {
        patches, report, ..
    } = import;
    let preference = |key: &str| ImportItem::Preference {
        key: key.to_owned(),
    };
    let mut carry = |key: &str, outcome: Outcome, note: &str, patch: Option<Patch>| {
        report.push(preference(key), outcome, note);
        patches.extend(patch);
    };
    let unreadable = "its value could not be read";

    // --- Switches ---
    let switches: [(&str, Field<bool>); 5] = [
        ("audio.denoise", |all| &mut all.voice.noise_suppression),
        ("audio.normalize", |all| &mut all.voice.automatic_gain),
        ("audio.aec", |all| &mut all.voice.echo_cancellation),
        ("window.tray_mode", |all| &mut all.app.close_to_tray),
        ("diag.overlay", |all| &mut all.app.diagnostics_overlay),
    ];
    for (key, field) in switches {
        if let Some(value) = rest.remove(key) {
            let on = switch(value);
            carry(
                key,
                Outcome::Carried,
                CARRIED,
                Some(Box::new(move |all| *field(all) = on)),
            );
        }
    }

    // --- Volumes ---
    let volumes: [(&str, Field<u16>); 5] = [
        ("audio.voice_volume", |all| &mut all.voice.output_volume),
        ("audio.stream_volume", |all| &mut all.voice.stream_volume),
        ("audio.secondary_volume", |all| {
            &mut all.voice.auxiliary_volume
        }),
        ("audio.music_send_volume", |all| {
            &mut all.voice.auxiliary_send_volume
        }),
        ("audio.notification_volume", |all| {
            &mut all.app.notification_volume
        }),
    ];
    for (key, field) in volumes {
        if let Some(value) = rest.remove(key) {
            match volume(value) {
                Some(percent) => carry(
                    key,
                    Outcome::Carried,
                    "carried over, as a percentage",
                    Some(Box::new(move |all| *field(all) = percent)),
                ),
                None => carry(key, Outcome::Dropped, unreadable, None),
            }
        }
    }

    // --- Devices and the display name ---
    let texts: [(&str, usize, SetText); 4] = [
        (
            "audio.capture_device",
            MAX_SETTING_TEXT_CHARS,
            |all, name| {
                all.voice.input_device = Some(name);
            },
        ),
        (
            "audio.playback_device",
            MAX_SETTING_TEXT_CHARS,
            |all, name| {
                all.voice.output_device = Some(name);
            },
        ),
        (
            "video.camera_device",
            MAX_SETTING_TEXT_CHARS,
            |all, name| {
                all.video.camera_device = Some(name);
            },
        ),
        (
            "profile.global_name",
            MAX_DISPLAY_NAME_CHARS,
            |all, name| {
                all.account.display_name = name;
            },
        ),
    ];
    for (key, max_chars, set) in texts {
        if let Some(value) = rest.remove(key) {
            match clean_name(value, max_chars) {
                Some(name) if name == value => carry(
                    key,
                    Outcome::Carried,
                    CARRIED,
                    Some(Box::new(move |all| set(all, name.clone()))),
                ),
                Some(name) => carry(
                    key,
                    Outcome::Changed,
                    "carried over, cut to the allowed length and characters",
                    Some(Box::new(move |all| set(all, name.clone()))),
                ),
                None => carry(key, Outcome::Dropped, "it is empty", None),
            }
        }
    }

    // --- Voice detection ---
    if let Some(value) = rest.remove("audio.vad_threshold") {
        // The 1.x threshold is a position on its meter, which runs from
        // the floor of the range to 0 dB.
        match number(value) {
            Some(position) => {
                let floor = f64::from(*SENSITIVITY_RANGE.start());
                let db = (floor - floor * position.clamp(0.0, 1.0)).round();
                // Within -60 to 0 after the clamp.
                let db = db as i32;
                carry(
                    "audio.vad_threshold",
                    Outcome::Changed,
                    "carried over, in dB",
                    Some(Box::new(move |all| all.voice.sensitivity_db = db)),
                );
            }
            None => carry("audio.vad_threshold", Outcome::Dropped, unreadable, None),
        }
    }
    let push_to_talk = rest.remove("audio.ptt").map(switch);
    let voice_detection = rest.remove("audio.vad").map(switch);
    if let Some(on) = push_to_talk {
        let mode = if on {
            InputMode::PushToTalk
        } else {
            InputMode::VoiceActivity
        };
        carry(
            "audio.ptt",
            Outcome::Carried,
            "carried over, as the input mode",
            Some(Box::new(move |all| all.voice.input_mode = mode)),
        );
    }
    match voice_detection {
        Some(false) if push_to_talk != Some(true) => carry(
            "audio.vad",
            Outcome::Changed,
            "1.x sent everything with voice detection off; 2.0 has no such mode, so the input \
             mode is voice activity with the sensitivity at its lowest",
            Some(Box::new(|all| {
                all.voice.input_mode = InputMode::VoiceActivity;
                all.voice.sensitivity_db = *SENSITIVITY_RANGE.start();
            })),
        ),
        Some(false) => carry(
            "audio.vad",
            Outcome::Dropped,
            "voice detection was off, which has no meaning in push to talk",
            None,
        ),
        Some(true) => carry(
            "audio.vad",
            Outcome::Carried,
            "voice detection is always on in voice activity",
            None,
        ),
        None => {}
    }
    if let Some(value) = rest.remove("audio.ptt_delay") {
        match number(value) {
            Some(delay) => {
                // Within 0 to 1000 after the clamp.
                let delay = delay.round().clamp(0.0, 1000.0) as u16;
                carry(
                    "audio.ptt_delay",
                    Outcome::Carried,
                    CARRIED,
                    Some(Box::new(move |all| {
                        all.voice.push_to_talk_release_ms = delay;
                    })),
                );
            }
            None => carry("audio.ptt_delay", Outcome::Dropped, unreadable, None),
        }
    }

    // --- Video ---
    if let Some(value) = rest.remove("video.share_bitrate") {
        match number(value) {
            Some(mbps) => {
                let kbps = (mbps * 1000.0).round().clamp(
                    f64::from(*SHARE_BITRATE_RANGE.start()),
                    f64::from(*SHARE_BITRATE_RANGE.end()),
                );
                // Within the range after the clamp.
                let kbps = kbps as u32;
                carry(
                    "video.share_bitrate",
                    Outcome::Carried,
                    "carried over, in kbit/s",
                    Some(Box::new(move |all| all.video.share_bitrate_kbps = kbps)),
                );
            }
            None => carry("video.share_bitrate", Outcome::Dropped, unreadable, None),
        }
    }
    // The lists of 1.x, by the index it stored.
    let unknown_choice = "its value is not one of the choices of 1.x";
    if let Some(value) = rest.remove("video.share_fps") {
        let rates = [
            FrameRate::Fps15,
            FrameRate::Fps30,
            FrameRate::Fps60,
            FrameRate::Fps120,
        ];
        match pick(value, &rates) {
            Some(rate) => carry(
                "video.share_fps",
                Outcome::Carried,
                CARRIED,
                Some(Box::new(move |all| all.video.share_frame_rate = rate)),
            ),
            None => carry("video.share_fps", Outcome::Dropped, unknown_choice, None),
        }
    }
    if let Some(value) = rest.remove("video.share_codec") {
        let codecs = [CodecChoice::Av1, CodecChoice::H265, CodecChoice::H264];
        match pick(value, &codecs) {
            Some(codec) => carry(
                "video.share_codec",
                Outcome::Carried,
                CARRIED,
                Some(Box::new(move |all| all.video.codec = codec)),
            ),
            None => carry("video.share_codec", Outcome::Dropped, unknown_choice, None),
        }
    }
    if let Some(value) = rest.remove("video.share_scale") {
        let scales = [
            ShareScale::Source,
            ShareScale::ThreeQuarters,
            ShareScale::Half,
            ShareScale::Quarter,
        ];
        match pick(value, &scales) {
            Some(scale) => carry(
                "video.share_scale",
                Outcome::Carried,
                CARRIED,
                Some(Box::new(move |all| all.video.share_scale = scale)),
            ),
            None => carry("video.share_scale", Outcome::Dropped, unknown_choice, None),
        }
    }
    if let Some(value) = rest.remove("video.camera_quality") {
        let sizes = [
            CameraResolution::P480,
            CameraResolution::P720,
            CameraResolution::P1080,
        ];
        match pick(value, &sizes) {
            Some(size) => carry(
                "video.camera_quality",
                Outcome::Carried,
                CARRIED,
                Some(Box::new(move |all| all.video.camera_resolution = size)),
            ),
            None => carry(
                "video.camera_quality",
                Outcome::Dropped,
                unknown_choice,
                None,
            ),
        }
    }

    // --- Shortcuts: three rows each ---
    let shortcuts = [
        ("audio.ptt", HotkeyAction::PushToTalk),
        ("audio.mute", HotkeyAction::ToggleMute),
        ("audio.deafen", HotkeyAction::ToggleDeafen),
    ];
    for (prefix, action) in shortcuts {
        let key_name = format!("{prefix}_key");
        let rows = [
            rest.remove(key_name.as_str()),
            rest.remove(format!("{prefix}_key2").as_str()),
            rest.remove(format!("{prefix}_mods").as_str()),
        ];
        let [Some(main), second, modifiers] = rows else {
            // 1.x reads the other two only when the first is there.
            continue;
        };
        if !options.windows_hotkeys {
            carry(
                &key_name,
                Outcome::Dropped,
                "the shortcut is made of Windows key codes, which this system does not use",
                None,
            );
            continue;
        }
        let code = |value: Option<&str>| match value {
            None => Some(0),
            Some(value) => number(value)
                .filter(|code| code.fract() == 0.0 && (0.0..=255.0).contains(code))
                .map(|code| code as i64),
        };
        let chord = (|| {
            let main = windows_key(code(Some(main))?)?;
            let modifiers = Modifiers::from_bits(u8::try_from(code(modifiers)?).ok()?)?;
            // 1.x shows the second key before the main one.
            match code(second)? {
                0 => Chord::new(modifiers, &[main]),
                second => Chord::new(modifiers, &[windows_key(second)?, main]),
            }
        })();
        match chord {
            Some(chord) => carry(
                &key_name,
                Outcome::Carried,
                "carried over with its modifiers and second key, as Windows key codes",
                Some(Box::new(move |all| {
                    all.hotkeys.set(action, HotkeyBinding::Chord(chord.clone()));
                })),
            ),
            None => carry(
                &key_name,
                Outcome::Dropped,
                "it is not a key combination 1.x could have stored",
                None,
            ),
        }
    }

    // --- What has no counterpart ---
    let without_counterpart = [
        (
            "audio.normalize_target",
            "automatic gain has no target level in 2.0",
        ),
        (
            "net.compatibility_mode",
            "it configured the network library of 1.x, which 2.0 does not use",
        ),
        (
            "security.ticket_trust_epoch",
            "an internal marker of 1.x about resumption tickets",
        ),
    ];
    for (key, why) in without_counterpart {
        if rest.remove(key).is_some() {
            carry(key, Outcome::Dropped, why, None);
        }
    }
    let per_user = rest.keys().filter(|key| key.starts_with("user.")).count();
    rest.retain(|key, _| !key.starts_with("user."));
    for key in rest.keys() {
        // A key is a text of any content: show a bounded, clean form.
        let shown = clean_name(key, 80).unwrap_or_else(|| "?".to_owned());
        report.push(
            preference(&shown),
            Outcome::Dropped,
            "2.0 has no setting for it",
        );
    }
    if per_user > 0 {
        report.push(
            ImportItem::PerUserAudio,
            Outcome::Dropped,
            format!(
                "{per_user} values: 1.x keyed them by a user id of one server without naming \
                 the server, and 2.0 servers give members new ids"
            ),
        );
    }
}

/// The lines about what is dropped as a whole. The line about server trust
/// is always there.
fn report_dropped(conn: &Connection, import: &mut V1Import) -> Result<(), ImportError> {
    let count = |sql: &str| conn.query_row(sql, [], |row| row.get::<_, i64>(0));

    let mut pins = 0;
    if has_table(conn, "tofu_certs")? {
        pins += count("SELECT count(*) FROM tofu_certs")?;
    }
    if has_column(conn, "saved_servers", "fingerprint")? {
        pins += count("SELECT count(*) FROM saved_servers WHERE length(fingerprint) > 0")?;
    }
    import.report.push(
        ImportItem::ServerTrust,
        Outcome::Dropped,
        format!(
            "server trust is not migrated ({pins} pinned certificate fingerprints are left \
             behind): a 2.0 server has a new identity key. The first connection to each party \
             pins that key from a 2.0 join link, or shows the server's six words to confirm"
        ),
    );

    if has_column(conn, "saved_servers", "password")? {
        let passwords = count("SELECT count(*) FROM saved_servers WHERE length(password) > 0")?;
        if passwords > 0 {
            import.report.push(
                ImportItem::SavedPasswords,
                Outcome::Dropped,
                format!(
                    "{passwords} saved passwords: 2.0 does not store join passwords; once the \
                     identity is a member of a server, its key is enough"
                ),
            );
        }
    }
    if has_table(conn, "resumption_tickets")? {
        let tickets = count("SELECT count(*) FROM resumption_tickets")?;
        if tickets > 0 {
            import.report.push(
                ImportItem::ResumptionTickets,
                Outcome::Dropped,
                format!("{tickets} tickets: 2.0 does not resume sessions"),
            );
        }
    }
    if import.identity.is_some() {
        import.report.push(
            ImportItem::OldDatabase,
            Outcome::Remains,
            "the import does not change the 1.x file: it still holds the recovery phrase and \
             the key in plain text until it is deleted or its secrets are erased",
        );
    }
    Ok(())
}

// Every saved server that is read has room in the list of parties.
const _: () = assert!(MAX_V1_SERVERS <= MAX_PARTIES);
