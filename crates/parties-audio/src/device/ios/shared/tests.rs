//! The life of the shared unit, on a unit that is only a note of what was
//! done to it. Its callbacks move samples as those of the real one do.

use super::*;
use crate::device::DeviceId;
use crate::device::ios::events::Event;
use crate::device::ios::fake::{FRAMES, Phone, refused};

mod again;

/// A stream as the backend has it.
struct Stream<E> {
    direction: Direction,
    health: Arc<StreamHealth>,
    end: E,
}

type Shared = SharedUnit<Phone>;

/// Nothing changes around these streams.
const AROUND: Surroundings = Surroundings {
    changes: 0,
    devices: Vec::new(),
    used: None,
};

fn setup() -> (Shared, Phone) {
    let phone = Phone::new();
    (SharedUnit::new(phone.clone()), phone)
}

fn microphone(unit: &mut Shared) -> Result<Stream<SampleConsumer>, DeviceError> {
    let health = Arc::new(StreamHealth::default());
    let (end, _) = unit.open_capture(Arc::clone(&health), Instant::now(), &AROUND)?;
    Ok(Stream {
        direction: Direction::Capture,
        health,
        end,
    })
}

fn speakers(unit: &mut Shared) -> Result<Stream<SampleProducer>, DeviceError> {
    let health = Arc::new(StreamHealth::default());
    let (end, _) = unit.open_playback(Arc::clone(&health), Instant::now(), &AROUND)?;
    Ok(Stream {
        direction: Direction::Playback,
        health,
        end,
    })
}

impl<E> Stream<E> {
    fn start(&self, unit: &mut Shared) -> Result<(), DeviceError> {
        unit.start(self.direction, &self.health)
    }

    fn close(self, unit: &mut Shared) {
        unit.close(self.direction, &self.health);
    }

    fn status(&self) -> StreamStatus {
        self.health.status()
    }
}

/// The speakers of a client that listens, with `periods` periods queued.
fn listening(unit: &mut Shared, periods: usize) -> Stream<SampleProducer> {
    let mut speakers = speakers(unit).expect("the speakers open");
    speakers.start(unit).expect("they start");
    assert!(speakers.end.write_all(&vec![0.5; FRAMES * 2 * periods]));
    speakers
}

fn talking(unit: &mut Shared) -> Stream<SampleConsumer> {
    let microphone = microphone(unit).expect("the microphone opens");
    microphone.start(unit).expect("it starts");
    microphone
}

const SOUND: Option<[f32; FRAMES]> = Some([0.5; FRAMES]);
const SILENCE: Option<[f32; FRAMES]> = Some([0.0; FRAMES]);

fn heard(phone: &Phone) -> Option<[f32; FRAMES]> {
    phone.period().map(|output| {
        output
            .try_into()
            .expect("the period has the length it always has")
    })
}

#[test]
fn the_unit_comes_with_the_first_stream_and_goes_with_the_last() {
    let (mut unit, phone) = setup();
    let speakers = listening(&mut unit, 1);
    let microphone = talking(&mut unit);
    assert_eq!(
        phone.done(),
        ["make", "deaf", "start", "stop", "hears", "start"]
    );
    microphone.close(&mut unit);
    assert_eq!(phone.done(), ["stop", "deaf", "start"]);
    speakers.close(&mut unit);
    assert_eq!(phone.done(), ["stop", "gone"]);
    assert_eq!(phone.world().units, 0);
}

#[test]
fn a_client_that_only_listens_never_turns_the_input_on() {
    let (mut unit, phone) = setup();
    let speakers = listening(&mut unit, 2);
    assert_eq!(heard(&phone), SOUND);
    unit.look(Instant::now(), 0);
    assert_eq!(heard(&phone), SOUND);
    unit.stop(speakers.direction, &speakers.health);
    speakers.start(&mut unit).expect("it starts again");
    speakers.close(&mut unit);
    assert!(!phone.done().contains(&"hears"));
}

