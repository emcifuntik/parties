//! Nothing from before is sent after the sound was forgotten.

use super::*;

/// Whatever is captured after a new destination or a new microphone holds
/// nothing from before: the first packet decodes to silence.
#[test]
fn nothing_of_before_is_sent_after_it_was_forgotten() {
    type Break = fn(&mut CaptureChain);
    let breaks: [Break; 4] = [
        |chain| chain.forget_sound(),
        |chain| chain.set_track(TrackId(12)),
        CaptureChain::reset_sequence,
        |chain| {
            chain.set_muted(true);
            chain.set_muted(false);
        },
    ];
    for (number, forget) in breaks.into_iter().enumerate() {
        let loaded = Denoiser::loaded().expect("the model");
        let mut chain = CaptureChain::with_denoiser(TRACK, loaded).expect("encoder");
        let mut echo = EchoStage::off();
        chain.gate_mut().set_enabled(false);
        for index in 0..61 {
            chain.process(&mut tone(index, 0.5), index * 480, &mut echo);
        }
        forget(&mut chain);
        let mut decoder = Decoder::new(ChannelLayout::Mono).expect("decoder");
        let mut pcm = [0.0; OPUS_FRAME_SIZE];
        let mut packets = 0;
        for index in 61..81 {
            let outcome = chain.process(&mut [0.0; FRAME_SIZE], index * 480, &mut echo);
            if let Some(packet) = outcome.packet {
                packets += 1;
                decoder.decode(packet.payload, &mut pcm).expect("decode");
                let level = rms(&pcm);
                assert!(level < 1e-4, "break {number}, packet {packets}: {level}");
            }
        }
        assert_eq!(packets, 10);
    }
}

/// Gives everything back 9 ms late, as the canceller that is built in does.
struct Late(std::collections::VecDeque<f32>);

impl EchoCanceller for Late {
    fn analyze_far_end(&mut self, _stereo: &[f32; FAR_END_BLOCK]) {}

    fn process_capture(&mut self, block: &mut [f32; FRAME_SIZE]) {
        for sample in block.iter_mut() {
            self.0.push_back(*sample);
            *sample = self.0.pop_front().expect("what was pushed");
        }
    }

    fn reset(&mut self) {}
}

#[test]
fn what_the_echo_canceller_still_held_is_not_sent_either() {
    let mut chain = plain_chain();
    chain.gate_mut().set_enabled(false);
    let mut echo = EchoStage::with(Box::new(Late(vec![0.0; 432].into())));
    for index in 0..20 {
        chain.process(&mut tone(index, 0.5), index * 480, &mut echo);
    }
    chain.forget_sound();
    for index in 20..24 {
        let outcome = chain.process(&mut [0.0; FRAME_SIZE], index * 480, &mut echo);
        assert_eq!(outcome.level, InputLevel::SILENT, "block {index}");
    }

    // The canceller goes on hearing a user who is muted.
    chain.set_muted(true);
    for index in 24..40 {
        chain.process(&mut tone(index, 0.5), index * 480, &mut echo);
    }
    chain.set_muted(false);
    let outcome = chain.process(&mut [0.0; FRAME_SIZE], 40 * 480, &mut echo);
    assert_eq!(outcome.level, InputLevel::SILENT);
}

/// The levels in dB of the blocks after somebody with a low voice fell silent
/// just when the sound was forgotten, with the canceller that is built in.
#[cfg(feature = "aec3")]
fn after_a_low_voice(mut chain: CaptureChain) -> Vec<f32> {
    chain.gate_mut().set_enabled(false);
    let mut echo = EchoStage::new(crate::echo::default_factory());
    assert!(echo.set_enabled(true));
    let low = |at: usize| 0.3 * (at as f32 * core::f32::consts::TAU * 120.0 / 48_000.0).sin();
    for index in 0..100 {
        let mut block = core::array::from_fn(|at| low(index * FRAME_SIZE + at));
        chain.process(&mut block, (index * FRAME_SIZE) as u32, &mut echo);
    }
    chain.forget_sound();
    (100..120)
        .map(|index| {
            let mut block = [0.0; FRAME_SIZE];
            let time = (index * FRAME_SIZE) as u32;
            20.0 * chain.process(&mut block, time, &mut echo).level.rms.log10()
        })
        .collect()
}

#[cfg(feature = "aec3")]
#[test]
fn the_echo_canceller_does_not_thump_after_the_sound_was_forgotten() {
    let plain = after_a_low_voice(plain_chain());
    assert!(plain.iter().all(|&db| db < -44.0), "{plain:?}");
    let loaded = Denoiser::loaded().expect("the model");
    let suppressing = CaptureChain::with_denoiser(TRACK, loaded).expect("encoder");
    let cleaned = after_a_low_voice(suppressing);
    assert!(cleaned.iter().all(|&db| db < -65.0), "{cleaned:?}");
}

/// Only what is from before is held back: the first word is not.
#[test]
fn what_is_said_after_the_sound_was_forgotten_is_soon_whole() {
    let mut chain = plain_chain();
    let mut echo = EchoStage::with(Box::new(Late(vec![0.0; 432].into())));
    chain.forget_sound();
    let levels: Vec<f32> = (0..8)
        .map(|index| {
            let outcome = chain.process(&mut tone(index, 0.5), index * 480, &mut echo);
            outcome.level.rms / rms(&tone(index, 0.5))
        })
        .collect();
    assert!(levels[5] > 0.7 && levels[6] > 0.97, "{levels:?}");
    // The network needs no fade: it gets the second block as it came.
    let loaded = Denoiser::loaded().expect("the model");
    let mut suppressing = CaptureChain::with_denoiser(TRACK, loaded).expect("encoder");
    suppressing.forget_sound();
    let mut block = tone(0, 0.5);
    suppressing.settle(&mut block, true);
    assert_eq!(block, [0.0; FRAME_SIZE]);
    block = tone(1, 0.5);
    suppressing.settle(&mut block, true);
    assert_eq!(block, tone(1, 0.5));
    // Without a canceller there is nothing to hold back.
    chain.forget_sound();
    let outcome = chain.process(&mut tone(8, 0.5), 8 * 480, &mut EchoStage::off());
    assert!((outcome.level.rms / rms(&tone(8, 0.5)) - 1.0).abs() < 1e-3);
}

/// The hold of the gate is forgotten too: what the next microphone hears
/// has to open it anew.
#[test]
fn a_gate_that_was_open_is_shut_after_the_sound_was_forgotten() {
    let mut chain = plain_chain();
    assert_eq!(run(&mut chain, &[(0, 0.3), (1, 0.3)]).len(), 1);
    chain.forget_sound();
    assert!(run(&mut chain, &[(2, 0.001), (3, 0.001)]).is_empty());
}
