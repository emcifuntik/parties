//! Noise suppression in the capture chain: typing is taken away and does not
//! open the gate, words are sent from their start, and the port of the
//! network does to a voice in noise what the network is known for.
//!
//! Everything is computed: the typing by the trial program
//! (`examples/noise_trial/signals.rs`), the voice here. It is a buzz through
//! the resonances of vowels, enough for the network to take it for speech. What
//! real speech gave is in `docs/spikes/007-deep-filter-net.md`.

#[path = "../examples/noise_trial/measure.rs"]
mod measure;
#[path = "../examples/noise_trial/signals.rs"]
mod signals;

use std::f32::consts::TAU;

use measure::{damage, decibels, delay};
use parties_audio::capture::{CaptureChain, PRE_ROLL_BLOCKS};
use parties_audio::constants::{FRAME_SIZE, OPUS_FRAME_SIZE};
use parties_audio::deep_filter::{DELAY, DeepFilter};
use parties_audio::denoise::Denoiser;
use parties_audio::echo::EchoStage;
use parties_audio::level::rms;
use parties_proto::ids::TrackId;
use parties_proto::media::AudioFlags;
use parties_store::settings::defaults::SENSITIVITY_DB;
use signals::{Random, add, fan, hiss, in_a_room, typing};

const SECOND: usize = 48_000;

/// The first three resonances of five vowels, in Hz.
const VOWELS: [[f32; 3]; 5] = [
    [730.0, 1_090.0, 2_440.0],
    [270.0, 2_290.0, 3_010.0],
    [530.0, 1_840.0, 2_480.0],
    [570.0, 840.0, 2_410.0],
    [300.0, 870.0, 2_240.0],
];

/// Words of three syllables of 180 ms with 700 ms between them, from
/// `starts_at` on, the loudest 10 ms at -17 dB.
fn voice(len: usize, starts_at: usize) -> Vec<f32> {
    const SYLLABLE: usize = SECOND * 180 / 1_000;
    const PERIOD: usize = 3 * SYLLABLE + SECOND * 700 / 1_000;
    let mut out = vec![0.0; len];
    let mut phase = 0.0_f32;
    let mut resonators = [[0.0_f32; 2]; 3];
    for (index, sample) in out.iter_mut().enumerate().skip(starts_at) {
        let time = index - starts_at;
        let in_word = time % PERIOD;
        let syllable = in_word / SYLLABLE;
        let envelope = if syllable < 3 {
            let part = (in_word % SYLLABLE) as f32 / SYLLABLE as f32;
            (part * core::f32::consts::PI).sin().powf(0.6)
        } else {
            0.0
        };
        // The pitch falls over a word and trembles a little.
        let pitch = 135.0 - 25.0 * in_word as f32 / PERIOD as f32
            + 3.0 * (time as f32 * TAU * 5.0 / SECOND as f32).sin();
        phase = (phase + pitch / SECOND as f32).fract();
        // The breath of the folds: a pulse that closes abruptly.
        let pulse = if phase < 0.6 {
            phase * phase * (0.6 - phase) * 12.0
        } else {
            0.0
        };
        let vowel = VOWELS[(time / SYLLABLE) % VOWELS.len()];
        let mut sum = 0.0;
        for ((state, hz), strength) in resonators.iter_mut().zip(vowel).zip([1.0, 0.6, 0.35]) {
            let radius = (-core::f32::consts::PI * 90.0 / SECOND as f32).exp();
            let next = 2.0 * radius * (TAU * hz / SECOND as f32).cos() * state[0]
                - radius * radius * state[1]
                + pulse * envelope;
            state[1] = state[0];
            state[0] = next;
            sum += strength * (next - state[1]);
        }
        *sample = sum;
    }
    let loudest = out.chunks_exact(FRAME_SIZE).map(rms).fold(1e-9, f32::max);
    out.iter().map(|sample| sample * 0.14 / loudest).collect()
}

/// A quiet room, under every voice.
fn room(len: usize, level: f32) -> Vec<f32> {
    hiss(&mut Random::new(11), len, level)
}

fn chain(denoiser: Denoiser) -> CaptureChain {
    CaptureChain::with_denoiser(TrackId(1), denoiser).expect("the capture chain")
}

/// With the network, and the gate of a new client: the threshold is read from
/// its settings, where the engine reads it.
fn suppressing() -> CaptureChain {
    let mut chain = chain(Denoiser::loaded().expect("the model"));
    chain
        .gate_mut()
        .set_threshold(1.0 + SENSITIVITY_DB as f32 / 60.0);
    chain
}

