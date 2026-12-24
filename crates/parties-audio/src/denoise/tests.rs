use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::ThreadId;
use std::time::Duration;

use super::judge::HELD_BLOCKS;
use super::pace::OVERRUNS;
use super::*;

/// A cleaner that halves what it gives back, so that it is told from the
/// microphone, and takes as long as it is told to.
struct Halver {
    held: Vec<[f32; FRAME_SIZE]>,
    takes: Duration,
    /// Counts the blocks it took that long for. A clock on the wall would
    /// also count what else the machine had to do.
    slow_blocks: Arc<AtomicU32>,
    fails: Option<Failure>,
}

#[derive(Clone, Copy)]
enum Failure {
    Error,
    NotANumber,
}

impl Halver {
    fn new(takes: Duration) -> Box<Self> {
        Box::new(Self {
            held: vec![[0.0; FRAME_SIZE]; DELAY_BLOCKS],
            takes,
            slow_blocks: Arc::default(),
            fails: None,
        })
    }

    fn broken(failure: Failure) -> Box<Self> {
        Box::new(Self {
            fails: Some(failure),
            ..*Self::new(Duration::ZERO)
        })
    }
}

impl Cleaner for Halver {
    fn clean(&mut self, block: &mut [f32; FRAME_SIZE]) -> Option<f32> {
        if !self.takes.is_zero() {
            std::thread::sleep(self.takes);
            self.slow_blocks.fetch_add(1, Ordering::Relaxed);
        }
        self.held.push(block.map(|sample| sample * 0.5));
        *block = self.held.remove(0);
        match self.fails {
            Some(Failure::Error) => return None,
            Some(Failure::NotANumber) => block[FRAME_SIZE / 2] = f32::NAN,
            None => {}
        }
        // No voice above the noise: how long a sound is held decides.
        Some(-5.0)
    }

    fn forget_sound(&mut self) {
        self.held.fill([0.0; FRAME_SIZE]);
    }
}

/// Builds what `make` gives for the number of the network, from 0, and
/// counts them. Every order builds two when the first keeps up: that one is
/// tried, the other given out.
fn builder(
    make: impl Fn(u32) -> Option<Box<dyn Cleaner>> + Send + Sync + 'static,
) -> (Denoiser, Arc<AtomicU32>) {
    let built = Arc::new(AtomicU32::new(0));
    let count = Arc::clone(&built);
    let build = move || make(count.fetch_add(1, Ordering::Relaxed));
    (Denoiser::with_build(Arc::new(build)), built)
}

impl Denoiser {
    /// For a computer that keeps up in the trial and then needs this long
    /// for a block, and how many blocks it has done so.
    pub(crate) fn slow_in_a_call(takes: Duration) -> (Self, Arc<AtomicU32>) {
        let slow_blocks = Arc::new(AtomicU32::new(0));
        let count = Arc::clone(&slow_blocks);
        let (denoiser, _) = builder(move |number| {
            let tried_only = number % 2 == 0;
            Some(Box::new(Halver {
                slow_blocks: Arc::clone(&count),
                ..*Halver::new(if tried_only { Duration::ZERO } else { takes })
            }))
        });
        (denoiser, slow_blocks)
    }

    /// Whether its other thread is still at work on a network.
    pub(crate) fn waits_for_a_network(&self) -> bool {
        matches!(&self.stage, Stage::Ordered(order, _) if !order.has_arrived())
    }
}

/// A suppressor whose thread has just delivered `delivery`.
fn delivered(delivery: Delivery) -> Denoiser {
    Denoiser {
        stage: Stage::Ordered(Order::delivered(delivery), Reason::First),
        ..Denoiser::new()
    }
}

/// A block of a ramp that never repeats and is never zero.
fn ramp(index: usize) -> [f32; FRAME_SIZE] {
    core::array::from_fn(|at| (index * FRAME_SIZE + at + 1_000) as f32 / 1e6)
}

/// By how much the sound of block `index`, which came [`DELAY_BLOCKS`] ago,
/// was scaled, or `None` when it is something else.
fn scale_of(block: &[f32; FRAME_SIZE], index: usize) -> Option<f32> {
    let came = ramp(index - DELAY_BLOCKS);
    let scale = block[0] / came[0];
    block
        .iter()
        .zip(&came)
        .all(|(out, came)| (out / came - scale).abs() < 1e-2)
        .then_some(scale)
}

/// Nothing is missing and nothing is there twice.
fn is_smooth(block: &[f32; FRAME_SIZE], index: usize) -> bool {
    let largest = 3.0 / 1e6 + 2.0 * ramp(index)[0] / FRAME_SIZE as f32;
    block
        .windows(2)
        .all(|pair| (pair[1] - pair[0]).abs() < largest)
}

