//! The jitter buffer of one source: the sequence logic of
//! `client/src/voice_mixer.cpp` (`VoiceMixer::push_packet`,
//! `VoiceMixer::decode_frame`), without the decoder.
//!
//! A buffer takes the packets of one track as they arrive
//! ([`JitterBuffer::push`]) and is asked once per 20 ms of output what to
//! play ([`JitterBuffer::next_frame`]). The answer is a [`Playout`]: decode
//! this packet, rebuild the frame from the forward error correction of the
//! next packet, conceal, or stay silent. The mixer does what it says with
//! an Opus decoder ([`crate::mixer`]).
//!
//! It is a plain value: no clock, no lock, no I/O. Its only clock is the
//! call of `next_frame`, one per frame of output, as in the C++, where the
//! playback device drove it.
//!
//! # The rules, as in the C++
//!
//! `next_seq` is the sequence number owed to the next output frame.
//!
//! 1. **Prime.** Nothing plays until [`JITTER_PRE_BUFFER`] packets are
//!    queued; then the clock starts at the oldest of them. That depth is
//!    what lets the successor of a lost packet arrive in time for FEC.
//! 2. **Underrun.** With nothing queued the frame is concealed, at most
//!    [`PLC_MAX_FRAMES`] times in a row; then the source goes silent and
//!    primes again. A pause of the sender's gate takes this path: sequence
//!    numbers have no gap across a pause.
//! 3. **Stale fronts** (older than the frame owed) are dropped unplayed.
//!    The clock never goes back.
//! 4. **Resync.** A gap of [`RESYNC_GAP`] frames or more is not loss; the
//!    clock snaps to the packet.
//! 5. **In order.** The packet owed is at the front: decode it.
//! 6. **One lost.** The successor of the frame owed is at the front:
//!    rebuild the frame from its FEC and leave it queued; it is decoded
//!    normally on the next frame.
//! 7. **A longer gap.** Conceal and advance; the last missing frame is
//!    then rebuilt by rule 6. After more than [`PLC_MAX_FRAMES`]
//!    concealed frames in a row the clock snaps to the front.
//!
//! On arrival: a packet older than the frame owed is late and dropped; a
//! sequence number that is already queued is a duplicate and dropped; the
//! queue is kept in order; beyond [`MAX_JITTER_PACKETS`] the oldest packet
//! is evicted and, once playing, the clock moves to the new front. Such an
//! eviction is catching up after a stall, not loss, so nothing is
//! concealed for it.
//!
//! # Where this differs from the C++
//!
//! Each of these is outside what the C++ tests pin down.
//!
//! - **Packets do not wait for ever to be primed.** In the C++ fewer than
//!   four packets stay queued until more arrive, so the end of a short
//!   utterance could play seconds later, glued to the next one. Here a
//!   queue that has not reached the pre-buffer depth after
//!   [`PRIME_TIMEOUT_FRAMES`] frames is played as it is. That bounds the
//!   time a packet can spend in the buffer.
//! - **A straggler cannot restart the clock in the past.** After an
//!   underrun the C++ takes the next packet as the new base whatever its
//!   number, so a delayed copy of a packet that already played would play
//!   again. Here a packet within [`RESYNC_GAP`] frames *behind* the last
//!   packet played is dropped as late; anything else is a sender that
//!   started over and is accepted.
//! - **The first packets may arrive out of order.** In the C++ the first
//!   packet after a pause is the base of the sequence, and one that the
//!   path delayed past its successor is dropped as late although nothing
//!   was played yet: the first word after every such pause lost its first
//!   20 ms. Here, until the clock starts, a packet older than the base
//!   (by less than the queue holds, and not behind a packet played) is
//!   queued and becomes the base.
//! - **A buffer can be told to start over** ([`JitterBuffer::flush`]). A
//!   buffer that is not asked for frames stands still with what it has
//!   queued, and plays it when it is asked again, however long ago that
//!   was: so did the C++. Whoever stops asking for a while flushes it:
//!   the stream mix does when its listener is deafened and when the
//!   output device changes ([`crate::playback`]).
//! - **Memory is fixed.** The C++ allocates a vector per packet. Here a
//!   buffer owns [`MAX_JITTER_PACKETS`] + 1 slots of
//!   [`MAX_PACKET_LEN`] bytes, allocated when it is created, and a packet
//!   longer than a slot is refused.
//!
//! # Known weaknesses kept from the C++
//!
//! - After an underrun, while concealment is still running (up to 200 ms),
//!   the clock runs ahead of the sender, so the first packets of speech
//!   that resumes within that time are late and dropped.
//! - Nothing shortens the delay after a stall: a queue that filled up
//!   stays up to [`MAX_JITTER_PACKETS`] frames deep until the next pause.
//!
//! Both can be fixed with the timestamp protocol 2.0 carries; the rules
//! above do not read it.
//!
//! # Capture stamps
//!
//! A packet may come with the time its first sample was captured
//! ([`JitterBuffer::push_stamped`]): the sound of a shared screen does,
//! on the clock of the share's pictures (`AudioFlags::CAPTURE_CLOCK`,
//! `docs/rust-rewrite/03-protocol-v2.md` section 6.2). The buffer keeps
//! the stamp with the packet and decides nothing by it; after each
//! [`JitterBuffer::next_frame`] it says which capture time the frame it
//! handed out begins at ([`JitterBuffer::frame_stamp`]), so that whoever
//! plays the frame can say which moment of the stream is heard
//! ([`crate::stream_clock`]).
//!
//! # Depth
//!
//! How many packets a buffer waits for and how many it holds is its
//! [`JitterDepth`]. A voice has the depth of the C++
//! ([`JitterDepth::VOICE`]). The sound of a watched stream
//! ([`JitterDepth::STREAM`]) holds more, and because a film has no pauses
//! to catch up in, its buffer follows the path in both directions by
//! itself:
//!
//! - **Too far behind.** While more stays queued than it aims for, it
//!   leaves out a frame now and then ([`JitterDepth::trim_above`]): the
//!   second weakness above.
//! - **Not far enough behind.** When the path got slower, packets arrive
//!   after their frame was concealed, one after the other, and a voice
//!   would be at that until its next pause. Here a few of them in a
//!   second make the buffer prime again
//!   ([`JitterDepth::recenter_after_late`]): one short gap, and it plays
//!   as far behind as the path now needs.

use parties_proto::limits::MAX_AUDIO_PAYLOAD_LEN;

use crate::constants::OPUS_FRAME_SIZE;

/// The most packets a source keeps queued: about 200 ms
/// (`VoiceMixer::MAX_JITTER_PACKETS`).
pub const MAX_JITTER_PACKETS: usize = 10;

/// How many packets are queued before a source starts to play: about
/// 80 ms (`VoiceMixer::JITTER_PRE_BUFFER`).
pub const JITTER_PRE_BUFFER: usize = 4;

/// After this many concealed frames in a row a source goes silent
/// (`VoiceMixer::PLC_MAX_FRAMES`).
pub const PLC_MAX_FRAMES: u32 = 10;

/// A forward gap of this many frames, about 640 ms, is a restarted
/// sequence or a pathological burst, not loss (`VoiceMixer::RESYNC_GAP`).
pub const RESYNC_GAP: i16 = 32;

