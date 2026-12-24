//! What of the microphone is sent: with RNNoise and a gate that opens by
//! level, as the client was before, and with the capture chain as it is.
//! First at the threshold of a new client, which is read from its settings.

use nnnoiseless::DenoiseState;
use parties_audio::capture::CaptureChain;
use parties_audio::constants::{FRAME_SIZE, OPUS_FRAME_SIZE};
use parties_audio::denoise::Denoiser;
use parties_audio::echo::EchoStage;
use parties_audio::gate::VoiceGate;
use parties_audio::level::rms;
use parties_proto::ids::TrackId;
use parties_store::settings::defaults::SENSITIVITY_DB;

use crate::measure::decibels;
use crate::signals::{Random, add, fan, hiss, in_a_room, typing};

/// The threshold of a new client, in dB, and two that somebody chose.
pub const THRESHOLDS_DB: [f32; 3] = [SENSITIVITY_DB as f32, -45.0, -34.2];

const SECOND: usize = 48_000;

/// Other noises, rooms and breaths for every `draw`. Draw 0 is the seed
/// itself.
pub const fn drawn(seed: u32, draw: u32) -> Random {
    Random::new(seed ^ draw.wrapping_mul(0x9E37_79B1))
}

/// The place of a level on the scale of the threshold.
fn position(db: f32) -> f32 {
    1.0 + db / 60.0
}

/// Which blocks of the input were sent before.
fn sent_before(input: &[f32], threshold_db: f32) -> Vec<bool> {
    let mut suppressor = DenoiseState::new();
    let mut gate = VoiceGate::new();
    gate.set_threshold(position(threshold_db));
    let blocks = input.as_chunks::<FRAME_SIZE>().0;
    let mut sent: Vec<bool> = blocks
        .iter()
        .map(|block| {
            let mut cleaned = [0.0; FRAME_SIZE];
            suppressor.process_frame(&mut cleaned, &block.map(|sample| sample * 32_768.0));
            gate.decide(rms(&cleaned) / 32_768.0, None).is_open()
        })
        .collect();
    // It gave every block back one later.
    sent.remove(0);
    sent.push(false);
    sent
}

/// Which blocks of the input the capture chain sends, by the timestamps of
/// its packets.
fn sent_now(input: &[f32], threshold_db: f32, automatic_gain: bool) -> Vec<bool> {
    let denoiser = Denoiser::loaded().expect("the model");
    let mut chain = CaptureChain::with_denoiser(TrackId(1), denoiser).expect("the chain");
    chain.gate_mut().set_threshold(position(threshold_db));
    chain.set_automatic_gain(automatic_gain);
    let mut echo = EchoStage::off();
    let blocks = input.as_chunks::<FRAME_SIZE>().0;
    let mut sent = vec![false; blocks.len()];
    for (index, block) in blocks.iter().enumerate() {
        let time = (index * FRAME_SIZE) as u32;
        if let Some(packet) = chain.process(&mut block.clone(), time, &mut echo).packet {
            let first = packet.header.timestamp as usize / FRAME_SIZE;
            for sent in sent
                .iter_mut()
                .skip(first)
                .take(OPUS_FRAME_SIZE / FRAME_SIZE)
            {
                *sent = true;
            }
        }
    }
    sent
}

/// Works out the rows of a table on as many threads, and prints them in
/// order.
fn print_rows<T: Send>(cases: Vec<T>, row: impl Fn(T) -> String + Sync) {
    std::thread::scope(|scope| {
        let rows: Vec<_> = cases
            .into_iter()
            .map(|case| scope.spawn(|| row(case)))
            .collect();
        for row in rows {
            println!("{}", row.join().expect("a row"));
        }
    });
}

/// Where somebody types.
#[derive(Clone, Copy)]
enum Place {
    Dry,
    Echoing,
}

impl Place {
    const ALL: [Self; 2] = [Self::Dry, Self::Echoing];

    const fn name(self) -> &'static str {
        match self {
            Self::Dry => "none",
            Self::Echoing => "0.4 s",
        }
    }

    fn typing(self, random: &mut Random, len: usize, level_db: f32) -> Vec<f32> {
        let dry = typing(random, len, level_db);
        match self {
            Self::Dry => dry,
            Self::Echoing => in_a_room(random, &dry, level_db),
        }
    }
}

type Room = fn(&mut Random, usize) -> Vec<f32>;

