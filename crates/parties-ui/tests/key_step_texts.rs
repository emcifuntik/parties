//! What each step of the dialog about a security key says that this window
//! asks itself, as a person reads it: every state of
//! `docs/design/specs/hardware-key-on-mac.md`, "Every state of every step".

mod common;

use common::Harness;
use common::key::{ShownKey, press_beside, shown};
use parties_ui::{
    fixtures::{self, Pictures},
    model::{
        KeyAsker, KeyDialog, KeyFault, KeyKind, KeyProblem, KeyStep, KeyTask, PinAsked, PinField,
    },
};

const TASKS: [KeyTask; 4] = [
    KeyTask::Create,
    KeyTask::Restore,
    KeyTask::Unlock,
    KeyTask::Add,
];

fn open(dialog: KeyDialog) -> Harness {
    let mut state = fixtures::glass_home(&Pictures::none());
    state.key_dialog = Some(dialog);
    Harness::with(state)
}

fn at(task: KeyTask, step: KeyStep) -> Harness {
    open(KeyDialog::of_step(KeyKind::HardwareKey, task, step, 1))
}

fn says(shell: &mut Harness) -> ShownKey {
    shown(shell).expect("the dialog is open")
}

fn wait(title: &str, line: &str, note: &str) -> ShownKey {
    ShownKey {
        title: title.to_owned(),
        line: line.to_owned(),
        note: Some(note.to_owned()),
        buttons: vec![("Cancel".to_owned(), true)],
        ..ShownKey::default()
    }
}

/// A dialog with a PIN: its line, its row, and whether "`go_on`" is on.
fn pin(title: &str, line: &str, row: &str, go_on: (&str, bool)) -> ShownKey {
    ShownKey {
        title: title.to_owned(),
        line: line.to_owned(),
        row: Some(row.to_owned()),
        buttons: vec![("Cancel".to_owned(), true), (go_on.0.to_owned(), go_on.1)],
        ..ShownKey::default()
    }
}

#[test]
fn a_key_is_asked_for_and_missed() {
    for (task, note) in [
        (KeyTask::Create, "It will hold your identity."),
        (KeyTask::Restore, "Use the key you made the identity with."),
        (KeyTask::Unlock, "Needed each time Parties starts."),
        (KeyTask::Add, "It becomes one more key of your identity."),
    ] {
        let mut shell = at(task, KeyStep::PlugIn { taken_out: false });
        let first = wait(
            "Plug in your security key",
            "Put it into a USB port of your Mac.",
            note,
        );
        assert_eq!(says(&mut shell), first);

        // Nothing seen for a while.
        let mut state = shell.model.snapshot();
        let Some(KeyDialog::Waiting(waits)) = &mut state.key_dialog else {
            panic!("a wait");
        };
        waits.no_key_seen();
        shell.model.apply(state);
        assert_eq!(
            says(&mut shell),
            ShownKey {
                note: Some("Already in? Take it out and put it in again.".to_owned()),
                ..first
            }
        );

        let mut shell = at(task, KeyStep::PlugIn { taken_out: true });
        assert_eq!(
            says(&mut shell),
            wait(
                "Plug in your security key",
                "The key was taken out. Put it in again.",
                "Parties goes on by itself.",
            )
        );
    }
}

#[test]
fn one_of_several_keys_is_chosen_by_a_touch() {
    for (keys, line) in [
        (2, "2 security keys are plugged in."),
        (3, "3 security keys are plugged in."),
    ] {
        let mut shell = at(KeyTask::Unlock, KeyStep::Choose { keys });
        assert_eq!(
            says(&mut shell),
            wait(
                "Touch the key you want to use",
                line,
                "Parties goes on with the one you touch.",
            )
        );
    }
}

#[test]
fn a_touch_is_asked_for_once_or_once_more() {
    let blinks = "Most keys blink while they wait.";
    let mut shell = at(KeyTask::Unlock, KeyStep::Touch { second: false });
    assert_eq!(
        says(&mut shell),
        wait(
            "Touch your security key",
            "Press its button or metal part with a finger.",
            blinks,
        )
    );
    let mut shell = at(KeyTask::Add, KeyStep::Touch { second: true });
    assert_eq!(
        says(&mut shell),
        wait(
            "Touch it once more",
            "The key is set up. This touch reads it.",
            blinks,
        )
    );
}

