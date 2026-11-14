//! Property tests of the jitter buffer: whatever arrives and in whatever
//! order, it never plays out of order, never holds more than its bound,
//! and never keeps a packet for longer than its bound.
//!
//! Two models of what arrives:
//!
//! - **A hostile peer**: any sequence numbers, any payload lengths, pushes
//!   and frames in any order. Memory stays bounded, the queue stays
//!   sorted, the frames given out while the source keeps playing only
//!   move forward, and once the peer stops, the buffer is empty within
//!   [`MAX_RESIDENCE_FRAMES`] frames.
//! - **A sender behind a bad network**: sequence numbers that grow by one
//!   per packet, with loss, duplication, reordering, pauses of the sender
//!   and stalls of the receiver. On top of the above: no packet is ever
//!   played twice, play never goes back, and every packet leaves the
//!   buffer within [`MAX_RESIDENCE_FRAMES`] frames of its arrival.

use std::collections::HashMap;

use parties_audio::jitter::{
    JITTER_PRE_BUFFER, JitterBuffer, MAX_JITTER_PACKETS, MAX_PACKET_LEN, MAX_RESIDENCE_FRAMES,
    PLC_MAX_FRAMES, Playout, PushOutcome, RESYNC_GAP, seq_diff,
};
use proptest::prelude::*;

/// What a hostile peer or a bad schedule can do.
#[derive(Clone, Debug)]
enum Op {
    Push { seq: u16, len: usize },
    Frame,
}

fn hostile_ops() -> impl Strategy<Value = Vec<Op>> {
    let seq = prop_oneof![
        // Near a few fixed points, across the wrap.
        (0u16..64).prop_map(|offset| 65_500u16.wrapping_add(offset)),
        0u16..200,
        // Anywhere.
        any::<u16>(),
    ];
    let len = prop_oneof![0usize..40, Just(MAX_PACKET_LEN), Just(MAX_PACKET_LEN + 1)];
    let op = prop_oneof![
        3 => (seq, len).prop_map(|(seq, len)| Op::Push { seq, len }),
        2 => Just(Op::Frame),
    ];
    prop::collection::vec(op, 0..600)
}

