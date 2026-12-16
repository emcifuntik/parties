//! Importing the data of a 1.x server into a new 2.0 server
//! (`docs/rust-rewrite/10-migration-plan.md` section 5,
//! `docs/rust-rewrite/05-permissions-and-roles.md` section 12).
//!
//! A 1.x server keeps a SQLite database and a directory of uploaded files.
//! [`plan`] reads both and says what an import would do; [`run`] does it,
//! into a data directory that is new. Both return a [`Report`]: the same
//! one, except that one of them says it was a dry run. This is the library
//! half of `parties-server import-v1`; the executable parses the command
//! line and the 1.x configuration file and prints the report.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`v1`] | What 1.x is: roles, permission bits, configuration, rows |
//! | `source` | Reading the 1.x database, read-only, in any of its shapes |
//! | `mapping` | The mapping, as pure functions; its documentation states the rules |
//! | `files` | The upload directory, the copy with its hash, the target directory |
//! | [`report`] | [`Report`]: counts, mappings, every repair and skip, what to do next |
//!
//! # What becomes what
//!
//! | 1.x | 2.0 |
//! |---|---|
//! | User with a 32-byte key | Member with the same key, the same name by the 2.0 rules, `joined_at` from `created_at`, `last_seen_at` from `last_login` |
//! | Role Owner (0), or a configured root fingerprint | The owner; when there are several, the one with the lowest id, and the others get "Admin" |
//! | Role Admin (1) | The generated role "Admin": `Administrator` |
//! | Role Moderator (2) | The generated role "Moderator", as a new 2.0 server has it |
//! | Role User (3), any other number | No role besides `@everyone`, as a new 2.0 server has it |
//! | Voice channel | Voice channel under the category "Voice channels", in 1.x order; `max_users`, or the server's `max_users_per_channel`, is its user limit |
//! | Text channel | Text channel under the category "Text channels", in 1.x order |
//! | `channel_permissions` without `JoinChannel` | `deny Connect` for the role in that channel ([`permissions_for`] has the whole table of bits) |
//! | Message that is not deleted | Message with the same author, text, pin and time; its id carries the time |
//! | Uploaded attachment whose file is there | Attachment with the name, the size of the file and its SHA-512; the file is copied |
//! | Server name, password, limits, retention | Runtime settings: see [`Report::settings`] |
//!
//! Everything else is in the report: under [`Report::notes`] when a row was
//! repaired or left out, under [`Report::not_imported`] when 1.x has
//! something 2.0 has no place for.
//!
//! # The target
//!
//! [`run`] writes two things into the target directory, which must not
//! exist or must be empty: `parties.db`, the database, and one file per
//! attachment at the path [`Options::file_path`] gives. The database is
//! written in one transaction through [`crate::Storage`], so it holds the
//! whole import or nothing; each file is copied, and synced, before that
//! transaction commits.
//!
//! When an import fails, for whatever reason, the target is as it was
//! before: a directory the import created is removed, a directory that was
//! empty is empty again. Should that removal fail too, the error is
//! [`ImportError::NotCleanedUp`] and names the directory to delete by hand.
//! The 1.x data is never written to, whatever happens.
//!
//! # Bounds
//!
//! The chat is streamed: [`MESSAGE_BATCH`] messages at a time are mapped,
//! their files copied through a buffer of 64 KiB, their rows written. What
//! is held in memory for the whole import is what a server holds anyway:
//! members, channels and roles. The report lists at most
//! [`report::MAX_NOTES`] repairs and skips and counts the rest.
//!
//! # Example
//!
//! ```no_run
//! use parties_perm::Timestamp;
//! use parties_server::import_v1::{self, Options, Source, v1};
//!
//! let source = Source {
//!     database: "old/parties.db".into(),
//!     files: "old/files".into(),
//!     // What the executable read from the 1.x `server.toml`.
//!     config: v1::Config { server_name: "The Den".to_owned(), ..v1::Config::default() },
//! };
//! let now = Timestamp(1_790_000_000_000);
//! // The dry run: nothing is written.
//! println!("{}", import_v1::plan(&source, now)?);
//! // The import.
//! let report = import_v1::run(&source, "new-data".as_ref(), Options::new(now))?;
//! assert!(!report.dry_run);
//! # Ok::<(), import_v1::ImportError>(())
//! ```

