//! Internals for the harnesses of `parties-fuzz`.

use parties_perm::{ChannelId, RoleLimits, Timestamp};
use parties_proto::ids::MessageId;

use crate::model::{ChannelKind, ChannelState};
use crate::storage::{Mentions, NewMessage, SearchError, SearchQuery, Storage, StorageError};

/// A database in memory with one text channel of messages, to search in.
#[derive(Debug)]
pub struct Searched {
    storage: Storage,
}

const CHANNEL: ChannelId = ChannelId(1);

impl Searched {
    /// A channel that holds `messages`.
    ///
    /// # Errors
    ///
    /// What the database reports.
    pub fn new<'a>(messages: impl IntoIterator<Item = &'a str>) -> Result<Self, StorageError> {
        let mut storage = Storage::open_in_memory()?;
        storage.write(|tx| {
            tx.put_channel(&ChannelState {
                id: CHANNEL,
                revision: 0,
                kind: ChannelKind::Text,
                parent: None,
                position: 0,
                name: "searched".to_owned(),
                topic: String::new(),
                overwrites: Vec::new(),
                user_limit: 0,
                limit_caps: RoleLimits::UNLIMITED,
                slow_mode_seconds: 0,
                created_at: Timestamp(0),
            })?;
            for (number, text) in (1..).zip(messages) {
                tx.insert_message(&NewMessage {
                    id: MessageId(number),
                    channel: CHANNEL,
                    author: None,
                    text,
                    reply_to: None,
                    mentions: &Mentions::default(),
                    attachments: &[],
                    system: None,
                })?;
            }
            Ok(())
        })?;
        Ok(Self { storage })
    }

    /// How many messages a search for `words` finds, `limit` at most, or
    /// `None` when it has more words than the server looks up. Nothing stops
    /// a search in a database in memory: it takes as long as it takes.
    ///
    /// # Errors
    ///
    /// What the database reports: a query it does not understand.
    pub fn search(&self, words: &str, limit: usize) -> Result<Option<usize>, SearchError> {
        let query = SearchQuery {
            words: words.to_owned(),
            channels: vec![CHANNEL],
            limit,
            ..SearchQuery::default()
        };
        match self.storage.search(&query) {
            Ok(found) => Ok(Some(found.messages.len())),
            Err(SearchError::TooManyWords) => Ok(None),
            Err(error) => Err(error),
        }
    }
}
