//! `tests/aux_stream_test.cpp`: the receiving side of the auxiliary
//! (music) stream, which reuses the mixer without make-up gain, and the
//! receiver regressions that file collects: recovery from a full queue,
//! clock drift, playback in pieces of any size, the sequence wrap, and
//! who counts as audible.
//!
//! Each test carries the name of its C++ function; the cases of `main`
//! carry their number. Case 6 of `main` tests `AudioActivity` alone and
//! lives with it, in `src/level.rs`
//! (`main_case_6_activity_expires_by_time`).
//!
//! What the port changes in the tests, because the interface changed: a
//! source is a `TrackId`; `on_stream_created` is the `created` flag of the
//! push; and the mixer is given the time, so "now" is a number here.

mod common;

use common::{Packet, encode_music, energy};
use parties_audio::constants::OPUS_FRAME_SIZE;
use parties_audio::mixer::{MixerConfig, VoiceMixer};
use parties_proto::ids::TrackId;

/// `kUser`.
const USER: TrackId = TrackId(7);
const USER_PLUS_1: TrackId = TrackId(8);
const USER_PLUS_2: TrackId = TrackId(9);

/// `kFrame`.
const FRAME: usize = OPUS_FRAME_SIZE;

fn aux_mixer() -> VoiceMixer {
    VoiceMixer::new(MixerConfig::AUX)
}

/// `run_energy`: drives a mixer tick by tick, one packet pushed and one
/// frame pulled, and sums the energy of the output. `on_created` stands
/// for the C++ `on_stream_created` handler.
fn run_energy_with(
    mixer: &mut VoiceMixer,
    packets: &[Packet],
    master: Option<f32>,
    on_created: impl Fn(&mut VoiceMixer, TrackId),
) -> f64 {
    if let Some(master) = master {
        mixer.set_master_volume(master);
    }
    let mut output = [0.0_f32; FRAME];
    let ticks = packets.len() + 20;
    let mut total = 0.0;
    for tick in 0..ticks {
        if let Some(packet) = packets.get(tick)
            && mixer.push_packet(USER, packet.seq, &packet.bytes).created()
        {
            on_created(mixer, USER);
        }
        output.fill(0.0);
        mixer.mix_output(&mut output, tick as i64 * 20_000);
        total += energy(&output);
    }
    total
}

fn run_energy(mixer: &mut VoiceMixer, packets: &[Packet], master: Option<f32>) -> f64 {
    run_energy_with(mixer, packets, master, |_, _| {})
}

/// `with_sequence_base`.
fn with_sequence_base(packets: &[Packet], base: u16) -> Vec<Packet> {
    packets
        .iter()
        .enumerate()
        .map(|(index, packet)| Packet {
            seq: base.wrapping_add(index as u16),
            bytes: packet.bytes.clone(),
        })
        .collect()
}

/// `test_overflow_recovery`: a full receive queue must return to decoding
/// real packets, even while the producer keeps sending. Otherwise every
/// eviction becomes another lost slot.
#[test]
fn test_overflow_recovery() {
    let packets = encode_music(160, 0.2);
    assert_eq!(packets.len(), 160, "overflow test encoded every frame");
    for sequence_base in [0u16, 65_512] {
        for burst in [7, 10] {
            let mut mixer = aux_mixer();
            let mut output = [0.0_f32; FRAME];
            let mut next = 0;
            let mut push_next = |mixer: &mut VoiceMixer| {
                let packet = &packets[next];
                next += 1;
                mixer.push_packet(USER, sequence_base.wrapping_add(packet.seq), &packet.bytes);
            };
            for _ in 0..20 {
                push_next(&mut mixer);
                mixer.mix_output(&mut output, 0);
            }
            // Accumulated clock drift between sender and receiver, or a
            // stall of playback.
            for _ in 0..burst {
                push_next(&mut mixer);
            }
            let before = mixer.decode_stats();
            for _ in 0..100 {
                push_next(&mut mixer);
                mixer.mix_output(&mut output, 0);
            }
            let after = mixer.decode_stats();
            let normal = after.normal - before.normal;
            println!(
                "[overflow base={sequence_base} burst={burst}] normal={normal} fec={} plc={}",
                after.fec - before.fec,
                after.plc - before.plc
            );
            assert!(
                normal >= 99,
                "a full queue recovers without reconnecting or stopping the sender \
                 (base {sequence_base}, burst {burst}: {normal})"
            );
        }
    }
}

