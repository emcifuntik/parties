//! The chat in the database (`docs/rust-rewrite/03-protocol-v2.md` sections
//! 5.6 and 7): messages, their mentions, reactions and attachments, the
//! unread markers, and the full-text search.
//!
//! Messages are not held in memory. The world reads them here when a member
//! asks for a page, and writes them here before it tells anyone.
//!
//! The search uses SQLite's FTS5, which the bundled SQLite is built with.
//! A query is words separated by white space; every word is handed to FTS5
//! as a quoted string, so nothing a member types is an operator.

use std::collections::BTreeMap;

use parties_perm::{ChannelId, RoleId, Timestamp, UserId};
use parties_proto::ids::{AttachmentId, EPOCH_UNIX_MS, MessageId, SEQUENCE_BITS};
use parties_proto::limits::{CONTENT_HASH_LEN, MAX_REPLY_EXCERPT_CHARS, UPLOAD_TOKEN_LEN};
use rusqlite::types::Value;
use rusqlite::{OptionalExtension, Row, params, params_from_iter};

use super::{
    Storage, StorageError, Tx, corrupt, loaded, loaded_opt_time, loaded_u32, stored,
    stored_opt_time, stored_time,
};
use crate::model::{PendingUpload, PictureHash, PictureType};

/// Who a message notifies: explicit lists, never parsed from the text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mentions {
    /// The members mentioned by name.
    pub users: Vec<UserId>,
    /// The roles mentioned.
    pub roles: Vec<RoleId>,
    /// Everyone who may view the channel.
    pub everyone: bool,
}

impl Mentions {
    fn to_json(&self) -> String {
        let mut object = serde_json::Map::new();
        if !self.users.is_empty() {
            let users: Vec<serde_json::Value> = self.users.iter().map(|id| id.0.into()).collect();
            object.insert("users".to_owned(), users.into());
        }
        if !self.roles.is_empty() {
            let roles: Vec<serde_json::Value> = self.roles.iter().map(|id| id.0.into()).collect();
            object.insert("roles".to_owned(), roles.into());
        }
        if self.everyone {
            object.insert("everyone".to_owned(), true.into());
        }
        serde_json::Value::Object(object).to_string()
    }

    fn from_json(text: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(text).ok()?;
        let object = value.as_object()?;
        let ids = |name: &str| -> Option<Vec<u64>> {
            match object.get(name) {
                None => Some(Vec::new()),
                Some(list) => list
                    .as_array()?
                    .iter()
                    .map(serde_json::Value::as_u64)
                    .collect(),
            }
        };
        Some(Self {
            users: ids("users")?.into_iter().map(UserId).collect(),
            roles: ids("roles")?.into_iter().map(RoleId).collect(),
            everyone: object
                .get("everyone")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
        })
    }
}

/// What a message written by the server says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemNotice {
    /// A member joined the server.
    MemberJoined {
        /// The member who joined.
        user: UserId,
        /// The member whose join code they used.
        code_creator: Option<UserId>,
    },
}

impl SystemNotice {
    fn to_json(self) -> String {
        match self {
            Self::MemberJoined { user, code_creator } => {
                let mut notice = serde_json::Map::new();
                notice.insert("user".to_owned(), user.0.into());
                if let Some(creator) = code_creator {
                    notice.insert("code_creator".to_owned(), creator.0.into());
                }
                let mut object = serde_json::Map::new();
                object.insert("member_joined".to_owned(), notice.into());
                serde_json::Value::Object(object).to_string()
            }
        }
    }

    /// Reads a stored notice. A kind this version does not know reads as
    /// `None`, as the wire schema says a client reads it.
    fn from_json(text: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(text).ok()?;
        let notice = value.get("member_joined")?;
        Some(Self::MemberJoined {
            user: UserId(notice.get("user")?.as_u64()?),
            code_creator: notice
                .get("code_creator")
                .and_then(serde_json::Value::as_u64)
                .map(UserId),
        })
    }
}

/// A file attached to a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredAttachment {
    /// The identifier; it also names the file of the network part.
    pub id: AttachmentId,
    /// The file name, cleaned.
    pub name: String,
    /// The length of the file in bytes.
    pub size: u64,
    /// The media type the server found in the content.
    pub media_type: String,
    /// SHA-512 of the file.
    pub sha512: [u8; CONTENT_HASH_LEN],
    /// The size in pixels the uploader stated; 0 when unknown.
    pub width: u32,
    /// See `width`.
    pub height: u32,
}

/// What the line above a reply shows of the message it answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyRef {
    /// The message answered.
    pub message: MessageId,
    /// Its author; `None` for a system message and for a deleted one.
    pub author: Option<UserId>,
    /// The start of its text.
    pub excerpt: String,
    /// The message is gone.
    pub deleted: bool,
    /// It has attachments.
    pub has_attachments: bool,
}

/// One emoji on a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredReaction {
    /// The emoji.
    pub emoji: String,
    /// How many members reacted with it.
    pub count: u32,
    /// The member the message was read for is one of them.
    pub me: bool,
}