/// What is heard all the time where nobody types.
const ROOMS: [(&str, Room); 4] = [
    ("quiet, -60 dB", |random, len| hiss(random, len, -60.0)),
    ("quiet, -80 dB", |random, len| hiss(random, len, -80.0)),
    ("fan at -45 dB", |random, len| fan(random, len, -45.0)),
    ("fan at -35 dB", |random, len| fan(random, len, -35.0)),
];

/// Somebody who listens and types now and then: 2.5 s of quiet, 2.5 s of
/// typing, 24 times. The first keys after the quiet are the hard ones. Then the
/// same with a fan that runs all the time.
pub fn typing_after_quiet(thresholds: &[f32], draw: u32) {
    const BOUTS: usize = 24;
    const HALF: usize = SECOND * 5 / 2;
    println!(
        "\nTyping after quiet, {BOUTS} bouts a row: bouts in which it was sent, seconds sent\n\n\
         | Threshold | Room | Echo | Typing | Before | Now |\n|---|---|---|---|---|---|"
    );
    for &threshold in thresholds {
        let mut cases = Vec::new();
        for (room, make) in ROOMS {
            for place in Place::ALL {
                cases.extend([-40.0, -30.0, -20.0, -10.0].map(|level| (room, make, place, level)));
            }
        }
        print_rows(cases, |(room, make, place, level)| {
            let mut input = Vec::new();
            for bout in 0..BOUTS as u32 {
                input.extend(vec![0.0; HALF]);
                let random = &mut drawn(671_087 + bout * 4_409, draw);
                input.extend(place.typing(random, HALF, level));
            }
            let input = add(&input, &make(&mut drawn(29, draw), input.len()));
            let told = |sent: &[bool]| {
                let bouts = sent
                    .chunks(2 * HALF / FRAME_SIZE)
                    .filter(|bout| bout.contains(&true));
                let blocks = sent.iter().filter(|&&sent| sent).count();
                format!("{}, {:.1}", bouts.count(), blocks as f32 / 100.0)
            };
            format!(
                "| {threshold} dB | {room} | {} | {level} dB | {} | {} |",
                place.name(),
                told(&sent_before(&input, threshold)),
                told(&sent_now(&input, threshold, false))
            )
        });
    }
}

/// Somebody who has just spoken and types a second later. With automatic
/// gain a quiet voice has raised the gain by some 20 dB when the typing
/// begins, which lowers the threshold by as much.
pub fn typing_after_speech(voices: &[Vec<f32>], thresholds: &[f32], draw: u32) {
    const RUNS: usize = 24;
    println!(
        "\nTyping a second after speech, {RUNS} runs a number: runs in which it was sent, at -30, -20 and -10 dB\n\n\
         | Threshold | Voice before | Automatic gain | Echo | Before | Now |\n|---|---|---|---|---|---|"
    );
    for &threshold in thresholds {
        let mut cases = Vec::new();
        for (name, scale) in [("loud", 1.0), ("20 dB lower", 0.1)] {
            for gain in [false, true] {
                cases.extend(Place::ALL.map(|place| (name, scale, gain, place)));
            }
        }
        print_rows(cases, |(name, scale, gain, place)| {
            let [mut before, mut now] = [[0; 3]; 2];
            for (column, level) in [-30.0, -20.0, -10.0].into_iter().enumerate() {
                for run in 0..RUNS {
                    let voice = &voices[run % voices.len()][run * SECOND / 2..][..6 * SECOND];
                    let mut input: Vec<f32> = voice.iter().map(|x| x * scale).collect();
                    input.extend(vec![0.0; SECOND]);
                    let typing_starts = input.len() / FRAME_SIZE;
                    let random = &mut drawn(1_302_811 + run as u32 * 6_011, draw);
                    input.extend(place.typing(random, 5 * SECOND, level));
                    let input = add(&input, &hiss(&mut drawn(29, draw), input.len(), -70.0));
                    let typed = |sent: &[bool]| sent[typing_starts..].contains(&true);
                    before[column] += usize::from(typed(&sent_before(&input, threshold)));
                    now[column] += usize::from(typed(&sent_now(&input, threshold, gain)));
                }
            }
            // The chain of before is made here without its gain.
            let before = if gain {
                "not measured".to_owned()
            } else {
                format!("{before:?}")
            };
            let gain = if gain { "on" } else { "off" };
            let echo = place.name();
            format!("| {threshold} dB | {name} | {gain} | {echo} | {before} | {now:?} |")
        });
    }
}

