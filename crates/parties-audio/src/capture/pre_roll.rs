//! What the gate did not let through last, for when it opens.

use std::collections::VecDeque;

use crate::constants::FRAME_SIZE;

/// The most blocks that are kept: 140 ms. The verdict on speech needs up to
/// 120 ([`crate::denoise::judge`]). Every block sent ahead is heard that much
/// later until the next pause, and more than this would not fit the queue of a
/// listener ([`crate::jitter::MAX_JITTER_PACKETS`]).
pub const PRE_ROLL_BLOCKS: usize = 14;

/// How many blocks before the first loud one are sent: 50 ms. The breath
/// before a word, or its first consonant, is below the threshold.
pub const LEAD_BLOCKS: usize = 5;

/// Blocks on their way to the encoder, the oldest first: those the gate
/// holds back, and after it has opened those that still wait for their packet.
#[derive(Debug)]
pub struct PreRoll {
    /// Never more than [`PRE_ROLL_BLOCKS`] and the block that is worked on,
    /// so that it never grows.
    blocks: VecDeque<Kept>,
}

#[derive(Debug)]
struct Kept {
    block: [f32; FRAME_SIZE],
    /// Over the threshold of the gate.
    loud: bool,
}

impl PreRoll {
    pub fn new() -> Self {
        Self {
            blocks: VecDeque::with_capacity(PRE_ROLL_BLOCKS + 1),
        }
    }

    /// Keeps a block that is not sent, instead of the oldest.
    pub fn keep(&mut self, block: &[f32; FRAME_SIZE], loud: bool) {
        if self.blocks.len() >= PRE_ROLL_BLOCKS {
            self.blocks.pop_front();
        }
        self.blocks.push_back(Kept {
            block: *block,
            loud,
        });
    }

    /// The gate opens: what is older than [`LEAD_BLOCKS`] before the first
    /// loud block is not sent.
    pub fn open(&mut self) {
        let first_loud = self.blocks.iter().position(|kept| kept.loud);
        let start = first_loud.unwrap_or(self.blocks.len());
        self.blocks.drain(..start.saturating_sub(LEAD_BLOCKS));
    }

    /// Adds a block that is sent, behind those that wait.
    pub fn send(&mut self, block: &[f32; FRAME_SIZE]) {
        self.blocks.push_back(Kept {
            block: *block,
            loud: false,
        });
    }

    pub fn take_oldest(&mut self) -> Option<[f32; FRAME_SIZE]> {
        self.blocks.pop_front().map(|kept| kept.block)
    }

    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    pub fn clear(&mut self) {
        self.blocks.clear();
    }
}