/// A message with everything a client is sent of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredMessage {
    /// The identifier; it says when the message was sent.
    pub id: MessageId,
    /// The channel the message is in.
    pub channel: ChannelId,
    /// The author; `None` for a message written by the server.
    pub author: Option<UserId>,
    /// The text, as the author wrote it.
    pub text: String,
    /// The message this one answers.
    pub reply_to: Option<ReplyRef>,
    /// The attachments, in the order the author named them.
    pub attachments: Vec<StoredAttachment>,
    /// The reactions, in the order their emoji were first used.
    pub reactions: Vec<StoredReaction>,
    /// Who the message shows as mentioned.
    pub mentions: Mentions,
    /// When the text was last edited.
    pub edited_at: Option<Timestamp>,
    /// The message is pinned.
    pub pinned: bool,
    /// Set for a message written by the server.
    pub system: Option<SystemNotice>,
}

/// What a request needs to know of a message before it acts on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MessageHead {
    /// The message.
    pub id: MessageId,
    /// The channel it is in.
    pub channel: ChannelId,
    /// Its author; `None` for a message written by the server.
    pub author: Option<UserId>,
    /// It is pinned.
    pub pinned: bool,
}

/// Where a page of history lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    /// The newest messages.
    Newest,
    /// The messages just before this one.
    Before(MessageId),
    /// The messages just after this one.
    After(MessageId),
    /// This message, with as many older as newer ones around it.
    Around(MessageId),
}

/// A part of the chat of a channel: messages without a gap, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct History {
    /// The messages.
    pub messages: Vec<StoredMessage>,
    /// The channel has no message older than the first one.
    pub reached_start: bool,
    /// The channel has no message newer than the last one.
    pub reached_end: bool,
}

/// What a search looks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchQuery {
    /// The words; a message matches when its text holds every one.
    pub words: String,
    /// The channels to search: the ones the member may read.
    pub channels: Vec<ChannelId>,
    /// Only messages of this author.
    pub author: Option<UserId>,
    /// Only messages that have an attachment.
    pub has_attachment: bool,
    /// Only messages older than this one.
    pub before: Option<MessageId>,
    /// How many messages at most.
    pub limit: usize,
}

/// A message to write.
#[derive(Clone, Debug)]
pub struct NewMessage<'a> {
    /// The identifier.
    pub id: MessageId,
    /// The channel.
    pub channel: ChannelId,
    /// The author; `None` for a message written by the server.
    pub author: Option<UserId>,
    /// The text.
    pub text: &'a str,
    /// The message answered.
    pub reply_to: Option<MessageId>,
    /// Who the message notifies.
    pub mentions: &'a Mentions,
    /// The finished uploads the message names, in order.
    pub attachments: &'a [AttachmentId],
    /// Set for a message written by the server.
    pub system: Option<SystemNotice>,
}

/// An attachment a member may download.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredFile {
    /// The attachment.
    pub id: AttachmentId,
    /// The channel of the message that names it.
    pub channel: ChannelId,
    /// The length of the file in bytes.
    pub size: u64,
    /// SHA-512 of the file.
    pub sha512: [u8; CONTENT_HASH_LEN],
}

/// The smallest identifier that carries the instant `at` or a later one:
/// what "older than" compares against. Identifiers carry the time they were
/// assigned at in their upper bits.
#[must_use]
pub fn first_id_at(at: Timestamp) -> u64 {
    at.0.saturating_sub(EPOCH_UNIX_MS)
        .checked_shl(SEQUENCE_BITS)
        .unwrap_or(u64::MAX)
}

const MESSAGE_COLUMNS: &str =
    "id, channel_id, author_id, text, reply_to_id, mentions, edited_at, pinned, system";

/// A message as its row says, before its reply, attachments and reactions
/// are read.
struct MessageRow {
    message: StoredMessage,
    reply_to: Option<MessageId>,
}

fn message_row(row: &Row<'_>) -> Result<MessageRow, StorageError> {
    const TABLE: &str = "messages";
    let author: Option<i64> = row.get(2)?;
    let reply_to: Option<i64> = row.get(4)?;
    let mentions: String = row.get(5)?;
    let system: Option<String> = row.get(8)?;
    Ok(MessageRow {
        message: StoredMessage {
            id: MessageId(loaded(row.get(0)?)),
            channel: ChannelId(loaded(row.get(1)?)),
            author: author.map(|author| UserId(loaded(author))),
            text: row.get(3)?,
            reply_to: None,
            attachments: Vec::new(),
            reactions: Vec::new(),
            mentions: Mentions::from_json(&mentions)
                .ok_or_else(|| corrupt(TABLE, "mentions is not a list of mentions"))?,
            edited_at: loaded_opt_time(row.get(6)?),
            pinned: row.get(7)?,
            system: system.as_deref().and_then(SystemNotice::from_json),
        },
        reply_to: reply_to.map(|id| MessageId(loaded(id))),
    })
}

fn attachment_row(row: &Row<'_>, first: usize) -> Result<StoredAttachment, StorageError> {
    const TABLE: &str = "attachments";
    let sha512: Vec<u8> = row.get(first + 4)?;
    Ok(StoredAttachment {
        id: AttachmentId(loaded(row.get(first)?)),
        name: row.get(first + 1)?,
        size: loaded(row.get(first + 2)?),
        media_type: row.get(first + 3)?,
        sha512: <[u8; CONTENT_HASH_LEN]>::try_from(sha512.as_slice())
            .map_err(|_| corrupt(TABLE, "sha512 does not have 64 bytes"))?,
        width: loaded_u32(TABLE, "width", row.get(first + 5)?)?,
        height: loaded_u32(TABLE, "height", row.get(first + 6)?)?,
    })
}