mod files;
mod mapping;
pub mod report;
mod source;
pub mod v1;

use std::io;
use std::path::{Path, PathBuf};

use parties_identity::handshake::{PasswordKdfParams, PasswordKey};
use parties_perm::{Timestamp, UserId};
use parties_proto::ids::AttachmentId;
use parties_proto::limits::UPLOAD_TOKEN_LEN;
use parties_proto::text;
use thiserror::Error;

pub use self::mapping::{
    GENERAL_CHANNEL, TEXT_CATEGORY, UNKNOWN_MEDIA_TYPE, VOICE_CATEGORY, permissions_for,
};
pub use self::report::Report;

use self::files::{Target, Uploads, copy_hashed, is_plain_relative};
use self::mapping::{ChatContext, MessageClock, PlannedMessage, Structure};
use self::report::{ItemKind, Reason, ShapeNote};
use self::source::{ChatItem, Database};
use crate::model::{PendingUpload, RoleState};
use crate::settings::JoinPassword;
use crate::storage::{Mentions, NewMessage, Storage, StorageError, Tx};

/// How many messages of the 1.x database are mapped, copied and written
/// before the next ones are read.
pub const MESSAGE_BATCH: usize = 256;

/// The length of the salt of the join password, in bytes.
const PASSWORD_SALT_LEN: usize = 16;

/// Why an import, or a dry run, could not be carried out. An error never
/// means that part of an import stayed behind, except
/// [`ImportError::NotCleanedUp`], which says where.
#[derive(Debug, Error)]
pub enum ImportError {
    /// The path of the 1.x database is not UTF-8, which SQLite needs in
    /// order to open a file without ever writing next to it.
    #[error("the path {0} is not valid UTF-8 and cannot be opened read-only")]
    SourcePath(PathBuf),
    /// The 1.x database has a write-ahead log or a journal that is not
    /// empty: the 1.x server is running, or it did not shut down cleanly.
    #[error(
        "{journal} is not empty: the 1.x server is running or was not shut down cleanly. Stop it, \
         or start and stop it once, so that the database file is complete; the import does not \
         write to the 1.x data, not even to finish that"
    )]
    SourceBusy {
        /// The log or journal file.
        journal: PathBuf,
    },
    /// The 1.x database cannot be opened.
    #[error("the 1.x database {path} cannot be opened: {source}")]
    SourceOpen {
        /// The database file.
        path: PathBuf,
        /// What SQLite said.
        source: rusqlite::Error,
    },
    /// The file is a database, but it has none of the tables of a 1.x
    /// server.
    #[error("{0} has none of the tables of a Parties 1.x server")]
    NotAV1Database(PathBuf),
    /// Reading the 1.x database failed.
    #[error("reading the 1.x database failed: {0}")]
    SourceRead(rusqlite::Error),
    /// The target exists and is not an empty directory. It was not touched.
    #[error("the target {0} exists and is not an empty directory; nothing was written")]
    TargetNotEmpty(PathBuf),
    /// A file or a directory could not be read or written.
    #[error("could not {action} {path}: {source}")]
    Io {
        /// What was tried.
        action: &'static str,
        /// On which file or directory.
        path: PathBuf,
        /// What the operating system said.
        source: io::Error,
    },
    /// [`Options::file_path`] returned a path that is not a plain relative
    /// one.
    #[error("the file layout gave {0}, which is not a relative path inside the data directory")]
    FilePath(PathBuf),
    /// The key of the join password could not be derived.
    #[error("the key of the join password could not be derived: {0}")]
    Password(String),
    /// The 2.0 database could not be written.
    #[error(transparent)]
    Storage(#[from] StorageError),
    /// The database that was written does not pass SQLite's checks.
    #[error("the imported database does not pass its consistency check")]
    Inconsistent,
    /// The import failed and what it had written could not be removed.
    #[error(
        "{cause}; what the import had written could not be removed ({cleanup}): delete {left} \
         before importing again"
    )]
    NotCleanedUp {
        /// Why the import failed.
        cause: Box<Self>,
        /// The directory that holds a part of an import.
        left: PathBuf,
        /// Why it could not be removed.
        cleanup: io::Error,
    },
}

