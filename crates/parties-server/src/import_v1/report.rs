//! The mapping report: what an import did, or what a dry run would do.
//!
//! A [`Report`] is plain data, so that a test can assert on it, and its
//! `Display` is the text an operator reads before opening the server.
//!
//! What a report never holds: the text of a message, a key, a password, the
//! name or the content of a file. Names of users, of channels and of the
//! server do appear.

use core::fmt;
use std::collections::BTreeMap;

use parties_perm::{ChannelId, Permissions, RoleId, UserId};

use super::v1::ChannelTable;

/// How many repairs and skips a report lists one by one. The counts stay
/// exact beyond it; [`Report::notes_not_listed`] says how many lines are
/// missing.
pub const MAX_NOTES: usize = 10_000;

/// How many members a line of the role mapping names.
pub const MAX_LISTED_NAMES: usize = 50;

/// A kind of thing a 1.x server holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ItemKind {
    /// A row of `users`.
    User,
    /// A row of `channels`.
    VoiceChannel,
    /// A row of `text_channels`.
    TextChannel,
    /// A row of `channel_permissions`; its id is the id of the channel.
    ChannelPermission,
    /// A row of `messages`.
    Message,
    /// A row of `file_attachments`.
    Attachment,
}

impl ItemKind {
    /// Every kind, in the order the report lists them.
    pub const ALL: [Self; 6] = [
        Self::User,
        Self::VoiceChannel,
        Self::TextChannel,
        Self::ChannelPermission,
        Self::Message,
        Self::Attachment,
    ];

    /// The kind as the report names one item of it.
    #[must_use]
    pub const fn singular(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::VoiceChannel => "voice channel",
            Self::TextChannel => "text channel",
            Self::ChannelPermission => "channel permission of channel",
            Self::Message => "message",
            Self::Attachment => "attachment",
        }
    }

    /// The kind as the report names its rows together.
    #[must_use]
    pub const fn plural(self) -> &'static str {
        match self {
            Self::User => "users",
            Self::VoiceChannel => "voice channels",
            Self::TextChannel => "text channels",
            Self::ChannelPermission => "channel permissions",
            Self::Message => "messages",
            Self::Attachment => "attachments",
        }
    }
}

impl From<ChannelTable> for ItemKind {
    fn from(table: ChannelTable) -> Self {
        match table {
            ChannelTable::Voice => Self::VoiceChannel,
            ChannelTable::Text => Self::TextChannel,
        }
    }
}

/// Whether an item was imported after a change, or left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Action {
    /// Imported, with the change the reason names.
    Repaired,
    /// Not imported.
    Skipped,
}

