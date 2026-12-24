//! What is tried again, and that the tries do not harm what works.

use super::*;
use crate::device::ios::patience::{MOST_LEFT_BEHIND, MOST_STILL_UNITS, TRY_AGAIN};

const SECOND: Duration = Duration::from_secs(1);

fn at(changes: u64, devices: &[&str], used: &str) -> Surroundings {
    Surroundings {
        changes,
        devices: devices.iter().map(|&id| DeviceId::new(id)).collect(),
        used: Some(DeviceId::new(used)),
    }
}

/// Opens the microphone and starts it, as its owner does.
fn talk(
    unit: &mut Shared,
    now: Instant,
    around: &Surroundings,
) -> Result<Stream<SampleConsumer>, DeviceError> {
    let health = Arc::new(StreamHealth::default());
    let (end, _) = unit.open_capture(Arc::clone(&health), now, around)?;
    let microphone = Stream {
        direction: Direction::Capture,
        health,
        end,
    };
    let started = microphone.start(unit);
    if let Err(error) = started {
        microphone.close(unit);
        return Err(error);
    }
    Ok(microphone)
}

fn stops(phone: &Phone) -> usize {
    phone.done().iter().filter(|&&step| step == "stop").count()
}

#[test]
fn a_microphone_that_stays_refused_hardly_disturbs_the_speakers() {
    let (mut unit, phone) = setup();
    let speakers = listening(&mut unit, 1);
    phone.done();
    phone.world().refuses_input = Some(DeviceError::Interrupted);
    let now = Instant::now();
    for second in 0..60 {
        let refused = talk(&mut unit, now + SECOND * second, &AROUND).map(drop);
        assert_eq!(refused, Err(DeviceError::Interrupted));
        assert_eq!(speakers.status(), StreamStatus::Ok);
    }
    assert_eq!(TRY_AGAIN * 2, SECOND * 60);
    assert_eq!(stops(&phone), 2, "one gap for each try");
    // It is allowed now, and the next try finds that.
    phone.world().refuses_input = None;
    let early = now + SECOND * 59;
    assert!(talk(&mut unit, early, &AROUND).is_err());
    let microphone = talk(&mut unit, now + SECOND * 60, &AROUND).expect("it works");
    assert_eq!(speakers.status(), StreamStatus::Ok);
    microphone.close(&mut unit);
}

#[test]
fn a_microphone_that_worked_since_does_not_wait() {
    let (mut unit, phone) = setup();
    let _speakers = listening(&mut unit, 1);
    phone.world().refuses_input = Some(DeviceError::Interrupted);
    let now = Instant::now();
    assert!(talk(&mut unit, now, &AROUND).is_err());
    // A headset came, and it works until the user closes it.
    phone.world().refuses_input = None;
    let headset = at(0, &["speaker", "wired"], "wired");
    let microphone = talk(&mut unit, now + SECOND, &headset).expect("it works");
    microphone.close(&mut unit);
    // The refusal from before says nothing of the next one.
    assert!(talk(&mut unit, now + SECOND * 2, &AROUND).is_ok());
}

#[test]
fn a_change_brings_the_next_try_of_the_microphone_forward() {
    let before = at(0, &["speaker", "earpiece"], "speaker");
    let changes = [
        at(1, &["speaker", "earpiece"], "speaker"),
        at(0, &["speaker", "wired"], "speaker"),
        at(0, &["speaker", "earpiece"], "earpiece"),
    ];
    for after in changes {
        let (mut unit, phone) = setup();
        let _speakers = listening(&mut unit, 1);
        phone.world().refuses_input = Some(DeviceError::Interrupted);
        let now = Instant::now();
        assert!(talk(&mut unit, now, &before).is_err());
        phone.world().refuses_input = None;
        assert!(talk(&mut unit, now + SECOND, &before).is_err());
        assert!(talk(&mut unit, now + SECOND, &after).is_ok(), "{after:?}");
    }
    // The owner knows of a change too.
    let (mut unit, phone) = setup();
    let _speakers = listening(&mut unit, 1);
    phone.world().refuses_input = Some(DeviceError::Interrupted);
    let now = Instant::now();
    assert!(talk(&mut unit, now, &before).is_err());
    phone.world().refuses_input = None;
    unit.forget_the_refusal();
    assert!(talk(&mut unit, now, &before).is_ok());
}