/// Where the data of a 1.x server is, and how the server was configured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// The database file: `[database] path` of the 1.x `server.toml`,
    /// `parties.db` by default.
    pub database: PathBuf,
    /// The upload directory: `[chat] file_storage_path`, `files` by
    /// default. Every path of the database is resolved inside it.
    pub files: PathBuf,
    /// The settings the 1.x server ran with.
    pub config: v1::Config,
}

/// What one batch of the chat held, for a progress display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// How many 1.x messages were read for this batch: at most
    /// [`MESSAGE_BATCH`].
    pub read: usize,
    /// How many of them are imported.
    pub messages: usize,
    /// How many attachments they have.
    pub attachments: usize,
}

/// Where the file of an attachment goes: where the server's file store
/// looks for it ([`crate::net::files::attachment_path_in_data_dir`]).
#[must_use]
pub fn default_file_path(attachment: AttachmentId) -> PathBuf {
    crate::net::files::attachment_path_in_data_dir(attachment)
}

/// How an import is carried out.
pub struct Options<'a> {
    /// The import time, in milliseconds since the Unix epoch. No time of
    /// the imported server lies after it. Give [`plan`] the same instant
    /// and it gives the same report.
    pub now: Timestamp,
    /// The Argon2id parameters of the join password, salt included. `None`
    /// for the recommended ones with a random salt.
    pub password_kdf: Option<PasswordKdfParams>,
    /// Where the file of an attachment goes, relative to the data
    /// directory. It must be where the file store of the server looks for
    /// it; [`default_file_path`] unless the executable knows better.
    pub file_path: fn(AttachmentId) -> PathBuf,
    /// Called after each batch of the chat.
    pub progress: Option<&'a mut dyn FnMut(Progress)>,
}

impl Options<'_> {
    /// The defaults, for an import at `now`.
    #[must_use]
    pub fn new(now: Timestamp) -> Self {
        Self {
            now,
            password_kdf: None,
            file_path: default_file_path,
            progress: None,
        }
    }
}

impl core::fmt::Debug for Options<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Options")
            .field("now", &self.now)
            .field("password_kdf", &self.password_kdf)
            .finish_non_exhaustive()
    }
}

/// What takes the result of the mapping: nothing, for a dry run, or the
/// target.
trait Sink {
    fn structure(&mut self, structure: &Structure) -> Result<(), ImportError>;
    fn messages(&mut self, messages: &[PlannedMessage]) -> Result<(), ImportError>;
}

struct DryRun;

impl Sink for DryRun {
    fn structure(&mut self, _: &Structure) -> Result<(), ImportError> {
        Ok(())
    }

    fn messages(&mut self, _: &[PlannedMessage]) -> Result<(), ImportError> {
        Ok(())
    }
}

/// Writes into the transaction of the import and copies the files.
struct Writer<'a, 'tx> {
    tx: &'a Tx<'tx>,
    uploads: &'a Uploads,
    target: &'a Path,
    file_path: fn(AttachmentId) -> PathBuf,
    password: Option<JoinPassword>,
}

impl Sink for Writer<'_, '_> {
    fn structure(&mut self, structure: &Structure) -> Result<(), ImportError> {
        let mut settings = structure.settings.clone();
        settings.join_password = self.password.take();
        self.tx.put_settings(&settings)?;
        self.tx.put_owner(structure.owner)?;
        let roles: Vec<&RoleState> = structure.roles.iter().collect();
        self.tx.put_roles(&roles)?;
        // A category comes before the channels in it.
        for channel in &structure.channels {
            self.tx.put_channel(channel)?;
        }
        for member in &structure.members {
            self.tx.put_member(member)?;
        }
        Ok(())
    }