/// Why an item was repaired or skipped. Each reason states what was found
/// and what the import did about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reason {
    /// The row has no integer id, so nothing can refer to it.
    RowUnreadable,
    /// A text was not UTF-8; the bytes that are not were replaced with
    /// U+FFFD.
    NotUtf8,

    /// The user has no public key: an account from before key identities,
    /// or a row without the column.
    NoPublicKey,
    /// The key does not have 32 bytes.
    KeyLength {
        /// How many bytes it has.
        bytes: usize,
    },
    /// The 32 bytes are not a key 2.0 accepts.
    KeyInvalid,
    /// Another user, with a lower id, has the same key.
    KeyTaken {
        /// The 1.x id of that user.
        by: i64,
    },
    /// An account of the plugin API of some 1.x builds: nobody holds its
    /// key.
    BotAccount,
    /// The server already has as many members as 2.0 holds.
    TooManyMembers,
    /// The role is none of the four 1.x roles. The user had no permission
    /// in 1.x, not even to join a channel; in 2.0 they are a member without
    /// an extra role.
    UnknownRole {
        /// The number found.
        role: i64,
    },
    /// The role is missing; the user becomes a member without an extra
    /// role.
    NoRole,
    /// Another user is the owner; this Owner gets the Admin role.
    SecondOwner,
    /// The host named this user as the owner on the command line.
    NamedOwner,
    /// The fingerprint of the user's key is one of the configured root
    /// fingerprints, which 1.x would have made Owner at the next login;
    /// treated as Owner.
    RootFingerprint,
    /// `created_at` is not a time; the import time is used.
    CreatedAtUnreadable,
    /// `last_login` is not a time; the member counts as never seen.
    LastLoginUnreadable,
    /// A time lies after the import; the import time is used.
    TimeAfterImport,

    /// Characters no 2.0 name may hold were removed.
    NameCleaned,
    /// The name was longer than 2.0 allows and was cut at the end.
    NameShortened,
    /// Nothing usable was left of the name; a generated one is used.
    NameReplaced,
    /// The name, after its repair, equalled that of an earlier channel of
    /// the same kind; a number was appended.
    NameTaken,

    /// The server already has as many channels as 2.0 holds.
    TooManyChannels,
    /// The row names a channel that does not exist or was not imported.
    UnknownChannel,
    /// The row of `channel_permissions` names a role that is none of the
    /// four.
    PermissionForUnknownRole {
        /// The number found.
        role: i64,
    },
    /// The row is about the Owner, whom 1.x never checked.
    PermissionForOwner,
    /// The row keeps Admins out of the channel. A 2.0 administrator cannot
    /// be kept out of a channel, so this is not imported.
    AdminCannotBeDenied,
    /// The row sets other bits than `JoinChannel` differently from the
    /// role's default. 1.x never looked at them in a channel; they are not
    /// imported.
    OtherBitsIgnored,

    /// The message was deleted in 1.x. Counted, not listed.
    Deleted,
    /// The sender is not an imported member; the message has no author, as
    /// one whose author left.
    AuthorUnknown,
    /// The text held U+0000, which was removed.
    NulRemoved,
    /// The text was longer than the 8000 characters 2.0 stores at most and
    /// was cut at the end.
    TextShortened,
    /// No text and no attachment is left.
    Empty,
    /// The time lies before 2026-01-01, the first instant a 2.0 message can
    /// carry; the message keeps its place and gets that instant.
    TimeBeforeEpoch,
    /// The time lies before that of the message 1.x stored before it (the
    /// clock was set back); the message keeps its place and gets the time
    /// of its predecessor.
    TimeOutOfOrder,
    /// The channel has more pinned messages than 2.0 allows; the newest
    /// stay pinned, this one is no longer.
    PinDropped,

    /// The upload never arrived.
    NotUploaded,
    /// The file is not on disk.
    FileMissing,
    /// The recorded path is empty, absolute, or leaves the upload
    /// directory.
    PathOutside,
    /// The path names something that is not a regular file.
    NotAFile,
    /// The message of the attachment was deleted in 1.x. Counted, not
    /// listed.
    MessageDeleted,
    /// The message of the attachment was not imported, or does not exist.
    MessageNotImported,
    /// The message has more attachments than 2.0 allows; the first stay.
    TooManyAttachments,
    /// The file on disk does not have the recorded size; the real size is
    /// used.
    SizeDiffers,
    /// The recorded media type is not of the form `type/subtype`;
    /// `application/octet-stream` is used.
    MediaTypeReplaced,
}

impl Reason {
    /// The reason in a few words, without its figures: what the counts of
    /// skipped items are keyed by.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::RowUnreadable => "the row has no integer id",
            Self::NotUtf8 => "a text was not UTF-8 and was repaired",
            Self::NoPublicKey => "no public key",
            Self::KeyLength { .. } => "the key does not have 32 bytes",
            Self::KeyInvalid => "the key is not a valid Ed25519 key",
            Self::KeyTaken { .. } => "an earlier user has the same key",
            Self::BotAccount => "a bot account of the 1.x plugin API",
            Self::TooManyMembers => "more members than a 2.0 server holds",
            Self::UnknownRole { .. } => "unknown role number, now a member without an extra role",
            Self::NoRole => "no role, now a member without an extra role",
            Self::SecondOwner => "a second Owner, now Admin",
            Self::NamedOwner => "named as the owner by the host, now the owner",
            Self::RootFingerprint => "a configured root fingerprint, treated as Owner",
            Self::CreatedAtUnreadable => "created_at is not a time, the import time is used",
            Self::LastLoginUnreadable => "last_login is not a time, counts as never seen",
            Self::TimeAfterImport => "a time after the import, the import time is used",
            Self::NameCleaned => "characters not allowed in a name were removed",
            Self::NameShortened => "the name was too long and was cut",
            Self::NameReplaced => "the name was unusable, a generated one is used",
            Self::NameTaken => "the name was taken, a number was appended",
            Self::TooManyChannels => "more channels than a 2.0 server holds",
            Self::UnknownChannel => "the channel does not exist or was not imported",
            Self::PermissionForUnknownRole { .. } => "the row is for an unknown role number",
            Self::PermissionForOwner => "the row is for the Owner, whom 1.x never checked",
            Self::AdminCannotBeDenied => "a 2.0 administrator cannot be kept out of a channel",
            Self::OtherBitsIgnored => "bits other than JoinChannel had no effect and are dropped",
            Self::Deleted => "deleted in 1.x",
            Self::AuthorUnknown => "the sender is not an imported member, no author",
            Self::NulRemoved => "U+0000 was removed from the text",
            Self::TextShortened => "the text was cut at 8000 characters",
            Self::Empty => "no text and no attachment left",
            Self::TimeBeforeEpoch => "time before 2026-01-01, set to that instant",
            Self::TimeOutOfOrder => "time before the previous message, set to its time",
            Self::PinDropped => "too many pins in the channel, no longer pinned",
            Self::NotUploaded => "the upload never arrived",
            Self::FileMissing => "the file is not on disk",
            Self::PathOutside => "the path is empty, absolute or leaves the upload directory",
            Self::NotAFile => "the path is not a regular file",
            Self::MessageDeleted => "its message was deleted in 1.x",
            Self::MessageNotImported => "its message was not imported",
            Self::TooManyAttachments => "more attachments than a 2.0 message has",
            Self::SizeDiffers => "the file does not have the recorded size, the real one is used",
            Self::MediaTypeReplaced => "unusable media type, application/octet-stream is used",
        }
    }
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())?;
        match self {
            Self::KeyLength { bytes } => write!(f, " (it has {bytes})"),
            Self::KeyTaken { by } => write!(f, " (user {by})"),
            Self::UnknownRole { role } | Self::PermissionForUnknownRole { role } => {
                write!(f, " (role {role})")
            }
            _ => Ok(()),
        }
    }
}

