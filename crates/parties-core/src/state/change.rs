//! What changed in a session's state, row by row.

use std::sync::Arc;

use parties_proto::v2;

use crate::error::RequestError;

/// One row of a collection changed.
#[derive(Clone, Debug, PartialEq)]
pub enum Row<K, V> {
    /// The row is new or has new content.
    Upserted(K, Arc<V>),
    /// The row is gone.
    Removed(K),
}

impl<K: Copy, V> Row<K, V> {
    /// The id of the row.
    pub const fn id(&self) -> K {
        match self {
            Self::Upserted(id, _) | Self::Removed(id) => *id,
        }
    }
}

/// One change of a session's state.
///
/// A list view keeps its rows current from the variant of its collection
/// and ignores the rest.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// Everything was replaced: the state snapshot of a new connection was
    /// applied. Read the snapshot again.
    Reset,
    /// [`SessionState::connection`](crate::SessionState::connection)
    /// changed.
    Connection,
    /// The server's settings or its owner changed.
    Server,
    /// The member's own record changed.
    Me,
    /// A role.
    Role(Row<u64, v2::Role>),
    /// A channel or a category.
    Channel(Row<u64, v2::Channel>),
    /// A member of the directory.
    Member(Row<u64, v2::Member>),
    /// The voice state of a session, by session id.
    VoiceState(Row<u64, v2::VoiceState>),
    /// A track.
    Track(Row<u32, v2::Track>),
    /// The unread marker of a channel, by channel id.
    ReadState(Row<u64, v2::ReadState>),
    /// The member's own effective permissions or limits changed.
    Permissions,
    /// [`SessionState::voice`](crate::SessionState::voice) changed: the
    /// mute and deafen flags, or the voice channel the session comes back
    /// to.
    Voice,
    /// After a reconnect the session tried to join the voice channel it
    /// was in.
    Rejoin {
        /// The voice channel.
        channel_id: u64,
        /// How the server answered. After an error the session is in no
        /// voice channel.
        result: Result<(), RequestError>,
    },
    /// The presence of a member changed who is not in the directory held
    /// here (a large server sends only a part of it). `ListMembers` by id
    /// fetches the record.
    UnknownMember(u64),
    /// An event the mirror keeps no state for, as the server sent it: the
    /// chat events, `SubscriberChanged` and `JoinCodeChanged`.
    Event(Arc<v2::event::Body>),
    /// A session in the user's voice room started or stopped speaking
    /// ([`SessionState::speaking`](crate::SessionState::speaking)). The id
    /// is the one of its voice state; the user's own session is among
    /// them. A row changes at most every
    /// [`SPEAKING_MIN_INTERVAL`](crate::limits::SPEAKING_MIN_INTERVAL).
    Speaking {
        /// The session, as the server numbers it.
        session_id: u64,
        /// Whether it speaks now.
        speaking: bool,
    },
}

/// The changes one input made: one event, one response, one snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct ChangeBatch {
    /// The [`SessionState::revision`](crate::SessionState::revision) these
    /// changes led to. A reader that holds a snapshot of this revision or a
    /// later one has them already.
    pub revision: u64,
    /// The changes, in the order they were made.
    pub changes: Arc<[Change]>,
}
