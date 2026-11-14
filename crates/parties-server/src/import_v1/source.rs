//! Reading a 1.x database, without changing a byte of it.
//!
//! The database is opened read-only and immutable: SQLite then takes no
//! lock, creates no `-wal` or `-shm` file next to it and never writes a
//! page, which also means that it cannot replay a write-ahead log. A
//! database whose log still holds something (the 1.x server is running, or
//! it was killed) is therefore refused, with the name of the file that
//! says so, instead of being read without its newest rows.
//!
//! The C++ migrations are never run. 1.x upgraded a database in place with
//! `CREATE TABLE IF NOT EXISTS`, so an older database simply lacks tables
//! (the chat, added in March 2026) or has other columns (accounts with
//! passwords before key identities; the bot columns of the plugin API).
//! The reader looks at which tables and columns exist and reads a missing
//! column as `NULL`; what that means for a row is the mapping's decision.
//!
//! SQLite stores any type in any column. A cell is read as what it is
//! asked for when it can be taken for that, the way the C++ accessors do:
//! a text as an integer never, a blob as a text with the bytes that are not
//! UTF-8 replaced. A row is never a reason to stop.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags, Row};

use super::ImportError;
use super::mapping::{PINS_KEPT, Rows};
use super::report::{ItemKind, Reason, Report, ShapeNote};
use super::v1::{self, ChannelTable};

/// How many attachments of one message are read. The 1.x wire format
/// counts them in one byte.
pub(crate) const MAX_V1_ATTACHMENTS_PER_MESSAGE: usize = 255;

/// The tables the current 1.x creates, with the columns it reads.
const SCHEMA: &[(&str, &[&str])] = &[
    (
        "users",
        &[
            "id",
            "public_key",
            "display_name",
            "fingerprint",
            "role",
            "created_at",
            "last_login",
        ],
    ),
    (
        "channels",
        &["id", "name", "max_users", "sort_order", "created_at"],
    ),
    ("channel_permissions", &["channel_id", "role", "permission"]),
    ("server_meta", &["key", "value"]),
    ("text_channels", &["id", "name", "sort_order", "created_at"]),
    (
        "messages",
        &[
            "id",
            "channel_id",
            "sender_id",
            "sender_name",
            "text",
            "pinned",
            "created_at",
            "deleted",
        ],
    ),
    (
        "file_attachments",
        &[
            "id",
            "message_id",
            "file_name",
            "file_size",
            "mime_type",
            "disk_path",
            "uploaded",
            "created_at",
        ],
    ),
];

/// The table whose absence has a note of its own: see
/// [`ShapeNote::GeneralCreated`].
const TEXT_CHANNELS: &str = "text_channels";

/// One row of the chat, in the order the reader finds them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ChatItem {
    /// A message with its attachments, in the order of their ids.
    Message(v1::Message, Vec<v1::Attachment>),
    /// An attachment whose message does not exist.
    Orphan(v1::Attachment),
    /// An attachment of a message that already has
    /// [`MAX_V1_ATTACHMENTS_PER_MESSAGE`].
    Excess(v1::Attachment),
    /// A row without an integer id.
    Unreadable(ItemKind),
}

/// The file SQLite opens for `path`, read-only and immutable, as a URI.
/// `None` when the path is not UTF-8, which a URI cannot carry.
fn immutable_uri(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    // SQLite wants `/` on every platform, and a `/` before a drive letter.
    let text = if cfg!(windows) {
        let text = text.replace('\\', "/");
        match text.strip_prefix("//?/") {
            // A verbatim path to a drive: `\\?\C:\...`.
            Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_owned(),
            _ => text,
        }
    } else {
        text.to_owned()
    };
    let mut uri = String::from("file:");
    if cfg!(windows) && text.as_bytes().get(1) == Some(&b':') {
        uri.push('/');
    } else if text.starts_with("//") {
        // A network path: an empty authority before it.
        uri.push_str("//");
    }
    for character in text.chars() {
        match character {
            '%' => uri.push_str("%25"),
            '?' => uri.push_str("%3f"),
            '#' => uri.push_str("%23"),
            character => uri.push(character),
        }
    }
    uri.push_str("?mode=ro&immutable=1");
    Some(uri)
}

/// `path` with `suffix` appended to its file name.
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// The cells of one row.
struct Cells<'row> {
    row: &'row Row<'row>,
    /// A text held bytes that are not UTF-8.
    not_utf8: bool,
}