/// One repair or one skip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Note {
    /// The kind of the item.
    pub kind: ItemKind,
    /// Its 1.x id.
    pub id: i64,
    /// What happened to it.
    pub action: Action,
    /// Why.
    pub reason: Reason,
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let action = match self.action {
            Action::Repaired => "repaired",
            Action::Skipped => "skipped",
        };
        write!(
            f,
            "{} {}: {action}: {}",
            self.kind.singular(),
            self.id,
            self.reason
        )
    }
}

/// The counts of one kind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    /// Rows read from the 1.x database.
    pub read: u64,
    /// Rows that have a counterpart in the 2.0 server.
    pub imported: u64,
    /// Imported rows that needed at least one repair.
    pub repaired: u64,
    /// Rows left out, by [`Reason::label`].
    pub skipped: BTreeMap<&'static str, u64>,
}

impl Tally {
    /// How many rows were left out, whatever the reason.
    #[must_use]
    pub fn skipped_total(&self) -> u64 {
        self.skipped.values().sum()
    }
}

/// Something about the 1.x database as a whole: which of the shapes it
/// has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShapeNote {
    /// A table 1.x creates is not there. The database was last opened by a
    /// build from before that table existed; 1.x itself would create it
    /// empty at the next start.
    MissingTable(&'static str),
    /// A column 1.x reads is not there; every row counts as having nothing
    /// in it.
    MissingColumn {
        /// The table.
        table: &'static str,
        /// The column.
        column: &'static str,
    },
    /// A table the current 1.x does not create. It is not imported.
    UnknownTable(String),
    /// A column the current 1.x does not create. It is not imported.
    UnknownColumn {
        /// The table.
        table: &'static str,
        /// The column.
        column: String,
    },
    /// The database has no `text_channels`: it is from before the chat. The
    /// text channel "general" is created, as 1.x creates it at its next
    /// start.
    GeneralCreated,
    /// The upload directory does not exist.
    NoUploadDirectory,
}

impl fmt::Display for ShapeNote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingTable(table) => write!(
                f,
                "the table {table} is missing (a database of an older 1.x build): it counts as empty"
            ),
            Self::MissingColumn { table, column } => write!(
                f,
                "the table {table} has no column {column}: every row counts as having none"
            ),
            Self::UnknownTable(table) => {
                write!(f, "the table {table} is not one 1.x creates: not imported")
            }
            Self::UnknownColumn { table, column } => write!(
                f,
                "the column {column} of {table} is not one the current 1.x creates: not imported"
            ),
            Self::GeneralCreated => f.write_str(
                "there are no text channels (a database from before the chat): the text channel \
                 \"general\" is created, as 1.x itself creates it",
            ),
            Self::NoUploadDirectory => f.write_str("the upload directory does not exist"),
        }
    }
}

