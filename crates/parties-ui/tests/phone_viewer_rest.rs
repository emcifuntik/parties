//! The viewer of the phone at rest: whatever a person did and whenever the
//! state answered, the page in the window is the picture of the state, and
//! what is done to "this picture" is done to the one that is seen.

mod common;

use common::{
    at_rest::{
        COARSE, Core, REST, across, agrees, begin_again, finger, leads_one_on, let_go, phone,
        tap_low, throw, turn,
    },
    phone::Phone,
    viewer::{FIRST, NEXT, PREVIOUS, remove, run, run_in_frames_of, tap_at},
};
use lurq::app::events::TouchPhase;
use parties_ui::model::ShellState;

/// How many runs of many things there are with each core.
const RUNS: usize = 10;

/// What happens to the viewer.
#[derive(Clone, Copy, Debug)]
enum Act {
    SwipeOn,
    SwipeBack,
    /// A finger taps the ground, and stops the pages if they glide.
    Tap,
    ButtonOn,
    ButtonBack,
    KeyOn,
    KeyBack,
    /// A finger catches the pages, holds them, and lets them go further back.
    Caught,
    /// A finger moves the pages a little, and stays down until the next one
    /// or the end.
    Held,
    /// The same, and the system takes the finger away.
    Cancelled,
    /// The phone is turned on its side, or back.
    Turn,
    RemoveBefore,
    RemoveThis,
    RemoveAfter,
}

const ACTS: [Act; 14] = [
    Act::SwipeOn,
    Act::SwipeBack,
    Act::Tap,
    Act::ButtonOn,
    Act::ButtonBack,
    Act::KeyOn,
    Act::KeyBack,
    Act::Caught,
    Act::Held,
    Act::Cancelled,
    Act::Turn,
    Act::RemoveBefore,
    Act::RemoveThis,
    Act::RemoveAfter,
];

const CORES: [Core; 5] = [
    Core::AtOnce,
    Core::Late(160),
    Core::Late(480),
    Core::Together,
    Core::Never,
];

/// The thing with this `number` in its run. `held` is where a finger is that
/// stays down.
fn act(phone: &mut Phone, held: &mut Option<(f32, f32)>, (number, act): (usize, Act)) {
    let is_finger = !matches!(
        act,
        Act::KeyOn
            | Act::KeyBack
            | Act::Turn
            | Act::RemoveBefore
            | Act::RemoveThis
            | Act::RemoveAfter
    );
    if is_finger && let Some(at) = held.take() {
        let_go(phone, at);
    }
    let press = |phone: &mut Phone, button: &str, key: &str| {
        if phone.exists(button) {
            tap_at(phone, button);
        } else {
            phone.window.key(key);
        }
    };
    let beside = |phone: &mut Phone, by: i64| {
        let viewer = phone.window.model.picture_viewer().unwrap();
        let at = i64::try_from(viewer.place).unwrap() + by;
        let there = usize::try_from(at).ok().and_then(|at| viewer.pages.get(at));
        if let Some(there) = there {
            remove(phone, there.attachment);
        }
    };
    match act {
        Act::SwipeOn => throw(phone, true),
        Act::SwipeBack => throw(phone, false),
        // Two in a row are not at one place, or they bring the picture closer.
        Act::Tap => tap_low(phone, [95.0, 295.0][number % 2]),
        Act::ButtonOn => press(phone, NEXT, "ArrowRight"),
        Act::ButtonBack => press(phone, PREVIOUS, "ArrowLeft"),
        Act::KeyOn => phone.window.key("ArrowRight"),
        Act::KeyBack => phone.window.key("ArrowLeft"),
        Act::Caught => {
            let at = across(phone, 120.0, 250.0);
            run(phone, 160);
            finger(phone, at, TouchPhase::End);
        }
        Act::Held => *held = Some(across(phone, 200.0, 180.0)),
        Act::Cancelled => {
            let at = across(phone, 200.0, 180.0);
            finger(phone, at, TouchPhase::Cancel);
        }
        Act::Turn => {
            turn(phone);
            phone.window.pass();
        }
        Act::RemoveBefore => beside(phone, -1),
        Act::RemoveThis => beside(phone, 0),
        Act::RemoveAfter => beside(phone, 1),
    }
}

