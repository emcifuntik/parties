//! Shared by the integration tests: the signals and encoders of the C++
//! tests, and the random number generator they seed.

#![allow(dead_code)]

pub mod room;

use parties_audio::codec::{Encoder, EncoderConfig, packet_has_lbrr};
use parties_audio::constants::{MAX_OPUS_PACKET, OPUS_FRAME_SIZE, SAMPLE_RATE};

/// An encoded frame with its sequence number (`struct Packet` of the C++
/// tests).
#[derive(Clone, Debug)]
pub struct Packet {
    pub seq: u16,
    pub bytes: Vec<u8>,
}

/// `make_reference` of `voice_loss_test.cpp`: a voiced-sounding mono
/// signal, two harmonics under a slow amplitude envelope, so that the
/// encoder stays in the modes that carry in-band FEC.
pub fn make_reference(frames: usize) -> Vec<Vec<f32>> {
    let w1 = 2.0 * std::f64::consts::PI * 200.0 / f64::from(SAMPLE_RATE);
    let w2 = 2.0 * std::f64::consts::PI * 400.0 / f64::from(SAMPLE_RATE);
    let (mut p1, mut p2) = (0.0_f64, 0.0_f64);
    let mut n = 0u64;
    (0..frames)
        .map(|_| {
            (0..OPUS_FRAME_SIZE)
                .map(|_| {
                    let envelope = 0.5
                        + 0.5
                            * (2.0 * std::f64::consts::PI * 2.5 * n as f64
                                / f64::from(SAMPLE_RATE))
                            .sin();
                    let sample = (0.3 * envelope * (p1.sin() + 0.5 * p2.sin())) as f32;
                    p1 += w1;
                    p2 += w2;
                    n += 1;
                    sample
                })
                .collect()
        })
        .collect()
}

/// `encode_all` of `voice_loss_test.cpp`: every frame through the voice
/// encoder. Returns the packets and how many carry in-band FEC.
pub fn encode_all(frames: &[Vec<f32>]) -> (Vec<Packet>, usize) {
    let mut encoder = Encoder::new(EncoderConfig::VOICE).expect("the voice encoder");
    let mut buffer = [0u8; MAX_OPUS_PACKET];
    let mut packets = Vec::with_capacity(frames.len());
    let mut lbrr = 0;
    for (index, frame) in frames.iter().enumerate() {
        let Ok(len) = encoder.encode(frame, &mut buffer) else {
            continue;
        };
        if len == 0 {
            continue;
        }
        if packet_has_lbrr(&buffer[..len]) {
            lbrr += 1;
        }
        packets.push(Packet {
            seq: index as u16,
            bytes: buffer[..len].to_vec(),
        });
    }
    (packets, lbrr)
}

/// `encode_music` of `aux_stream_test.cpp`: a tone of 220 Hz and 660 Hz
/// through the music encoder, mono.
pub fn encode_music(frames: usize, amplitude: f32) -> Vec<Packet> {
    let mut encoder = Encoder::new(EncoderConfig::AUX_MONO).expect("the music encoder");
    let mut buffer = [0u8; MAX_OPUS_PACKET];
    let w1 = 2.0 * std::f64::consts::PI * 220.0 / f64::from(SAMPLE_RATE);
    let w2 = 2.0 * std::f64::consts::PI * 660.0 / f64::from(SAMPLE_RATE);
    let (mut p1, mut p2) = (0.0_f64, 0.0_f64);
    let mut packets = Vec::with_capacity(frames);
    for index in 0..frames {
        let frame: Vec<f32> = (0..OPUS_FRAME_SIZE)
            .map(|_| {
                let sample = (f64::from(amplitude) * (p1.sin() + 0.4 * p2.sin())) as f32;
                p1 += w1;
                p2 += w2;
                sample
            })
            .collect();
        let Ok(len) = encoder.encode(&frame, &mut buffer) else {
            continue;
        };
        if len == 0 {
            continue;
        }
        packets.push(Packet {
            seq: index as u16,
            bytes: buffer[..len].to_vec(),
        });
    }
    packets
}

/// The sum of squares of a block, in double precision as the C++ tests
/// add it.
pub fn energy(samples: &[f32]) -> f64 {
    samples.iter().map(|&s| f64::from(s) * f64::from(s)).sum()
}

/// `std::mt19937`: the 32-bit Mersenne Twister, for the tests that seed
/// one.
pub struct Mt19937 {
    state: [u32; 624],
    index: usize,
}

impl Mt19937 {
    pub fn new(seed: u32) -> Self {
        let mut state = [0u32; 624];
        state[0] = seed;
        for i in 1..624 {
            state[i] = 1_812_433_253u32
                .wrapping_mul(state[i - 1] ^ (state[i - 1] >> 30))
                .wrapping_add(i as u32);
        }
        Self { state, index: 624 }
    }

    pub fn next_u32(&mut self) -> u32 {
        if self.index >= 624 {
            for i in 0..624 {
                let y = (self.state[i] & 0x8000_0000) | (self.state[(i + 1) % 624] & 0x7FFF_FFFF);
                let mut next = self.state[(i + 397) % 624] ^ (y >> 1);
                if y & 1 != 0 {
                    next ^= 0x9908_B0DF;
                }
                self.state[i] = next;
            }
            self.index = 0;
        }
        let mut y = self.state[self.index];
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9D2C_5680;
        y ^= (y << 15) & 0xEFC6_0000;
        y ^ (y >> 18)
    }

    /// `std::uniform_real_distribution<double>(0.0, 1.0)` over this
    /// generator, as `std::generate_canonical` builds it from two draws.
    pub fn next_unit(&mut self) -> f64 {
        let low = f64::from(self.next_u32());
        let high = f64::from(self.next_u32());
        (low + high * 4_294_967_296.0) / 18_446_744_073_709_551_616.0
    }
}

/// A small generator for tests that only need noise.
pub struct Lcg(pub u64);

impl Lcg {
    pub fn next_u32(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 32) as u32
    }

    /// A number in `[0, 1)`.
    pub fn next_unit(&mut self) -> f64 {
        f64::from(self.next_u32()) / 4_294_967_296.0
    }
}