/// What a 1.x role becomes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RoleTarget {
    /// The owner of the 2.0 server.
    Owner,
    /// A member with the generated role "Admin".
    Admin,
    /// A member with the generated role "Moderator".
    Moderator,
    /// A member with no role besides `@everyone`.
    Member,
}

impl fmt::Display for RoleTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Owner => "the owner",
            Self::Admin => "member with the role \"Admin\"",
            Self::Moderator => "member with the role \"Moderator\"",
            Self::Member => "member without an extra role (@everyone)",
        })
    }
}

/// One line of the role mapping: the members that ended up as `target`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleMapping {
    /// What they are in 2.0.
    pub target: RoleTarget,
    /// How many members.
    pub members: u64,
    /// Their names, at most [`MAX_LISTED_NAMES`], and none for
    /// [`RoleTarget::Member`].
    pub names: Vec<String>,
}

/// A role the import created.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedRole {
    /// Its 2.0 id.
    pub id: RoleId,
    /// Its name.
    pub name: String,
    /// Its position; `@everyone` is 0.
    pub position: u32,
    /// What it adds to `@everyone`, or for `@everyone` what everyone may
    /// do.
    pub permissions: Permissions,
}

/// The imported owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerMapping {
    /// The 1.x id of the user.
    pub v1_id: i64,
    /// The 2.0 id of the member.
    pub id: UserId,
    /// Their name.
    pub name: String,
}

/// An overwrite a channel got from its rows of `channel_permissions`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverwriteMapping {
    /// The role: `@everyone` or `Moderator`.
    pub role: String,
    /// What it allows in the channel.
    pub allow: Permissions,
    /// What it denies in the channel.
    pub deny: Permissions,
}

/// One line of the channel mapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelMapping {
    /// The table the channel is from.
    pub table: ChannelTable,
    /// Its 1.x id; `None` for the text channel the import created.
    pub v1_id: Option<i64>,
    /// Its 1.x name.
    pub v1_name: String,
    /// Its 2.0 id.
    pub id: ChannelId,
    /// Its 2.0 name.
    pub name: String,
    /// The generated category it is in.
    pub category: String,
    /// Its place in the category, from 0.
    pub position: u32,
    /// Voice: how many participants it takes; 0 for no limit.
    pub user_limit: u32,
    /// Its overwrites.
    pub overwrites: Vec<OverwriteMapping>,
}

/// One line of the settings mapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingMapping {
    /// The 1.x setting, as `server.toml` names it.
    pub v1: &'static str,
    /// The 2.0 setting it became.
    pub v2: &'static str,
    /// The value in 2.0, as text. Never a secret.
    pub value: String,
}

/// What an import did, or what a dry run would do. Both give the same
/// report, except for [`Report::dry_run`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Nothing was written.
    pub dry_run: bool,
    /// What shape the 1.x database has, where it is not the current one.
    pub shape: Vec<ShapeNote>,
    /// The counts per kind.
    pub counts: BTreeMap<ItemKind, Tally>,
    /// The roles the import created, lowest position first.
    pub generated_roles: Vec<GeneratedRole>,
    /// What the members became, by what they are in 2.0.
    pub roles: Vec<RoleMapping>,
    /// The owner, when a 1.x Owner was imported.
    pub owner: Option<OwnerMapping>,
    /// The channels, in the order 2.0 lists them.
    pub channels: Vec<ChannelMapping>,
    /// The settings that have a 2.0 counterpart.
    pub settings: Vec<SettingMapping>,
    /// Every repair and every skip, in the order they were found, up to
    /// [`MAX_NOTES`]. Deleted messages and their attachments are counted
    /// only.
    pub notes: Vec<Note>,
    /// How many repairs and skips are not in [`Report::notes`] because the
    /// list was full.
    pub notes_not_listed: u64,
    /// What 1.x holds that has no place in 2.0.
    pub not_imported: Vec<String>,
    /// What the operator does next.
    pub next_steps: Vec<String>,
}

impl Report {
    /// The counts of one kind.
    #[must_use]
    pub fn tally(&self, kind: ItemKind) -> Tally {
        self.counts.get(&kind).cloned().unwrap_or_default()
    }

    /// The notes about one item.
    pub fn notes_about(&self, kind: ItemKind, id: i64) -> impl Iterator<Item = &Note> {
        self.notes
            .iter()
            .filter(move |note| note.kind == kind && note.id == id)
    }