impl<'row> Cells<'row> {
    const fn new(row: &'row Row<'row>) -> Self {
        Self {
            row,
            not_utf8: false,
        }
    }

    fn cell(&self, index: usize) -> ValueRef<'row> {
        self.row.get_ref(index).unwrap_or(ValueRef::Null)
    }

    fn integer(&self, index: usize) -> Option<i64> {
        match self.cell(index) {
            ValueRef::Integer(value) => Some(value),
            _ => None,
        }
    }

    fn flag(&self, index: usize) -> bool {
        self.integer(index).is_some_and(|value| value != 0)
    }

    fn text(&mut self, index: usize) -> Option<String> {
        match self.cell(index) {
            ValueRef::Null => None,
            ValueRef::Integer(value) => Some(value.to_string()),
            ValueRef::Real(value) => Some(value.to_string()),
            ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
                let text = String::from_utf8_lossy(bytes);
                if matches!(text, std::borrow::Cow::Owned(_)) {
                    self.not_utf8 = true;
                }
                Some(text.into_owned())
            }
        }
    }

    fn blob(&self, index: usize) -> Option<Vec<u8>> {
        match self.cell(index) {
            ValueRef::Text(bytes) | ValueRef::Blob(bytes) => Some(bytes.to_vec()),
            _ => None,
        }
    }
}

/// A 1.x database, open for reading.
#[derive(Debug)]
pub(crate) struct Database {
    connection: Connection,
    /// The tables there are, with their columns, in lower case.
    tables: BTreeMap<String, Vec<String>>,
}

impl Database {
    /// Opens the database file at `path`.
    pub(crate) fn open(path: &Path) -> Result<Self, ImportError> {
        // What the log holds is not in the file yet, and reading it would
        // mean writing next to the file.
        for suffix in ["-wal", "-journal"] {
            let journal = sibling(path, suffix);
            if std::fs::metadata(&journal).is_ok_and(|metadata| metadata.len() > 0) {
                return Err(ImportError::SourceBusy { journal });
            }
        }
        let uri = immutable_uri(path).ok_or_else(|| ImportError::SourcePath(path.to_path_buf()))?;
        let open = |uri: &str| -> Result<Self, rusqlite::Error> {
            let connection = Connection::open_with_flags(
                uri,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
            )?;
            connection.pragma_update(None, "query_only", true)?;
            let mut tables = BTreeMap::new();
            let names: Vec<String> = connection
                .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            for name in names {
                let columns: Vec<String> = connection
                    .prepare("SELECT name FROM pragma_table_info(?1)")?
                    .query_map([&name], |row| row.get::<_, String>(0))?
                    .map(|column| column.map(|column| column.to_lowercase()))
                    .collect::<Result<_, _>>()?;
                tables.insert(name.to_lowercase(), columns);
            }
            Ok(Self { connection, tables })
        };
        let database = open(&uri).map_err(|source| ImportError::SourceOpen {
            path: path.to_path_buf(),
            source,
        })?;
        if !SCHEMA
            .iter()
            .any(|(table, _)| database.tables.contains_key(*table))
        {
            return Err(ImportError::NotAV1Database(path.to_path_buf()));
        }
        Ok(database)
    }

    fn has(&self, table: &str, column: &str) -> bool {
        self.tables
            .get(table)
            .is_some_and(|columns| columns.iter().any(|name| name == column))
    }

    /// Says how the database differs from one the current 1.x made.
    pub(crate) fn describe(&self, report: &mut Report) {
        for (table, columns) in SCHEMA {
            let Some(found) = self.tables.get(*table) else {
                if *table != TEXT_CHANNELS {
                    report.shape.push(ShapeNote::MissingTable(table));
                }
                continue;
            };
            for column in *columns {
                if !found.iter().any(|name| name == column) {
                    report
                        .shape
                        .push(ShapeNote::MissingColumn { table, column });
                }
            }
            for column in found {
                if !columns.contains(&column.as_str()) {
                    report.shape.push(ShapeNote::UnknownColumn {
                        table,
                        column: column.clone(),
                    });
                }
            }
        }
        for table in self.tables.keys() {
            let known = SCHEMA.iter().any(|(name, _)| name == table);
            // SQLite's own tables and the tables of the full-text index.
            let internal = table.starts_with("sqlite_") || table.starts_with("messages_fts");
            if !known && !internal {
                report.shape.push(ShapeNote::UnknownTable(table.clone()));
            }
        }
    }