#[test]
fn a_finger_is_asked_for_beside_the_pin() {
    let with_pin = |shown: ShownKey| ShownKey {
        buttons: vec![
            ("Use the PIN instead".to_owned(), true),
            ("Cancel".to_owned(), true),
        ],
        ..shown
    };
    let mut shell = at(KeyTask::Unlock, KeyStep::Finger { refused: None });
    let mut now = says(&mut shell);
    let mut expected = with_pin(wait(
        "Put your finger on your key",
        "Its reader checks that it is you.",
        "Most keys blink while they wait.",
    ));
    now.buttons.sort();
    expected.buttons.sort();
    assert_eq!(now, expected);

    for (left, line) in [
        (2, "Not recognised. 2 attempts left."),
        (1, "Not recognised. 1 attempt left."),
    ] {
        let mut shell = at(
            KeyTask::Unlock,
            KeyStep::Finger {
                refused: Some(left),
            },
        );
        let mut now = says(&mut shell);
        now.buttons.sort();
        assert_eq!(
            now,
            ShownKey {
                line: line.to_owned(),
                note: Some("Lift the finger, then put it down flat.".to_owned()),
                ..expected.clone()
            }
        );
    }
}

#[test]
fn a_pin_is_asked_for_with_the_reason_and_what_is_left() {
    const OWN: &str = "It is the PIN of the key, not the password of your Mac.";
    const FINGER: &str = "The fingerprint did not work. The PIN of the key does.";
    for (why, attempts_left, line, row) in [
        (PinAsked::First, 8, OWN, "You touch the key after this."),
        (PinAsked::First, 5, OWN, "5 attempts left"),
        (PinAsked::First, 1, OWN, "1 attempt left"),
        (
            PinAsked::FingerFailed,
            8,
            FINGER,
            "You touch the key after this.",
        ),
        (PinAsked::Wrong, 6, OWN, "Wrong PIN. 6 attempts left."),
        (
            PinAsked::Wrong,
            1,
            OWN,
            "Wrong PIN. 1 attempt left, then the key locks for good.",
        ),
        // What no key can mean is not shown.
        (
            PinAsked::Wrong,
            0,
            OWN,
            "Wrong PIN. 1 attempt left, then the key locks for good.",
        ),
        (
            PinAsked::Wrong,
            u32::MAX,
            OWN,
            "Wrong PIN. 8 attempts left.",
        ),
    ] {
        let mut shell = at(KeyTask::Unlock, KeyStep::Pin { why, attempts_left });
        let empty = pin("Enter the PIN of your key", line, row, ("Continue", false));
        assert_eq!(says(&mut shell), empty);
        shell.model.pin_field(PinField::First).set("1".to_owned());
        assert_eq!(
            says(&mut shell),
            pin("Enter the PIN of your key", line, row, ("Continue", true))
        );
    }
}

#[test]
fn a_new_pin_is_asked_for_by_the_rule_of_the_key() {
    const LINE: &str = "Your key has none yet, and Parties needs one.";
    for (least, refused, row) in [
        (4, false, "At least 4 characters: digits, letters or both."),
        (6, false, "At least 6 characters: digits, letters or both."),
        (0, false, "At least 4 characters: digits, letters or both."),
        (4, true, "The key does not take this PIN. Choose another."),
    ] {
        let mut shell = at(KeyTask::Add, KeyStep::NewPin { least, refused });
        assert_eq!(
            says(&mut shell),
            pin("Set a PIN for your key", LINE, row, ("Set PIN", false))
        );
        for field in PinField::ALL {
            shell.model.pin_field(field).set("482913".to_owned());
        }
        let rule = format!(
            "At least {} characters: digits, letters or both.",
            least.max(4)
        );
        assert_eq!(
            says(&mut shell),
            pin("Set a PIN for your key", LINE, &rule, ("Set PIN", true))
        );
    }
}