    /// Whether the item was left out for `reason`.
    #[must_use]
    pub fn skipped(&self, kind: ItemKind, id: i64, reason: Reason) -> bool {
        self.notes_about(kind, id)
            .any(|note| note.action == Action::Skipped && note.reason == reason)
    }

    /// Whether the item was imported with the repair `reason`.
    #[must_use]
    pub fn repaired(&self, kind: ItemKind, id: i64, reason: Reason) -> bool {
        self.notes_about(kind, id)
            .any(|note| note.action == Action::Repaired && note.reason == reason)
    }

    fn entry(&mut self, kind: ItemKind) -> &mut Tally {
        self.counts.entry(kind).or_default()
    }

    fn note(&mut self, note: Note) {
        if self.notes.len() < MAX_NOTES {
            self.notes.push(note);
        } else {
            self.notes_not_listed += 1;
        }
    }

    /// A row was read.
    pub(crate) fn count_read(&mut self, kind: ItemKind) {
        self.entry(kind).read += 1;
    }

    /// A row was imported, with these repairs.
    pub(crate) fn count_imported(&mut self, kind: ItemKind, id: i64, repairs: &[Reason]) {
        let tally = self.entry(kind);
        tally.imported += 1;
        if !repairs.is_empty() {
            tally.repaired += 1;
        }
        for reason in repairs {
            self.note(Note {
                kind,
                id,
                action: Action::Repaired,
                reason: *reason,
            });
        }
    }

    /// A row was left out, and the report says which.
    pub(crate) fn count_skipped(&mut self, kind: ItemKind, id: i64, reason: Reason) {
        self.count_skipped_unlisted(kind, reason);
        self.note(Note {
            kind,
            id,
            action: Action::Skipped,
            reason,
        });
    }

