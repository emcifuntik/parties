//! `tests/voice_loss_test.cpp`: how the voice path holds up under packet
//! loss.
//!
//! A synthetic voiced signal is encoded with the voice encoder (in-band
//! FEC), and the packets go through the real mixer under loss patterns.
//! The C++ test is one `main` with a canary and four cases; each is a test
//! here under its number, with the same inputs and the same thresholds.

mod common;

use common::{Mt19937, Packet, encode_all, energy, make_reference};
use parties_audio::constants::OPUS_FRAME_SIZE;
use parties_audio::jitter::DecodeStats;
use parties_audio::mixer::{MixerConfig, VoiceMixer};
use parties_proto::ids::TrackId;

/// `kUser`.
const USER: TrackId = TrackId(1);

/// `n` of `main`: 250 frames, 5 s.
const FRAMES: usize = 250;

struct RunResult {
    stats: DecodeStats,
    out_energy: f64,
}

/// `run`: drives the mixer tick by tick. At tick T the packet T arrives,
/// unless dropped, and then one 20 ms frame is pulled. The pre-buffer of
/// the mixer creates the delay that gives FEC its lookahead.
fn run(packets: &[Packet], dropped: impl Fn(u16) -> bool) -> RunResult {
    let mut mixer = VoiceMixer::new(MixerConfig::VOICE);
    let mut output = [0.0_f32; OPUS_FRAME_SIZE];
    // A tail of 20 ticks to drain.
    let total_ticks = packets.len() + 20;
    let mut out_energy = 0.0;
    for tick in 0..total_ticks {
        if let Some(packet) = packets.get(tick)
            && !dropped(packet.seq)
        {
            mixer.push_packet(USER, packet.seq, &packet.bytes);
        }
        output.fill(0.0);
        mixer.mix_output(&mut output, tick as i64 * 20_000);
        out_energy += energy(&output);
    }
    RunResult {
        stats: mixer.decode_stats(),
        out_energy,
    }
}

fn packets() -> (Vec<Packet>, usize) {
    let (packets, lbrr) = encode_all(&make_reference(FRAMES));
    assert!(packets.len() >= FRAMES - 2, "encoded most frames");
    (packets, lbrr)
}

/// `main`, the canary: the encoder must emit in-band FEC. The first packet
/// has no frame before it to protect; the large majority must carry it.
#[test]
fn main_canary_the_encoder_emits_in_band_fec() {
    let (packets, lbrr) = packets();
    println!("[voice_loss] LBRR packets: {lbrr} / {}", packets.len());
    assert!(
        lbrr >= packets.len() * 7 / 10,
        "encoder emits in-band FEC (LBRR) on most packets: {lbrr} of {}",
        packets.len()
    );
}

/// `main`, case 1: a clean run. No loss: all decodes in order, no FEC.
#[test]
fn main_case_1_clean_run() {
    let (packets, _) = packets();
    let result = run(&packets, |_| false);
    println!("[clean] {:?}", result.stats);
    assert_eq!(result.stats.fec, 0, "no FEC recovery on a lossless stream");
    assert_eq!(result.stats.resync, 0, "no resync on a lossless stream");
    assert!(
        result.stats.normal >= (FRAMES * 9 / 10) as u64,
        "clean run decodes ~all frames in order"
    );
    assert!(result.out_energy > 0.0, "clean run produced audio");
}

/// `main`, case 2: 10% isolated loss, every tenth packet. Each loss is
/// rebuilt from the FEC of its successor, not skipped or concealed.
#[test]
fn main_case_2_isolated_loss() {
    let (packets, _) = packets();
    // The first is spared to keep the warm-up clean.
    let dropped = |seq: u16| seq % 10 == 5 && seq != 5;
    let dropped_total = packets.iter().filter(|packet| dropped(packet.seq)).count();
    let result = run(&packets, dropped);
    println!("[10%-isolated] drops={dropped_total} {:?}", result.stats);
    assert!(
        result.stats.fec >= (dropped_total * 7 / 10) as u64,
        "most isolated losses are recovered via FEC"
    );
    assert_eq!(
        result.stats.resync, 0,
        "isolated loss never triggers resync"
    );
    assert!(result.out_energy > 0.0, "lossy run still produced audio");
}

/// `main`, case 3: bursts of three losses in a row. The last of each burst
/// is rebuilt from FEC, the earlier ones concealed; never a hard skip.
#[test]
fn main_case_3_bursts_of_three() {
    let (packets, _) = packets();
    let burst = |seq: u16| matches!(seq % 40, 10..=12);
    let result = run(&packets, burst);
    println!("[burst3] {:?}", result.stats);
    assert!(
        result.stats.fec > 0,
        "bursts still recover their trailing frame via FEC"
    );
    assert!(
        result.stats.plc > 0,
        "bursts conceal earlier frames via PLC"
    );
    assert_eq!(result.stats.resync, 0, "a 3-burst is well under RESYNC_GAP");
    assert!(result.out_energy > 0.0, "burst run still produced audio");
}

/// `main`, case 4: seeded random 10% loss. FEC dominates, the clock never
/// skips, a resync stays rare.
///
/// The C++ draws from `std::mt19937 rng(12345)` through
/// `std::uniform_real_distribution<double>`. The generator here is the
/// same; the distribution is built from two draws as `generate_canonical`
/// does it, which is not specified to the bit across standard libraries,
/// so the set of dropped packets may differ from a given C++ build. The
/// thresholds do not depend on it.
#[test]
fn main_case_4_random_loss() {
    let (packets, _) = packets();
    let mut rng = Mt19937::new(12_345);
    let mut drop = vec![false; packets.len()];
    let mut dropped_total = 0;
    for flag in drop.iter_mut().skip(5) {
        if rng.next_unit() < 0.10 {
            *flag = true;
            dropped_total += 1;
        }
    }
    let result = run(&packets, |seq| {
        drop.get(usize::from(seq)).copied().unwrap_or(false)
    });
    println!("[10%-random] drops={dropped_total} {:?}", result.stats);
    assert!(dropped_total > 0);
    assert!(result.stats.fec > 0, "random loss exercises FEC recovery");
    assert!(
        result.stats.fec + result.stats.normal >= (FRAMES * 8 / 10) as u64,
        "the bulk of frames are real audio (decoded or FEC-recovered)"
    );
    assert!(
        result.stats.resync <= 1,
        "random isolated/short loss rarely resyncs"
    );
}

/// Not in the C++ test: the generator is the one the C++ seeds. The
/// 10000th output of `std::mt19937` seeded with 5489 is fixed by the C++
/// standard.
#[test]
fn the_generator_is_the_mersenne_twister_of_the_standard() {
    let mut rng = Mt19937::new(5_489);
    let mut last = 0;
    for _ in 0..10_000 {
        last = rng.next_u32();
    }
    assert_eq!(last, 4_123_659_995);
    let unit = Mt19937::new(12_345).next_unit();
    assert!((0.0..1.0).contains(&unit));
}
