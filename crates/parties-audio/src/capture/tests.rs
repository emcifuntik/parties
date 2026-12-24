use super::*;
use crate::codec::{ChannelLayout, Decoder};
use crate::echo::{EchoCanceller, EchoStage, FAR_END_BLOCK};
use crate::gain::AGC_TARGET_DBFS;
use crate::gate::VAD_HOLD_FRAMES;
use crate::jitter::{JitterBuffer, PushOutcome};

mod forgotten;

const TRACK: TrackId = TrackId(11);

/// A tone of the given amplitude; `index` is the number of the block.
fn tone(index: u32, amplitude: f32) -> [f32; FRAME_SIZE] {
    let mut block = [0.0; FRAME_SIZE];
    for (i, sample) in block.iter_mut().enumerate() {
        let n = (index as usize * FRAME_SIZE + i) as f32;
        *sample = amplitude * (n * 2.0 * std::f32::consts::PI * 300.0 / 48_000.0).sin();
    }
    block
}

/// A chain without suppression, so that the level of a block is what
/// the test put in.
fn plain_chain() -> CaptureChain {
    let mut chain = CaptureChain::new(TRACK).expect("encoder");
    chain.set_denoise_enabled(false);
    chain
}

/// Runs `blocks` through the chain and returns the headers of the
/// packets, each with the index of the block that completed it.
fn run(chain: &mut CaptureChain, blocks: &[(u32, f32)]) -> Vec<(u32, AudioHeader)> {
    let mut echo = EchoStage::off();
    let mut packets = Vec::new();
    for &(index, amplitude) in blocks {
        let mut block = tone(index, amplitude);
        let outcome = chain.process(&mut block, index * FRAME_SIZE as u32, &mut echo);
        if let Some(packet) = outcome.packet {
            assert!(!packet.payload.is_empty());
            assert!(packet.payload.len() <= MAX_OPUS_PACKET);
            packets.push((index, packet.header));
        }
    }
    packets
}

#[test]
fn two_blocks_make_a_packet() {
    let mut chain = plain_chain();
    let blocks: Vec<(u32, f32)> = (0..10).map(|index| (index, 0.3)).collect();
    let packets = run(&mut chain, &blocks);
    assert_eq!(packets.len(), 5);
    for (number, (completed_by, header)) in packets.iter().enumerate() {
        assert_eq!(*completed_by as usize, number * 2 + 1);
        assert_eq!(header.track, TRACK);
        assert_eq!(usize::from(header.seq), number);
        assert_eq!(header.timestamp as usize, number * OPUS_FRAME_SIZE);
        assert_eq!(header.flags, AudioFlags::EMPTY);
        // A sine of amplitude 0.3 has a root mean square of 0.212:
        // -13.5 dBov.
        assert!((13..=14).contains(&header.level), "level {}", header.level);
    }
    assert_eq!(chain.stats().packets, 5);
    assert_eq!(chain.next_seq(), 5);
}

#[test]
fn a_quiet_microphone_sends_nothing() {
    let mut chain = plain_chain();
    let blocks: Vec<(u32, f32)> = (0..50).map(|index| (index, 0.001)).collect();
    assert!(run(&mut chain, &blocks).is_empty());
    let mut echo = EchoStage::off();
    let outcome = chain.process(&mut tone(50, 0.001), 0, &mut echo);
    assert!(!outcome.transmitting);
    assert!(outcome.level.rms > 0.0);
}

#[test]
fn the_hold_keeps_sending_and_the_last_packet_ends_the_talkspurt() {
    let mut chain = plain_chain();
    // Four loud blocks, then quiet for ever.
    let blocks: Vec<(u32, f32)> = (0..80)
        .map(|index| (index, if index < 4 { 0.3 } else { 0.001 }))
        .collect();
    let packets = run(&mut chain, &blocks);
    // 4 loud blocks and 30 blocks of hold: 34 blocks, 17 packets.
    assert_eq!(packets.len(), (4 + VAD_HOLD_FRAMES as usize) / 2);
    let (last_block, last) = packets.last().expect("packets");
    assert_eq!(*last_block, 33);
    assert_eq!(last.flags, AudioFlags::END_OF_TALKSPURT);
    for (_, header) in &packets[..packets.len() - 1] {
        assert_eq!(header.flags, AudioFlags::EMPTY);
    }
}