/// `test_clock_drift`: encoded music replayed with a producer clock that
/// is slightly faster or slower than the receiver's.
fn clock_drift(ticks: usize, drift_interval: usize) {
    let packets = encode_music(32, 0.2);
    assert_eq!(packets.len(), 32, "clock drift test encoded every frame");
    for faster in [true, false] {
        let mut mixer = aux_mixer();
        let mut output = [0.0_f32; FRAME];
        let mut sent = 0u32;
        let mut push_next = |mixer: &mut VoiceMixer| {
            let packet = &packets[sent as usize % packets.len()];
            mixer.push_packet(USER, (65_500u32.wrapping_add(sent)) as u16, &packet.bytes);
            sent += 1;
        };
        let mut normal_before_tail = 0;
        for tick in 0..ticks {
            let drift = tick > 0 && tick % drift_interval == 0;
            if faster || !drift {
                push_next(&mut mixer);
            }
            if faster && drift {
                push_next(&mut mixer);
            }
            mixer.mix_output(&mut output, tick as i64 * 20_000);
            assert!(
                output.iter().all(|sample| sample.is_finite()),
                "continuous playback remains finite"
            );
            if tick == ticks - 1001 {
                normal_before_tail = mixer.decode_stats().normal;
            }
        }
        let stats = mixer.decode_stats();
        println!(
            "[clock {} ticks={ticks}] {stats:?} tail-normal={}",
            if faster { "faster" } else { "slower" },
            stats.normal - normal_before_tail
        );
        assert!(
            stats.normal as f64 > ticks as f64 * 0.98,
            "clock drift does not trap sustained playback in concealment"
        );
        assert!(
            stats.normal - normal_before_tail > 980,
            "the final 20 seconds still decode normally without a reconnect"
        );
        if faster {
            assert!(stats.resync > 0, "faster producer exercises queue catch-up");
            assert!(
                stats.fec == 0 && stats.plc == 0,
                "intentional queue evictions do not become synthetic packet loss"
            );
        }
    }
}

/// `test_clock_drift(false)`: four minutes per clock direction, across
/// the sequence wrap.
#[test]
fn test_clock_drift() {
    clock_drift(12_000, 500);
}

/// `test_clock_drift(true)`, the `--soak` run of the C++ test: 46 minutes
/// and several sequence wraps per clock direction.
#[test]
#[ignore = "a soak run of about a minute; the C++ test runs it only with --soak"]
fn test_clock_drift_soak() {
    clock_drift(140_000, 5_000);
}

/// `render_partitioned`: device callbacks need not divide 960 samples. A
/// second source joins halfway through the first one's frame, so their
/// read positions differ too.
fn render_partitioned(packets: &[Packet], callback_sizes: &[usize]) -> Vec<f32> {
    let mut mixer = aux_mixer();
    let add_user = |mixer: &mut VoiceMixer, track: TrackId| {
        for packet in packets {
            mixer.push_packet(track, packet.seq, &packet.bytes);
        }
    };
    add_user(&mut mixer, USER);
    let mut output = vec![0.0_f32; 6 * FRAME];
    let mut offset = 0;
    let mut callback = 0;
    while offset < output.len() {
        if offset == 480 {
            add_user(&mut mixer, USER_PLUS_1);
        }
        let mut count = callback_sizes[callback % callback_sizes.len()].min(output.len() - offset);
        callback += 1;
        if offset < 480 {
            count = count.min(480 - offset);
        }
        mixer.mix_output(&mut output[offset..offset + count], 0);
        offset += count;
    }
    output
}