/// Gives the suppressor quiet blocks until it is what `wanted` says; waits for
/// its thread.
fn drive(denoiser: &mut Denoiser, wanted: impl Fn(&Denoiser) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !wanted(denoiser) {
        assert!(Instant::now() < deadline, "still {denoiser:?}");
        denoiser.process(&mut ramp(0));
        if denoiser.waits_for_a_network() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[test]
fn until_the_network_is_there_the_microphone_passes_as_late_as_with_it() {
    let mut denoiser = delivered(Delivery::Network(Halver::new(Duration::ZERO)));
    for index in 0..DELAY_BLOCKS {
        let mut block = ramp(index);
        denoiser.process(&mut block);
        assert_eq!(block, [0.0; FRAME_SIZE]);
    }
    let mut heard_at = None;
    for index in DELAY_BLOCKS..100 {
        let mut block = ramp(index);
        let speech = denoiser.process(&mut block);
        // Every sample is there once, from either, and no step between
        // them: only the block that fades is no plain scale.
        match (scale_of(&block, index), heard_at) {
            (Some(scale), None) => {
                assert!((scale - 1.0).abs() < 1e-2, "block {index}: {scale}");
                assert_eq!(speech, None);
                assert_eq!(denoiser.state(), SuppressionState::Starting);
            }
            (None, None) => {
                heard_at = Some(index);
                assert!(is_smooth(&block, index));
                assert_eq!(denoiser.state(), SuppressionState::Working);
            }
            (scale, Some(_)) => {
                let scale = scale.expect("a whole block of the network");
                assert!((scale - 0.5).abs() < 1e-2, "block {index}: {scale}");
                assert!(speech.is_some());
            }
        }
    }
    assert_eq!(heard_at, Some(WARM_UP_BLOCKS as usize - 1));
}

/// The computer is slow for good, and shows it in the trial: the audio
/// thread, which is this one, never runs the network.
#[test]
fn a_network_that_does_not_keep_up_never_reaches_the_audio_thread() {
    struct Slow(Arc<Mutex<Vec<ThreadId>>>);
    impl Cleaner for Slow {
        fn clean(&mut self, _block: &mut [f32; FRAME_SIZE]) -> Option<f32> {
            let thread = std::thread::current().id();
            self.0.lock().expect("the threads").push(thread);
            std::thread::sleep(Duration::from_millis(12));
            Some(20.0)
        }
        fn forget_sound(&mut self) {}
    }
    let ran_on = Arc::new(Mutex::new(Vec::new()));
    let threads = Arc::clone(&ran_on);
    let (mut denoiser, built) = builder(move |_| Some(Box::new(Slow(Arc::clone(&threads)))));
    denoiser.load();
    drive(&mut denoiser, |denoiser| {
        matches!(denoiser.stage, Stage::GivenUp(_))
    });
    assert_eq!(denoiser.state(), SuppressionState::TooSlow);
    // Once, and once after every rest.
    let tries = RESTS.len() as u32 + 1;
    assert_eq!(built.load(Ordering::Relaxed), tries);
    assert!(
        !ran_on
            .lock()
            .expect("the threads")
            .contains(&std::thread::current().id())
    );
}

/// It keeps up in the trial and not in the call, where the processor has
/// other things to do. Whatever it costs there is what the speakers lack.
#[test]
fn a_computer_that_is_too_slow_costs_two_blocks_a_try_and_a_few_tries() {
    for takes in [12, 30].map(Duration::from_millis) {
        let (mut denoiser, slow_blocks) = Denoiser::slow_in_a_call(takes);
        denoiser.load();
        drive(&mut denoiser, |denoiser| {
            matches!(denoiser.stage, Stage::GivenUp(_))
        });
        let tries = RESTS.len() as u32 + 1;
        assert_eq!(slow_blocks.load(Ordering::Relaxed), OVERRUNS * tries);
        assert_eq!(denoiser.state(), SuppressionState::TooSlow);

        // That was the last time, however long the call.
        for _ in 0..=RESTS[2] {
            denoiser.process(&mut ramp(0));
        }
        assert_eq!(slow_blocks.load(Ordering::Relaxed), OVERRUNS * tries);
        // Until the user turns the switch.
        denoiser.try_again();
        assert_eq!(denoiser.state(), SuppressionState::Starting);
    }
}

#[test]
fn what_is_too_slow_leaves_without_a_gap_and_comes_back_after_its_rest() {
    let (mut denoiser, _) = builder(|_| Some(Halver::new(Duration::ZERO)));
    denoiser.load();
    drive(&mut denoiser, |denoiser| {
        denoiser.state() == SuppressionState::Working
    });
    for warm in 0..DELAY_BLOCKS {
        denoiser.process(&mut ramp(warm));
    }
    denoiser.network = Some(Halver::new(Duration::from_millis(16)));
    let mut index = DELAY_BLOCKS;
    while denoiser.state() == SuppressionState::Working {
        let mut block = ramp(index);
        denoiser.process(&mut block);
        assert!(index == DELAY_BLOCKS || is_smooth(&block, index), "{index}");
        index += 1;
    }
    assert_eq!(denoiser.state(), SuppressionState::TooSlow);

    let rests_from = index;
    while matches!(denoiser.stage, Stage::Resting { .. }) {
        let mut block = ramp(index);
        assert_eq!(denoiser.process(&mut block), None);
        let scale = scale_of(&block, index).expect("the microphone");
        assert!((scale - 1.0).abs() < 1e-2, "block {index}: {scale}");
        index += 1;
    }
    assert_eq!(index - rests_from, RESTS[0] as usize);
    // What was in the way is over.
    drive(&mut denoiser, |denoiser| {
        denoiser.state() == SuppressionState::Working
    });
}

#[test]
fn after_a_long_time_of_work_a_stall_counts_as_the_first() {
    let (mut denoiser, _) = builder(|_| Some(Halver::new(Duration::ZERO)));
    denoiser.rests = RESTS.len();
    denoiser.failures = MAX_FAILURES;
    denoiser.network = Some(Halver::new(Duration::ZERO));
    denoiser.stage = Stage::Cleaning {
        blocks: SETTLED_BLOCKS - 2,
    };
    denoiser.process(&mut ramp(0));
    assert_eq!(
        (denoiser.rests, denoiser.failures),
        (RESTS.len(), MAX_FAILURES)
    );
    denoiser.process(&mut ramp(1));
    assert_eq!((denoiser.rests, denoiser.failures), (0, 0));
}

#[test]
fn a_network_that_cannot_be_built_leaves_the_microphone() {
    let mut denoiser = delivered(Delivery::Failed);
    for index in 0..50 {
        let mut block = ramp(index);
        assert_eq!(denoiser.process(&mut block), None);
        if index > DELAY_BLOCKS {
            assert_eq!(scale_of(&block, index).map(f32::round), Some(1.0));
        }
    }
    assert_eq!(denoiser.state(), SuppressionState::Failed);
}

/// What a broken network gives back is not heard, and the next one is a new
/// one: the numbers it cannot get rid of are in its memory.
#[test]
fn a_network_that_breaks_is_replaced_and_the_microphone_passes_meanwhile() {
    for failure in [Failure::Error, Failure::NotANumber] {
        let (mut denoiser, _) = builder(|_| Some(Halver::new(Duration::ZERO)));
        denoiser.network = Some(Halver::broken(failure));
        denoiser.stage = Stage::Cleaning { blocks: 0 };
        for index in 0..100 {
            let mut block = ramp(index);
            denoiser.process(&mut block);
            assert!(block.iter().all(|sample| sample.is_finite()));
            if index == DELAY_BLOCKS {
                assert_eq!(denoiser.state(), SuppressionState::Failed);
                let scale = scale_of(&block, index).expect("the microphone");
                assert!((scale - 1.0).abs() < 1e-2, "{scale}");
            }
        }
        drive(&mut denoiser, |denoiser| {
            denoiser.state() == SuppressionState::Working
        });
    }
}

#[test]
fn a_network_that_breaks_every_time_is_not_built_for_ever() {
    let (mut denoiser, built) = builder(|number| {
        let tried_only = number % 2 == 0;
        Some(if tried_only {
            Halver::new(Duration::ZERO)
        } else {
            Halver::broken(Failure::NotANumber)
        })
    });
    denoiser.load();
    drive(&mut denoiser, |denoiser| {
        matches!(denoiser.stage, Stage::GivenUp(_))
    });
    assert_eq!(denoiser.state(), SuppressionState::Failed);
    assert_eq!(built.load(Ordering::Relaxed), 2 * (MAX_FAILURES + 1));
}

#[test]
fn the_judge_is_asked_about_the_block_that_goes_out() {
    let mut denoiser = Denoiser {
        network: Some(Halver::new(Duration::ZERO)),
        stage: Stage::Cleaning { blocks: 0 },
        ..Denoiser::new()
    };
    let verdicts: Vec<Option<bool>> = (0..20)
        .map(|_| denoiser.process(&mut [0.1; FRAME_SIZE]))
        .collect();
    let first = verdicts.iter().position(|&speech| speech == Some(true));
    assert_eq!(first, Some(DELAY_BLOCKS + HELD_BLOCKS as usize - 1));
    assert!(!verdicts.contains(&None));
}

#[test]
fn nothing_of_before_is_heard_after_it_was_forgotten() {
    let mut denoiser = Denoiser::loaded().expect("the model");
    for index in 0..50 {
        let mut block = ramp(index).map(|sample| (sample * 3e4).sin() * 0.3);
        denoiser.process(&mut block);
    }
    denoiser.forget_sound();
    for _ in 0..10 {
        let mut block = [0.0; FRAME_SIZE];
        denoiser.process(&mut block);
        assert!(block.iter().all(|sample| sample.abs() < 1e-6));
    }
}

/// The real network, on a thread that is not heard.
#[test]
fn the_network_arrives_from_its_thread() {
    let mut denoiser = Denoiser::new();
    assert_eq!(denoiser.state(), SuppressionState::Off);
    denoiser.load();
    denoiser.load();
    assert_eq!(denoiser.state(), SuppressionState::Starting);
    // A machine that is busy may find it too slow, and tries again.
    drive(&mut denoiser, |denoiser| denoiser.network.is_some());
}