#[test]
fn a_gate_that_closes_inside_a_frame_completes_it() {
    let mut chain = plain_chain();
    // Three loud blocks: the hold runs out on block 32, the first half
    // of a frame, and block 33 is below the threshold.
    let blocks: Vec<(u32, f32)> = (0..80)
        .map(|index| (index, if index < 3 { 0.3 } else { 0.001 }))
        .collect();
    let packets = run(&mut chain, &blocks);
    let (last_block, last) = packets.last().expect("packets");
    assert_eq!(*last_block, 33);
    assert_eq!(last.flags, AudioFlags::END_OF_TALKSPURT);
    assert_eq!(last.timestamp, 32 * FRAME_SIZE as u32);
    assert_eq!(packets.len(), 17);
}

#[test]
fn the_sequence_has_no_gap_across_a_pause_and_the_timestamp_jumps() {
    let mut chain = plain_chain();
    let blocks: Vec<(u32, f32)> = (0..300)
        .map(|index| {
            let loud = index < 4 || (200..204).contains(&index);
            (index, if loud { 0.3 } else { 0.001 })
        })
        .collect();
    let packets = run(&mut chain, &blocks);
    for (number, (_, header)) in packets.iter().enumerate() {
        assert_eq!(usize::from(header.seq), number);
    }
    let first_of_second = packets
        .iter()
        .find(|(block, _)| *block >= 200)
        .expect("a second talkspurt");
    assert_eq!(first_of_second.1.seq, 17);
    assert_eq!(first_of_second.1.timestamp, 200 * FRAME_SIZE as u32);
    // Nothing of the first talkspurt is in the second.
    let ends: Vec<u16> = packets
        .iter()
        .filter(|(_, header)| header.flags.contains(AudioFlags::END_OF_TALKSPURT))
        .map(|(_, header)| header.seq)
        .collect();
    assert_eq!(ends, [16, 33]);
}

#[test]
fn without_voice_activation_everything_is_sent() {
    let mut chain = plain_chain();
    chain.gate_mut().set_enabled(false);
    let blocks: Vec<(u32, f32)> = (0..20).map(|index| (index, 0.0)).collect();
    let packets = run(&mut chain, &blocks);
    assert_eq!(packets.len(), 10);
    // Digital silence is level 127.
    assert!(packets.iter().all(|(_, header)| header.level == 127));
}

#[test]
fn muting_stops_at_once_and_keeps_nothing() {
    let mut chain = plain_chain();
    let mut echo = EchoStage::off();
    // One block is waiting for its second half.
    assert!(
        chain
            .process(&mut tone(0, 0.3), 0, &mut echo)
            .packet
            .is_none()
    );
    chain.set_muted(true);
    assert!(chain.muted());
    for index in 1..10 {
        let outcome = chain.process(&mut tone(index, 0.3), index * 480, &mut echo);
        assert_eq!(outcome.level, InputLevel::SILENT);
        assert!(!outcome.transmitting);
        assert!(outcome.packet.is_none());
    }
    chain.set_muted(false);
    // A whole new frame is needed: the block from before is gone.
    assert!(
        chain
            .process(&mut tone(10, 0.3), 4800, &mut echo)
            .packet
            .is_none()
    );
    let outcome = chain.process(&mut tone(11, 0.3), 5280, &mut echo);
    let packet = outcome.packet.expect("a packet");
    assert_eq!(packet.header.seq, 0);
    assert_eq!(packet.header.timestamp, 4800);
}