    fn messages(&mut self, messages: &[PlannedMessage]) -> Result<(), ImportError> {
        let mentions = Mentions::default();
        for message in messages {
            let mut attached = Vec::with_capacity(message.attachments.len());
            for attachment in &message.attachments {
                let relative = (self.file_path)(attachment.id);
                if !is_plain_relative(&relative) {
                    return Err(ImportError::FilePath(relative));
                }
                let (size, sha512, head) = copy_hashed(
                    &self.uploads.path(&attachment.path),
                    &self.target.join(relative),
                )?;
                // The media type from the content, as for a 2.0 upload;
                // what 1.x claimed only where the content names nothing.
                let sniffed = crate::net::files::sniff_media_type(&head);
                let media_type = if sniffed == UNKNOWN_MEDIA_TYPE {
                    attachment.media_type.clone()
                } else {
                    sniffed.to_owned()
                };
                // A finished upload, which the message then takes.
                self.tx.put_upload(&PendingUpload {
                    id: attachment.id,
                    channel: message.channel,
                    uploader: message.author.unwrap_or(UserId(0)),
                    name: attachment.name.clone(),
                    size,
                    media_type,
                    sha512,
                    width: 0,
                    height: 0,
                    token: [0; UPLOAD_TOKEN_LEN],
                    complete: true,
                    created_at: message.at,
                    touched_at: message.at,
                })?;
                attached.push(attachment.id);
            }
            self.tx.insert_message(&NewMessage {
                id: message.id,
                channel: message.channel,
                author: message.author,
                text: &message.text,
                reply_to: None,
                mentions: &mentions,
                attachments: &attached,
                system: None,
            })?;
            if message.pinned {
                self.tx.set_pinned(message.id, true)?;
            }
        }
        Ok(())
    }
}

/// Reads, maps and hands on: the part a dry run and an import share.
fn import(
    source: &Source,
    database: &Database,
    uploads: &Uploads,
    now: Timestamp,
    sink: &mut dyn Sink,
    mut progress: Option<&mut dyn FnMut(Progress)>,
) -> Result<Report, ImportError> {
    let mut report = Report::default();
    database.describe(&mut report);
    if !uploads.exists() {
        report.shape.push(ShapeNote::NoUploadDirectory);
    }

    let rows = database.rows(&mut report)?;
    let structure = mapping::structure(&rows, &source.config, now, &mut report);
    drop(rows);
    sink.structure(&structure)?;

    let context = ChatContext {
        text_channels: structure.text_channels,
        users: structure.users,
        pin_floor: database.pin_floors()?,
        taken: structure.taken,
        now,
    };
    let mut clock = MessageClock::default();
    let mut batch: Vec<PlannedMessage> = Vec::with_capacity(MESSAGE_BATCH);
    let mut read = 0usize;
    let mut flush = |batch: &mut Vec<PlannedMessage>,
                     read: &mut usize,
                     sink: &mut dyn Sink|
     -> Result<(), ImportError> {
        sink.messages(batch)?;
        if let Some(progress) = &mut progress {
            progress(Progress {
                read: *read,
                messages: batch.len(),
                attachments: batch.iter().map(|message| message.attachments.len()).sum(),
            });
        }
        batch.clear();
        *read = 0;
        Ok(())
    };
    database.chat(&mut |item| {
        match item {
            ChatItem::Message(message, attachments) => {
                read += 1;
                if let Some(draft) =
                    mapping::draft_message(&message, &attachments, &context, &mut report)
                {
                    let found = draft
                        .attachments
                        .iter()
                        .map(|attachment| uploads.find(&attachment.path))
                        .collect::<Result<Vec<_>, _>>()?;
                    batch.extend(mapping::finish_message(
                        draft,
                        found,
                        &context,
                        &mut clock,
                        &mut report,
                    ));
                }
                if read >= MESSAGE_BATCH {
                    flush(&mut batch, &mut read, sink)?;
                }
            }
            ChatItem::Orphan(attachment) => {
                report.count_read(ItemKind::Attachment);
                report.count_skipped(
                    ItemKind::Attachment,
                    attachment.id,
                    Reason::MessageNotImported,
                );
            }
            ChatItem::Excess(attachment) => {
                report.count_read(ItemKind::Attachment);
                report.count_skipped(
                    ItemKind::Attachment,
                    attachment.id,
                    Reason::TooManyAttachments,
                );
            }
            ChatItem::Unreadable(kind) => source::count_unreadable(&mut report, kind),
        }
        Ok(())
    })?;
    if read > 0 {
        flush(&mut batch, &mut read, sink)?;
    }

    describe_rest(source, database.meta_rows()?, &mut report);
    Ok(report)
}