/// `test_partial_playback_frames`: the played signal does not depend on
/// the size of the callbacks nor on when a source joined.
#[test]
fn test_partial_playback_frames() {
    let packets = encode_music(8, 0.2);
    assert_eq!(
        packets.len(),
        8,
        "partial playback test encoded every frame"
    );
    let reference = render_partitioned(&packets, &[1]);
    assert!(energy(&reference) > 1.0, "the reference is not silence");
    let partitions: [&[usize]; 6] = [
        &[480],
        &[128],
        &[512],
        &[1024],
        &[4096],
        &[127, 256, 480, 1024, 37],
    ];
    for callbacks in partitions {
        let output = render_partitioned(&packets, callbacks);
        let mut max_error = 0.0_f32;
        for (got, expected) in output.iter().zip(&reference) {
            assert!(got.is_finite(), "partial playback produces finite samples");
            max_error = max_error.max((got - expected).abs());
        }
        println!(
            "[callback={} variants={}] max PCM error={max_error:.6}",
            callbacks[0],
            callbacks.len()
        );
        assert!(
            max_error < 1e-6,
            "playback PCM is independent of callback size and user join timing"
        );
    }
}

/// The packets of `main`: `encode_music(200)`, 4 s.
fn main_packets() -> Vec<Packet> {
    let packets = encode_music(200, 0.2);
    assert!(packets.len() >= 190, "encoded most music frames");
    packets
}

/// `main`, case 1: the same packets through a voice mixer (make-up gain)
/// and an auxiliary mixer (none), at unity. The voice mix is +6 dB: about
/// twice the amplitude, four times the energy.
#[test]
fn main_case_1_the_auxiliary_mix_gets_no_make_up_gain() {
    let packets = main_packets();
    let aux_energy = run_energy(&mut aux_mixer(), &packets, None);
    let primary_energy = run_energy(&mut VoiceMixer::new(MixerConfig::VOICE), &packets, None);
    println!(
        "[makeup] aux={aux_energy:.3} primary={primary_energy:.3} ratio={:.2}",
        primary_energy / aux_energy
    );
    assert!(aux_energy > 0.0, "aux mix produced audio");
    assert!(
        primary_energy > aux_energy * 3.0,
        "primary makeup gain makes it markedly louder than the aux mix"
    );
    assert!(
        primary_energy < aux_energy * 5.0,
        "makeup ratio is ~4x (no clipping distorting it)"
    );
}

/// `main`, case 2: the master volume of the auxiliary mix scales it: 0 is
/// silence, 2 is louder than unity.
#[test]
fn main_case_2_the_master_volume_scales_the_mix() {
    let packets = main_packets();
    let aux_energy = run_energy(&mut aux_mixer(), &packets, None);

    let muted = run_energy(&mut aux_mixer(), &packets, Some(0.0));
    println!("[master=0] energy={muted:.6}");
    assert!(
        muted < aux_energy * 1e-3,
        "master volume 0 silences the aux mix"
    );

    let loud = run_energy(&mut aux_mixer(), &packets, Some(2.0));
    println!("[master=2] energy={loud:.3} (unity={aux_energy:.3})");
    assert!(
        loud > aux_energy * 1.5,
        "master volume 2 is louder than unity"
    );
}

/// `main`, case 3: the saved volume of a member is applied when the first
/// packet creates the source, as the application does it. It matters
/// because the saved preference exists before the mixer has a source for
/// that member.
#[test]
fn main_case_3_saved_volumes_are_applied_when_a_source_is_created() {
    let packets = main_packets();
    let aux_energy = run_energy(&mut aux_mixer(), &packets, None);

    let muted = run_energy_with(&mut aux_mixer(), &packets, None, |mixer, track| {
        mixer.set_track_volume(track, 0.0);
    });
    println!("[per-user=0] energy={muted:.6}");
    assert!(
        muted < aux_energy * 1e-3,
        "saved per-user music volume is applied on stream creation"
    );

    let loud = run_energy_with(&mut aux_mixer(), &packets, None, |mixer, track| {
        mixer.set_track_volume(track, 2.0);
    });
    println!("[per-user=2] energy={loud:.3} (unity={aux_energy:.3})");
    assert!(
        loud > aux_energy * 1.5,
        "per-user music volume scales only that member's VOICE2 stream"
    );
}