#[test]
fn a_microphone_that_opens_leaves_the_listener_a_gap_and_nothing_else() {
    let (mut unit, phone) = setup();
    let speakers = listening(&mut unit, 3);
    assert_eq!(heard(&phone), SOUND);
    let mut microphone = talking(&mut unit);
    // The same ring goes on where it was, with nobody told anything.
    assert_eq!(heard(&phone), SOUND);
    assert_eq!(speakers.status(), StreamStatus::Ok);
    let mut samples = [0.0; FRAMES * 2];
    assert_eq!(microphone.end.read(&mut samples), FRAMES);
    assert!((samples[0] - 0.25).abs() < f32::EPSILON);
    // And again when it closes.
    microphone.close(&mut unit);
    assert_eq!(heard(&phone), SOUND);
    assert_eq!(speakers.status(), StreamStatus::Ok);
    assert!(!phone.world().input, "nobody listens, so it does not hear");
}

#[test]
fn speakers_that_open_beside_a_microphone_do_not_touch_it() {
    let (mut unit, phone) = setup();
    let mut microphone = talking(&mut unit);
    assert_eq!(heard(&phone), SILENCE);
    phone.done();
    let speakers = listening(&mut unit, 1);
    assert_eq!(heard(&phone), SOUND);
    speakers.close(&mut unit);
    assert_eq!(phone.done(), [""; 0], "the unit was left alone");
    assert_eq!(heard(&phone), SILENCE);
    let mut samples = [0.0; FRAMES * 4];
    assert_eq!(microphone.end.read(&mut samples), FRAMES * 3);
}

#[test]
fn a_stream_that_is_stopped_moves_nothing_while_the_other_runs() {
    let (mut unit, phone) = setup();
    let speakers = listening(&mut unit, 2);
    let mut microphone = talking(&mut unit);
    unit.stop(microphone.direction, &microphone.health);
    assert_eq!(heard(&phone), SOUND);
    assert_eq!(microphone.end.read(&mut [0.0; 1]), 0);
    // The last one takes the unit with it, which stays there to go on.
    phone.done();
    unit.stop(speakers.direction, &speakers.health);
    assert_eq!(phone.done(), ["stop"]);
    assert_eq!(heard(&phone), None);
    speakers.start(&mut unit).expect("it starts again");
    assert_eq!(phone.done(), ["start"]);
    assert_eq!(heard(&phone), SOUND);
}

#[test]
fn a_microphone_the_unit_refuses_does_not_take_the_sound_away() {
    let (mut unit, phone) = setup();
    let speakers = listening(&mut unit, 1);
    phone.done();
    phone.world().refuses_input = Some(refused());
    assert_eq!(microphone(&mut unit).map(drop), Err(refused()));
    assert_eq!(phone.done(), ["stop", "hears", "deaf", "start"]);
    assert_eq!(speakers.status(), StreamStatus::Ok);
    assert_eq!(heard(&phone), SOUND);
}

#[test]
fn a_unit_that_does_not_come_back_breaks_the_speakers() {
    let (mut unit, phone) = setup();
    let speakers = listening(&mut unit, 1);
    phone.world().refuses_to_start = true;
    assert_eq!(microphone(&mut unit).map(drop), Err(refused()));
    assert_eq!(speakers.status(), StreamStatus::Invalidated);
    assert_eq!(phone.world().units, 0);
    // What the owner still does with them does nothing.
    phone.world().refuses_to_start = false;
    phone.done();
    speakers.start(&mut unit).expect("open, and broken");
    speakers.close(&mut unit);
    assert_eq!(phone.done(), [""; 0]);
    // And they open again.
    listening(&mut unit, 1);
    assert_eq!(heard(&phone), SOUND);
}