/// A list of identifiers as the inside of an SQL `IN (...)`. The values are
/// integers, so the text holds nothing a peer chose.
fn id_list(ids: impl Iterator<Item = u64>) -> String {
    let mut list = String::new();
    for id in ids {
        if !list.is_empty() {
            list.push(',');
        }
        list.push_str(&stored(id).to_string());
    }
    list
}

/// The words of a search as an FTS5 query: every word a quoted string, so
/// that it is looked up as it is and never read as an operator. A word
/// without a letter or digit holds no token and is left out; `None` when no
/// word is left.
fn fts_query(words: &str) -> Option<String> {
    let mut query = String::new();
    for word in words.split_whitespace() {
        if !word.chars().any(char::is_alphanumeric) {
            continue;
        }
        if !query.is_empty() {
            query.push(' ');
        }
        query.push('"');
        query.push_str(&word.replace('"', "\"\""));
        query.push('"');
    }
    (!query.is_empty()).then_some(query)
}

impl Storage {
    /// Reads rows of `messages` and everything that hangs on them.
    fn messages_where(
        &self,
        condition: &str,
        values: Vec<Value>,
        viewer: Option<UserId>,
    ) -> Result<Vec<StoredMessage>, StorageError> {
        let sql = format!("SELECT {MESSAGE_COLUMNS} FROM messages {condition}");
        let mut statement = self.connection.prepare(&sql)?;
        let mut rows = statement.query(params_from_iter(values))?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            found.push(message_row(row)?);
        }
        self.hydrate(found, viewer)
    }

    /// Adds the reply reference, the attachments and the reactions to rows.
    fn hydrate(
        &self,
        rows: Vec<MessageRow>,
        viewer: Option<UserId>,
    ) -> Result<Vec<StoredMessage>, StorageError> {
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let ids = id_list(rows.iter().map(|row| row.message.id.0));
        let mut attachments: BTreeMap<MessageId, Vec<StoredAttachment>> = BTreeMap::new();
        {
            let sql = format!(
                "SELECT message_id, id, name, size, media_type, sha512, width, height \
                 FROM attachments WHERE message_id IN ({ids}) ORDER BY message_id, seq, id"
            );
            let mut statement = self.connection.prepare(&sql)?;
            let mut found = statement.query([])?;
            while let Some(row) = found.next()? {
                let message = MessageId(loaded(row.get(0)?));
                attachments
                    .entry(message)
                    .or_default()
                    .push(attachment_row(row, 1)?);
            }
        }
        let mut reactions: BTreeMap<MessageId, Vec<StoredReaction>> = BTreeMap::new();
        {
            let sql = format!(
                "SELECT message_id, emoji, COUNT(*), MAX(user_id = ?1), MIN(rowid) AS first \
                 FROM reactions WHERE message_id IN ({ids}) \
                 GROUP BY message_id, emoji ORDER BY message_id, first"
            );
            let mut statement = self.connection.prepare(&sql)?;
            let mut found = statement.query([stored(viewer.map_or(0, |viewer| viewer.0))])?;
            while let Some(row) = found.next()? {
                let message = MessageId(loaded(row.get(0)?));
                reactions.entry(message).or_default().push(StoredReaction {
                    emoji: row.get(1)?,
                    count: loaded_u32("reactions", "count", row.get(2)?)?,
                    me: viewer.is_some() && row.get::<_, bool>(3)?,
                });
            }
        }
        let mut messages = Vec::with_capacity(rows.len());
        for MessageRow {
            mut message,
            reply_to,
        } in rows
        {
            message.attachments = attachments.remove(&message.id).unwrap_or_default();
            message.reactions = reactions.remove(&message.id).unwrap_or_default();
            message.reply_to = match reply_to {
                Some(original) => Some(self.reply_ref(original)?),
                None => None,
            };
            messages.push(message);
        }
        Ok(messages)
    }

    /// What a reply shows of the message it answers, as that message is
    /// now.
    fn reply_ref(&self, original: MessageId) -> Result<ReplyRef, StorageError> {
        let found = self
            .connection
            .prepare_cached(
                "SELECT author_id, text, \
                 EXISTS (SELECT 1 FROM attachments WHERE message_id = messages.id) \
                 FROM messages WHERE id = ?1",
            )?
            .query_row([stored(original.0)], |row| {
                Ok((
                    row.get::<_, Option<i64>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, bool>(2)?,
                ))
            })
            .optional()?;
        Ok(match found {
            Some((author, text, has_attachments)) => ReplyRef {
                message: original,
                author: author.map(|author| UserId(loaded(author))),
                excerpt: text.chars().take(MAX_REPLY_EXCERPT_CHARS).collect(),
                deleted: false,
                has_attachments,
            },
            None => ReplyRef {
                message: original,
                author: None,
                excerpt: String::new(),
                deleted: true,
                has_attachments: false,
            },
        })
    }

    /// What a request needs to know of a message; `None` when there is no
    /// such message (any more).
    pub(crate) fn message_head(&self, id: MessageId) -> Result<Option<MessageHead>, StorageError> {
        Ok(self
            .connection
            .prepare_cached("SELECT channel_id, author_id, pinned FROM messages WHERE id = ?1")?
            .query_row([stored(id.0)], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, bool>(2)?,
                ))
            })
            .optional()?
            .map(|(channel, author, pinned)| MessageHead {
                id,
                channel: ChannelId(loaded(channel)),
                author: author.map(|author| UserId(loaded(author))),
                pinned,
            }))
    }

    /// One message, as `viewer` is sent it.
    pub(crate) fn message(
        &self,
        id: MessageId,
        viewer: Option<UserId>,
    ) -> Result<Option<StoredMessage>, StorageError> {
        Ok(self
            .messages_where("WHERE id = ?1", vec![Value::Integer(stored(id.0))], viewer)?
            .pop())
    }

    fn exists(
        &self,
        condition: &str,
        channel: ChannelId,
        id: MessageId,
    ) -> Result<bool, StorageError> {
        let sql =
            format!("SELECT EXISTS (SELECT 1 FROM messages WHERE channel_id = ?1 AND {condition})");
        Ok(self
            .connection
            .query_row(&sql, params![stored(channel.0), stored(id.0)], |row| {
                row.get(0)
            })?)
    }

    /// A page of the chat of a channel. `None` for a page around a message
    /// that does not exist in the channel.
    pub(crate) fn history(
        &self,
        channel: ChannelId,
        anchor: Anchor,
        limit: usize,
        viewer: Option<UserId>,
    ) -> Result<Option<History>, StorageError> {
        let channel_value = Value::Integer(stored(channel.0));
        let limit = limit.max(1);
        let count = |limit: usize| Value::Integer(i64::try_from(limit).unwrap_or(i64::MAX));
        let older = |before: MessageId, limit: usize| {
            self.messages_where(
                "WHERE channel_id = ?1 AND id < ?2 ORDER BY id DESC LIMIT ?3",
                vec![
                    channel_value.clone(),
                    Value::Integer(stored(before.0)),
                    count(limit),
                ],
                viewer,
            )
            .map(|mut messages| {
                messages.reverse();
                messages
            })
        };
        let newer = |after: MessageId, limit: usize| {
            self.messages_where(
                "WHERE channel_id = ?1 AND id > ?2 ORDER BY id ASC LIMIT ?3",
                vec![
                    channel_value.clone(),
                    Value::Integer(stored(after.0)),
                    count(limit),
                ],
                viewer,
            )
        };
        let messages = match anchor {
            Anchor::Newest => older(MessageId(u64::MAX >> 1), limit)?,
            Anchor::Before(before) => older(before, limit)?,
            Anchor::After(after) => newer(after, limit)?,
            Anchor::Around(around) => {
                let Some(middle) = self.message(around, viewer)? else {
                    return Ok(None);
                };
                if middle.channel != channel {
                    return Ok(None);
                }
                let before = (limit - 1) / 2;
                let mut messages = older(around, before)?;
                messages.push(middle);
                messages.extend(newer(around, limit - 1 - before)?);
                messages
            }
        };
        let (reached_start, reached_end) = match (messages.first(), messages.last()) {
            (Some(first), Some(last)) => (
                !self.exists("id < ?2", channel, first.id)?,
                !self.exists("id > ?2", channel, last.id)?,
            ),
            _ => match anchor {
                Anchor::Before(before) => (true, !self.exists("id >= ?2", channel, before)?),
                Anchor::After(after) => (!self.exists("id <= ?2", channel, after)?, true),
                Anchor::Newest | Anchor::Around(_) => (true, true),
            },
        };
        Ok(Some(History {
            messages,
            reached_start,
            reached_end,
        }))
    }

    /// The messages a search finds, newest first, and whether no older
    /// message matches.
    pub(crate) fn search(
        &self,
        query: &SearchQuery,
        viewer: Option<UserId>,
    ) -> Result<(Vec<StoredMessage>, bool), StorageError> {
        let Some(words) = fts_query(&query.words) else {
            return Ok((Vec::new(), true));
        };
        if query.channels.is_empty() {
            return Ok((Vec::new(), true));
        }
        let channels = id_list(query.channels.iter().map(|channel| channel.0));
        let mut condition = format!(
            "WHERE id IN (SELECT rowid FROM messages_fts WHERE messages_fts MATCH ?1) \
             AND channel_id IN ({channels})"
        );
        let mut values = vec![Value::Text(words)];
        if let Some(author) = query.author {
            values.push(Value::Integer(stored(author.0)));
            condition.push_str(&format!(" AND author_id = ?{}", values.len()));
        }
        if query.has_attachment {
            condition
                .push_str(" AND EXISTS (SELECT 1 FROM attachments WHERE message_id = messages.id)");
        }
        if let Some(before) = query.before {
            values.push(Value::Integer(stored(before.0)));
            condition.push_str(&format!(" AND id < ?{}", values.len()));
        }
        // One more than asked for says whether there is more.
        values.push(Value::Integer(
            i64::try_from(query.limit.saturating_add(1)).unwrap_or(i64::MAX),
        ));
        condition.push_str(&format!(" ORDER BY id DESC LIMIT ?{}", values.len()));
        let mut messages = self.messages_where(&condition, values, viewer)?;
        let reached_end = messages.len() <= query.limit;
        messages.truncate(query.limit);
        Ok((messages, reached_end))
    }

    /// The pinned messages of a channel, newest first.
    pub(crate) fn pins(
        &self,
        channel: ChannelId,
        viewer: Option<UserId>,
    ) -> Result<Vec<StoredMessage>, StorageError> {
        self.messages_where(
            "WHERE channel_id = ?1 AND pinned <> 0 ORDER BY id DESC",
            vec![Value::Integer(stored(channel.0))],
            viewer,
        )
    }

    /// How many messages are pinned in a channel.
    pub(crate) fn pin_count(&self, channel: ChannelId) -> Result<usize, StorageError> {
        let count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM messages WHERE channel_id = ?1 AND pinned <> 0",
            [stored(channel.0)],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or(usize::MAX))
    }

    /// The newest message of every channel that has one.
    pub(crate) fn last_message_ids(&self) -> Result<BTreeMap<ChannelId, MessageId>, StorageError> {
        let mut statement = self
            .connection
            .prepare("SELECT channel_id, MAX(id) FROM messages GROUP BY channel_id")?;
        let mut rows = statement.query([])?;
        let mut newest = BTreeMap::new();
        while let Some(row) = rows.next()? {
            newest.insert(
                ChannelId(loaded(row.get(0)?)),
                MessageId(loaded(row.get(1)?)),
            );
        }
        Ok(newest)
    }

    /// The newest message of one channel.
    pub(crate) fn last_message_in(
        &self,
        channel: ChannelId,
    ) -> Result<Option<MessageId>, StorageError> {
        let newest: Option<i64> = self
            .connection
            .prepare_cached("SELECT MAX(id) FROM messages WHERE channel_id = ?1")?
            .query_row([stored(channel.0)], |row| row.get(0))?;
        Ok(newest.map(|id| MessageId(loaded(id))))
    }

    /// The newest message a member wrote in a channel: what slow mode
    /// counts from.
    pub(crate) fn last_message_of(
        &self,
        channel: ChannelId,
        author: UserId,
    ) -> Result<Option<MessageId>, StorageError> {
        let newest: Option<i64> = self
            .connection
            .prepare_cached(
                "SELECT MAX(id) FROM messages WHERE channel_id = ?1 AND author_id = ?2",
            )?
            .query_row(params![stored(channel.0), stored(author.0)], |row| {
                row.get(0)
            })?;
        Ok(newest.map(|id| MessageId(loaded(id))))
    }

    /// The unread markers of a member: the newest message they acknowledged
    /// in each channel where they acknowledged one.
    pub(crate) fn read_states(
        &self,
        user: UserId,
    ) -> Result<BTreeMap<ChannelId, MessageId>, StorageError> {
        let mut statement = self.connection.prepare_cached(
            "SELECT channel_id, last_read_id FROM read_states WHERE user_id = ?1",
        )?;
        let mut rows = statement.query([stored(user.0)])?;
        let mut markers = BTreeMap::new();
        while let Some(row) = rows.next()? {
            markers.insert(
                ChannelId(loaded(row.get(0)?)),
                MessageId(loaded(row.get(1)?)),
            );
        }
        Ok(markers)
    }

    /// How many messages after a member's marker mention them in each
    /// channel: by name, through one of `roles`, or as everyone.
    pub(crate) fn mention_counts(
        &self,
        user: UserId,
        roles: &[RoleId],
    ) -> Result<BTreeMap<ChannelId, u32>, StorageError> {
        let roles = id_list(roles.iter().map(|role| role.0));
        let sql = format!(
            "SELECT m.channel_id, COUNT(DISTINCT m.message_id) FROM message_mentions m \
             LEFT JOIN read_states r ON r.user_id = ?1 AND r.channel_id = m.channel_id \
             WHERE m.message_id > COALESCE(r.last_read_id, 0) \
             AND (m.kind = 2 OR (m.kind = 0 AND m.target_id = ?1) \
                  OR (m.kind = 1 AND m.target_id IN ({roles}))) \
             GROUP BY m.channel_id"
        );
        let mut statement = self.connection.prepare(&sql)?;
        let mut rows = statement.query([stored(user.0)])?;
        let mut counts = BTreeMap::new();
        while let Some(row) = rows.next()? {
            counts.insert(
                ChannelId(loaded(row.get(0)?)),
                loaded_u32("message_mentions", "count", row.get(1)?)?,
            );
        }
        Ok(counts)
    }

    /// The reactions of one message with one emoji: how many members
    /// reacted with it, whether `user` is one of them, and how many
    /// different emoji the message has.
    pub(crate) fn reaction_state(
        &self,
        message: MessageId,
        emoji: &str,
        user: UserId,
    ) -> Result<(u32, bool, usize), StorageError> {
        let (count, mine): (i64, bool) = self
            .connection
            .prepare_cached(
                "SELECT COUNT(*), COALESCE(MAX(user_id = ?3), 0) FROM reactions \
             WHERE message_id = ?1 AND emoji = ?2",
            )?
            .query_row(params![stored(message.0), emoji, stored(user.0)], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?;
        let distinct: i64 = self
            .connection
            .prepare_cached("SELECT COUNT(DISTINCT emoji) FROM reactions WHERE message_id = ?1")?
            .query_row([stored(message.0)], |row| row.get(0))?;
        Ok((
            loaded_u32("reactions", "count", count)?,
            mine,
            usize::try_from(distinct).unwrap_or(usize::MAX),
        ))
    }

    /// The attachments that hang on a channel, on one message, or on
    /// nothing a caller names but a condition: the files the network part
    /// has to remove when the rows go.
    fn attachment_ids(&self, condition: &str, id: u64) -> Result<Vec<AttachmentId>, StorageError> {
        let sql = format!("SELECT id FROM attachments WHERE {condition}");
        let mut statement = self.connection.prepare(&sql)?;
        let mut rows = statement.query([stored(id)])?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next()? {
            ids.push(AttachmentId(loaded(row.get(0)?)));
        }
        Ok(ids)
    }

    /// Every attachment of a channel, uploads that no message names
    /// included.
    pub(crate) fn attachments_of_channel(
        &self,
        channel: ChannelId,
    ) -> Result<Vec<AttachmentId>, StorageError> {
        self.attachment_ids("channel_id = ?1", channel.0)
    }

    /// The attachments of one message.
    pub(crate) fn attachments_of_message(
        &self,
        message: MessageId,
    ) -> Result<Vec<AttachmentId>, StorageError> {
        self.attachment_ids("message_id = ?1", message.0)
    }

    /// The attachments of the messages older than `before`, at most
    /// `limit`: what a retention step removes with them.
    pub(crate) fn attachments_of_messages_before(
        &self,
        before: u64,
        limit: usize,
    ) -> Result<Vec<AttachmentId>, StorageError> {
        let sql = format!(
            "message_id IN (SELECT id FROM messages WHERE id < ?1 ORDER BY id LIMIT {limit})"
        );
        self.attachment_ids(&sql, before)
    }

    /// The attached files older than `before`, oldest first, at most
    /// `limit`.
    pub(crate) fn attachments_before(
        &self,
        before: u64,
        limit: usize,
    ) -> Result<Vec<AttachmentId>, StorageError> {
        let sql = format!("message_id IS NOT NULL AND id < ?1 ORDER BY id LIMIT {limit}");
        self.attachment_ids(&sql, before)
    }

    /// The oldest attached files with their sizes, at most `limit`: what a
    /// quota removes first.
    pub(crate) fn oldest_attachments(
        &self,
        limit: usize,
    ) -> Result<Vec<(AttachmentId, u64)>, StorageError> {
        let sql = format!(
            "SELECT id, size FROM attachments WHERE message_id IS NOT NULL ORDER BY id LIMIT {limit}"
        );
        let mut statement = self.connection.prepare(&sql)?;
        let mut rows = statement.query([])?;
        let mut oldest = Vec::new();
        while let Some(row) = rows.next()? {
            oldest.push((AttachmentId(loaded(row.get(0)?)), loaded(row.get(1)?)));
        }
        Ok(oldest)
    }

    /// An attachment that a message names: what a download needs.
    pub(crate) fn stored_file(&self, id: AttachmentId) -> Result<Option<StoredFile>, StorageError> {
        let found = self
            .connection
            .prepare_cached(
                "SELECT channel_id, size, sha512 FROM attachments \
                 WHERE id = ?1 AND message_id IS NOT NULL",
            )?
            .query_row([stored(id.0)], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                ))
            })
            .optional()?;
        let Some((channel, size, sha512)) = found else {
            return Ok(None);
        };
        Ok(Some(StoredFile {
            id,
            channel: ChannelId(loaded(channel)),
            size: loaded(size),
            sha512: <[u8; CONTENT_HASH_LEN]>::try_from(sha512.as_slice())
                .map_err(|_| corrupt("attachments", "sha512 does not have 64 bytes"))?,
        }))
    }

    /// How many bytes a member announced since `since`: what the daily
    /// quota counts.
    pub(crate) fn uploaded_bytes_since(
        &self,
        user: UserId,
        since: Timestamp,
    ) -> Result<u64, StorageError> {
        let bytes: i64 = self
            .connection
            .prepare_cached(
                "SELECT COALESCE(SUM(size), 0) FROM attachments \
             WHERE uploader_id = ?1 AND created_at > ?2",
            )?
            .query_row(params![stored(user.0), stored_time(since)], |row| {
                row.get(0)
            })?;
        Ok(loaded(bytes))
    }

    /// How many bytes the file store holds or has promised to take.
    pub(crate) fn file_bytes(&self) -> Result<u64, StorageError> {
        let bytes: i64 = self.connection.query_row(
            "SELECT COALESCE(SUM(size), 0) FROM attachments",
            [],
            |row| row.get(0),
        )?;
        Ok(loaded(bytes))
    }

    /// How many messages the server holds.
    pub(crate) fn message_count(&self) -> Result<u64, StorageError> {
        let count: i64 = self
            .connection
            .query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))?;
        Ok(loaded(count))
    }

    /// How many files messages name, and their bytes together.
    pub(crate) fn attachment_stats(&self) -> Result<(u64, u64), StorageError> {
        let (count, bytes): (i64, i64) = self.connection.query_row(
            "SELECT COUNT(*), COALESCE(SUM(size), 0) FROM attachments \
             WHERE message_id IS NOT NULL",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok((loaded(count), loaded(bytes)))
    }

    /// The size of the database in bytes: its pages.
    pub(crate) fn database_bytes(&self) -> Result<u64, StorageError> {
        let pages: i64 = self
            .connection
            .pragma_query_value(None, "page_count", |row| row.get(0))?;
        let page_size: i64 = self
            .connection
            .pragma_query_value(None, "page_size", |row| row.get(0))?;
        Ok(loaded(pages).saturating_mul(loaded(page_size)))
    }

    /// The bytes of a picture the server holds, with its format.
    pub(crate) fn picture_data(
        &self,
        hash: &PictureHash,
    ) -> Result<Option<(PictureType, Vec<u8>)>, StorageError> {
        let found = self
            .connection
            .prepare_cached("SELECT media_type, data FROM pictures WHERE hash = ?1")?
            .query_row([hash.as_bytes().as_slice()], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
            })
            .optional()?;
        let Some((format, data)) = found else {
            return Ok(None);
        };
        let format = PictureType::from_code(format)
            .ok_or_else(|| corrupt("pictures", "media_type is unknown"))?;
        Ok(Some((format, data)))
    }

    /// The uploads that no message names yet.
    pub(super) fn load_uploads(
        &self,
    ) -> Result<BTreeMap<AttachmentId, PendingUpload>, StorageError> {
        const TABLE: &str = "attachments";
        let mut statement = self.connection.prepare(
            "SELECT id, name, size, media_type, sha512, width, height, channel_id, uploader_id, \
             complete, token, created_at, touched_at FROM attachments WHERE message_id IS NULL",
        )?;
        let mut rows = statement.query([])?;
        let mut uploads = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let file = attachment_row(row, 0)?;
            let token: Option<Vec<u8>> = row.get(10)?;
            let token = token
                .as_deref()
                .and_then(|token| <[u8; UPLOAD_TOKEN_LEN]>::try_from(token).ok())
                .ok_or_else(|| corrupt(TABLE, "token does not have 16 bytes"))?;
            uploads.insert(
                file.id,
                PendingUpload {
                    id: file.id,
                    channel: ChannelId(loaded(row.get(7)?)),
                    uploader: UserId(loaded(row.get(8)?)),
                    name: file.name,
                    size: file.size,
                    media_type: file.media_type,
                    sha512: file.sha512,
                    width: file.width,
                    height: file.height,
                    token,
                    complete: row.get(9)?,
                    created_at: Timestamp(loaded(row.get(11)?)),
                    touched_at: Timestamp(loaded(row.get(12)?)),
                },
            );
        }
        Ok(uploads)
    }

    /// Whether the full-text index agrees with the messages it indexes:
    /// SQLite's own check of an FTS5 table. For tests and for the
    /// executable's start-up.
    ///
    /// # Errors
    ///
    /// [`StorageError::Sqlite`] when the index is out of step.
    pub fn check_search_index(&self) -> Result<(), StorageError> {
        self.connection.execute(
            "INSERT INTO messages_fts(messages_fts, rank) VALUES ('integrity-check', 1)",
            [],
        )?;
        Ok(())
    }
}