/// Whether 2.0 clients, which put a typed password into Unicode normal
/// form C, derive the same key from the 1.x password as the import does
/// from its bytes.
fn password_is_normal(password: &str) -> bool {
    password.is_ascii() || text::description(password).is_ok_and(|normal| normal == password)
}

/// The two closing lists of the report: what has no place in 2.0, and what
/// the operator does next.
fn describe_rest(source: &Source, meta_rows: u64, report: &mut Report) {
    let mut not_imported: Vec<String> = [
        "messages deleted in 1.x, which were only marked, and their files",
        "attachments that were announced and never uploaded",
        "messages.sender_name, the name a sender had when they wrote: 2.0 shows the current name \
         of the author",
        "users.fingerprint: 2.0 computes it from the key",
        "the bits of channel_permissions other than JoinChannel: 1.x never looked at them in a \
         channel",
        "the 1.x full-text index: 2.0 builds its own while the messages are written",
        "[identity] root_fingerprints: used here once, to find the owner by the fingerprint of \
         each user's key; a 2.0 host names the owner by key, with `[owner] key` in server.toml",
        "[voice] default_bitrate: 2.0 has no server-wide voice bitrate",
        "[server] listen_ip and port, [tls] cert_file and key_file, [logging] level, \
         [auth] allow_legacy_auth: a 2.0 host sets its own in server.toml, and a 2.0 server has \
         an identity key in place of the 1.x certificate",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    if source.config.chat.file_retention != "ring" {
        not_imported.push(
            "[chat] max_total_file_storage: 1.x only used it with file_retention = \"ring\""
                .to_owned(),
        );
    }
    if meta_rows > 0 {
        not_imported.push(format!(
            "server_meta: {meta_rows} rows; 1.x never read or wrote this table"
        ));
    }
    report.not_imported = not_imported;

    let mut steps = vec![
        "Point `[storage] data_dir` of the 2.0 server.toml at the target directory and start the \
         server. It creates its identity key there at its first start."
            .to_owned(),
        "Send every member a 2.0 join link. A 2.0 server has a new identity key, and the link \
         pins it; the certificate their 1.x client trusted is not used any more. Members keep \
         their identity: the same recovery phrase gives the same key, and the server knows them \
         by it, with their role and their messages."
            .to_owned(),
    ];
    steps.push(match &report.owner {
        Some(owner) => format!(
            "The owner is \"{}\"; the claim of ownership is skipped. Leave `[owner] key` out of \
             server.toml, or set it to that member's key: a key set there that belongs to \
             someone else makes that account the owner instead.",
            owner.name
        ),
        None => "No owner was imported. Set `[owner] key` in server.toml to the key of the \
                 member who is to own the server, or claim ownership at the first start."
            .to_owned(),
    });
    if source.config.server_password.is_empty() {
        steps.push(
            "The join policy is \"open\", as a 1.x server without a password was: anyone who \
             connects becomes a member. Change it in the server settings if that is not wanted."
                .to_owned(),
        );
    } else if password_is_normal(&source.config.server_password) {
        steps.push(
            "The join policy is \"password\", with the 1.x password. Members who were imported \
             do not need it."
                .to_owned(),
        );
    } else {
        steps.push(
            "The join policy is \"password\", but the 1.x password holds characters that 2.0 \
             clients write in another form than it is stored in, so typing it may not work. Set \
             the password again from a 2.0 client."
                .to_owned(),
        );
    }
    steps.push(
        "Review the roles. The 2.0 role \"Moderator\" may do more than a 1.x Moderator could \
         (remove and time out members, change nicknames, move members, read the audit log), and \
         pinning a message, which anyone could do in 1.x, now needs `PinMessages`."
            .to_owned(),
    );
    steps.push(
        "The media type of an attachment is detected from its content, as for a 2.0 upload; \
         where the content names no type, it keeps the one its uploader claimed in 1.x."
            .to_owned(),
    );
    steps.push(
        "Keep the 1.x data until the new server has been checked. The import did not change it."
            .to_owned(),
    );
    report.next_steps = steps;
}

/// The dry run: reads the 1.x data, maps it and checks that every file is
/// there, and writes nothing, not next to the 1.x database either.
///
/// `now` is the import time: see [`Options::now`].
///
/// # Errors
///
/// An [`ImportError`] when the 1.x database cannot be opened or read, or a
/// file that is there cannot be opened. What is merely unexpected in the
/// data is in the report.
pub fn plan(source: &Source, now: Timestamp) -> Result<Report, ImportError> {
    let database = Database::open(&source.database)?;
    let uploads = Uploads::open(&source.files)?;
    let mut report = import(source, &database, &uploads, now, &mut DryRun, None)?;
    report.dry_run = true;
    Ok(report)
}

/// The join password of the imported server: the Argon2id key of the 1.x
/// password.
fn join_password(
    password: &str,
    params: Option<PasswordKdfParams>,
) -> Result<JoinPassword, ImportError> {
    let params = match params {
        Some(params) => params,
        None => {
            let mut salt = [0u8; PASSWORD_SALT_LEN];
            getrandom::fill(&mut salt).map_err(|error| ImportError::Password(error.to_string()))?;
            PasswordKdfParams::recommended(&salt)
                .map_err(|error| ImportError::Password(error.to_string()))?
        }
    };
    let key = PasswordKey::derive(password, &params)
        .map_err(|error| ImportError::Password(error.to_string()))?;
    Ok(JoinPassword::new(params, *key.expose()))
}

/// Writes the import into `target`, which exists and is empty.
fn write(
    source: &Source,
    database: &Database,
    uploads: &Uploads,
    target: &Path,
    password: Option<JoinPassword>,
    options: Options<'_>,
) -> Result<Report, ImportError> {
    let mut storage = Storage::open(&target.join(files::DATABASE_FILE))?;
    storage.migrate()?;
    // The storage rolls a transaction back when its closure fails with an
    // error of its own. A failure that is not the storage's is kept here,
    // and the transaction is given an error only to make it roll back.
    let mut failure = None;
    let written = storage.write(|tx| {
        let mut writer = Writer {
            tx,
            uploads,
            target,
            file_path: options.file_path,
            password,
        };
        match import(
            source,
            database,
            uploads,
            options.now,
            &mut writer,
            options.progress,
        ) {
            Ok(report) => Ok(report),
            Err(ImportError::Storage(error)) => Err(error),
            Err(other) => {
                failure = Some(other);
                Err(StorageError::Sqlite(rusqlite::Error::QueryReturnedNoRows))
            }
        }
    });
    if let Some(failure) = failure {
        return Err(failure);
    }
    let report = written?;
    if !storage.is_consistent()? {
        return Err(ImportError::Inconsistent);
    }
    storage.check_search_index()?;
    Ok(report)
}

/// The import: reads the 1.x data and writes a new 2.0 data directory at
/// `target`, which must not exist or must be an empty directory; its
/// parent must exist. See the module documentation for what is written and
/// for what a failure leaves.
///
/// # Errors
///
/// [`ImportError::TargetNotEmpty`] before anything is touched; otherwise
/// as [`plan`], or because the target could not be written. After an
/// error the target is as it was, unless the error is
/// [`ImportError::NotCleanedUp`].
pub fn run(source: &Source, target: &Path, options: Options<'_>) -> Result<Report, ImportError> {
    Target::check(target)?;
    let database = Database::open(&source.database)?;
    let uploads = Uploads::open(&source.files)?;
    let password = if source.config.server_password.is_empty() {
        None
    } else {
        Some(join_password(
            &source.config.server_password,
            options.password_kdf.clone(),
        )?)
    };
    let target = Target::prepare(target)?;
    // The database is closed when `write` returns, which a directory that
    // is to be removed needs.
    match write(
        source,
        &database,
        &uploads,
        target.root(),
        password,
        options,
    ) {
        Ok(report) => Ok(report),
        Err(cause) => match target.remove() {
            Ok(()) => Err(cause),
            Err(cleanup) => Err(ImportError::NotCleanedUp {
                cause: Box::new(cause),
                left: target.root().to_path_buf(),
                cleanup,
            }),
        },
    }
}