/// How many frames a queue below the pre-buffer depth waits before it is
/// played as it is: 200 ms. Not in the C++; see the module documentation.
pub const PRIME_TIMEOUT_FRAMES: u32 = 10;

/// The longest packet a buffer stores: the limit of the audio datagram.
pub const MAX_PACKET_LEN: usize = MAX_AUDIO_PAYLOAD_LEN;

/// The most frames a packet can stay in a buffer that is asked for a frame
/// regularly, whatever a peer sends: the wait to prime, then every packet
/// queued before it taking a full concealment run.
pub const MAX_RESIDENCE_FRAMES: u32 =
    PRIME_TIMEOUT_FRAMES + (MAX_JITTER_PACKETS as u32) * (PLC_MAX_FRAMES + 2);

/// The most packets any depth may hold: the positions of a buffer are kept
/// in bytes.
pub const MAX_DEPTH_PACKETS: usize = 64;

/// The most packets the sound of a watched stream keeps queued: 320 ms,
/// a little over what the playout clock of its pictures delays a frame by
/// at most (`parties_media::PLAYOUT_MAX_DELAY_MS`), so that a burst the
/// pictures ride out does not cost the sound a packet.
pub const STREAM_MAX_JITTER_PACKETS: usize = 16;

/// How many packets of a watched stream's sound are queued before it
/// starts to play: 60 ms (`StreamAudioPlayer::kPreBuffer`), one packet
/// less than a voice. A voice waits for the successor of a lost packet,
/// which carries its copy; the music modes of Opus carry none, so that
/// packet buys nothing here. What the depth costs is delay, and the
/// pictures of the stream are held for as long ([`crate::stream_clock`]):
/// measured on loopback (`parties-core`, `tests/stream_sound.rs`), the
/// sound reaches the speakers 96 ms after it was captured with this
/// depth, and about 20 ms later with a packet more. What it buys on a slow path it
/// does not have to buy ahead: the buffer primes again when the path got
/// slower ([`STREAM_RECENTER_AFTER_LATE`]), and behind a path that delays
/// by 20 to 60 ms and loses a twentieth both depths held a tone equally
/// well in the same test.
pub const STREAM_JITTER_PRE_BUFFER: usize = 3;

/// The sound of a watched stream is brought back towards its pre-buffer
/// while more than this many packets are queued: 100 ms.
pub const STREAM_TRIM_ABOVE: usize = STREAM_JITTER_PRE_BUFFER + 2;

/// How many frames in a row a buffer must be over its
/// [`JitterDepth::trim_above`] before it leaves one out: half a second.
/// A burst that drains by itself costs nothing; a queue that stays long
/// loses 20 ms of every 500 until it is back.
pub const TRIM_AFTER_FRAMES: u32 = 25;

/// How many packets of a watched stream's sound may arrive after their
/// frame was concealed, within [`RECENTER_WINDOW_FRAMES`], before the
/// buffer primes again: the third one does it. One or two are a path
/// that hiccuped; more are a path that got slower.
pub const STREAM_RECENTER_AFTER_LATE: u32 = 3;

/// The frames within which late packets are counted for
/// [`JitterDepth::recenter_after_late`]: one second.
pub const RECENTER_WINDOW_FRAMES: u32 = 50;

/// How deep a jitter buffer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct JitterDepth {
    /// How many packets are queued before a source starts to play.
    pub pre_buffer: usize,
    /// The most packets kept queued; beyond it the oldest is evicted. At
    /// most [`MAX_DEPTH_PACKETS`] and at least `pre_buffer`:
    /// [`JitterBuffer::with_depth`] brings a depth into that range.
    pub max_packets: usize,
    /// While more packets than this stay queued for
    /// [`TRIM_AFTER_FRAMES`] frames, one frame is left out, so that the
    /// delay a stall left behind goes away without a pause of the sender.
    /// `None`: the delay stays until the next pause, as in the C++.
    pub trim_above: Option<usize>,
    /// When this many packets arrived after their frame was concealed
    /// within [`RECENTER_WINDOW_FRAMES`] frames, the buffer primes again:
    /// it plays nothing until its pre-buffer is there, and then as far
    /// behind as the path needs now. `None`: late packets are dropped one
    /// by one until the next pause, as in the C++.
    pub recenter_after_late: Option<u32>,
}

impl JitterDepth {
    /// The depth of a voice, as in the C++: [`JITTER_PRE_BUFFER`] and
    /// [`MAX_JITTER_PACKETS`], never trimmed and never primed again while
    /// it plays.
    pub const VOICE: Self = Self {
        pre_buffer: JITTER_PRE_BUFFER,
        max_packets: MAX_JITTER_PACKETS,
        trim_above: None,
        recenter_after_late: None,
    };

    /// The depth of the sound of a watched stream:
    /// [`STREAM_JITTER_PRE_BUFFER`], [`STREAM_MAX_JITTER_PACKETS`], trimmed
    /// above [`STREAM_TRIM_ABOVE`], primed again after
    /// [`STREAM_RECENTER_AFTER_LATE`] late packets.
    pub const STREAM: Self = Self {
        pre_buffer: STREAM_JITTER_PRE_BUFFER,
        max_packets: STREAM_MAX_JITTER_PACKETS,
        trim_above: Some(STREAM_TRIM_ABOVE),
        recenter_after_late: Some(STREAM_RECENTER_AFTER_LATE),
    };

    /// The depth with its numbers inside their ranges.
    const fn bounded(self) -> Self {
        let max_packets = if self.max_packets > MAX_DEPTH_PACKETS {
            MAX_DEPTH_PACKETS
        } else if self.max_packets == 0 {
            1
        } else {
            self.max_packets
        };
        let pre_buffer = if self.pre_buffer > max_packets {
            max_packets
        } else if self.pre_buffer == 0 {
            1
        } else {
            self.pre_buffer
        };
        Self {
            pre_buffer,
            max_packets,
            trim_above: self.trim_above,
            recenter_after_late: self.recenter_after_late,
        }
    }
}

impl Default for JitterDepth {
    fn default() -> Self {
        Self::VOICE
    }
}

/// The signed distance from `a` to `b` in sequence space: positive when
/// `b` is ahead of `a` (`seq_diff`).
#[must_use]
pub const fn seq_diff(a: u16, b: u16) -> i16 {
    b.wrapping_sub(a) as i16
}

/// How frames were produced, summed over the life of a buffer or of a
/// mixer (`VoiceMixer::DecodeStats`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DecodeStats {
    /// Frames decoded from their own packet, in order.
    pub normal: u64,
    /// Lost frames rebuilt from the FEC of the next packet.
    pub fec: u64,
    /// Frames concealed: no packet and no successor.
    pub plc: u64,
    /// Times the clock jumped forward: after an overrun, a large gap, or a
    /// concealment run that ended.
    pub resync: u64,
    /// Times a buffer that played primed again because packets kept
    /// arriving late ([`JitterDepth::recenter_after_late`]).
    pub recentered: u64,
}

impl DecodeStats {
    /// Adds the counts of `other`.
    pub fn add(&mut self, other: &Self) {
        self.normal = self.normal.wrapping_add(other.normal);
        self.fec = self.fec.wrapping_add(other.fec);
        self.plc = self.plc.wrapping_add(other.plc);
        self.resync = self.resync.wrapping_add(other.resync);
        self.recentered = self.recentered.wrapping_add(other.recentered);
    }
}