#[test]
fn a_microphone_that_does_not_start_breaks_the_speakers_once() {
    // The unit comes back with another rate, which breaks the speakers, and
    // then it does not start.
    let (mut unit, phone) = setup();
    phone.world().rate_with_input = Some(16_000);
    phone.world().refuses_to_hear = Some(DeviceError::Interrupted);
    let mut speakers = listening(&mut unit, 1);
    let mut broken = 0;
    let now = Instant::now();
    for second in 0..20 {
        assert!(talk(&mut unit, now + SECOND * second, &AROUND).is_err());
        if speakers.status() != StreamStatus::Ok {
            broken += 1;
            speakers.close(&mut unit);
            speakers = listening(&mut unit, 1);
        }
    }
    assert_eq!(broken, 1);
    assert!(heard(&phone).is_some());
}

#[test]
fn a_moment_without_hardware_does_not_cost_the_speakers_the_unit() {
    let (mut unit, phone) = setup();
    let speakers = listening(&mut unit, 1);
    phone.done();
    phone.world().rate = 0;
    let now = Instant::now();
    assert!(talk(&mut unit, now, &AROUND).is_err_and(|error| error.may_pass()));
    assert_eq!(phone.done(), [""; 0]);
    assert_eq!(speakers.status(), StreamStatus::Ok);
    // Nothing was disturbed, so the next try does not wait.
    phone.world().rate = 48_000;
    assert!(talk(&mut unit, now + SECOND, &AROUND).is_ok());
}

#[test]
fn speakers_do_not_stay_on_a_unit_that_does_not_come_back_deaf() {
    let (mut unit, phone) = setup();
    let speakers = listening(&mut unit, 1);
    let microphone = talking(&mut unit);
    phone.world().refuses_everything = true;
    microphone.close(&mut unit);
    assert_eq!(speakers.status(), StreamStatus::Invalidated);
    assert_eq!(phone.world().units, 0);
}

#[test]
fn units_that_stand_still_are_not_made_one_after_the_other() {
    // The unit says that it runs, or that it does not.
    for says_so in [true, false] {
        let (mut unit, phone) = setup();
        phone.world().silent = true;
        phone.world().stops_by_itself = !says_so;
        let mut now = Instant::now();
        let mut made = 0;
        let mut waits = Vec::new();
        for _ in 0..60 {
            now += SECOND;
            let health = Arc::new(StreamHealth::default());
            if unit.made.is_none() {
                match unit.open_playback(Arc::clone(&health), now, &AROUND) {
                    Ok(_) => {
                        made += 1;
                        unit.start(Direction::Playback, &health)
                            .expect("it starts, and that is all");
                    }
                    Err(error) => waits.push(error),
                }
            }
            unit.look(now, 0);
        }
        // Those before the wait, and one after it.
        assert_eq!(made, MOST_STILL_UNITS + 1, "says so: {says_so}");
        assert!(waits.len() > 30);
        assert!(waits.iter().all(DeviceError::may_pass));
        // The end of an interruption nobody told the begin of.
        assert!(unit.ready(now, 0).is_err());
        assert!(unit.ready(now, 1).is_ok());
    }
}

#[test]
fn units_that_hang_have_a_bound() {
    let (mut unit, phone) = setup();
    for _ in 0..MOST_LEFT_BEHIND {
        assert!(!unit.is_worn_out());
        let _speakers = listening(&mut unit, 1);
        phone.world().hangs = Some(Direction::Playback);
        unit.break_playback();
    }
    assert!(unit.is_worn_out());
    phone.done();
    for error in [
        speakers(&mut unit).map(drop),
        microphone(&mut unit).map(drop),
    ] {
        assert!(error.is_err_and(|error| !error.may_pass()));
    }
    assert_eq!(phone.done(), [""; 0]);
    assert_eq!(phone.world().left_behind, MOST_LEFT_BEHIND);
    let log = phone.world().log.clone();
    log.lock().note(Event::ServicesReset, Instant::now());
    assert!(!unit.is_worn_out());
    listening(&mut unit, 1);
}
