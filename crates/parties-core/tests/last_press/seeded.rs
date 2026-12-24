//! Runs nobody thought of: presses, servers that answer, refuse, put off,
//! keep silent or forget, connections that end and requests that are given
//! up, in an order that follows from the number of the run.

use parties_audio::device::virtual_device::VirtualBackend;

use super::*;

/// How many runs there are.
const RUNS: u64 = 480;

/// The numbers of a run (SplitMix64).
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, count: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^= mixed >> 31;
        usize::try_from(mixed % count as u64).expect("below a count")
    }

    fn one_of<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())]
    }
}

const TOLD: [Told; 9] = [
    Told::Everything,
    Told::Everything,
    Told::Nothing,
    Told::Forget,
    Told::Unsaid,
    Told::ToWait,
    Told::Refuse,
    Told::LeavesWait,
    Told::RefuseLeaves,
];

fn run_number(number: u64) -> Run {
    let mut numbers = Numbers(number);
    let start = numbers.one_of(&[None, Some(0), Some(1)]);
    let silent = numbers.one_of(&TOLD);
    let mut steps = Vec::new();
    for _ in 0..4 + numbers.below(5) {
        let site = numbers.below(2);
        match numbers.below(8) {
            0..=3 => {
                let press = [Press::Room, Press::Stage, Press::Leave][numbers.below(3)];
                steps.push(Step::Press(press(site)));
            }
            4 | 5 => steps.push(Step::Tell(site, numbers.one_of(&TOLD))),
            6 => {
                // It lets the session back in, unless a later step says no.
                let told = numbers.one_of(&[Told::Everything, Told::ToWait]);
                steps.extend([Step::Lost(site), Step::Tell(site, told)]);
            }
            _ => steps.push(Step::Wait),
        }
    }
    steps.extend([answers(0), answers(1)]);
    (start, silent, steps)
}

/// The user talks all the time, and gives up on a request soon.
pub fn talks(seed: u8) -> Client {
    let mut config = support::config();
    config.request_timeout = Duration::from_millis(200);
    let devices = VirtualBackend::null();
    let client = Client::with_audio(seed, config, devices.clone());
    let audio = client.engine.audio();
    // A sine is noise to the suppressor: it would be taken out.
    audio.update_settings(|settings| settings.noise_suppression = false);
    devices.feed_capture(&support::sound::tone(440.0, 120.0));
    client
}

/// Wherever a run ends, the user is there for everybody, is heard there, and
/// nothing of them goes anywhere else.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn the_user_is_in_one_room_and_heard_in_no_other_whatever_happens() {
    all_end_well((0..RUNS).map(run_number).collect(), true).await;
}