/// Packets a buffer did not play, by reason.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DropStats {
    /// Arrived after the frame they belong to.
    pub late: u64,
    /// Arrived twice.
    pub duplicate: u64,
    /// Longer than [`MAX_PACKET_LEN`].
    pub oversized: u64,
    /// Evicted from a full queue, or found stale at the front.
    pub evicted: u64,
    /// Left out to shorten a queue that stayed long
    /// ([`JitterDepth::trim_above`]).
    pub trimmed: u64,
}

impl DropStats {
    /// Adds the counts of `other`.
    pub fn add(&mut self, other: &Self) {
        self.late = self.late.wrapping_add(other.late);
        self.duplicate = self.duplicate.wrapping_add(other.duplicate);
        self.oversized = self.oversized.wrapping_add(other.oversized);
        self.evicted = self.evicted.wrapping_add(other.evicted);
        self.trimmed = self.trimmed.wrapping_add(other.trimmed);
    }
}

/// What became of a packet given to [`JitterBuffer::push`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushOutcome {
    /// The packet is queued.
    Queued,
    /// The packet is queued and the queue was full: its oldest packet was
    /// evicted.
    QueuedEvicting {
        /// The sequence number of the evicted packet. It can be the packet
        /// just pushed, when that one is the oldest.
        evicted_seq: u16,
        /// Whether the clock moved forward to the new front.
        resynced: bool,
    },
    /// The frame the packet belongs to has been played or skipped.
    Late,
    /// A packet with this sequence number is queued already.
    Duplicate,
    /// The payload is longer than [`MAX_PACKET_LEN`].
    TooLong,
}

impl PushOutcome {
    /// Whether the packet was accepted.
    #[must_use]
    pub const fn is_queued(self) -> bool {
        matches!(self, Self::Queued | Self::QueuedEvicting { .. })
    }
}

/// What to play for one 20 ms frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Playout<'a> {
    /// Nothing: the source is not playing. Output silence and leave the
    /// decoder alone.
    Silence,
    /// Decode this packet: it is the one owed.
    Normal {
        /// Its sequence number.
        seq: u16,
        /// Its payload.
        payload: &'a [u8],
    },
    /// The packet owed is lost and its successor is here: rebuild the frame
    /// from the successor's forward error correction. The successor stays
    /// queued and comes back as [`Playout::Normal`] on the next frame.
    Fec {
        /// The sequence number of the lost frame.
        seq: u16,
        /// The payload of the packet after it.
        next_payload: &'a [u8],
    },
    /// Conceal: no packet for this frame and no successor.
    Conceal {
        /// The sequence number of the frame.
        seq: u16,
    },
}

#[derive(Clone, Copy)]
struct Slot {
    seq: u16,
    len: u16,
    /// When the first sample of the packet was captured, in samples at
    /// 48 kHz on its sender's capture clock, when the packet says.
    stamp: Option<u32>,
    data: [u8; MAX_PACKET_LEN],
}

impl Slot {
    const EMPTY: Self = Self {
        seq: 0,
        len: 0,
        stamp: None,
        data: [0; MAX_PACKET_LEN],
    };

    fn payload(&self) -> &[u8] {
        &self.data[..usize::from(self.len)]
    }
}

/// The jitter buffer of one source. See the module documentation.
///
/// Creating one allocates its slots, about 11 KiB for a voice; nothing
/// else does.
#[derive(Clone)]
pub struct JitterBuffer {
    depth: JitterDepth,
    /// One slot more than the bound: a packet is inserted before the
    /// oldest is evicted.
    slots: Box<[Slot]>,
    /// A permutation of the slot indices. The first `len` entries are the
    /// queued packets, oldest first; the rest are free slots.
    order: Box<[u8]>,
    len: usize,
    /// Enough packets were buffered and the clock is running (`primed`).
    primed: bool,
    /// A packet has set the base of the sequence (`has_seq`).
    has_seq: bool,
    /// The base was set by an arrival and the clock has not started from
    /// it yet: an older packet may still lower it.
    base_unplayed: bool,
    /// The sequence number owed to the next frame (`next_seq`).
    next_seq: u16,
    /// Frames without a packet in a row (`consecutive_empty`).
    consecutive_empty: u32,
    /// Frames a non-empty queue has waited to reach the pre-buffer depth.
    prime_wait: u32,
    /// Frames in a row the queue was longer than the depth aims for.
    over_target: u32,
    /// Packets that arrived after their frame was concealed, within the
    /// window that is running.
    late_count: u32,
    /// Frames of that window that have passed.
    late_window: u32,
    /// One past the last packet that was decoded, if any.
    played_until: Option<u16>,
    /// The capture stamp the frame of the last [`Self::next_frame`]
    /// begins at, when a packet said.
    frame_stamp: Option<u32>,
    stats: DecodeStats,
    drops: DropStats,
}

impl core::fmt::Debug for JitterBuffer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("JitterBuffer")
            .field("queued", &self.len)
            .field("primed", &self.primed)
            .field("next_seq", &self.next_seq)
            .field("consecutive_empty", &self.consecutive_empty)
            .field("stats", &self.stats)
            .field("drops", &self.drops)
            .finish_non_exhaustive()
    }
}

impl Default for JitterBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl JitterBuffer {
    /// An empty buffer of the depth of a voice ([`JitterDepth::VOICE`]).
    #[must_use]
    pub fn new() -> Self {
        Self::with_depth(JitterDepth::VOICE)
    }

    /// An empty buffer of the given depth, brought into its ranges.
    #[must_use]
    pub fn with_depth(depth: JitterDepth) -> Self {
        let depth = depth.bounded();
        let slots = depth.max_packets + 1;
        // At most `MAX_DEPTH_PACKETS` + 1: an index fits a byte.
        let order: Vec<u8> = (0..slots).map(|index| index as u8).collect();
        Self {
            depth,
            slots: vec![Slot::EMPTY; slots].into_boxed_slice(),
            order: order.into_boxed_slice(),
            len: 0,
            primed: false,
            has_seq: false,
            base_unplayed: false,
            next_seq: 0,
            consecutive_empty: 0,
            prime_wait: 0,
            over_target: 0,
            late_count: 0,
            late_window: 0,
            played_until: None,
            frame_stamp: None,
            stats: DecodeStats::default(),
            drops: DropStats::default(),
        }
    }

    /// The depth of the buffer.
    #[must_use]
    pub const fn depth(&self) -> JitterDepth {
        self.depth
    }

    /// How many packets are queued: at most [`JitterDepth::max_packets`],
    /// which is [`MAX_JITTER_PACKETS`] for a voice.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether no packet is queued.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Whether the source is playing: it has buffered enough and has not
    /// run dry since.
    #[cfg(test)]
    #[must_use]
    pub const fn is_primed(&self) -> bool {
        self.primed
    }