/// What the words were spoken into.
fn surroundings(len: usize, draw: u32) -> Vec<(&'static str, Vec<f32>)> {
    let random = &mut drawn(0x7a11_e5e5, draw);
    vec![
        ("quiet, -80 dB", hiss(random, len, -80.0)),
        ("quiet, -60 dB", hiss(random, len, -60.0)),
        ("typing at -30 dB", typing(random, len, -30.0)),
        ("typing at -20 dB", typing(random, len, -20.0)),
        ("fan at -45 dB", fan(random, len, -45.0)),
        ("fan at -35 dB", fan(random, len, -35.0)),
    ]
}

/// What was lost of the words of several voices.
#[derive(Default)]
struct Lost {
    blocks: usize,
    late: usize,
    worst_late: usize,
}

impl Lost {
    /// `loud`: the blocks of the words at the threshold; `starts`: those
    /// with 300 ms without any before them.
    fn add(&mut self, loud: &[bool], starts: &[usize], sent: &[bool]) {
        self.blocks += loud
            .iter()
            .zip(sent)
            .filter(|&(&loud, &sent)| loud && !sent)
            .count();
        for &start in starts {
            let late = sent[start..].iter().take_while(|&&sent| !sent).count();
            self.late += usize::from(late > 0);
            self.worst_late = self.worst_late.max(late);
        }
    }

    fn told(&self, loud: usize) -> String {
        let share = 100.0 * self.blocks as f32 / loud.max(1) as f32;
        let worst = match self.worst_late {
            0 => String::new(),
            100.. => ", at most over 1 s".to_owned(),
            blocks => format!(", at most {} ms", blocks * 10),
        };
        format!("{share:.2} %, {} late{worst}", self.late)
    }
}

/// What of the words is not sent, and how many words start late: their first
/// block at the threshold is missing. `voices` say the same in the same way.
pub fn words(name: &str, voices: &[Vec<f32>], threshold: f32, draw: u32) {
    let len = voices.iter().map(Vec::len).min().unwrap_or(0) / FRAME_SIZE * FRAME_SIZE;
    print_rows(surroundings(len, draw), |(place, noise)| {
        let [mut before, mut now, mut cleaned] = [(); 3].map(|()| Lost::default());
        let (mut all, mut words) = (0, 0);
        for voice in voices {
            let voice = &voice[..len];
            let loud: Vec<bool> = voice
                .chunks_exact(FRAME_SIZE)
                .map(|block| decibels(rms(block)) >= threshold)
                .collect();
            let starts: Vec<usize> = (30..loud.len() - 100)
                .filter(|&index| loud[index] && !loud[index - 30..index].contains(&true))
                .collect();
            all += loud.iter().filter(|&&loud| loud).count();
            words += starts.len();
            let input = add(&add(voice, &noise), &hiss(&mut drawn(31, draw), len, -70.0));
            before.add(&loud, &starts, &sent_before(&input, threshold));
            now.add(&loud, &starts, &sent_now(&input, threshold, false));
            cleaned.add(&loud, &starts, &loud_after_cleaning(&input, threshold));
        }
        format!(
            "| {threshold} dB | {name} | {place} | {words} | {} | {} | {} |",
            before.told(all),
            now.told(all),
            cleaned.told(all)
        )
    });
}

pub fn words_head() {
    println!(
        "\nWords: share of their 10 ms blocks over the threshold that was not sent, words that start late. The last column \
         is what a gate without any judge would lose, because the network had taken it away already\n\n\
         | Threshold | Voice | Around it | Words | Before | Now | The network alone |\n|---|---|---|---|---|---|---|"
    );
}

/// What a gate that asks for the level alone would send of the cleaned
/// sound, with the same hold and nothing sent ahead.
fn loud_after_cleaning(input: &[f32], threshold_db: f32) -> Vec<bool> {
    let mut denoiser = Denoiser::loaded().expect("the model");
    let mut gate = VoiceGate::new();
    gate.set_threshold(position(threshold_db));
    let mut sent: Vec<bool> = input
        .as_chunks::<FRAME_SIZE>()
        .0
        .iter()
        .map(|block| {
            let mut block = *block;
            denoiser.process(&mut block);
            gate.decide(rms(&block), None).is_open()
        })
        .collect();
    let late = parties_audio::denoise::DELAY_BLOCKS;
    sent.drain(..late);
    sent.extend([false; parties_audio::denoise::DELAY_BLOCKS]);
    sent
}