#[test]
fn speakers_whose_rate_changes_with_the_microphone_are_opened_again() {
    let (mut unit, phone) = setup();
    let old = listening(&mut unit, 1);
    phone.world().rate_with_input = Some(16_000);
    let mut microphone = talking(&mut unit);
    assert_eq!(old.status(), StreamStatus::Invalidated);
    assert_eq!(microphone.status(), StreamStatus::Ok);
    // Silence until then, and the microphone goes on meanwhile.
    assert_eq!(heard(&phone), SILENCE);
    phone.done();
    old.close(&mut unit);
    let health = Arc::new(StreamHealth::default());
    let (_, format) = unit
        .open_playback(health, Instant::now(), &AROUND)
        .expect("they open again");
    assert_eq!(format.playback.rate, 16_000);
    assert_eq!(phone.done(), [""; 0]);
    assert_eq!(microphone.end.read(&mut [0.0; FRAMES]), FRAMES);
}

#[test]
fn a_start_that_fails_leaves_the_stream_stopped() {
    let (mut unit, phone) = setup();
    let speakers = speakers(&mut unit).expect("they open");
    phone.world().refuses_to_start = true;
    assert_eq!(speakers.start(&mut unit), Err(refused()));
    assert_eq!(speakers.status(), StreamStatus::Ok);
    phone.world().refuses_to_start = false;
    phone.done();
    // The microphone that opens next does not start them.
    let microphone = microphone(&mut unit).expect("it opens");
    assert_eq!(phone.done(), ["hears"]);
    microphone.start(&mut unit).expect("it starts");
    assert_eq!(heard(&phone), SILENCE);
    assert_eq!(speakers.health.callbacks(), 0);
}

#[test]
fn a_unit_that_cannot_be_made_leaves_nothing_behind() {
    let (mut unit, phone) = setup();
    phone.world().refuses_everything = true;
    assert_eq!(speakers(&mut unit).map(drop), Err(refused()));
    phone.world().refuses_everything = false;
    phone.world().refuses_input = Some(refused());
    assert_eq!(microphone(&mut unit).map(drop), Err(refused()));
    assert_eq!(phone.world().units, 0, "one that was not set up is gone");
    phone.world().refuses_input = None;
    talking(&mut unit);
}

#[test]
fn hardware_with_another_rate_breaks_both_streams_and_the_unit() {
    let (mut unit, phone) = setup();
    let speakers = listening(&mut unit, 1);
    let microphone = talking(&mut unit);
    // A moment without a route is no change.
    phone.world().rate = 0;
    unit.look(Instant::now(), 0);
    assert_eq!(speakers.status(), StreamStatus::Ok);
    phone.world().rate = 16_000;
    unit.look(Instant::now(), 0);
    for status in [speakers.status(), microphone.status()] {
        assert_eq!(status, StreamStatus::Invalidated);
    }
    assert_eq!(phone.world().units, 0);
    // The owner opens one after the other, while the old ones are there.
    let again = talking(&mut unit);
    speakers.close(&mut unit);
    microphone.close(&mut unit);
    unit.look(Instant::now(), 0);
    assert_eq!(again.status(), StreamStatus::Ok);
}

#[test]
fn a_rate_that_follows_from_opening_breaks_the_streams_once() {
    let (mut unit, phone) = setup();
    let mut broken = 0;
    for _ in 0..5 {
        // Whenever no unit is there, the hardware goes back.
        phone.world().rate = 48_000;
        let speakers = listening(&mut unit, 1);
        phone.world().rate = 16_000;
        unit.look(Instant::now(), 0);
        if speakers.status() == StreamStatus::Ok {
            unit.look(Instant::now(), 0);
            assert_eq!(speakers.status(), StreamStatus::Ok);
            break;
        }
        broken += 1;
    }
    assert_eq!(broken, 1);
    // A change the other way is another one.
    phone.world().rate = 48_000;
    unit.look(Instant::now(), 0);
    assert_eq!(phone.world().units, 0);
}

#[test]
fn media_services_that_start_anew_leave_nothing_of_the_unit() {
    let (mut unit, phone) = setup();
    let speakers = listening(&mut unit, 1);
    let microphone = talking(&mut unit);
    phone.world().losses = 1;
    unit.look(Instant::now(), 0);
    for status in [speakers.status(), microphone.status()] {
        assert_eq!(status, StreamStatus::Invalidated);
    }
    assert_eq!(phone.world().units, 0);
    // Between two looks it is found by the next stream that opens.
    listening(&mut unit, 1);
    phone.world().losses = 2;
    phone.done();
    talking(&mut unit);
    assert_eq!(phone.done(), ["stop", "gone", "make", "hears", "start"]);
}