#[test]
fn samples_that_are_not_numbers_become_silence() {
    let mut chain = CaptureChain::new(TRACK).expect("encoder");
    chain.gate_mut().set_enabled(false);
    let mut echo = EchoStage::off();
    let mut packets = 0;
    for index in 0..20 {
        let mut block = tone(index, 0.3);
        block[7] = f32::NAN;
        block[100] = f32::INFINITY;
        let outcome = chain.process(&mut block, index * 480, &mut echo);
        assert!(outcome.level.rms.is_finite());
        assert!(block.iter().all(|sample| sample.is_finite()));
        packets += usize::from(outcome.packet.is_some());
    }
    assert_eq!(packets, 10);
    assert_eq!(chain.stats().bad_samples, 40);
    assert_eq!(chain.stats().encode_errors, 0);
}

#[test]
fn the_packets_decode_to_the_signal() {
    let mut chain = plain_chain();
    let mut decoder = Decoder::new(ChannelLayout::Mono).expect("decoder");
    let mut echo = EchoStage::off();
    let mut pcm = [0.0_f32; OPUS_FRAME_SIZE];
    let mut energy = 0.0_f64;
    for index in 0..100 {
        let mut block = tone(index, 0.3);
        let outcome = chain.process(&mut block, index * 480, &mut echo);
        assert!(outcome.transmitting);
        assert_eq!(outcome.speech, None);
        if let Some(packet) = outcome.packet {
            decoder.decode(packet.payload, &mut pcm).expect("decode");
            if index >= 20 {
                energy += pcm
                    .iter()
                    .map(|&s| f64::from(s) * f64::from(s))
                    .sum::<f64>();
            }
        }
    }
    // 40 frames of a sine of amplitude 0.3: 0.045 per sample.
    let expected = 40.0 * 960.0 * 0.045;
    assert!(
        (energy / expected - 1.0).abs() < 0.25,
        "energy {energy}, expected about {expected}"
    );
}

/// What a packet holds was heard before the suppressor held it back, and
/// its timestamp says so: a voice and the stream it belongs to stay in step.
#[test]
fn the_delay_of_the_suppressor_is_in_the_timestamps() {
    let start = 48_000;
    let first_packet = |denoiser: Denoiser, suppress: bool| {
        let mut chain = CaptureChain::with_denoiser(TRACK, denoiser).expect("encoder");
        chain.set_denoise_enabled(suppress);
        chain.gate_mut().set_enabled(false);
        let mut echo = EchoStage::off();
        (0..2)
            .find_map(|index| {
                let mut block = tone(index, 0.3);
                let outcome = chain.process(&mut block, start + index * 480, &mut echo);
                outcome.packet.map(|packet| packet.header.timestamp)
            })
            .expect("a packet")
    };
    assert_eq!(first_packet(Denoiser::new(), false), start);
    // Before the network is there the microphone is as late as with it.
    let late = start - DELAY as u32;
    assert_eq!(first_packet(Denoiser::new(), true), late);
    let loaded = Denoiser::loaded().expect("the model");
    assert_eq!(first_packet(loaded, true), late);
}

#[test]
fn the_state_of_the_suppression_is_told() {
    let mut chain = CaptureChain::new(TRACK).expect("encoder");
    let mut echo = EchoStage::off();
    assert_eq!(chain.suppression(), SuppressionState::Off);
    // The first block, even a muted one, starts to read the network.
    chain.set_muted(true);
    chain.process(&mut tone(0, 0.3), 0, &mut echo);
    assert_eq!(chain.suppression(), SuppressionState::Starting);
    chain.set_denoise_enabled(false);
    assert_eq!(chain.suppression(), SuppressionState::Off);
}