#[test]
fn a_key_is_taken_out_after_three_wrong_pins() {
    for (attempts_left, left) in [
        (5, "5 attempts are left before the key locks for good."),
        (1, "1 attempt is left before the key locks for good."),
    ] {
        let mut shell = at(KeyTask::Unlock, KeyStep::Replug { attempts_left });
        assert_eq!(
            says(&mut shell),
            ShownKey {
                title: "Take the key out and put it back".to_owned(),
                line: "After 3 wrong PINs in a row it asks for that.".to_owned(),
                points: vec![
                    "Parties goes on by itself once the key is back.".to_owned(),
                    left.to_owned(),
                    "Not sure of the PIN? Look it up first.".to_owned(),
                ],
                buttons: vec![("Cancel".to_owned(), true)],
                ..ShownKey::default()
            }
        );
    }
}

fn problem(fault: KeyFault, task: KeyTask) -> Harness {
    let problem = KeyProblem::new(fault, KeyKind::HardwareKey, task).asked_by(KeyAsker::Window);
    open(KeyDialog::Problem(problem))
}

#[test]
fn a_locked_key_says_what_a_reset_costs_and_offers_another_key() {
    for (task, around, points) in [
        (
            KeyTask::Unlock,
            "Close",
            [
                "Only the program of its maker can reset it.",
                "A reset erases your key for Parties from it.",
                "A spare key or a linked device still signs you in.",
            ],
        ),
        (
            KeyTask::Create,
            "Keep it on this device",
            [
                "Only the program of its maker can reset it.",
                "A reset erases everything that is on it.",
                "Nothing was changed.",
            ],
        ),
    ] {
        let mut shell = problem(KeyFault::PinBlocked, task);
        let now = says(&mut shell);
        assert_eq!(now.title, "The security key is locked");
        assert_eq!(now.line, "Too many wrong PINs. It takes no more tries.");
        assert_eq!(now.points, points);
        let labels: Vec<&str> = now
            .buttons
            .iter()
            .map(|(label, _)| label.as_str())
            .collect();
        assert_eq!(labels, [around, "Use another key"]);
        // The dialog stands as high as its frame.
        assert_eq!(shell.bounds("key-dialog").3, 332.0);
        // Beside it is the way out, as for every other step.
        press_beside(&mut shell);
        assert_eq!(shown(&mut shell), None);
    }
}

#[test]
fn a_key_that_was_not_touched_ran_out_of_time() {
    let mut shell = problem(KeyFault::Timeout, KeyTask::Unlock);
    let now = says(&mut shell);
    assert_eq!(now.title, "The request ran out of time");
    assert_eq!(now.line, "The key was not touched in time.");
    assert_eq!(
        now.points,
        [
            "Touch the key when its light blinks.",
            "No light? Take it out and put it in again.",
            "Nothing was changed.",
        ]
    );
}

/// Nobody but this window asks here: no word of it is about Windows.
#[test]
fn no_step_and_no_problem_of_it_names_windows() {
    let steps = [
        KeyStep::PlugIn { taken_out: false },
        KeyStep::PlugIn { taken_out: true },
        KeyStep::Choose { keys: 2 },
        KeyStep::Pin {
            why: PinAsked::First,
            attempts_left: 8,
        },
        KeyStep::NewPin {
            least: 4,
            refused: false,
        },
        KeyStep::Replug { attempts_left: 5 },
        KeyStep::Finger { refused: None },
        KeyStep::Touch { second: false },
        KeyStep::Touch { second: true },
    ];
    let faults = [
        KeyFault::NoPrf,
        KeyFault::Unsupported,
        KeyFault::NoCredential,
        KeyFault::WrongKey,
        KeyFault::AlreadyAdded,
        KeyFault::Full,
        KeyFault::Timeout,
        KeyFault::PinInvalid,
        KeyFault::PinBlocked,
        KeyFault::Failed { code: 0x3a },
    ];
    let names_none = |mut shell: Harness| {
        let now = format!("{:?}", says(&mut shell));
        assert!(!now.contains("Windows"), "{now}");
    };
    for task in TASKS {
        for step in steps {
            names_none(at(task, step));
        }
        for fault in faults {
            names_none(problem(fault, task));
        }
    }
}
