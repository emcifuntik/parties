//! The `Ready` snapshot in several frames: splitting it on the server and
//! putting it back together on the client
//! (`docs/architecture/03-protocol-v2.md` section 5.3).
//!
//! A snapshot that does not fit one control frame is sent as several
//! `Ready` frames in a row. Every frame but the last has `more` set. The
//! receiver appends the repeated fields in the order received; every other
//! field is sent in one frame only.
//!
//! - [`ReadyFrames::split`] is the server's side. A snapshot that cannot be
//!   sent must be noticed before the client is told it was accepted, so a
//!   [`ReadyFrames`] can only be made by splitting, and a value of that type
//!   is always within the limits a client enforces.
//! - [`ReadyAssembler`] is the client's side. Splitting a snapshot and
//!   assembling the frames gives the snapshot back.
//!
//! A server is not trusted either. One snapshot has at most
//! [`MAX_READY_FRAMES`] frames, and its repeated fields together hold at
//! most [`MAX_READY_ITEMS`] entries, so a server cannot make a client buffer
//! without bound. The second limit is needed because an entry can be two
//! bytes on the wire and a hundred times that in memory.

use bytes::{Bytes, BytesMut};
use prost::Message;
use thiserror::Error;

use crate::frame::FrameCodec;
use crate::limits::{MAX_CONTROL_FRAME_LEN, MAX_READY_FRAMES, MAX_READY_ITEMS};
use crate::pack::{Packer, PartTooLarge};
use crate::v2::{Ready, ServerHandshake};

/// A snapshot is larger than a client accepts. This is a protocol
/// violation: the client closes the connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum SnapshotError {
    /// The snapshot has more frames than [`MAX_READY_FRAMES`].
    #[error("the state snapshot has more than {MAX_READY_FRAMES} frames")]
    TooManyFrames,
    /// The repeated fields of the snapshot hold more entries than
    /// [`MAX_READY_ITEMS`].
    #[error("the state snapshot has more than {MAX_READY_ITEMS} entries")]
    TooManyItems,
}

/// Collects the `Ready` frames of one snapshot.
///
/// ```
/// use parties_proto::snapshot::ReadyAssembler;
/// use parties_proto::v2::{Ready, Role};
///
/// let role = |id| Role { id, ..Role::default() };
/// let first = Ready { more: true, seq: 40, roles: vec![role(1)], ..Ready::default() };
/// let last = Ready { roles: vec![role(2)], ..Ready::default() };
///
/// let mut assembler = ReadyAssembler::new();
/// assert_eq!(assembler.push(first)?, None);
/// let ready = assembler.push(last)?.expect("the last frame completes the snapshot");
/// assert_eq!(ready.seq, 40);
/// assert_eq!(ready.roles, [role(1), role(2)]);
/// assert!(!ready.more);
/// # Ok::<(), parties_proto::snapshot::SnapshotError>(())
/// ```
#[derive(Clone, Debug, Default)]
pub struct ReadyAssembler {
    snapshot: Ready,
    frames: usize,
}

impl ReadyAssembler {
    /// An assembler that has seen no frame yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the next `Ready` frame. Returns the whole snapshot, with `more`
    /// cleared, once the last frame has arrived; the assembler is then empty
    /// again.
    ///
    /// After an error the assembler is empty too, and the connection is
    /// closed.
    pub fn push(&mut self, part: Ready) -> Result<Option<Ready>, SnapshotError> {
        self.frames += 1;
        if self.frames > MAX_READY_FRAMES {
            *self = Self::default();
            return Err(SnapshotError::TooManyFrames);
        }
        if items(&self.snapshot).saturating_add(items(&part)) > MAX_READY_ITEMS {
            *self = Self::default();
            return Err(SnapshotError::TooManyItems);
        }
        let more = part.more;
        merge(&mut self.snapshot, part);
        if more {
            return Ok(None);
        }
        Ok(Some(core::mem::take(self).snapshot))
    }
}

/// How many entries the repeated fields of `ready` hold.
fn items(ready: &Ready) -> usize {
    ready.roles.len()
        + ready.channels.len()
        + ready.channel_permissions.len()
        + ready.voice_states.len()
        + ready.tracks.len()
        + ready.members.len()
        + ready.read_states.len()
}