#[test]
fn a_unit_that_stopped_by_itself_is_found_by_the_second_look() {
    let (mut unit, phone) = setup();
    let speakers = listening(&mut unit, 1);
    heard(&phone);
    unit.look(Instant::now(), 0);
    phone.world().stops_by_itself = true;
    unit.look(Instant::now(), 0);
    assert_eq!(speakers.status(), StreamStatus::Invalidated);
    assert_eq!(phone.world().units, 0);
}

#[test]
fn a_unit_that_only_says_it_stopped_is_believed_when_no_callback_comes() {
    let (mut unit, phone) = setup();
    let speakers = listening(&mut unit, 3);
    for _ in 0..3 {
        heard(&phone);
        phone.world().stops_by_itself = true;
        unit.look(Instant::now(), 0);
        assert_eq!(speakers.status(), StreamStatus::Ok);
        phone.world().stops_by_itself = false;
    }
}

#[test]
fn streams_an_interruption_broke_go_without_waking_the_unit() {
    let (mut unit, phone) = setup();
    let speakers = listening(&mut unit, 1);
    let microphone = talking(&mut unit);
    phone.done();
    // The router does this, by the health it gave the streams.
    for health in [&speakers.health, &microphone.health] {
        health.set_status(StreamStatus::Invalidated);
    }
    unit.look(Instant::now(), 0);
    assert_eq!(phone.done(), ["stop", "gone"]);
    microphone.close(&mut unit);
    speakers.close(&mut unit);
    assert_eq!(phone.done(), [""; 0]);
}

#[test]
fn a_route_that_was_taken_breaks_the_speakers_alone() {
    let (mut unit, phone) = setup();
    let speakers = listening(&mut unit, 1);
    let microphone = talking(&mut unit);
    phone.done();
    unit.break_playback();
    assert_eq!(speakers.status(), StreamStatus::Invalidated);
    assert_eq!(microphone.status(), StreamStatus::Ok);
    assert_eq!(phone.done(), [""; 0]);
    assert_eq!(heard(&phone), SILENCE);
    // Alone, they take the unit with them.
    microphone.close(&mut unit);
    listening(&mut unit, 1);
    unit.break_playback();
    assert_eq!(phone.world().units, 0);
}

#[test]
fn a_direction_has_one_stream() {
    let (mut unit, _phone) = setup();
    let first = listening(&mut unit, 1);
    assert!(speakers(&mut unit).is_err());
    assert_eq!(first.status(), StreamStatus::Ok);
}

#[test]
fn a_unit_that_says_it_runs_and_calls_nobody_is_given_up_soon() {
    let (mut unit, phone) = setup();
    let speakers = listening(&mut unit, 3);
    let now = Instant::now();
    // Silence that ends in time is none, however long all of it is.
    for round in 0..4 {
        let begin = now + LONGEST_SILENCE * round;
        heard(&phone);
        unit.look(begin, 0);
        phone.world().silent = true;
        assert_eq!(heard(&phone), None);
        unit.look(begin + LONGEST_SILENCE / 4, 0);
        unit.look(begin + LONGEST_SILENCE / 2, 0);
        assert_eq!(speakers.status(), StreamStatus::Ok);
        phone.world().silent = false;
    }
    heard(&phone);
    unit.look(now + LONGEST_SILENCE * 4, 0);
    phone.world().silent = true;
    let silent_since = now + LONGEST_SILENCE * 5;
    unit.look(silent_since, 0);
    unit.look(silent_since + LONGEST_SILENCE / 2, 0);
    assert_eq!(speakers.status(), StreamStatus::Ok);
    unit.look(silent_since + LONGEST_SILENCE, 0);
    assert_eq!(speakers.status(), StreamStatus::Invalidated);
    assert_eq!(phone.world().units, 0);
}

