//! What changed in a session's state, row by row.

use std::sync::Arc;

use parties_proto::v2;

use crate::LeaveCause;
use crate::chat::{Chat, ChatMessage, MessageKey};
use crate::error::RequestError;
use crate::pictures::PictureHash;
use crate::transfer::{Transfer, TransferId};
use crate::video::{Music, MusicEnd, Share, ShareEnd, ShareKind, VideoStream};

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
    /// The names of former members
    /// ([`SessionState::former`](crate::SessionState::former)): there are
    /// more of them, or one is another.
    FormerMembers,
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
    /// An event as the server sent it: `SubscriberChanged`,
    /// `FramesRefused` and
    /// `JoinCodeChanged`, which the mirror keeps no state for, and the
    /// chat events. What a chat event changed in an open chat or in an
    /// unread marker comes as [`Change::Message`], [`Change::Chat`] and
    /// [`Change::ReadState`] in the same batch.
    Event(Arc<v2::event::Body>),
    /// A chat was opened or closed, or something about it other than its
    /// messages changed: whether a page is being fetched, whether there
    /// are older or newer messages, who is typing, how long the next
    /// message is held back, the uploads of its draft. By channel id. The
    /// row carries the window as it is after this batch.
    Chat(Row<u64, Chat>),
    /// A message of an open chat is new, changed, or left the window.
    Message {
        /// The channel of the chat.
        channel_id: u64,
        /// The row of
        /// [`Chat::messages`](crate::Chat::messages).
        row: Row<MessageKey, ChatMessage>,
    },
    /// An upload or a download started, moved, ended or was removed. The
    /// bytes moved are reported at most every
    /// [`TRANSFER_PROGRESS_INTERVAL`](crate::limits::TRANSFER_PROGRESS_INTERVAL).
    Transfer(Row<TransferId, Transfer>),
    /// The fetch of a profile picture ended: ask for it again
    /// ([`SessionHandle::picture`](crate::SessionHandle::picture)). The
    /// state of the session does not hold pictures.
    Picture(PictureHash),
    /// The fetch of an attachment into memory ended: ask for it again
    /// ([`SessionHandle::inline_attachment`](crate::SessionHandle::inline_attachment)).
    /// The hash is the SHA-512 of the attachment. The state of the session
    /// does not hold the file.
    Inline(PictureHash),
    /// A video stream of the user's voice room is new, changed, or ended
    /// ([`SessionState::streams`](crate::SessionState::streams)), by
    /// track id: what its publisher announced, who watches the user's own,
    /// whether the user watches it.
    Stream(Row<u32, VideoStream>),
    /// A share of the user started, changed or ended
    /// ([`SessionState::shares`](crate::SessionState::shares)).
    Share(Row<ShareKind, Share>),
    /// A share of the user ended without the user stopping it. Its rows
    /// leave in the same batch.
    ShareEnded {
        /// What was shared.
        kind: ShareKind,
        /// Why it ended.
        reason: ShareEnd,
    },
    /// The music the user shares started, went live or ended
    /// ([`SessionState::music`](crate::SessionState::music)).
    Music(Option<Arc<Music>>),
    /// The music of the user ended without the user stopping it. Its row
    /// leaves in the same batch, or left up to
    /// [`LEAVE_CAUSE_GRACE`](crate::limits::LEAVE_CAUSE_GRACE) before:
    /// when the server ends the track, what follows says whether the
    /// session left its room.
    MusicEnded {
        /// Why it ended.
        reason: MusicEnd,
    },
    /// The session left its voice room, and why. It comes before the
    /// [`Change::ShareEnded`] of the shares that ended with the room, in
    /// the same batch. A leave the session did not ask for may come up to
    /// [`LEAVE_CAUSE_GRACE`](crate::limits::LEAVE_CAUSE_GRACE) after the
    /// voice state that said so: the server says whether the room was
    /// deleted after it.
    LeftRoom {
        /// The room the session was in.
        channel_id: u64,
        /// Its name when the session left it: a deleted room is gone from
        /// the state.
        name: String,
        /// The room the session went to, when it went to one.
        to: Option<u64>,
        /// Who or what caused it.
        cause: LeaveCause,
        /// The shares that ended with the room.
        shares: Vec<ShareKind>,
    },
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