/// Merges `part` into `snapshot`. The pattern names every field, so a field
/// added to `Ready` does not compile until it is merged here and, when it
/// is repeated, counted in [`items`] and spread by [`ReadyFrames::split`].
fn merge(snapshot: &mut Ready, part: Ready) {
    let Ready {
        more: _,
        seq,
        settings,
        owner_id,
        everyone_role_id,
        me,
        roles,
        channels,
        server_permissions,
        channel_permissions,
        limits,
        voice_states,
        tracks,
        members,
        members_partial,
        member_count,
        read_states,
        picture_cache_key,
    } = part;

    // Fields sent in one frame only: a frame that sets one supplies it.
    if seq != 0 {
        snapshot.seq = seq;
    }
    if owner_id != 0 {
        snapshot.owner_id = owner_id;
    }
    if everyone_role_id != 0 {
        snapshot.everyone_role_id = everyone_role_id;
    }
    if server_permissions != 0 {
        snapshot.server_permissions = server_permissions;
    }
    if member_count != 0 {
        snapshot.member_count = member_count;
    }
    if members_partial {
        snapshot.members_partial = true;
    }
    if settings.is_some() {
        snapshot.settings = settings;
    }
    if me.is_some() {
        snapshot.me = me;
    }
    if limits.is_some() {
        snapshot.limits = limits;
    }
    if !picture_cache_key.is_empty() {
        snapshot.picture_cache_key = picture_cache_key;
    }

    // Repeated fields: appended in the order received.
    snapshot.roles.extend(roles);
    snapshot.channels.extend(channels);
    snapshot.channel_permissions.extend(channel_permissions);
    snapshot.voice_states.extend(voice_states);
    snapshot.tracks.extend(tracks);
    snapshot.members.extend(members);
    snapshot.read_states.extend(read_states);
    snapshot.more = false;
}

// ---------------------------------------------------------------------------
// The server's side
// ---------------------------------------------------------------------------

/// Why a snapshot cannot be sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum SnapshotSplitError {
    /// The repeated fields hold more entries than a client accepts.
    #[error("the state snapshot has {found} entries, more than {MAX_READY_ITEMS}")]
    TooManyItems {
        /// How many entries the snapshot holds.
        found: usize,
    },
    /// The snapshot needs more frames than a client accepts.
    #[error("the state snapshot needs more than {MAX_READY_FRAMES} frames")]
    TooManyFrames,
    /// One entry of a repeated field, or the fields that are sent once, do
    /// not fit a frame by themselves.
    #[error("a part of the state snapshot of {len} bytes does not fit one frame")]
    PartTooLarge {
        /// The encoded length of the part, in bytes.
        len: usize,
    },
}

impl From<PartTooLarge> for SnapshotSplitError {
    fn from(part: PartTooLarge) -> Self {
        Self::PartTooLarge { len: part.0 }
    }
}

/// What the `more` flag costs a frame: one byte of key and one of value.
const MORE_LEN: usize = 2;

/// A state snapshot as the control frames that carry it: `ServerHandshake`
/// frames, each with one `Ready` part.
///
/// The equivalent of `parties_transport::ReadyFrames`, which can move
/// here: the two split a snapshot the same way, and this one also spreads
/// the unread markers.
///
/// ```
/// use parties_proto::snapshot::ReadyFrames;
/// use parties_proto::v2::{Member, Ready};
///
/// let snapshot = Ready {
///     seq: 7,
///     members: vec![Member { user_id: 1, ..Member::default() }],
///     ..Ready::default()
/// };
/// let frames = ReadyFrames::split(snapshot)?;
/// assert_eq!(frames.len(), 1);
/// # Ok::<(), parties_proto::snapshot::SnapshotSplitError>(())
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct ReadyFrames {
    /// Whole frames, length prefix included, in the order they are sent.
    frames: Vec<Bytes>,
}

/// How many frames there are and how long they are together, and nothing
/// of what they hold: the first frame carries the cache key of the
/// server, which is in no log.
impl core::fmt::Debug for ReadyFrames {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ReadyFrames")
            .field("frames", &self.frames.len())
            .field("bytes", &self.frames.iter().map(Bytes::len).sum::<usize>())
            .finish()
    }
}