    /// A `SELECT` of `columns` and then of the expression `last` from
    /// `table`, with `NULL` for each column the table does not have.
    fn select(&self, table: &str, columns: &[&str], last: Option<&str>) -> String {
        let list: Vec<String> = columns
            .iter()
            .map(|column| {
                if self.has(table, column) {
                    format!("\"{column}\"")
                } else {
                    "NULL".to_owned()
                }
            })
            .chain(last.map(str::to_owned))
            .collect();
        format!("SELECT {} FROM \"{table}\"", list.join(", "))
    }

    /// The order of a query: by the columns of `by` that exist.
    fn order(&self, table: &str, by: &[&str]) -> String {
        let columns: Vec<String> = by
            .iter()
            .filter(|column| self.has(table, column))
            .map(|column| format!("\"{column}\""))
            .collect();
        if columns.is_empty() {
            String::new()
        } else {
            format!(" ORDER BY {}", columns.join(", "))
        }
    }

    /// Reads every row of a table that exists; nothing for one that does
    /// not. `read` returns `None` for a row without an integer id.
    fn table<T>(
        &self,
        table: &str,
        columns: &[&str],
        order: &[&str],
        mut read: impl FnMut(&mut Cells<'_>) -> Option<T>,
        mut unreadable: impl FnMut(),
    ) -> Result<Vec<T>, rusqlite::Error> {
        let mut found = Vec::new();
        if !self.tables.contains_key(table) {
            return Ok(found);
        }
        let sql = self.select(table, columns, None) + &self.order(table, order);
        let mut statement = self.connection.prepare(&sql)?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            match read(&mut Cells::new(row)) {
                Some(value) => found.push(value),
                None => unreadable(),
            }
        }
        Ok(found)
    }

    fn channels(
        &self,
        table: ChannelTable,
        report: &mut Report,
    ) -> Result<Vec<v1::Channel>, rusqlite::Error> {
        let (name, kind) = match table {
            ChannelTable::Voice => ("channels", ItemKind::VoiceChannel),
            ChannelTable::Text => (TEXT_CHANNELS, ItemKind::TextChannel),
        };
        self.table(
            name,
            &["id", "name", "max_users", "sort_order", "created_at"],
            &["sort_order", "id"],
            |cells| {
                Some(v1::Channel {
                    table,
                    id: cells.integer(0)?,
                    name: cells.text(1).unwrap_or_default(),
                    max_users: cells.integer(2).unwrap_or(0),
                    sort_order: cells.integer(3).unwrap_or(0),
                    created_at: cells.text(4),
                    not_utf8: cells.not_utf8,
                })
            },
            || count_unreadable(report, kind),
        )
    }

    /// Reads everything but the chat. These tables are small: a 1.x server
    /// holds its users and channels in memory too.
    pub(crate) fn rows(&self, report: &mut Report) -> Result<Rows, ImportError> {
        let mut read = || -> Result<Rows, rusqlite::Error> {
            let mut unreadable_users = 0u32;
            let users = self.table(
                "users",
                &[
                    "id",
                    "public_key",
                    "display_name",
                    "fingerprint",
                    "role",
                    "created_at",
                    "last_login",
                    "is_bot",
                ],
                &["id"],
                |cells| {
                    Some(v1::User {
                        id: cells.integer(0)?,
                        public_key: cells.blob(1),
                        display_name: cells.text(2).unwrap_or_default(),
                        fingerprint: cells.text(3).unwrap_or_default(),
                        role: cells.integer(4),
                        created_at: cells.text(5),
                        last_login: cells.text(6),
                        is_bot: cells.flag(7),
                        not_utf8: cells.not_utf8,
                    })
                },
                || unreadable_users += 1,
            )?;
            let mut unreadable_permissions = 0u32;
            let permissions = self.table(
                "channel_permissions",
                &["channel_id", "role", "permission"],
                &["channel_id", "role"],
                |cells| {
                    Some(v1::ChannelPermission {
                        channel_id: cells.integer(0)?,
                        role: cells.integer(1)?,
                        permission: cells.integer(2)?,
                    })
                },
                || unreadable_permissions += 1,
            )?;
            for _ in 0..unreadable_users {
                count_unreadable(report, ItemKind::User);
            }
            for _ in 0..unreadable_permissions {
                count_unreadable(report, ItemKind::ChannelPermission);
            }
            Ok(Rows {
                users,
                voice_channels: self.channels(ChannelTable::Voice, report)?,
                text_channels: if self.tables.contains_key(TEXT_CHANNELS) {
                    Some(self.channels(ChannelTable::Text, report)?)
                } else {
                    None
                },
                permissions,
            })
        };
        read().map_err(ImportError::SourceRead)
    }