/// `main`, case 4: the sequence number has 16 bits, so a continuous stream
/// wraps every 21.8 minutes. The exact step from 65535 to 0: no packet may
/// be dropped as stale and the decoder must not conceal or resync at the
/// boundary.
#[test]
fn main_case_4_the_sequence_wrap() {
    let wrap_packets = with_sequence_base(&encode_music(32, 0.2), 65_524);
    let mut wrapped = aux_mixer();
    let wrap_energy = run_energy(&mut wrapped, &wrap_packets, None);
    let stats = wrapped.decode_stats();
    println!("[sequence-wrap] energy={wrap_energy:.3} {stats:?}");
    assert!(wrap_energy > 1.0, "audio survives the uint16 sequence wrap");
    assert!(
        stats.normal >= wrap_packets.len() as u64,
        "all packets around the sequence wrap decode normally"
    );
    assert_eq!(
        stats.resync, 0,
        "sequence wrap does not trigger jitter resync"
    );
}

/// `main`, case 5: activity belongs to the decoded source, before any
/// receive volume. Removing one member must not clear another member's
/// indicator.
#[test]
fn main_case_5_activity_follows_the_source_not_the_volume() {
    let mut aux = aux_mixer();
    aux.set_master_volume(0.0);
    let music = encode_music(8, 0.2);
    let silence = encode_music(8, 0.0);
    let mut output = [0.0_f32; FRAME];
    let now = 0;
    for packet in &music {
        aux.push_packet(USER, packet.seq, &packet.bytes);
        aux.push_packet(USER_PLUS_1, packet.seq, &packet.bytes);
        let quiet = &silence[usize::from(packet.seq)];
        aux.push_packet(USER_PLUS_2, quiet.seq, &quiet.bytes);
        aux.set_track_volume(USER, 0.0);
        aux.mix_output(&mut output, now);
    }
    let active: Vec<TrackId> = aux.active_tracks(now).collect();
    assert_eq!(
        active.len(),
        2,
        "only audible sources are visible, even at zero receive volume"
    );
    assert!(
        active.contains(&USER),
        "music activity identifies the sender"
    );
    aux.remove(USER);
    let remaining: Vec<TrackId> = aux.active_tracks(now).collect();
    assert_eq!(
        remaining,
        [USER_PLUS_1],
        "leaving clears only that sender's music activity"
    );
    aux.clear();
    assert!(
        aux.active_tracks(now).next().is_none(),
        "channel cleanup clears music activity"
    );
}

/// Not in the C++ test, which read the wall clock: the indicator of a
/// source expires by time without anything being played.
#[test]
fn activity_expires_while_nothing_is_played() {
    let mut aux = aux_mixer();
    let music = encode_music(8, 0.2);
    let mut output = [0.0_f32; FRAME];
    for (tick, packet) in music.iter().enumerate() {
        aux.push_packet(USER, packet.seq, &packet.bytes);
        aux.mix_output(&mut output, tick as i64 * 20_000);
    }
    // The last audible frame was mixed at 140 ms.
    assert!(aux.is_active(USER, 600_000));
    assert!(!aux.is_active(USER, 640_000));
    let mut changes = Vec::new();
    aux.activity_changes(100_000, |track, active| changes.push((track, active)));
    aux.activity_changes(200_000, |track, active| changes.push((track, active)));
    aux.activity_changes(700_000, |track, active| changes.push((track, active)));
    assert_eq!(changes, [(USER, true), (USER, false)]);
}