#[test]
fn a_unit_that_does_not_run_is_silent_for_as_long_as_it_likes() {
    let (mut unit, _phone) = setup();
    let speakers = listening(&mut unit, 1);
    unit.stop(speakers.direction, &speakers.health);
    let now = Instant::now();
    unit.look(now, 0);
    unit.look(now + LONGEST_SILENCE * 2, 0);
    // Nor does that time count once it runs.
    speakers.start(&mut unit).expect("it starts again");
    unit.look(now + LONGEST_SILENCE * 4, 0);
    assert_eq!(speakers.status(), StreamStatus::Ok);
}

#[test]
fn a_unit_whose_last_stream_breaks_with_the_rate_goes_with_it() {
    // The microphone closes and the rate goes back, which breaks the
    // speakers: at once, or as they start.
    for started in [true, false] {
        let (mut unit, phone) = setup();
        phone.world().rate_with_input = Some(16_000);
        let microphone = microphone(&mut unit).expect("it opens");
        let speakers = speakers(&mut unit).expect("they open");
        if started {
            speakers.start(&mut unit).expect("they start");
        }
        microphone.close(&mut unit);
        if !started {
            speakers.start(&mut unit).expect("open, and broken");
        }
        assert_eq!(speakers.status(), StreamStatus::Invalidated);
        assert_eq!(phone.world().units, 0, "started: {started}");
        speakers.close(&mut unit);
        assert_eq!(phone.world().units, 0);
        // The next one gets a new one.
        listening(&mut unit, 1);
        assert_eq!(heard(&phone), SOUND);
    }
}

#[test]
fn a_unit_whose_callback_hangs_is_left_behind_and_never_touched_again() {
    // The phone panics when a unit is stopped, set up or disposed while a
    // callback hangs in it.
    type Way = fn(&mut Shared, Stream<SampleConsumer>);
    let services_die: Way = |unit, _| {
        unit.maker.world().losses += 1;
        unit.look(Instant::now(), 0);
    };
    let microphone_stops: Way = |unit, microphone| {
        unit.stop(microphone.direction, &microphone.health);
    };
    // Each with the directions it touches.
    let ways: [(Way, &[Direction]); 4] = [
        (services_die, &BOTH),
        (|unit, microphone| microphone.close(unit), &BOTH),
        (microphone_stops, &[Direction::Capture]),
        (|unit, _| unit.break_playback(), &[Direction::Playback]),
    ];
    for (which, (way, directions)) in ways.into_iter().enumerate() {
        for &hangs in directions {
            let (mut unit, phone) = setup();
            let speakers = listening(&mut unit, 1);
            let microphone = talking(&mut unit);
            let health = Arc::clone(&microphone.health);
            phone.done();
            phone.world().hangs = Some(hangs);
            way(&mut unit, microphone);
            assert_eq!(phone.done(), ["left behind"], "{which} {hangs:?}");
            assert_eq!(speakers.status(), StreamStatus::Invalidated);
            assert_eq!(unit.left.all, 1);
            assert_eq!(phone.world().left_behind, 1);
            // What the owner still does with the old streams does nothing.
            unit.close(Direction::Capture, &health);
            speakers.close(&mut unit);
            assert_eq!(phone.done(), [""; 0]);
            // The next opening makes everything anew.
            listening(&mut unit, 1);
            talking(&mut unit);
            assert_eq!(heard(&phone), SOUND);
            // They are counted.
            phone.world().hangs = Some(hangs);
            phone.world().losses += 1;
            unit.look(Instant::now(), 0);
            assert_eq!(phone.world().left_behind, 2);
        }
    }
}

#[test]
fn a_microphone_that_finds_the_unit_hanging_is_worth_another_try() {
    let (mut unit, phone) = setup();
    let old = listening(&mut unit, 1);
    phone.world().hangs = Some(Direction::Playback);
    let error = microphone(&mut unit).map(drop).expect_err("it hangs");
    assert!(error.may_pass());
    assert_eq!(old.status(), StreamStatus::Invalidated);
    talking(&mut unit);
    assert_eq!(phone.world().units, 1);
}