    /// How many rows `server_meta` has. 1.x never wrote or read one.
    pub(crate) fn meta_rows(&self) -> Result<u64, ImportError> {
        if !self.tables.contains_key("server_meta") {
            return Ok(0);
        }
        let count: i64 = self
            .connection
            .query_row("SELECT COUNT(*) FROM server_meta", [], |row| row.get(0))
            .map_err(ImportError::SourceRead)?;
        Ok(count.cast_unsigned())
    }

    /// For each text channel with more than [`PINS_KEPT`] pinned messages:
    /// the id of the oldest of the newest [`PINS_KEPT`].
    pub(crate) fn pin_floors(&self) -> Result<HashMap<i64, i64>, ImportError> {
        let mut floors = HashMap::new();
        if !["id", "channel_id", "pinned"]
            .iter()
            .all(|column| self.has("messages", column))
        {
            return Ok(floors);
        }
        let live = if self.has("messages", "deleted") {
            " AND COALESCE(deleted, 0) = 0"
        } else {
            ""
        };
        let sql = format!(
            "SELECT channel_id, id FROM messages WHERE pinned <> 0{live} \
             ORDER BY channel_id, id DESC"
        );
        let mut read = || -> Result<(), rusqlite::Error> {
            let mut statement = self.connection.prepare(&sql)?;
            let mut rows = statement.query([])?;
            // The channel being counted, how many of its pins went by, and
            // the id of the last one that stays.
            let mut current: Option<(i64, usize, i64)> = None;
            while let Some(row) = rows.next()? {
                let cells = Cells::new(row);
                let (Some(channel), Some(id)) = (cells.integer(0), cells.integer(1)) else {
                    continue;
                };
                match &mut current {
                    Some((counted, seen, last_kept)) if *counted == channel => {
                        *seen += 1;
                        if *seen <= PINS_KEPT {
                            *last_kept = id;
                        } else {
                            floors.insert(channel, *last_kept);
                        }
                    }
                    _ => current = Some((channel, 1, id)),
                }
            }
            Ok(())
        };
        read().map_err(ImportError::SourceRead)?;
        Ok(floors)
    }

    /// Reads the chat: every message in the order of its id, each with its
    /// attachments, and the attachments that belong to no message. One
    /// message and its attachments are in memory at a time.
    pub(crate) fn chat(
        &self,
        sink: &mut dyn FnMut(ChatItem) -> Result<(), ImportError>,
    ) -> Result<(), ImportError> {
        const ATTACHMENT_COLUMNS: [&str; 7] = [
            "id",
            "message_id",
            "file_name",
            "file_size",
            "mime_type",
            "disk_path",
            "uploaded",
        ];
        let read_attachment = |row: &Row<'_>| -> Option<v1::Attachment> {
            let mut cells = Cells::new(row);
            Some(v1::Attachment {
                id: cells.integer(0)?,
                message_id: cells.integer(1),
                file_name: cells.text(2).unwrap_or_default(),
                file_size: cells.integer(3),
                mime_type: cells.text(4).unwrap_or_default(),
                disk_path: cells.text(5).unwrap_or_default(),
                uploaded: cells.flag(6),
                not_utf8: cells.not_utf8,
            })
        };
        let source = ImportError::SourceRead;