#[test]
fn the_input_gain_scales_the_microphone_and_stays_within_full_scale() {
    let mut chain = plain_chain();
    chain.gate_mut().set_enabled(false);
    let mut echo = EchoStage::off();
    let plain = chain.process(&mut tone(0, 0.1), 0, &mut echo).level.rms;
    chain.set_input_gain(2.0);
    assert_eq!(chain.input_gain(), 2.0);
    let mut block = tone(1, 0.1);
    let doubled = chain.process(&mut block, 480, &mut echo).level.rms;
    assert!(
        (doubled / plain - 2.0).abs() < 0.01,
        "{doubled} against {plain}"
    );
    // Far too much gain: clipped, not beyond full scale.
    chain.set_input_gain(100.0);
    let mut block = tone(2, 0.3);
    chain.process(&mut block, 960, &mut echo);
    assert!(block.iter().all(|sample| sample.abs() <= 1.0));
    // Nonsense is ignored.
    chain.set_input_gain(f32::NAN);
    chain.set_input_gain(-1.0);
    chain.set_input_gain(f32::INFINITY);
    assert_eq!(chain.input_gain(), 100.0);
}

/// Doubles the microphone and remembers the level it was given.
struct Doubler(std::sync::Arc<std::sync::Mutex<Vec<f32>>>);

impl CaptureChain {
    pub(crate) const fn denoiser(&self) -> &Denoiser {
        &self.denoiser
    }
}

impl EchoCanceller for Doubler {
    fn analyze_far_end(&mut self, _stereo: &[f32; FAR_END_BLOCK]) {}

    fn process_capture(&mut self, block: &mut [f32; FRAME_SIZE]) {
        self.0.lock().expect("levels").push(rms(block));
        for sample in block.iter_mut() {
            *sample *= 2.0;
        }
    }

    fn reset(&mut self) {}
}

#[test]
fn the_canceller_sits_between_the_input_gain_and_everything_else() {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut echo = EchoStage::with(Box::new(Doubler(std::sync::Arc::clone(&seen))));
    let mut chain = plain_chain();
    chain.gate_mut().set_enabled(false);
    chain.set_input_gain(0.5);
    let raw = rms(&tone(0, 0.2));
    let outcome = chain.process(&mut tone(0, 0.2), 0, &mut echo);
    // The canceller saw the microphone after the input gain, and the
    // meter saw what the canceller made of it.
    let given = seen.lock().expect("levels")[0];
    assert!((given / raw - 0.5).abs() < 0.001, "{given} against {raw}");
    assert!((outcome.level.rms / raw - 1.0).abs() < 0.001);

    // Muted: the canceller still sees every block, and nothing else
    // runs.
    chain.set_muted(true);
    for index in 1..5 {
        let outcome = chain.process(&mut tone(index, 0.2), index * 480, &mut echo);
        assert_eq!(outcome.level, InputLevel::SILENT);
    }
    assert_eq!(seen.lock().expect("levels").len(), 5);
}

#[test]
fn automatic_gain_brings_a_quiet_microphone_to_the_target_and_the_gate_sees_it() {
    let mut chain = plain_chain();
    let mut echo = EchoStage::off();
    // Off: a tone at -46 dB stays below the default threshold of
    // -34 dB, and nothing is sent.
    let quiet = 0.007;
    let mut sent = 0;
    for index in 0..100 {
        let outcome = chain.process(&mut tone(index, quiet), index * 480, &mut echo);
        assert_eq!(outcome.gain_db, None);
        sent += usize::from(outcome.packet.is_some());
    }
    assert_eq!(sent, 0);
    assert_eq!(chain.automatic_gain_db(), None);

    // On, with words and pauses so that the stage (which judges by
    // level here: suppression is off) knows the voice from the floor.
    chain.set_automatic_gain(true);
    assert!(chain.automatic_gain());
    let mut last_word_level = 0.0;
    let mut sent = 0;
    for index in 100..1_100 {
        let word = index % 50 < 30;
        let amplitude = if word { quiet } else { 0.000_05 };
        let outcome = chain.process(&mut tone(index, amplitude), index * 480, &mut echo);
        assert!(outcome.gain_db.is_some());
        if word {
            last_word_level = outcome.level.rms;
        }
        sent += usize::from(outcome.packet.is_some());
    }
    let level_db = 20.0 * last_word_level.log10();
    assert!(
        (level_db - AGC_TARGET_DBFS).abs() < 1.0,
        "the words are at {level_db} dB"
    );
    let gain = chain.automatic_gain_db().expect("it is on");
    assert!((gain - 23.1).abs() < 1.0, "{gain} dB");
    // The gate opened for them.
    assert!(sent > 300, "{sent} packets");

    // Off again: the microphone is as it was.
    chain.set_automatic_gain(false);
    let outcome = chain.process(&mut tone(1_100, quiet), 0, &mut echo);
    let untouched = rms(&tone(1_100, quiet));
    assert!((outcome.level.rms / untouched - 1.0).abs() < 0.001);
}