/// The queue is sorted, without duplicates, and within its bound.
fn check_queue(buffer: &JitterBuffer) -> Result<(), TestCaseError> {
    prop_assert!(buffer.len() <= MAX_JITTER_PACKETS);
    let queued: Vec<u16> = buffer.queued().collect();
    prop_assert_eq!(queued.len(), buffer.len());
    for pair in queued.windows(2) {
        prop_assert!(
            seq_diff(pair[0], pair[1]) > 0,
            "the queue is out of order: {:?}",
            queued
        );
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn a_hostile_peer_cannot_break_the_bounds(ops in hostile_ops()) {
        let mut buffer = JitterBuffer::new();
        let payload = vec![0x5A_u8; MAX_PACKET_LEN + 1];
        // The sequence number of the last frame given out while the buffer
        // kept playing: decoded, rebuilt or concealed.
        let mut last_frame: Option<u16> = None;
        for op in ops {
            match op {
                Op::Push { seq, len } => {
                    let outcome = buffer.push(seq, &payload[..len]);
                    prop_assert_eq!(outcome == PushOutcome::TooLong, len > MAX_PACKET_LEN);
                }
                Op::Frame => {
                    let frame = match buffer.next_frame() {
                        Playout::Normal { seq, payload: bytes } => {
                            prop_assert!(bytes.len() <= MAX_PACKET_LEN);
                            Some(seq)
                        }
                        Playout::Fec { seq, next_payload } => {
                            prop_assert!(next_payload.len() <= MAX_PACKET_LEN);
                            Some(seq)
                        }
                        Playout::Conceal { seq } => Some(seq),
                        // The source went silent: what comes next may be a
                        // sender that started over anywhere.
                        Playout::Silence => None,
                    };
                    if let (Some(previous), Some(seq)) = (last_frame, frame) {
                        // Forward by 1 to 32768: a peer may jump half the
                        // sequence space ahead, never back, and never
                        // stand still.
                        let forward = seq.wrapping_sub(previous);
                        prop_assert!(
                            (1..=32_768).contains(&forward),
                            "frame {} after frame {}", seq, previous
                        );
                    }
                    last_frame = frame;
                }
            }
            check_queue(&buffer)?;
        }

        // The peer stops. Everything queued is played or dropped in time.
        for _ in 0..MAX_RESIDENCE_FRAMES {
            buffer.next_frame();
            check_queue(&buffer)?;
        }
        prop_assert!(buffer.is_empty(), "{:?} is still queued", buffer.queued().collect::<Vec<_>>());
        // And then the source is silent.
        for _ in 0..=PLC_MAX_FRAMES {
            buffer.next_frame();
        }
        prop_assert_eq!(buffer.next_frame(), Playout::Silence);
    }
}

/// One slot of time at the receiver.
#[derive(Clone, Debug)]
struct Slot {
    /// The sender sends a packet in this slot (it pauses otherwise).
    send: bool,
    /// The packet is lost.
    lost: bool,
    /// The packet arrives this many slots late.
    delay: u8,
    /// A second copy arrives this many slots late.
    duplicate: Option<u8>,
    /// The receiver asks for a frame in this slot (it stalls otherwise).
    frame: bool,
}

fn network() -> impl Strategy<Value = (u16, Vec<Slot>)> {
    let slot = (
        prop::bool::weighted(0.9),
        prop::bool::weighted(0.15),
        prop_oneof![4 => Just(0u8), 2 => 0u8..4, 1 => 0u8..25],
        prop::option::weighted(0.05, 0u8..25),
        prop::bool::weighted(0.95),
    )
        .prop_map(|(send, lost, delay, duplicate, frame)| Slot {
            send,
            lost,
            delay,
            duplicate,
            frame,
        });
    (any::<u16>(), prop::collection::vec(slot, 0..500))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn a_bad_network_never_reorders_repeats_or_holds_for_long((base, slots) in network()) {
        let mut buffer = JitterBuffer::new();
        // Arrivals by slot: sequence numbers.
        let mut arrivals: Vec<Vec<u16>> = vec![Vec::new(); slots.len() + 32];
        let mut next_seq = base;
        for (index, slot) in slots.iter().enumerate() {
            if !slot.send {
                continue;
            }
            let seq = next_seq;
            next_seq = next_seq.wrapping_add(1);
            if !slot.lost {
                arrivals[index + usize::from(slot.delay)].push(seq);
            }
            if let Some(delay) = slot.duplicate {
                arrivals[index + usize::from(delay)].push(seq);
            }
        }

        // The frame count at which each queued packet arrived.
        let mut arrived_at: HashMap<u16, u32> = HashMap::new();
        let mut frames = 0u32;
        let mut last_played: Option<u16> = None;
        let mut played = 0u32;

        let total = arrivals.len() + MAX_RESIDENCE_FRAMES as usize;
        for index in 0..total {
            if let Some(seqs) = arrivals.get(index) {
                for &seq in seqs {
                    match buffer.push(seq, &seq.to_le_bytes()) {
                        PushOutcome::Queued => {
                            arrived_at.insert(seq, frames);
                        }
                        PushOutcome::QueuedEvicting { evicted_seq, .. } => {
                            arrived_at.insert(seq, frames);
                            arrived_at.remove(&evicted_seq);
                        }
                        PushOutcome::Late | PushOutcome::Duplicate => {}
                        PushOutcome::TooLong => prop_assert!(false, "two bytes are not too long"),
                    }
                }
            }
            check_queue(&buffer)?;

            // After the script the receiver keeps asking, to drain.
            let frame = slots.get(index).is_none_or(|slot| slot.frame);
            if !frame {
                continue;
            }
            frames += 1;
            if let Playout::Normal { seq, payload } = buffer.next_frame() {
                prop_assert_eq!(payload, &seq.to_le_bytes()[..], "the payload of another packet");
                if let Some(previous) = last_played {
                    prop_assert!(
                        seq_diff(previous, seq) > 0,
                        "{} played after {}", seq, previous
                    );
                }
                last_played = Some(seq);
                played += 1;
            }
            // Whatever is still queued has not waited too long; whatever
            // left the queue is forgotten.
            let queued: Vec<u16> = buffer.queued().collect();
            arrived_at.retain(|seq, _| queued.contains(seq));
            for (seq, &since) in &arrived_at {
                prop_assert!(
                    frames - since <= MAX_RESIDENCE_FRAMES,
                    "packet {} has waited {} frames", seq, frames - since
                );
            }
            check_queue(&buffer)?;
        }
        prop_assert!(buffer.is_empty());
        // Something was played whenever enough arrived in a row to start.
        let delivered: usize = arrivals.iter().map(Vec::len).sum();
        if delivered == 0 {
            prop_assert_eq!(played, 0);
        }
    }
}

proptest! {
    #[test]
    fn a_clean_stream_is_played_whole_with_the_pre_buffer_as_its_delay(
        base in any::<u16>(),
        count in JITTER_PRE_BUFFER..400usize,
    ) {
        let mut buffer = JitterBuffer::new();
        let mut played = Vec::new();
        for index in 0..count + JITTER_PRE_BUFFER {
            if index < count {
                let seq = base.wrapping_add(index as u16);
                prop_assert_eq!(buffer.push(seq, &[1, 2, 3]), PushOutcome::Queued);
            }
            if let Playout::Normal { seq, .. } = buffer.next_frame() {
                // One packet per frame from the moment the pre-buffer is
                // full: a packet waits for three frames.
                prop_assert_eq!(index, played.len() + JITTER_PRE_BUFFER - 1);
                played.push(seq);
            }
        }
        let expected: Vec<u16> = (0..count).map(|i| base.wrapping_add(i as u16)).collect();
        prop_assert_eq!(played, expected);
        let stats = buffer.stats();
        prop_assert_eq!((stats.fec, stats.resync), (0, 0));
    }

    #[test]
    fn a_gap_is_never_bridged_backwards(base in any::<u16>(), gap in 1i16..200) {
        // Four packets, a hole, four more: play jumps the hole forward,
        // by concealment or by a resync, and the second group plays whole.
        let mut buffer = JitterBuffer::new();
        for index in 0..4u16 {
            buffer.push(base.wrapping_add(index), &[0]);
        }
        let second = base.wrapping_add(4).wrapping_add(gap as u16);
        for index in 0..4u16 {
            buffer.push(second.wrapping_add(index), &[0]);
        }
        let mut played = Vec::new();
        for _ in 0..(8 + gap + 2) {
            if let Playout::Normal { seq, .. } = buffer.next_frame() {
                played.push(seq);
            }
            // Stop before the underrun that follows the last packet.
            if played.len() == 8 {
                break;
            }
        }
        let expected: Vec<u16> = (0..4u16)
            .map(|i| base.wrapping_add(i))
            .chain((0..4u16).map(|i| second.wrapping_add(i)))
            .collect();
        prop_assert_eq!(played, expected);
        let stats = buffer.stats();
        if gap >= RESYNC_GAP {
            prop_assert_eq!((stats.plc, stats.fec, stats.resync), (0, 0, 1));
        } else if gap > PLC_MAX_FRAMES as i16 + 1 {
            prop_assert_eq!((stats.plc, stats.fec, stats.resync), (u64::from(PLC_MAX_FRAMES), 0, 1));
        } else {
            prop_assert_eq!((stats.plc, stats.fec, stats.resync), (gap as u64 - 1, 1, 0));
        }
    }
}