    /// A row was left out, and only the count says so.
    pub(crate) fn count_skipped_unlisted(&mut self, kind: ItemKind, reason: Reason) {
        *self.entry(kind).skipped.entry(reason.label()).or_default() += 1;
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.dry_run {
            writeln!(
                f,
                "Import of a Parties 1.x server: dry run, nothing was written"
            )?;
        } else {
            writeln!(f, "Import of a Parties 1.x server: done")?;
        }

        if !self.shape.is_empty() {
            writeln!(f, "\nThe 1.x database")?;
            for note in &self.shape {
                writeln!(f, "  - {note}")?;
            }
        }

        writeln!(f, "\nCounts")?;
        writeln!(
            f,
            "  {:<22}{:>10}{:>10}{:>10}{:>10}",
            "", "read", "imported", "repaired", "skipped"
        )?;
        for kind in ItemKind::ALL {
            let tally = self.tally(kind);
            writeln!(
                f,
                "  {:<22}{:>10}{:>10}{:>10}{:>10}",
                kind.plural(),
                tally.read,
                tally.imported,
                tally.repaired,
                tally.skipped_total()
            )?;
        }
        for kind in ItemKind::ALL {
            for (label, count) in &self.tally(kind).skipped {
                writeln!(f, "  skipped {}: {count}: {label}", kind.plural())?;
            }
        }

        writeln!(f, "\nRoles")?;
        for role in &self.generated_roles {
            writeln!(
                f,
                "  generated role \"{}\" (position {}): {}",
                role.name, role.position, role.permissions
            )?;
        }
        writeln!(f, "  1.x Owner (0), the one     -> {}", RoleTarget::Owner)?;
        writeln!(f, "  1.x Owner (0), any other   -> {}", RoleTarget::Admin)?;
        writeln!(f, "  1.x Admin (1)              -> {}", RoleTarget::Admin)?;
        writeln!(
            f,
            "  1.x Moderator (2)          -> {}",
            RoleTarget::Moderator
        )?;
        writeln!(f, "  1.x User (3)               -> {}", RoleTarget::Member)?;
        writeln!(f, "  any other number           -> {}", RoleTarget::Member)?;
        for mapping in &self.roles {
            write!(f, "  {}: {}", mapping.target, mapping.members)?;
            if !mapping.names.is_empty() {
                write!(f, " ({}", mapping.names.join(", "))?;
                let listed = u64::try_from(mapping.names.len()).unwrap_or(u64::MAX);
                if mapping.members > listed {
                    write!(f, ", and {} more", mapping.members - listed)?;
                }
                write!(f, ")")?;
            }
            writeln!(f)?;
        }
        match &self.owner {
            Some(owner) => writeln!(
                f,
                "  owner: \"{}\" (1.x user {}, 2.0 member {})",
                owner.name, owner.v1_id, owner.id.0
            )?,
            None => writeln!(f, "  owner: none was imported")?,
        }

        writeln!(f, "\nChannels")?;
        let mut category = None;
        for channel in &self.channels {
            if category != Some(&channel.category) {
                writeln!(f, "  category \"{}\"", channel.category)?;
                category = Some(&channel.category);
            }
            let kind = match channel.table {
                ChannelTable::Voice => "voice",
                ChannelTable::Text => "text",
            };
            match channel.v1_id {
                Some(id) => write!(f, "    {kind} {id} \"{}\"", channel.v1_name)?,
                None => write!(f, "    {kind} (created)")?,
            }
            write!(f, " -> {} \"{}\"", channel.id.0, channel.name)?;
            if channel.table == ChannelTable::Voice {
                match channel.user_limit {
                    0 => write!(f, ", no user limit")?,
                    limit => write!(f, ", user limit {limit}")?,
                }
            }
            for overwrite in &channel.overwrites {
                write!(f, "; {}:", overwrite.role)?;
                if !overwrite.allow.is_empty() {
                    write!(f, " allow {}", overwrite.allow)?;
                }
                if !overwrite.deny.is_empty() {
                    write!(f, " deny {}", overwrite.deny)?;
                }
            }
            writeln!(f)?;
        }
        if self.channels.is_empty() {
            writeln!(f, "  none")?;
        }

        writeln!(f, "\nSettings")?;
        for setting in &self.settings {
            writeln!(f, "  {} -> {}: {}", setting.v1, setting.v2, setting.value)?;
        }

        let total = u64::try_from(self.notes.len()).unwrap_or(u64::MAX) + self.notes_not_listed;
        writeln!(f, "\nRepairs and skips ({total})")?;
        for note in &self.notes {
            writeln!(f, "  {note}")?;
        }
        if self.notes_not_listed > 0 {
            writeln!(
                f,
                "  and {} more that are counted above and not listed",
                self.notes_not_listed
            )?;
        }

        writeln!(f, "\nNot imported: 1.x has it, 2.0 has no place for it")?;
        for line in &self.not_imported {
            writeln!(f, "  - {line}")?;
        }

        writeln!(f, "\nAfter the import")?;
        for (index, step) in self.next_steps.iter().enumerate() {
            writeln!(f, "  {}. {step}", index + 1)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_counts_follow_what_is_recorded_and_the_list_is_bounded() {
        let mut report = Report::default();
        for id in 0..3 {
            report.count_read(ItemKind::Message);
            report.count_imported(ItemKind::Message, id, &[]);
        }
        report.count_read(ItemKind::Message);
        report.count_imported(
            ItemKind::Message,
            3,
            &[Reason::NulRemoved, Reason::AuthorUnknown],
        );
        report.count_read(ItemKind::Message);
        report.count_skipped(ItemKind::Message, 4, Reason::Empty);
        report.count_read(ItemKind::Message);
        report.count_skipped_unlisted(ItemKind::Message, Reason::Deleted);

        let tally = report.tally(ItemKind::Message);
        assert_eq!((tally.read, tally.imported, tally.repaired), (6, 4, 1));
        assert_eq!(tally.skipped_total(), 2);
        assert_eq!(tally.skipped[Reason::Deleted.label()], 1);
        assert_eq!(report.notes.len(), 3, "the deleted message is not listed");
        assert!(report.repaired(ItemKind::Message, 3, Reason::NulRemoved));
        assert!(report.skipped(ItemKind::Message, 4, Reason::Empty));
        assert!(!report.skipped(ItemKind::Message, 3, Reason::Empty));

        for id in 0..i64::try_from(MAX_NOTES).expect("a small bound") {
            report.count_skipped(ItemKind::Attachment, id, Reason::FileMissing);
        }
        assert_eq!(report.notes.len(), MAX_NOTES);
        assert_eq!(report.notes_not_listed, 3);
        assert_eq!(
            report.tally(ItemKind::Attachment).skipped_total(),
            u64::try_from(MAX_NOTES).expect("a small bound")
        );
        assert!(report.to_string().contains("and 3 more"));
    }

    #[test]
    fn a_note_reads_as_a_sentence_with_the_id_it_concerns() {
        let note = Note {
            kind: ItemKind::User,
            id: 17,
            action: Action::Skipped,
            reason: Reason::KeyLength { bytes: 31 },
        };
        assert_eq!(
            note.to_string(),
            "user 17: skipped: the key does not have 32 bytes (it has 31)"
        );
    }
}