/// The blocks of `input` that were sent, by the timestamps of the packets.
/// Within a talkspurt nothing may be missing or sent twice, also while the
/// chain catches up with what came before the gate opened.
fn sent(chain: &mut CaptureChain, input: &[f32]) -> Vec<bool> {
    let mut echo = EchoStage::off();
    let blocks = input.as_chunks::<FRAME_SIZE>().0;
    let mut sent = vec![false; blocks.len()];
    let mut next = None;
    // The clock runs on from one input to the next: a frame may hold a block
    // of each. It starts late enough for the delay to be taken off.
    let start = SECOND / FRAME_SIZE + chain.stats().blocks as usize;
    for (index, block) in blocks.iter().enumerate() {
        let time = ((start + index) * FRAME_SIZE) as u32;
        let outcome = chain.process(&mut block.clone(), time, &mut echo);
        let Some(packet) = outcome.packet else {
            continue;
        };
        let at = packet.header.timestamp;
        if let Some((due, ended)) = next {
            assert!(at == due || (ended && at > due), "{at} instead of {due}");
        }
        let ended = packet.header.flags.contains(AudioFlags::END_OF_TALKSPURT);
        next = Some((at + OPUS_FRAME_SIZE as u32, ended));
        let first = at as usize / FRAME_SIZE;
        for block in [first, first + 1] {
            // What was held at the start is from before the input.
            if let Some(sent) = block
                .checked_sub(start)
                .and_then(|block| sent.get_mut(block))
            {
                *sent = true;
            }
        }
    }
    sent
}

fn count(sent: &[bool]) -> usize {
    sent.iter().filter(|&&sent| sent).count()
}

/// Typing as it is heard in a dry room and in one that echoes, where a key
/// stays over the threshold until the next.
fn typing_in_two_rooms(seed: u32, len: usize, level: f32) -> [Vec<f32>; 2] {
    let random = &mut Random::new(seed);
    let dry = typing(random, len, level);
    let echoing = in_a_room(random, &dry, level);
    [dry, echoing]
}

#[test]
fn typing_after_quiet_does_not_open_the_gate_of_a_new_client() {
    for (seed, level) in [(1, -30.0), (2, -20.0), (3, -10.0)] {
        // Every bout comes after quiet: the first keys are the hard ones.
        let mut noise = room(20 * SECOND, -70.0);
        for bout in 0..5 {
            let keys = typing_in_two_rooms(seed * 7_919 + bout, 2 * SECOND, level);
            let keys = &keys[bout as usize % 2];
            for (sample, key) in noise[(4 * bout as usize + 2) * SECOND..]
                .iter_mut()
                .zip(keys)
            {
                *sample += key;
            }
        }
        let now = count(&sent(&mut suppressing(), &noise));
        assert_eq!(now, 0, "at {level} dB");
        // By level alone, as with the suppression off, it would.
        let mut plain = suppressing();
        plain.set_denoise_enabled(false);
        let by_level = count(&sent(&mut plain, &noise));
        assert!(by_level > 100, "at {level} dB");
    }
}

/// The network lets more of the first keys through when it has just heard
/// somebody speak.
#[test]
fn typing_a_second_after_speech_does_not_open_the_gate_of_a_new_client() {
    for (seed, level) in [(11, -30.0), (12, -20.0), (13, -10.0)] {
        for keys in typing_in_two_rooms(seed * 7_919, 3 * SECOND, level) {
            let mut chain = suppressing();
            // Three seconds with a word at the end, and a second of quiet.
            let words = voice(4 * SECOND, SECOND);
            let speech = add(&words[..3 * SECOND], &room(3 * SECOND, -70.0));
            assert!(count(&sent(&mut chain, &speech)) > 100);
            sent(&mut chain, &room(SECOND, -70.0));
            let noise = add(&keys, &room(keys.len(), -70.0));
            assert_eq!(count(&sent(&mut chain, &noise)), 0, "at {level} dB");
        }
    }
}