/// The picture at rest is one that `acts` can have led to from the third: no
/// further on than they went on, and no further back than they went back. Of
/// the pictures that are no more nobody knows whether they were passed.
fn is_explained(phone: &Phone, acts: &[(Act, u64)], what: &str) {
    let viewer = phone.window.model.picture_viewer().expect(what);
    let (began, now) = (FIRST + 2, viewer.attachment);
    let count = |went: fn(&Act) -> bool| acts.iter().filter(|(act, _)| went(act)).count();
    let on = count(|act| matches!(act, Act::SwipeOn | Act::ButtonOn | Act::KeyOn));
    let back = count(|act| {
        matches!(
            act,
            Act::SwipeBack | Act::ButtonBack | Act::KeyBack | Act::Caught
        )
    });
    let pictures = || viewer.pages.iter().map(|page| page.attachment);
    let went_on = pictures().filter(|id| (began + 1..=now).contains(id));
    let went_back = pictures().filter(|id| (now..began).contains(id));
    assert!(went_on.count() <= on, "{what}: it is at {now}");
    assert!(went_back.count() <= back, "{what}: it is at {now}");
}

/// `millis` go by, and the core answers as it does.
fn goes_by(phone: &mut Phone, core: Core, millis: u64) {
    let Core::Late(every) = core else {
        return run(phone, millis);
    };
    let mut left = millis;
    while left > 0 {
        let now = left.min(every);
        run(phone, now);
        left -= now;
        if now == every {
            phone.answer_at_once(1);
        }
    }
}

/// Everything is over: what is still to be answered is, or never will be.
fn comes_to_rest(phone: &mut Phone, core: Core) {
    match core {
        Core::AtOnce => {}
        Core::Late(every) => {
            while phone.answer_at_once(1) == 1 {
                run_in_frames_of(phone, 32, every);
            }
        }
        Core::Together => {
            phone.answer_at_once(usize::MAX);
        }
        Core::Never => phone.forget(),
    }
    run_in_frames_of(phone, COARSE, REST);
}

fn one_run(phone: &mut Phone, state: &ShellState, core: Core, acts: &[(Act, u64)]) {
    begin_again(phone, state);
    let mut held = None;
    for (number, (now, after)) in acts.iter().enumerate() {
        if phone.window.model.picture_viewer_open() {
            act(phone, &mut held, (number, *now));
        }
        goes_by(phone, core, *after);
    }
    if let Some(at) = held {
        let_go(phone, at);
    }
    comes_to_rest(phone, core);
    if phone.window.model.picture_viewer_open() {
        let what = format!("{core:?} {acts:?}");
        // A step that is answered late may mean another picture by then, once
        // one was removed.
        let is_removed = |(act, _): &(Act, u64)| {
            matches!(act, Act::RemoveBefore | Act::RemoveThis | Act::RemoveAfter)
        };
        if core == Core::AtOnce || !acts.iter().any(is_removed) {
            is_explained(phone, acts, &what);
        }
        // One way after some, and the other after others.
        let frames: u64 = acts.iter().map(|(_, after)| after / 16).sum();
        leads_one_on(phone, frames.is_multiple_of(2), &what);
        agrees(phone, &what);
    }
}

/// Every core at once, each with a window of its own.
fn with_every_core(runs: impl Fn(usize, Core, &mut Phone, &ShellState) + Sync) {
    std::thread::scope(|scope| {
        for (number, core) in CORES.into_iter().enumerate() {
            let runs = &runs;
            scope.spawn(move || {
                let (mut phone, state) = phone(core);
                runs(number, core, &mut phone, &state);
            });
        }
    });
}

#[test]
fn whatever_two_things_happen_the_page_is_the_picture_of_the_state() {
    with_every_core(|number, core, phone, state| {
        for (one, first) in ACTS.into_iter().enumerate() {
            for (other, second) in ACTS.into_iter().enumerate() {
                // Each pair at one core, and each thing at all of them.
                if (one + 2 * other) % CORES.len() != number {
                    continue;
                }
                // While it glides, just before and after it was told, and at
                // rest.
                let after = [16, 176, 352, 432, 512, 1200][(one + 3 * other) % 6];
                one_run(phone, state, core, &[(first, after), (second, 0)]);
            }
        }
    });
}

#[test]
fn it_is_after_many_things_in_many_orders() {
    with_every_core(|number, core, phone, state| {
        // The numbers of Lehmer from a fixed one: the same at every run.
        let mut last = number as u64 + 1;
        let mut next = |below: usize| {
            last = last * 48_271 % 0x7fff_ffff;
            last as usize / 7 % below
        };
        for round in 0..RUNS {
            // Every other one with less motion.
            let is_still = round % 2 == 1;
            phone.window.app.theme().set_reduced_motion(Some(is_still));
            let count = 3 + next(4);
            let acts: Vec<(Act, u64)> = (0..count)
                .map(|_| (ACTS[next(ACTS.len())], 16 * next(45) as u64))
                .collect();
            one_run(phone, state, core, &acts);
        }
    });
}