impl ReadyFrames {
    /// Splits a snapshot into frames of the control stream's size.
    ///
    /// # Errors
    ///
    /// A [`SnapshotSplitError`] when the snapshot is larger than a client
    /// accepts. The server then has to send less: page the member
    /// directory, for example
    /// (`docs/architecture/13-profiles-access-and-hardware-keys.md`
    /// section 2).
    pub fn split(snapshot: Ready) -> Result<Self, SnapshotSplitError> {
        Self::split_with(snapshot, MAX_CONTROL_FRAME_LEN)
    }

    /// Splits a snapshot into frames of at most `max_frame_len` bytes of
    /// message. A limit above the control stream's is lowered to it.
    ///
    /// # Errors
    ///
    /// As [`ReadyFrames::split`].
    pub fn split_with(snapshot: Ready, max_frame_len: usize) -> Result<Self, SnapshotSplitError> {
        let max_frame_len = max_frame_len.min(MAX_CONTROL_FRAME_LEN);
        let found = items(&snapshot);
        if found > MAX_READY_ITEMS {
            return Err(SnapshotSplitError::TooManyItems { found });
        }

        // A frame carries a `ServerHandshake` whose one field is the
        // `Ready` part: a key, a length and the part.
        let budget = max_frame_len
            .saturating_sub(1 + prost::length_delimiter_len(max_frame_len))
            .saturating_sub(MORE_LEN);

        // The pattern of `merge`: every field is named, so a repeated field
        // added to `Ready` cannot be forgotten here.
        let Ready {
            more: _,
            seq,
            settings,
            owner_id,
            everyone_role_id,
            me,
            roles,
            channels,
            server_permissions,
            channel_permissions,
            limits,
            voice_states,
            tracks,
            members,
            members_partial,
            member_count,
            read_states,
            picture_cache_key,
        } = snapshot;

        // The fields that are sent once open the first frame.
        let head = Ready {
            seq,
            settings,
            owner_id,
            everyone_role_id,
            me,
            server_permissions,
            limits,
            members_partial,
            member_count,
            picture_cache_key,
            ..Ready::default()
        };
        let mut packer = Packer::new(head, budget)?;

        // Every repeated field, in the order of its field number.
        for entry in roles {
            packer.push(entry, |part: &mut Ready| &mut part.roles)?;
        }
        for entry in channels {
            packer.push(entry, |part: &mut Ready| &mut part.channels)?;
        }
        for entry in channel_permissions {
            packer.push(entry, |part: &mut Ready| &mut part.channel_permissions)?;
        }
        for entry in voice_states {
            packer.push(entry, |part: &mut Ready| &mut part.voice_states)?;
        }
        for entry in tracks {
            packer.push(entry, |part: &mut Ready| &mut part.tracks)?;
        }
        for entry in members {
            packer.push(entry, |part: &mut Ready| &mut part.members)?;
        }
        for entry in read_states {
            packer.push(entry, |part: &mut Ready| &mut part.read_states)?;
        }

        let parts = packer.finish();
        if parts.len() > MAX_READY_FRAMES {
            return Err(SnapshotSplitError::TooManyFrames);
        }

        let codec = FrameCodec::new(max_frame_len);
        let last = parts.len() - 1;
        let mut frames = Vec::with_capacity(parts.len());
        for (index, mut part) in parts.into_iter().enumerate() {
            part.more = index != last;
            let message = ServerHandshake::from(part);
            let mut frame = BytesMut::new();
            // The budget above is conservative, so this does not fail; if
            // it ever did, the snapshot must not be sent.
            codec
                .encode(&message, &mut frame)
                .map_err(|_| SnapshotSplitError::PartTooLarge {
                    len: message.encoded_len(),
                })?;
            frames.push(frame.freeze());
        }
        Ok(Self { frames })
    }

    /// How many frames the snapshot takes: at least one.
    #[must_use]
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Never true: a snapshot takes at least one frame.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// The frames, length prefixes included, in the order they are sent.
    #[must_use]
    pub fn frames(&self) -> &[Bytes] {
        &self.frames
    }

    /// How many bytes the snapshot takes on the control stream.
    #[must_use]
    pub fn wire_len(&self) -> usize {
        self.frames.iter().map(Bytes::len).sum()
    }
}