        let has_attachments = self.tables.contains_key("file_attachments");
        let attachment_sql = self.select("file_attachments", &ATTACHMENT_COLUMNS, None)
            + &self.order("file_attachments", &["message_id", "id"]);
        let mut attachment_statement = if has_attachments {
            Some(self.connection.prepare(&attachment_sql).map_err(source)?)
        } else {
            None
        };
        let mut attachment_rows = match &mut attachment_statement {
            Some(statement) => Some(statement.query([]).map_err(source)?),
            None => None,
        };
        // The next attachment, read and not yet handed on.
        let mut pending: Option<v1::Attachment> = None;
        let mut next_attachment = |pending: &mut Option<v1::Attachment>,
                                   sink: &mut dyn FnMut(ChatItem) -> Result<(), ImportError>|
         -> Result<Option<v1::Attachment>, ImportError> {
            if let Some(attachment) = pending.take() {
                return Ok(Some(attachment));
            }
            let Some(rows) = &mut attachment_rows else {
                return Ok(None);
            };
            loop {
                match rows.next().map_err(source)? {
                    None => return Ok(None),
                    Some(row) => match read_attachment(row) {
                        Some(attachment) => return Ok(Some(attachment)),
                        None => sink(ChatItem::Unreadable(ItemKind::Attachment))?,
                    },
                }
            }
        };

        if self.tables.contains_key("messages") {
            // The text of a deleted message is not read at all.
            let text = if self.has("messages", "text") {
                if self.has("messages", "deleted") {
                    "CASE WHEN COALESCE(deleted, 0) <> 0 THEN '' ELSE text END"
                } else {
                    "text"
                }
            } else {
                "NULL"
            };
            let sql = self.select(
                "messages",
                &[
                    "id",
                    "channel_id",
                    "sender_id",
                    "pinned",
                    "created_at",
                    "deleted",
                ],
                Some(text),
            ) + &self.order("messages", &["id"]);
            let mut statement = self.connection.prepare(&sql).map_err(source)?;
            let mut rows = statement.query([]).map_err(source)?;
            while let Some(row) = rows.next().map_err(source)? {
                let mut cells = Cells::new(row);
                let Some(id) = cells.integer(0) else {
                    sink(ChatItem::Unreadable(ItemKind::Message))?;
                    continue;
                };
                let message = v1::Message {
                    id,
                    channel_id: cells.integer(1),
                    sender_id: cells.integer(2),
                    pinned: cells.flag(3),
                    created_at: cells.integer(4),
                    deleted: cells.flag(5),
                    text: cells.text(6).unwrap_or_default(),
                    not_utf8: cells.not_utf8,
                };
                let mut attached = Vec::new();
                while let Some(attachment) = next_attachment(&mut pending, sink)? {
                    match attachment.message_id {
                        Some(of) if of == id => {
                            if attached.len() < MAX_V1_ATTACHMENTS_PER_MESSAGE {
                                attached.push(attachment);
                            } else {
                                sink(ChatItem::Excess(attachment))?;
                            }
                        }
                        Some(of) if of > id => {
                            pending = Some(attachment);
                            break;
                        }
                        _ => sink(ChatItem::Orphan(attachment))?,
                    }
                }
                sink(ChatItem::Message(message, attached))?;
            }
        }
        while let Some(attachment) = next_attachment(&mut pending, sink)? {
            sink(ChatItem::Orphan(attachment))?;
        }
        Ok(())
    }
}

/// Records a row that has no integer id. It has no id to be listed under,
/// so the list names it as 0.
pub(crate) fn count_unreadable(report: &mut Report, kind: ItemKind) {
    report.count_read(kind);
    report.count_skipped(kind, 0, Reason::RowUnreadable);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_uri_keeps_the_path_and_escapes_what_a_uri_reads() {
        if cfg!(windows) {
            assert_eq!(
                immutable_uri(Path::new(r"C:\data\old server\parties.db")).as_deref(),
                Some("file:/C:/data/old server/parties.db?mode=ro&immutable=1")
            );
            assert_eq!(
                immutable_uri(Path::new(r"\\?\C:\data\100%#1?.db")).as_deref(),
                Some("file:/C:/data/100%25%231%3f.db?mode=ro&immutable=1")
            );
            assert_eq!(
                immutable_uri(Path::new(r"\\host\share\parties.db")).as_deref(),
                Some("file:////host/share/parties.db?mode=ro&immutable=1")
            );
        } else {
            assert_eq!(
                immutable_uri(Path::new("/var/lib/old/100%#1?.db")).as_deref(),
                Some("file:/var/lib/old/100%25%231%3f.db?mode=ro&immutable=1")
            );
        }
        assert_eq!(
            immutable_uri(Path::new("relative/parties.db")).as_deref(),
            Some("file:relative/parties.db?mode=ro&immutable=1")
        );
    }
}