    /// The sequence numbers queued, oldest first.
    pub fn queued(&self) -> impl Iterator<Item = u16> + '_ {
        self.order[..self.len]
            .iter()
            .map(|&slot| self.slots[usize::from(slot)].seq)
    }

    /// How frames were produced so far.
    #[must_use]
    pub const fn stats(&self) -> DecodeStats {
        self.stats
    }

    /// Packets that were not played, so far.
    #[must_use]
    pub const fn drops(&self) -> DropStats {
        self.drops
    }

    /// The bytes a buffer of the depth of a voice holds for packets,
    /// queued or not: a constant.
    #[cfg(test)]
    #[must_use]
    pub const fn capacity_bytes() -> usize {
        (MAX_JITTER_PACKETS + 1) * MAX_PACKET_LEN
    }

    fn slot_at(&self, position: usize) -> &Slot {
        &self.slots[usize::from(self.order[position])]
    }

    fn front_seq(&self) -> u16 {
        self.slot_at(0).seq
    }

    /// Removes the front of the queue and returns the index of its slot,
    /// which stays intact until the next packet is stored.
    fn pop_front(&mut self) -> usize {
        debug_assert!(self.len > 0);
        let slot = self.order[0];
        self.order[..self.len].rotate_left(1);
        self.len -= 1;
        usize::from(slot)
    }

    /// The capture time the frame begins at that the last
    /// [`next_frame`](Self::next_frame) handed out, in samples at 48 kHz
    /// on the sender's capture clock: the stamp of the packet for
    /// [`Playout::Normal`], one frame before the stamp of the packet the
    /// frame is rebuilt from for [`Playout::Fec`]. `None` when that packet
    /// came without a stamp, and for a frame that is concealed or silent:
    /// a concealed frame follows the one before it, which the caller
    /// knows.
    #[must_use]
    pub const fn frame_stamp(&self) -> Option<u32> {
        self.frame_stamp
    }

    /// Throws away what is queued and stops playing: the source was not
    /// played for a while (its listener was deafened, the device was
    /// gone), and what it holds is from before. Not in the C++, where a
    /// buffer that stood still played its old packets when it was pulled
    /// again. The packets count as evicted; the next packet that arrives
    /// sets the sequence anew, and the buffer primes as at its start.
    pub fn flush(&mut self) {
        self.drops.evicted = self.drops.evicted.wrapping_add(self.len as u64);
        self.len = 0;
        self.primed = false;
        self.has_seq = false;
        self.consecutive_empty = 0;
        self.prime_wait = 0;
        self.over_target = 0;
        self.late_count = 0;
        self.late_window = 0;
        // What comes after a pause is not a straggler of what was played
        // before it, whatever its number.
        self.played_until = None;
        self.frame_stamp = None;
    }

    /// Takes a packet as it arrives (`VoiceMixer::push_packet`), without
    /// a capture stamp.
    pub fn push(&mut self, seq: u16, payload: &[u8]) -> PushOutcome {
        self.push_stamped(seq, None, payload)
    }

    /// Takes a packet as it arrives, with the time its first sample was
    /// captured when its sender says: see "Capture stamps" in the
    /// [module documentation](self).
    pub fn push_stamped(&mut self, seq: u16, stamp: Option<u32>, payload: &[u8]) -> PushOutcome {
        let Ok(payload_len) = u16::try_from(payload.len()) else {
            self.drops.oversized += 1;
            return PushOutcome::TooLong;
        };
        if payload.len() > MAX_PACKET_LEN {
            self.drops.oversized += 1;
            return PushOutcome::TooLong;
        }

        // The first packet sets the base of the sequence.
        if !self.has_seq {
            // Not in the C++: a straggler from before the underrun must not
            // become the base.
            if let Some(played_until) = self.played_until {
                let behind = seq_diff(played_until, seq);
                if behind < 0 && behind > -RESYNC_GAP {
                    self.drops.late += 1;
                    return PushOutcome::Late;
                }
            }
            self.next_seq = seq;
            self.has_seq = true;
            self.base_unplayed = true;
        }

        // Too old: its frame has been played or skipped. Not in the C++:
        // before the clock starts from the base, nothing was played or
        // skipped, and a packet the path delayed past the base becomes it.
        let behind = seq_diff(self.next_seq, seq);
        if behind < 0 {
            let behind_played = self
                .played_until
                .map(|played_until| seq_diff(played_until, seq))
                .is_some_and(|diff| diff < 0 && diff > -RESYNC_GAP);
            let lowers_base = self.base_unplayed
                && !behind_played
                && usize::from(behind.unsigned_abs()) < self.depth.max_packets;
            if !lowers_base {
                self.drops.late += 1;
                self.note_late(seq);
                return PushOutcome::Late;
            }
            self.next_seq = seq;
        }

        // Find where it goes, from the back: packets mostly arrive in
        // order.
        let mut insert_at = self.len;
        for position in (1..=self.len).rev() {
            let distance = seq_diff(self.slot_at(position - 1).seq, seq);
            if distance == 0 {
                self.drops.duplicate += 1;
                return PushOutcome::Duplicate;
            }
            if distance > 0 {
                insert_at = position;
                break;
            }
            insert_at = position - 1;
        }

        // Store it in the first free slot and move that slot into place.
        let slot_index = self.order[self.len];
        let slot = &mut self.slots[usize::from(slot_index)];
        slot.seq = seq;
        slot.len = payload_len;
        slot.stamp = stamp;
        slot.data[..payload.len()].copy_from_slice(payload);
        self.order[insert_at..=self.len].rotate_right(1);
        self.len += 1;

        // Keep the newest window. An eviction is catching up, not loss:
        // concealing the evicted frame would leave the queue full, and every
        // later arrival would evict the next packet owed.
        if self.len > self.depth.max_packets {
            let evicted = self.pop_front();
            let evicted_seq = self.slots[evicted].seq;
            self.drops.evicted += 1;
            let front = self.front_seq();
            let mut resynced = false;
            if self.primed && seq_diff(self.next_seq, front) > 0 {
                self.next_seq = front;
                self.consecutive_empty = 0;
                self.stats.resync += 1;
                resynced = true;
            }
            return PushOutcome::QueuedEvicting {
                evicted_seq,
                resynced,
            };
        }
        PushOutcome::Queued
    }

    /// A packet arrived too late. Not in the C++: when it would have been
    /// played had the buffer been further behind, it counts towards
    /// priming again ([`JitterDepth::recenter_after_late`]). A second copy
    /// of a packet counts like any late packet: the transport delivers a
    /// datagram once, and a sender that repeats old numbers only makes
    /// its own sound stand for a moment.
    fn note_late(&mut self, seq: u16) {
        let Some(limit) = self.depth.recenter_after_late else {
            return;
        };
        // Only while playing, and only a packet a deeper buffer would have
        // played: one that is further behind than the buffer can hold says
        // nothing a longer wait could answer.
        let behind = -i32::from(seq_diff(self.next_seq, seq));
        if !self.primed || behind > self.depth.max_packets as i32 {
            return;
        }
        self.late_count += 1;
        if self.late_count >= limit {
            // The clock stands until the pre-buffer is there again, and
            // goes on from the oldest packet that is queued then: the
            // buffer is as far behind as the path needs now.
            self.late_count = 0;
            self.late_window = 0;
            self.primed = false;
            self.prime_wait = 0;
            self.consecutive_empty = 0;
            self.stats.recentered += 1;
        }
    }

    /// Says what to play for the next 20 ms frame and advances the clock
    /// (`VoiceMixer::decode_frame`). The payload it returns is borrowed
    /// from the buffer until the next call.
    pub fn next_frame(&mut self) -> Playout<'_> {
        self.frame_stamp = None;
        // The window late packets are counted in.
        if self.depth.recenter_after_late.is_some() {
            self.late_window += 1;
            if self.late_window >= RECENTER_WINDOW_FRAMES {
                self.late_window = 0;
                self.late_count = 0;
            }
        }

        // 1. Prime: buffer packets before the first frame, then start the
        //    clock at the oldest of them.
        if !self.primed {
            if self.len < self.depth.pre_buffer {
                if self.len == 0 {
                    self.prime_wait = 0;
                    return Playout::Silence;
                }
                // Not in the C++: do not hold a few packets for ever.
                self.prime_wait += 1;
                if self.prime_wait <= PRIME_TIMEOUT_FRAMES {
                    return Playout::Silence;
                }
            }
            self.primed = true;
            self.base_unplayed = false;
            self.prime_wait = 0;
            self.over_target = 0;
            self.next_seq = self.front_seq();
        }

        // Not in the C++: a queue that stays longer than the depth aims
        // for loses its oldest packet, unplayed. A stall of the path left
        // that delay behind, and a source without pauses would keep it.
        if let Some(target) = self.depth.trim_above {
            // At least one packet stays: the one the clock goes on from.
            if self.len > target.max(1) {
                self.over_target += 1;
                if self.over_target >= TRIM_AFTER_FRAMES {
                    self.over_target = 0;
                    self.pop_front();
                    self.drops.trimmed += 1;
                    // The frame owed is the new front: nothing is
                    // concealed for what was left out.
                    if seq_diff(self.next_seq, self.front_seq()) > 0 {
                        self.next_seq = self.front_seq();
                    }
                }
            } else {
                self.over_target = 0;
            }
        }

        // 2. Underrun: nothing to rebuild from. Conceal for a while, then
        //    go silent and prime again.
        if self.len == 0 {
            self.consecutive_empty = self.consecutive_empty.saturating_add(1);
            if self.consecutive_empty <= PLC_MAX_FRAMES {
                return self.conceal();
            }
            self.primed = false;
            self.has_seq = false;
            return Playout::Silence;
        }

        // 3. Drop fronts older than the frame owed, unplayed.
        while self.len > 0 && seq_diff(self.next_seq, self.front_seq()) < 0 {
            self.pop_front();
            self.drops.evicted += 1;
        }
        if self.len == 0 {
            self.consecutive_empty = self.consecutive_empty.saturating_add(1);
            return self.conceal();
        }

        let front = self.front_seq();
        // 0: the frame owed is here. More: frames are missing before it.
        let mut gap = seq_diff(self.next_seq, front);

        // 4. Resync: a gap this large is not loss.
        if gap >= RESYNC_GAP {
            self.next_seq = front;
            gap = 0;
            self.stats.resync += 1;
        }

        // 5. In order.
        if gap == 0 {
            return self.decode_front();
        }

        // 6. One frame lost, its successor is at the front: rebuild it from
        //    the successor's FEC. The successor is not consumed.
        if gap == 1 {
            let seq = self.next_seq;
            self.next_seq = self.next_seq.wrapping_add(1);
            self.consecutive_empty = 0;
            self.stats.fec += 1;
            // The lost frame was captured one frame before its successor.
            self.frame_stamp = self
                .slot_at(0)
                .stamp
                .map(|stamp| stamp.wrapping_sub(OPUS_FRAME_SIZE as u32));
            return Playout::Fec {
                seq,
                next_payload: self.slot_at(0).payload(),
            };
        }

        // 7. A longer gap: conceal and advance. Bound the run, then snap to
        //    the front.
        self.consecutive_empty = self.consecutive_empty.saturating_add(1);
        if self.consecutive_empty > PLC_MAX_FRAMES {
            self.next_seq = front;
            self.stats.resync += 1;
            return self.decode_front();
        }
        self.conceal()
    }

    /// Rules 5 and the end of 7: consume the front.
    fn decode_front(&mut self) -> Playout<'_> {
        let slot = self.pop_front();
        let seq = self.slots[slot].seq;
        self.next_seq = seq.wrapping_add(1);
        self.played_until = Some(self.next_seq);
        self.frame_stamp = self.slots[slot].stamp;
        self.consecutive_empty = 0;
        self.stats.normal += 1;
        Playout::Normal {
            seq,
            payload: self.slots[slot].payload(),
        }
    }

    fn conceal(&mut self) -> Playout<'_> {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        self.stats.plc += 1;
        Playout::Conceal { seq }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(seq: u16) -> [u8; 3] {
        let [low, high] = seq.to_le_bytes();
        [low, high, 0xAB]
    }

    fn push(buffer: &mut JitterBuffer, seq: u16) -> PushOutcome {
        buffer.push(seq, &payload(seq))
    }

    /// Queues `seqs` and primes the buffer.
    fn primed(seqs: core::ops::Range<u16>) -> JitterBuffer {
        let mut buffer = JitterBuffer::new();
        for seq in seqs {
            assert_eq!(push(&mut buffer, seq), PushOutcome::Queued);
        }
        buffer
    }

    fn expect_normal(buffer: &mut JitterBuffer, seq: u16) {
        match buffer.next_frame() {
            Playout::Normal {
                seq: got,
                payload: bytes,
            } => {
                assert_eq!(got, seq);
                assert_eq!(bytes, &payload(seq)[..]);
            }
            other => panic!("expected packet {seq}, got {other:?}"),
        }
    }

    #[test]
    fn sequence_distance_wraps() {
        assert_eq!(seq_diff(0, 1), 1);
        assert_eq!(seq_diff(1, 0), -1);
        assert_eq!(seq_diff(65_535, 0), 1);
        assert_eq!(seq_diff(0, 65_535), -1);
        assert_eq!(seq_diff(100, 100), 0);
        assert_eq!(seq_diff(0, 32_767), 32_767);
        assert_eq!(seq_diff(0, 32_768), -32_768);
    }

    #[test]
    fn nothing_plays_before_the_pre_buffer_is_full() {
        let mut buffer = JitterBuffer::new();
        assert_eq!(buffer.next_frame(), Playout::Silence);
        for seq in 0..3 {
            push(&mut buffer, seq);
            assert_eq!(buffer.next_frame(), Playout::Silence);
            assert!(!buffer.is_primed());
        }
        push(&mut buffer, 3);
        expect_normal(&mut buffer, 0);
        assert!(buffer.is_primed());
        expect_normal(&mut buffer, 1);
        assert_eq!(buffer.stats().normal, 2);
    }

    #[test]
    fn a_short_burst_plays_after_the_prime_timeout() {
        let mut buffer = JitterBuffer::new();
        push(&mut buffer, 7);
        push(&mut buffer, 8);
        for _ in 0..PRIME_TIMEOUT_FRAMES {
            assert_eq!(buffer.next_frame(), Playout::Silence);
        }
        expect_normal(&mut buffer, 7);
        expect_normal(&mut buffer, 8);
        assert!(matches!(buffer.next_frame(), Playout::Conceal { seq: 9 }));
    }

    #[test]
    fn packets_are_put_in_order_and_duplicates_dropped() {
        let mut buffer = JitterBuffer::new();
        for seq in [10, 13, 11, 12] {
            assert_eq!(push(&mut buffer, seq), PushOutcome::Queued);
        }
        assert_eq!(push(&mut buffer, 12), PushOutcome::Duplicate);
        assert_eq!(push(&mut buffer, 10), PushOutcome::Duplicate);
        assert_eq!(buffer.queued().collect::<Vec<_>>(), [10, 11, 12, 13]);
        for seq in 10..14 {
            expect_normal(&mut buffer, seq);
        }
        assert_eq!(buffer.drops().duplicate, 2);
    }

    #[test]
    fn a_packet_older_than_the_first_one_is_played_first_when_it_comes_before_the_clock() {
        // The first packet is the base of the sequence in the C++, and an
        // older one is late. Here it is the base until the clock starts.
        let mut buffer = JitterBuffer::new();
        push(&mut buffer, 5);
        assert_eq!(push(&mut buffer, 4), PushOutcome::Queued);
        assert_eq!(push(&mut buffer, 6), PushOutcome::Queued);
        assert_eq!(push(&mut buffer, 3), PushOutcome::Queued);
        for seq in 3..7 {
            expect_normal(&mut buffer, seq);
        }
        // Once it plays, an older packet is late again.
        assert_eq!(push(&mut buffer, 2), PushOutcome::Late);
        assert_eq!(buffer.drops().late, 1);
    }

    #[test]
    fn before_the_clock_a_packet_far_behind_the_base_or_behind_what_played_is_late() {
        let mut buffer = JitterBuffer::new();
        push(&mut buffer, 100);
        // Further behind than the queue holds.
        assert_eq!(
            push(&mut buffer, 100 - MAX_JITTER_PACKETS as u16),
            PushOutcome::Late
        );
        // After a pause: a straggler of the words before it.
        let mut buffer = primed(0..4);
        for seq in 0..4 {
            expect_normal(&mut buffer, seq);
        }
        for _ in 0..=PLC_MAX_FRAMES {
            buffer.next_frame();
        }
        assert_eq!(push(&mut buffer, 5), PushOutcome::Queued);
        assert_eq!(push(&mut buffer, 3), PushOutcome::Late);
        assert_eq!(push(&mut buffer, 4), PushOutcome::Queued);
    }

    #[test]
    fn a_packet_for_a_played_frame_is_late() {
        let mut buffer = primed(0..4);
        expect_normal(&mut buffer, 0);
        assert_eq!(push(&mut buffer, 0), PushOutcome::Late);
        assert_eq!(push(&mut buffer, 4), PushOutcome::Queued);
    }

    #[test]
    fn one_lost_packet_is_rebuilt_from_its_successor() {
        let mut buffer = JitterBuffer::new();
        for seq in [0, 1, 3, 4] {
            push(&mut buffer, seq);
        }
        expect_normal(&mut buffer, 0);
        expect_normal(&mut buffer, 1);
        match buffer.next_frame() {
            Playout::Fec { seq, next_payload } => {
                assert_eq!(seq, 2);
                assert_eq!(next_payload, &payload(3)[..]);
            }
            other => panic!("expected FEC, got {other:?}"),
        }
        // The successor was not consumed.
        expect_normal(&mut buffer, 3);
        expect_normal(&mut buffer, 4);
        let stats = buffer.stats();
        assert_eq!(
            (stats.normal, stats.fec, stats.plc, stats.resync),
            (4, 1, 0, 0)
        );
    }

    #[test]
    fn a_burst_is_concealed_and_its_last_frame_rebuilt() {
        let mut buffer = JitterBuffer::new();
        for seq in [0, 1, 5, 6] {
            push(&mut buffer, seq);
        }
        expect_normal(&mut buffer, 0);
        expect_normal(&mut buffer, 1);
        assert_eq!(buffer.next_frame(), Playout::Conceal { seq: 2 });
        assert_eq!(buffer.next_frame(), Playout::Conceal { seq: 3 });
        assert!(matches!(buffer.next_frame(), Playout::Fec { seq: 4, .. }));
        expect_normal(&mut buffer, 5);
        let stats = buffer.stats();
        assert_eq!(
            (stats.normal, stats.fec, stats.plc, stats.resync),
            (3, 1, 2, 0)
        );
    }

    #[test]
    fn an_underrun_is_concealed_ten_times_then_silent() {
        let mut buffer = primed(0..4);
        for seq in 0..4 {
            expect_normal(&mut buffer, seq);
        }
        for frame in 0..PLC_MAX_FRAMES {
            assert_eq!(
                buffer.next_frame(),
                Playout::Conceal {
                    seq: 4 + frame as u16
                }
            );
        }
        assert_eq!(buffer.next_frame(), Playout::Silence);
        assert!(!buffer.is_primed());
        assert_eq!(buffer.next_frame(), Playout::Silence);
        assert_eq!(buffer.stats().plc, u64::from(PLC_MAX_FRAMES));
    }

    #[test]
    fn speech_that_resumes_during_concealment_is_late_as_in_the_c_plus_plus() {
        let mut buffer = primed(0..4);
        for seq in 0..4 {
            expect_normal(&mut buffer, seq);
        }
        // Three frames of underrun, then the sender continues at 4.
        for _ in 0..3 {
            assert!(matches!(buffer.next_frame(), Playout::Conceal { .. }));
        }
        assert_eq!(push(&mut buffer, 4), PushOutcome::Late);
    }

    #[test]
    fn after_the_silence_the_sender_continues_where_it_stopped() {
        let mut buffer = primed(0..4);
        for seq in 0..4 {
            expect_normal(&mut buffer, seq);
        }
        for _ in 0..=PLC_MAX_FRAMES {
            buffer.next_frame();
        }
        assert!(!buffer.is_primed());
        // Sequence numbers have no gap across a pause.
        for seq in 4..8 {
            assert_eq!(push(&mut buffer, seq), PushOutcome::Queued);
        }
        expect_normal(&mut buffer, 4);
    }

    #[test]
    fn a_straggler_after_the_silence_does_not_replay() {
        let mut buffer = primed(0..4);
        for seq in 0..4 {
            expect_normal(&mut buffer, seq);
        }
        for _ in 0..=PLC_MAX_FRAMES {
            buffer.next_frame();
        }
        // A delayed copy of packet 2, which has played.
        assert_eq!(push(&mut buffer, 2), PushOutcome::Late);
        assert_eq!(buffer.len(), 0);
        // A sender that started over far away is taken as it is.
        assert_eq!(push(&mut buffer, 40_000), PushOutcome::Queued);
    }

    #[test]
    fn a_large_gap_snaps_the_clock() {
        let mut buffer = primed(0..4);
        expect_normal(&mut buffer, 0);
        for seq in 1..4 {
            expect_normal(&mut buffer, seq);
        }
        // The next packet is 32 frames ahead of the one owed (4).
        push(&mut buffer, 36);
        expect_normal(&mut buffer, 36);
        assert_eq!(buffer.stats().resync, 1);
        assert_eq!(buffer.stats().plc, 0);
    }

    #[test]
    fn a_long_gap_is_concealed_ten_times_then_skipped() {
        let mut buffer = primed(0..4);
        for seq in 0..4 {
            expect_normal(&mut buffer, seq);
        }
        // 20 frames are missing: fewer than the resync gap.
        push(&mut buffer, 24);
        for frame in 0..PLC_MAX_FRAMES {
            assert_eq!(
                buffer.next_frame(),
                Playout::Conceal {
                    seq: 4 + frame as u16
                }
            );
        }
        expect_normal(&mut buffer, 24);
        let stats = buffer.stats();
        assert_eq!((stats.plc, stats.resync), (10, 1));
    }

    #[test]
    fn a_full_queue_keeps_the_newest_and_moves_the_clock() {
        let mut buffer = primed(0..4);
        expect_normal(&mut buffer, 0);
        // A stall: ten more packets arrive with no frame asked for.
        for seq in 4..11 {
            assert_eq!(push(&mut buffer, seq), PushOutcome::Queued);
        }
        assert_eq!(buffer.len(), MAX_JITTER_PACKETS);
        assert_eq!(
            push(&mut buffer, 11),
            PushOutcome::QueuedEvicting {
                evicted_seq: 1,
                resynced: true
            }
        );
        assert_eq!(buffer.len(), MAX_JITTER_PACKETS);
        expect_normal(&mut buffer, 2);
        let stats = buffer.stats();
        assert_eq!((stats.fec, stats.plc, stats.resync), (0, 0, 1));
        assert_eq!(buffer.drops().evicted, 1);
    }

    #[test]
    fn a_full_queue_before_playing_evicts_without_a_resync() {
        // More than the bound arrives before the first frame is asked for.
        let mut buffer = JitterBuffer::new();
        for seq in 0..10 {
            push(&mut buffer, seq);
        }
        assert_eq!(
            push(&mut buffer, 10),
            PushOutcome::QueuedEvicting {
                evicted_seq: 0,
                resynced: false
            }
        );
        expect_normal(&mut buffer, 1);
        assert_eq!(buffer.stats().resync, 0);
    }

    #[test]
    fn the_sequence_wraps_without_a_hitch() {
        let mut buffer = JitterBuffer::new();
        let base = 65_533_u16;
        for offset in 0..8u16 {
            push(&mut buffer, base.wrapping_add(offset));
        }
        for offset in 0..8u16 {
            expect_normal(&mut buffer, base.wrapping_add(offset));
        }
        let stats = buffer.stats();
        assert_eq!(
            (stats.normal, stats.fec, stats.plc, stats.resync),
            (8, 0, 0, 0)
        );
    }

    #[test]
    fn an_oversized_packet_is_refused() {
        let mut buffer = JitterBuffer::new();
        let long = vec![0u8; MAX_PACKET_LEN + 1];
        assert_eq!(buffer.push(0, &long), PushOutcome::TooLong);
        assert_eq!(buffer.push(0, &long[..MAX_PACKET_LEN]), PushOutcome::Queued);
        let huge = vec![0u8; 70_000];
        assert_eq!(buffer.push(1, &huge), PushOutcome::TooLong);
        assert_eq!(buffer.drops().oversized, 2);
        assert_eq!(JitterBuffer::capacity_bytes(), 11_000);
    }

    #[test]
    fn a_depth_is_brought_into_its_ranges() {
        let wild = JitterBuffer::with_depth(JitterDepth {
            pre_buffer: 500,
            max_packets: 500,
            ..JitterDepth::VOICE
        });
        assert_eq!(wild.depth().max_packets, MAX_DEPTH_PACKETS);
        assert_eq!(wild.depth().pre_buffer, MAX_DEPTH_PACKETS);
        let none = JitterBuffer::with_depth(JitterDepth {
            pre_buffer: 0,
            max_packets: 0,
            trim_above: Some(0),
            recenter_after_late: Some(0),
        });
        assert_eq!((none.depth().pre_buffer, none.depth().max_packets), (1, 1));
        assert_eq!(JitterBuffer::new().depth(), JitterDepth::VOICE);
        assert_eq!(JitterDepth::default(), JitterDepth::VOICE);
    }

    #[test]
    fn the_sound_of_a_stream_holds_more_and_never_more_than_its_bound() {
        let mut buffer = JitterBuffer::with_depth(JitterDepth::STREAM);
        // It plays once its pre-buffer is there.
        for seq in 0..STREAM_JITTER_PRE_BUFFER as u16 - 1 {
            push(&mut buffer, seq);
            assert_eq!(buffer.next_frame(), Playout::Silence);
        }
        push(&mut buffer, STREAM_JITTER_PRE_BUFFER as u16 - 1);
        expect_normal(&mut buffer, 0);
        // A burst after a stall: more than a voice would keep, all kept.
        let queued = STREAM_JITTER_PRE_BUFFER as u16 - 1;
        let room = STREAM_MAX_JITTER_PACKETS as u16 - queued;
        for seq in queued + 1..queued + 1 + room {
            assert_eq!(push(&mut buffer, seq), PushOutcome::Queued);
        }
        assert_eq!(buffer.len(), STREAM_MAX_JITTER_PACKETS);
        assert!(buffer.len() > MAX_JITTER_PACKETS);
        // One more evicts the oldest.
        assert!(matches!(
            push(&mut buffer, 100),
            PushOutcome::QueuedEvicting { evicted_seq: 1, .. }
        ));
        assert_eq!(buffer.len(), STREAM_MAX_JITTER_PACKETS);
    }

    #[test]
    fn a_path_that_got_slower_is_followed_by_priming_again_and_a_voice_is_not() {
        // A hundred frames arrive as they are sent. Then the path delays
        // every other packet by five frames and the rest by two: more
        // than the buffer plays behind, for half of them, with no pause
        // to start over in.
        let run = |depth: JitterDepth| {
            let mut buffer = JitterBuffer::with_depth(depth);
            let mut in_flight: Vec<(u16, u16)> = Vec::new();
            let mut concealed_late = 0u64;
            for tick in 0..600u16 {
                let delay = match tick {
                    0..100 => 0,
                    _ if tick % 2 == 0 => 5,
                    _ => 2,
                };
                in_flight.push((tick + delay, tick));
                let mut arrived: Vec<u16> = in_flight
                    .iter()
                    .filter(|(at, _)| *at == tick)
                    .map(|(_, seq)| *seq)
                    .collect();
                in_flight.retain(|(at, _)| *at != tick);
                arrived.sort_unstable();
                for seq in arrived {
                    push(&mut buffer, seq);
                }
                let concealed = !matches!(
                    buffer.next_frame(),
                    Playout::Normal { .. } | Playout::Silence
                );
                // The last four seconds: what the buffer settled at.
                if tick >= 400 && concealed {
                    concealed_late += 1;
                }
            }
            (buffer, concealed_late)
        };

        // The sound of a stream primes again once, and from then on plays
        // far enough behind: nothing is late, nothing is concealed.
        let (stream, concealed) = run(JitterDepth::STREAM);
        assert_eq!(stream.stats().recentered, 1, "{:?}", stream.stats());
        assert_eq!(concealed, 0, "{:?}", stream.stats());
        assert!(
            stream.drops().late <= u64::from(STREAM_RECENTER_AFTER_LATE) + 2,
            "{:?}",
            stream.drops()
        );
        assert_eq!(stream.drops().trimmed, 0);
        assert!(stream.len() <= STREAM_TRIM_ABOVE);

        // A voice drops every late packet until its next pause, as in the
        // C++: half of the frames stay concealed.
        let (voice, concealed) = run(JitterDepth::VOICE);
        assert_eq!(voice.stats().recentered, 0);
        assert!(concealed >= 90, "{concealed} of 200 concealed");
        assert!(voice.drops().late > 200, "{:?}", voice.drops());
    }

    #[test]
    fn packets_from_long_ago_do_not_prime_a_stream_again() {
        let mut buffer = JitterBuffer::with_depth(JitterDepth::STREAM);
        for seq in 0..200u16 {
            push(&mut buffer, seq);
            let _ = buffer.next_frame();
            // Something sends a number from further back than the buffer
            // could ever hold.
            if seq >= 40 {
                assert_eq!(push(&mut buffer, seq - 30), PushOutcome::Late);
            }
        }
        assert_eq!(buffer.stats().recentered, 0);
        assert_eq!(buffer.stats().plc, 0);
        assert_eq!(buffer.drops().late, 160);
    }

    #[test]
    fn a_queue_that_stays_long_is_trimmed_back_and_a_voice_is_not() {
        // A stall delivered a burst, and then the packets come as evenly
        // as they are played: the queue would stay as long as it is.
        let run = |depth: JitterDepth| {
            let mut buffer = JitterBuffer::with_depth(depth);
            let burst = depth.max_packets as u16;
            for seq in 0..burst {
                push(&mut buffer, seq);
            }
            let mut played = Vec::new();
            let mut longest = 0;
            for frame in 0..500u16 {
                if let Playout::Normal { seq, .. } = buffer.next_frame() {
                    played.push(seq);
                }
                push(&mut buffer, burst + frame);
                longest = longest.max(buffer.len());
            }
            (buffer, played, longest)
        };

        let (stream, played, longest) = run(JitterDepth::STREAM);
        assert!(longest <= STREAM_MAX_JITTER_PACKETS);
        // Every packet over what it aims for was left out, one every half
        // second.
        assert_eq!(
            stream.drops().trimmed,
            (STREAM_MAX_JITTER_PACKETS - STREAM_TRIM_ABOVE) as u64
        );
        assert_eq!(stream.len(), STREAM_TRIM_ABOVE);
        // Nothing was concealed for what was left out, and nothing played
        // twice or out of order.
        assert_eq!(stream.stats().plc, 0);
        assert!(played.windows(2).all(|pair| pair[1] > pair[0]));
        // Every gap is one frame: 20 ms.
        assert!(played.windows(2).all(|pair| pair[1] - pair[0] <= 2));
        assert_eq!(played.len(), 500);

        // A voice keeps the delay until its next pause, as in the C++.
        let (voice, _, _) = run(JitterDepth::VOICE);
        assert_eq!(voice.drops().trimmed, 0);
        assert_eq!(voice.len(), MAX_JITTER_PACKETS);
    }

    #[test]
    fn an_empty_payload_is_a_packet() {
        let mut buffer = JitterBuffer::new();
        for seq in 0..4 {
            assert_eq!(buffer.push(seq, &[]), PushOutcome::Queued);
        }
        assert_eq!(
            buffer.next_frame(),
            Playout::Normal {
                seq: 0,
                payload: &[]
            }
        );
    }

    #[test]
    fn a_frame_says_which_capture_time_it_begins_at() {
        const FRAME: u32 = OPUS_FRAME_SIZE as u32;
        let mut buffer = JitterBuffer::with_depth(JitterDepth::STREAM);
        assert_eq!(buffer.frame_stamp(), None);
        // Packets 0, 1, 2 and 4 with their stamps; 3 is lost. The stamps
        // start near the wrap of the clock.
        let base = u32::MAX - FRAME;
        for seq in [0u16, 1, 2, 4] {
            let stamp = base.wrapping_add(u32::from(seq) * FRAME);
            assert!(
                buffer
                    .push_stamped(seq, Some(stamp), &payload(seq))
                    .is_queued()
            );
        }
        for seq in 0u16..3 {
            expect_normal(&mut buffer, seq);
            assert_eq!(
                buffer.frame_stamp(),
                Some(base.wrapping_add(u32::from(seq) * FRAME))
            );
        }
        // The lost one is rebuilt from its successor: one frame before it.
        assert!(matches!(buffer.next_frame(), Playout::Fec { seq: 3, .. }));
        assert_eq!(buffer.frame_stamp(), Some(base.wrapping_add(3 * FRAME)));
        expect_normal(&mut buffer, 4);
        assert_eq!(buffer.frame_stamp(), Some(base.wrapping_add(4 * FRAME)));
        // Nothing left: a concealed frame has no stamp of its own.
        assert!(matches!(buffer.next_frame(), Playout::Conceal { seq: 5 }));
        assert_eq!(buffer.frame_stamp(), None);
    }

    #[test]
    fn a_flushed_buffer_plays_nothing_from_before() {
        let mut buffer = JitterBuffer::with_depth(JitterDepth::STREAM);
        for seq in 0u16..5 {
            assert!(
                buffer
                    .push_stamped(seq, Some(u32::from(seq) * 960), &payload(seq))
                    .is_queued()
            );
        }
        expect_normal(&mut buffer, 0);
        expect_normal(&mut buffer, 1);
        // Not played for a while: the three packets that wait are old.
        buffer.flush();
        assert!(buffer.is_empty() && !buffer.is_primed());
        assert_eq!(buffer.drops().evicted, 3);
        assert_eq!(buffer.frame_stamp(), None);
        assert_eq!(buffer.next_frame(), Playout::Silence);
        // What comes now starts anew, whatever its number: one far ahead,
        // as after a pause, primes like the first packets of a source.
        for seq in 300u16..302 {
            assert!(
                buffer
                    .push_stamped(seq, Some(1_000_000), &payload(seq))
                    .is_queued()
            );
            assert_eq!(buffer.next_frame(), Playout::Silence);
        }
        assert!(
            buffer
                .push_stamped(302, Some(1_001_920), &payload(302))
                .is_queued()
        );
        expect_normal(&mut buffer, 300);
        assert_eq!(buffer.frame_stamp(), Some(1_000_000));
        // And a sender that started over meanwhile is not a straggler.
        buffer.flush();
        for seq in 0u16..3 {
            assert!(buffer.push(seq, &payload(seq)).is_queued());
        }
        expect_normal(&mut buffer, 0);
        assert_eq!(buffer.stats().plc, 0);
    }

    #[test]
    fn a_packet_without_a_stamp_plays_without_one() {
        let mut buffer = JitterBuffer::new();
        for seq in 0u16..4 {
            // The second packet comes from a sender that does not say.
            let stamp = (seq != 1).then_some(u32::from(seq) * 960);
            assert!(buffer.push_stamped(seq, stamp, &payload(seq)).is_queued());
        }
        expect_normal(&mut buffer, 0);
        assert_eq!(buffer.frame_stamp(), Some(0));
        expect_normal(&mut buffer, 1);
        assert_eq!(buffer.frame_stamp(), None);
        expect_normal(&mut buffer, 2);
        assert_eq!(buffer.frame_stamp(), Some(1_920));
        // A slot that held a stamp does not lend it to the next packet.
        assert!(buffer.push(4, &payload(4)).is_queued());
        expect_normal(&mut buffer, 3);
        expect_normal(&mut buffer, 4);
        assert_eq!(buffer.frame_stamp(), None);
    }
}
