//! Splitting a state snapshot into `Ready` frames
//! (`docs/rust-rewrite/03-protocol-v2.md` section 5.3).
//!
//! A snapshot that does not fit one control frame is sent as several
//! `Ready` frames in a row. Every frame but the last has `more` set, the
//! repeated fields are spread over the frames in the order they hold, and
//! every other field is sent in the first frame only.
//! [`parties_proto::snapshot::ReadyAssembler`] puts the frames back
//! together on the client; splitting and assembling a snapshot gives the
//! snapshot back.
//!
//! The server makes a snapshot when it admits a session, and a snapshot
//! that cannot be sent must be noticed there, before the client is told it
//! was accepted. [`ReadyFrames::split`] is therefore the only way to make a
//! [`ReadyFrames`], and a value of that type is always within the limits a
//! client enforces.

use parties_proto::bytes::{Bytes, BytesMut};
use parties_proto::frame::FrameCodec;
use parties_proto::limits::{MAX_CONTROL_FRAME_LEN, MAX_READY_FRAMES, MAX_READY_ITEMS};
use parties_proto::prost::{self, Message};
use parties_proto::v2::{Ready, ServerHandshake};
use thiserror::Error;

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

/// A state snapshot as the control frames that carry it.
///
/// ```
/// use parties_proto::snapshot::ReadyAssembler;
/// use parties_proto::v2::{Member, Ready};
/// use parties_transport::ReadyFrames;
///
/// let snapshot = Ready {
///     seq: 7,
///     members: vec![Member { user_id: 1, ..Member::default() }],
///     ..Ready::default()
/// };
/// let frames = ReadyFrames::split(snapshot)?;
/// assert_eq!(frames.len(), 1);
/// # Ok::<(), parties_transport::SnapshotSplitError>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadyFrames {
    /// Whole frames, length prefix included, in the order they are sent.
    frames: Vec<Bytes>,
}

/// What the `more` flag costs a frame: one byte of key and one of value.
const MORE_LEN: usize = 2;

/// The most a field key costs: two bytes cover every field number below
/// 2048. The repeated fields of `Ready` need one today.
const MAX_KEY_LEN: usize = 2;

/// What one entry of a repeated field adds to the encoded snapshot, at
/// most: its key, its length and its bytes.
fn entry_cost(len: usize) -> usize {
    MAX_KEY_LEN + prost::length_delimiter_len(len) + len
}

impl ReadyFrames {
    /// Splits a snapshot into frames of the control stream's size.
    ///
    /// # Errors
    ///
    /// A [`SnapshotSplitError`] when the snapshot is larger than a client
    /// accepts. The server then has to send less: page the member
    /// directory, for example
    /// (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md`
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
    pub fn split_with(
        mut snapshot: Ready,
        max_frame_len: usize,
    ) -> Result<Self, SnapshotSplitError> {
        let max_frame_len = max_frame_len.min(MAX_CONTROL_FRAME_LEN);
        let items = snapshot.roles.len()
            + snapshot.channels.len()
            + snapshot.channel_permissions.len()
            + snapshot.voice_states.len()
            + snapshot.tracks.len()
            + snapshot.members.len();
        if items > MAX_READY_ITEMS {
            return Err(SnapshotSplitError::TooManyItems { found: items });
        }

        // A frame carries a `ServerHandshake` whose one field is the
        // `Ready` part: a key, a length and the part.
        let budget = max_frame_len
            .saturating_sub(1 + prost::length_delimiter_len(max_frame_len))
            .saturating_sub(MORE_LEN);

        let roles = core::mem::take(&mut snapshot.roles);
        let channels = core::mem::take(&mut snapshot.channels);
        let channel_permissions = core::mem::take(&mut snapshot.channel_permissions);
        let voice_states = core::mem::take(&mut snapshot.voice_states);
        let tracks = core::mem::take(&mut snapshot.tracks);
        let members = core::mem::take(&mut snapshot.members);

        // What is left holds the fields that are sent once. They open the
        // first frame.
        snapshot.more = false;
        let mut packer = Packer {
            used: snapshot.encoded_len(),
            current: snapshot,
            budget,
            parts: Vec::new(),
        };
        if packer.used > budget {
            return Err(SnapshotSplitError::PartTooLarge { len: packer.used });
        }

        // The pattern of `ReadyAssembler`: every repeated field, in the
        // order of its field number.
        for entry in roles {
            packer.push(entry, |part| &mut part.roles)?;
        }
        for entry in channels {
            packer.push(entry, |part| &mut part.channels)?;
        }
        for entry in channel_permissions {
            packer.push(entry, |part| &mut part.channel_permissions)?;
        }
        for entry in voice_states {
            packer.push(entry, |part| &mut part.voice_states)?;
        }
        for entry in tracks {
            packer.push(entry, |part| &mut part.tracks)?;
        }
        for entry in members {
            packer.push(entry, |part| &mut part.members)?;
        }

        let Packer {
            current, mut parts, ..
        } = packer;
        parts.push(current);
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

/// Fills `Ready` parts up to the budget of a frame.
struct Packer {
    /// The part being filled.
    current: Ready,
    /// An upper bound of the encoded length of `current`.
    used: usize,
    /// The most a part may take, the `more` flag left aside.
    budget: usize,
    /// The parts that are full.
    parts: Vec<Ready>,
}

impl Packer {
    /// Adds one entry of a repeated field, starting a new part when the
    /// current one is full.
    fn push<T: Message>(
        &mut self,
        entry: T,
        field: impl FnOnce(&mut Ready) -> &mut Vec<T>,
    ) -> Result<(), SnapshotSplitError> {
        let len = entry.encoded_len();
        let cost = entry_cost(len);
        if cost > self.budget {
            return Err(SnapshotSplitError::PartTooLarge { len });
        }
        if self.used + cost > self.budget {
            self.parts.push(core::mem::take(&mut self.current));
            self.used = 0;
        }
        field(&mut self.current).push(entry);
        self.used += cost;
        Ok(())
    }
}