impl Tx<'_> {
    /// Writes a new message with who it notifies, and hands it its
    /// attachments.
    pub(crate) fn insert_message(&self, message: &NewMessage<'_>) -> Result<(), StorageError> {
        let id = stored(message.id.0);
        let channel = stored(message.channel.0);
        self.tx
            .prepare_cached(
                "INSERT INTO messages (id, channel_id, author_id, text, reply_to_id, mentions, \
                 system) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?
            .execute(params![
                id,
                channel,
                message.author.map(|author| stored(author.0)),
                message.text,
                message.reply_to.map(|reply| stored(reply.0)),
                message.mentions.to_json(),
                message.system.map(SystemNotice::to_json),
            ])?;
        let mut mention = self.tx.prepare_cached(
            "INSERT OR IGNORE INTO message_mentions (message_id, channel_id, kind, target_id) \
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        for user in &message.mentions.users {
            mention.execute(params![id, channel, 0, stored(user.0)])?;
        }
        for role in &message.mentions.roles {
            mention.execute(params![id, channel, 1, stored(role.0)])?;
        }
        if message.mentions.everyone {
            mention.execute(params![id, channel, 2, 0])?;
        }
        let mut attach = self.tx.prepare_cached(
            "UPDATE attachments SET message_id = ?1, seq = ?2, token = NULL WHERE id = ?3",
        )?;
        for (seq, attachment) in message.attachments.iter().enumerate() {
            attach.execute(params![
                id,
                i64::try_from(seq).unwrap_or(i64::MAX),
                stored(attachment.0)
            ])?;
        }
        Ok(())
    }

    /// Replaces the text of a message and what it shows as mentioned. Who
    /// it notified when it was sent stays.
    pub(crate) fn edit_message(
        &self,
        message: MessageId,
        text: &str,
        mentions: &Mentions,
        edited_at: Timestamp,
    ) -> Result<(), StorageError> {
        self.tx
            .prepare_cached(
                "UPDATE messages SET text = ?2, mentions = ?3, edited_at = ?4 WHERE id = ?1",
            )?
            .execute(params![
                stored(message.0),
                text,
                mentions.to_json(),
                stored_opt_time(Some(edited_at)),
            ])?;
        Ok(())
    }

    /// Deletes a message with its mentions, reactions and attachment rows.
    pub(crate) fn delete_message(&self, message: MessageId) -> Result<(), StorageError> {
        self.tx
            .prepare_cached("DELETE FROM messages WHERE id = ?1")?
            .execute([stored(message.0)])?;
        Ok(())
    }

    /// Deletes the messages older than `before`, at most `limit`, and says
    /// how many went.
    pub(crate) fn delete_messages_before(
        &self,
        before: u64,
        limit: usize,
    ) -> Result<usize, StorageError> {
        let sql = format!(
            "DELETE FROM messages WHERE id IN \
             (SELECT id FROM messages WHERE id < ?1 ORDER BY id LIMIT {limit})"
        );
        Ok(self.tx.execute(&sql, [stored(before)])?)
    }

    /// Pins or unpins a message.
    pub(crate) fn set_pinned(&self, message: MessageId, pinned: bool) -> Result<(), StorageError> {
        self.tx
            .prepare_cached("UPDATE messages SET pinned = ?2 WHERE id = ?1")?
            .execute(params![stored(message.0), pinned])?;
        Ok(())
    }

    /// Records that a member reacted to a message with an emoji.
    pub(crate) fn add_reaction(
        &self,
        message: MessageId,
        emoji: &str,
        user: UserId,
    ) -> Result<(), StorageError> {
        self.tx
            .prepare_cached(
                "INSERT OR IGNORE INTO reactions (message_id, emoji, user_id) VALUES (?1, ?2, ?3)",
            )?
            .execute(params![stored(message.0), emoji, stored(user.0)])?;
        Ok(())
    }

    /// Takes a reaction back.
    pub(crate) fn remove_reaction(
        &self,
        message: MessageId,
        emoji: &str,
        user: UserId,
    ) -> Result<(), StorageError> {
        self.tx
            .prepare_cached(
                "DELETE FROM reactions WHERE message_id = ?1 AND emoji = ?2 AND user_id = ?3",
            )?
            .execute(params![stored(message.0), emoji, stored(user.0)])?;
        Ok(())
    }

    /// Moves a member's unread marker of a channel forward. A marker never
    /// moves back: the greater of the stored and the new one is kept.
    pub(crate) fn put_read_state(
        &self,
        user: UserId,
        channel: ChannelId,
        last_read: MessageId,
    ) -> Result<(), StorageError> {
        self.tx
            .prepare_cached(
                "INSERT INTO read_states (user_id, channel_id, last_read_id) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(user_id, channel_id) DO UPDATE                  SET last_read_id = MAX(last_read_id, excluded.last_read_id)",
            )?
            .execute(params![
                stored(user.0),
                stored(channel.0),
                stored(last_read.0)
            ])?;
        Ok(())
    }

    /// Writes an upload that no message names yet, new or changed.
    pub(crate) fn put_upload(&self, upload: &PendingUpload) -> Result<(), StorageError> {
        self.tx
            .prepare_cached(
                "INSERT INTO attachments (id, channel_id, uploader_id, name, size, media_type, \
                 sha512, width, height, complete, token, created_at, touched_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13) \
                 ON CONFLICT(id) DO UPDATE SET media_type = excluded.media_type, \
                 complete = excluded.complete, touched_at = excluded.touched_at",
            )?
            .execute(params![
                stored(upload.id.0),
                stored(upload.channel.0),
                stored(upload.uploader.0),
                upload.name,
                stored(upload.size),
                upload.media_type,
                upload.sha512.as_slice(),
                upload.width,
                upload.height,
                upload.complete,
                upload.token.as_slice(),
                stored_time(upload.created_at),
                stored_time(upload.touched_at),
            ])?;
        Ok(())
    }

    /// Deletes the row of an attachment or of an upload.
    pub(crate) fn delete_attachment(&self, attachment: AttachmentId) -> Result<(), StorageError> {
        self.tx
            .prepare_cached("DELETE FROM attachments WHERE id = ?1")?
            .execute([stored(attachment.0)])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_of_a_search_is_quoted_and_operators_are_just_words() {
        assert_eq!(
            fts_query("hello  World").as_deref(),
            Some("\"hello\" \"World\"")
        );
        assert_eq!(
            fts_query("a OR b NOT c*").as_deref(),
            Some("\"a\" \"OR\" \"b\" \"NOT\" \"c*\"")
        );
        assert_eq!(
            fts_query("say \"hi\"").as_deref(),
            Some("\"say\" \"\"\"hi\"\"\"")
        );
        assert_eq!(fts_query("  "), None);
        assert_eq!(fts_query("!!! ---"), None);
    }

    #[test]
    fn an_identifier_bound_carries_the_instant() {
        assert_eq!(first_id_at(Timestamp(0)), 0);
        assert_eq!(first_id_at(Timestamp(EPOCH_UNIX_MS)), 0);
        assert_eq!(
            first_id_at(Timestamp(EPOCH_UNIX_MS + 3)),
            3 << SEQUENCE_BITS
        );
    }

    #[test]
    fn mentions_and_notices_round_trip_through_their_stored_form() {
        let mentions = Mentions {
            users: vec![UserId(5), UserId(6)],
            roles: vec![RoleId(9)],
            everyone: true,
        };
        assert_eq!(Mentions::from_json(&mentions.to_json()), Some(mentions));
        assert_eq!(Mentions::from_json("{}"), Some(Mentions::default()));
        assert_eq!(Mentions::default().to_json(), "{}");
        assert_eq!(Mentions::from_json("[]"), None);
        for notice in [
            SystemNotice::MemberJoined {
                user: UserId(4),
                code_creator: Some(UserId(2)),
            },
            SystemNotice::MemberJoined {
                user: UserId(4),
                code_creator: None,
            },
        ] {
            assert_eq!(SystemNotice::from_json(&notice.to_json()), Some(notice));
        }
        assert_eq!(SystemNotice::from_json(r#"{"later_kind":{}}"#), None);
    }
}