/// The most that is ever sent ahead arrives in twice its time, and
/// everything is played by a listener who hears nothing else.
#[test]
fn what_is_sent_ahead_fits_the_queue_of_a_listener() {
    let mut chain = plain_chain();
    for index in 0..2 * PRE_ROLL_BLOCKS as u32 {
        chain.pre_roll.keep(&tone(index, 0.3), true);
    }
    assert_eq!(chain.pre_roll.len(), PRE_ROLL_BLOCKS);
    let mut listener = JitterBuffer::new();
    let mut echo = EchoStage::off();
    let mut sent = 0;
    for index in 0..200 {
        let outcome = chain.process(&mut tone(index, 0.3), (100 + index) * 480, &mut echo);
        if let Some(packet) = outcome.packet {
            sent += 1;
            let queued = listener.push(packet.header.seq, packet.payload);
            assert_eq!(queued, PushOutcome::Queued, "packet {sent}");
        }
        if index % 2 == 1 {
            listener.next_frame();
        }
    }
    // The block that opens the gate is whole with the last of them.
    assert_eq!(sent, (PRE_ROLL_BLOCKS + 200) / 2);
}

#[test]
fn a_word_is_sent_from_shortly_before_it_and_not_from_long_before() {
    let mut chain = plain_chain();
    for index in 0..PRE_ROLL_BLOCKS {
        chain.pre_roll.keep(&[0.0; FRAME_SIZE], index >= 9);
    }
    let now = 100 * FRAME_SIZE as u32;
    let mut echo = EchoStage::off();
    let outcome = chain.process(&mut tone(0, 0.3), now, &mut echo);
    let first = outcome.packet.expect("a packet").header.timestamp;
    let blocks_back = (now - first) as usize / FRAME_SIZE;
    assert_eq!(blocks_back, PRE_ROLL_BLOCKS - 9 + LEAD_BLOCKS);
}

/// One sample beyond all measure, as a broken driver gives it: the sound that
/// follows is sent, whether the network survives it or not.
#[test]
fn a_sample_beyond_all_measure_does_not_end_the_microphone() {
    let loaded = Denoiser::loaded().expect("the model");
    let mut chain = CaptureChain::with_denoiser(TRACK, loaded).expect("encoder");
    chain.set_automatic_gain(true);
    chain.gate_mut().set_enabled(false);
    let mut echo = EchoStage::off();
    let mut decoder = Decoder::new(ChannelLayout::Mono).expect("decoder");
    let mut pcm = [0.0; OPUS_FRAME_SIZE];
    let mut packets = 0;
    for index in 0..300 {
        let mut block = tone(index, 0.3);
        if index == 50 {
            block[100] = 3.4e38;
        }
        let outcome = chain.process(&mut block, index * 480, &mut echo);
        assert!(outcome.level.rms.is_finite(), "block {index}");
        if let Some(packet) = outcome.packet {
            packets += 1;
            decoder.decode(packet.payload, &mut pcm).expect("decode");
        }
    }
    assert_eq!((packets, chain.stats().encode_errors), (150, 0));
    assert!(chain.automatic_gain_db().is_some_and(f32::is_finite));
    assert!(rms(&pcm).is_finite());
}