#[test]
fn a_quiet_voice_raises_the_gain_and_typing_after_it_does_not_open_the_gate() {
    let mut chain = suppressing();
    chain.set_automatic_gain(true);
    // A quiet talker: the gain rises for them.
    let quiet: Vec<f32> = voice(10 * SECOND, SECOND / 2)
        .iter()
        .map(|s| s * 0.1)
        .collect();
    let quiet = add(&quiet, &room(quiet.len(), -80.0));
    let heard = count(&sent(&mut chain, &quiet));
    assert!(heard > 200, "{heard} blocks sent");
    let raised = chain.automatic_gain_db().expect("the gain is on");
    assert!(raised > 10.0, "{raised} dB");
    // Then nobody speaks for a second, longer than the gate is held, and
    // somebody types.
    let silence = room(SECOND, -80.0);
    sent(&mut chain, &silence);
    let keys = typing(&mut Random::new(7_919), 10 * SECOND, -20.0);
    let noise = add(&keys, &room(keys.len(), -80.0));
    assert_eq!(count(&sent(&mut chain, &noise)), 0);
    let after = chain.automatic_gain_db().expect("the gain is on");
    assert!(after <= raised + 0.1, "{raised} dB became {after} dB");
}

#[test]
fn a_word_is_sent_from_its_start_also_while_somebody_types() {
    let speech = voice(8 * SECOND, SECOND);
    let loud: Vec<bool> = speech
        .chunks_exact(FRAME_SIZE)
        .map(|block| decibels(rms(block)) > SENSITIVITY_DB as f32)
        .collect();
    let noises = [
        vec![0.0; speech.len()],
        typing(&mut Random::new(7_919), speech.len(), -30.0),
        fan(&mut Random::new(5), speech.len(), -40.0),
    ];
    for (number, noise) in noises.iter().enumerate() {
        let input = add(&add(&speech, &room(speech.len(), -65.0)), noise);
        let sent = sent(&mut suppressing(), &input);
        let missing = loud
            .iter()
            .zip(&sent)
            .filter(|&(&loud, &sent)| loud && !sent);
        assert_eq!(missing.count(), 0, "noise {number}");
        let first_loud = loud.iter().position(|&loud| loud).expect("a word");
        let first_sent = sent.iter().position(|&sent| sent).expect("a packet");
        assert!(
            first_sent + 1 >= first_loud - PRE_ROLL_BLOCKS,
            "noise {number}: sent from {first_sent}, the word starts at {first_loud}"
        );
        // Between the words the gate closes.
        assert!(sent[first_loud..].contains(&false), "noise {number}");
    }
}

#[test]
fn with_push_to_talk_everything_is_sent_from_the_first_block() {
    let mut chain = suppressing();
    chain.gate_mut().set_enabled(false);
    let sent = sent(&mut chain, &hiss(&mut Random::new(3), SECOND, -30.0));
    // The last blocks are still inside of the suppressor.
    let whole = sent.len() - DELAY / FRAME_SIZE;
    assert_eq!(count(&sent[..whole]), whole);
}

/// The port, held against what was measured when it was written: a mistake
/// in a window, a band or a delay costs many dB.
#[test]
fn the_network_cleans_a_voice_and_leaves_a_clean_one() {
    let clean = |input: &[f32]| -> Vec<f32> {
        let mut filter = DeepFilter::new().expect("the model");
        input
            .as_chunks::<FRAME_SIZE>()
            .0
            .iter()
            .flat_map(|block| {
                let mut block = *block;
                filter.process(&mut block).expect("a frame");
                block
            })
            .collect()
    };
    let speech = voice(8 * SECOND, SECOND);
    let room = room(speech.len(), -65.0);
    let output = clean(&add(&speech, &room));
    assert_eq!(delay(&speech, &output), DELAY);
    let untouched = damage(&speech, &room, &output, DELAY).si_sdr_db;
    assert!(
        untouched > 20.0,
        "a clean voice came back at {untouched} dB"
    );

    let noise = add(&room, &hiss(&mut Random::new(3), speech.len(), -30.0));
    let noisy = add(&speech, &noise);
    let before = damage(&speech, &noise, &noisy, 0);
    let after = damage(&speech, &noise, &clean(&noisy), DELAY);
    assert!(
        after.si_sdr_db > before.si_sdr_db + 5.0,
        "{} dB from {} dB",
        after.si_sdr_db,
        before.si_sdr_db
    );
    assert!(
        after.noise_in_pauses_db < -20.0,
        "{}",
        after.noise_in_pauses_db
    );

    let keys = add(&room, &typing(&mut Random::new(7_919), speech.len(), -20.0));
    let after = damage(&speech, &keys, &clean(&add(&speech, &keys)), DELAY);
    assert!(
        after.noise_in_pauses_db < -15.0,
        "{}",
        after.noise_in_pauses_db
    );
    assert!(
        after.noise_under_words_db < -5.0,
        "{}",
        after.noise_under_words_db
    );
}
