//! Headless tests of the dialogs about a security key that this window
//! asks itself, step by step
//! (`docs/design/specs/hardware-key-on-mac.md`): how they are drawn, where
//! the keyboard is, and what becomes of a PIN that is typed.

mod common;

use std::sync::{Arc, Mutex};

use common::key::{press_beside, shown, type_text};
use common::{Harness, close};
use lurq::app::ClipboardWriter;
use parties_ui::{
    Command, ShellModel,
    fixtures::{self, Pictures},
    model::{
        KeyDialog, KeyKind, KeyStep, KeyTask, NewPinCheck, PinAsked, PinField, ShellState, TypedPin,
    },
};

/// The code a security key types when nothing waits for its touch.
const CODE: &str = "cccccbdefghijklnrtuvcbdefghijklnrtuvcbdefghi";

const PIN: KeyStep = KeyStep::Pin {
    why: PinAsked::First,
    attempts_left: 8,
};
const NEW_PIN: KeyStep = KeyStep::NewPin {
    least: 4,
    refused: false,
};

fn dialog(step: KeyStep, opening: u32) -> KeyDialog {
    KeyDialog::of_step(KeyKind::HardwareKey, KeyTask::Unlock, step, opening)
}

/// The window on Home at `step`, and the commands it sends. Nobody carries
/// them out: the test says what the key does.
fn window(step: KeyStep) -> (Harness, Arc<Mutex<Vec<Command>>>) {
    let mut state = fixtures::glass_home(&Pictures::none());
    state.key_dialog = Some(dialog(step, 1));
    let sent = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&sent);
    let model = ShellModel::with_handler(
        state,
        Arc::new(move |_: &ShellModel, command| log.lock().expect("the log").push(command)),
    );
    (Harness::on_model(model, false), sent)
}

fn sent(log: &Arc<Mutex<Vec<Command>>>) -> Vec<Command> {
    core::mem::take(&mut *log.lock().expect("the log"))
}

/// The window with the core of the fixtures behind it, at `step`.
fn answered(step: KeyStep) -> Harness {
    let mut state = fixtures::glass_home(&Pictures::none());
    state.key_dialog = Some(dialog(step, 1));
    Harness::with(state)
}

fn change(shell: &mut Harness, change: impl FnOnce(&mut ShellState)) {
    let mut state = shell.model.snapshot();
    change(&mut state);
    shell.model.apply(state);
    shell.pass();
    shell.pass();
}

fn go_to(shell: &mut Harness, step: KeyStep, opening: u32) {
    change(shell, |state| {
        state.key_dialog = Some(dialog(step, opening))
    });
}

fn typed(shell: &Harness, field: PinField) -> String {
    shell.model.pin_field(field).get_untracked()
}

fn row(shell: &mut Harness) -> String {
    shown(shell).and_then(|shown| shown.row).expect("a row")
}

fn can_go_on(shell: &mut Harness) -> bool {
    shell.exists("key-dialog-accept") && !shell.has_class("key-dialog-accept", "inert")
}

// --- As the spec draws them ---

#[test]
fn every_dialog_has_the_size_of_its_frame_and_its_place() {
    let frame = |step| match step {
        KeyStep::Pin { .. } => 336.0,
        KeyStep::NewPin { .. } => 414.0,
        KeyStep::Replug { .. } => 332.0,
        _ => 294.0,
    };
    for step in [
        KeyStep::PlugIn { taken_out: false },
        KeyStep::PlugIn { taken_out: true },
        KeyStep::Choose { keys: 2 },
        PIN,
        NEW_PIN,
        KeyStep::Replug { attempts_left: 5 },
        KeyStep::Finger { refused: Some(2) },
        KeyStep::Touch { second: true },
    ] {
        let (mut shell, _) = window(step);
        let height = frame(step);
        let bounds = shell.bounds("key-dialog");
        assert_eq!((bounds.2, bounds.3), (440.0, height), "{step:?}");
        assert!(close(bounds.1, ((900.0 - height) / 2.0 - 20.0).round()));
        let cancel = shell.bounds("key-dialog-cancel");
        assert!(close(cancel.1 + cancel.3, bounds.1 + height - 24.0));
        assert_eq!(cancel.3, 36.0);
    }
}

#[test]
fn the_fields_for_a_pin_lie_as_they_are_drawn() {
    let (mut shell, _) = window(PIN);
    let top = shell.bounds("key-dialog").1;
    let field = shell.bounds("key-pin");
    assert_eq!((field.2, field.3), (392.0, 44.0));
    assert!(close(
        field.1,
        top + 24.0 + 24.0 + 4.0 + 20.0 + 14.0 + 16.0 + 6.0
    ));

    let (mut shell, _) = window(NEW_PIN);
    let first = shell.bounds("key-new-pin");
    let again = shell.bounds("key-new-pin-again");
    assert_eq!((first.2, first.3, again.3), (392.0, 44.0, 44.0));
    assert!(close(again.1, first.1 + 44.0 + 12.0 + 16.0 + 6.0));
}

/// 1020 by 640 is the smallest window: the tallest dialog stands in it
/// whole.
#[test]
fn the_tallest_dialog_fits_the_smallest_window() {
    let (mut shell, _) = window(NEW_PIN);
    shell.tree.resize(1020, 640);
    shell.pass();
    let bounds = shell.bounds("key-dialog");
    assert_eq!((bounds.1, bounds.2, bounds.3), (93.0, 440.0, 414.0));
    let set = shell.bounds("key-dialog-accept");
    assert!(close(set.1 + set.3, bounds.1 + 414.0 - 24.0));
}

/// The row under the fields is always there: what it says never moves the
/// buttons.
#[test]
fn a_dialog_keeps_its_height_whatever_its_row_says() {
    let (mut shell, _) = window(PIN);
    let height = shell.bounds("key-dialog").3;
    for (why, attempts_left) in [
        (PinAsked::Wrong, 6),
        (PinAsked::Wrong, 1),
        (PinAsked::FingerFailed, 8),
    ] {
        go_to(&mut shell, KeyStep::Pin { why, attempts_left }, 2);
        assert_eq!(shell.bounds("key-dialog").3, height);
    }
}

// --- The keyboard ---

#[test]
fn the_caret_is_in_the_field_and_tab_goes_through_the_dialog() {
    let (mut shell, _) = window(PIN);
    assert_eq!(shell.focused().as_deref(), Some("key-pin-input"));
    // Something typed, or "Continue" is no stop.
    type_text(&mut shell, "1234");
    for stop in [
        "key-pin-show",
        "key-dialog-cancel",
        "key-dialog-accept",
        "key-pin-input",
    ] {
        shell.key("Tab");
        assert_eq!(shell.focused().as_deref(), Some(stop));
    }

    let (mut shell, _) = window(NEW_PIN);
    assert_eq!(shell.focused().as_deref(), Some("key-new-pin-input"));
    for field in PinField::ALL {
        shell.model.pin_field(field).set("1234".to_owned());
    }
    shell.pass();
    for stop in [
        "key-new-pin-show",
        "key-new-pin-again-input",
        "key-new-pin-again-show",
        "key-dialog-cancel",
        "key-dialog-accept",
        "key-new-pin-input",
    ] {
        shell.key("Tab");
        assert_eq!(shell.focused().as_deref(), Some(stop));
    }
}

#[test]
fn enter_goes_on_only_where_the_button_does() {
    let (mut shell, log) = window(PIN);
    shell.key("Enter");
    assert!(sent(&log).is_empty(), "nothing is typed");
    type_text(&mut shell, "482913");
    shell.key("Enter");
    assert_eq!(sent(&log), [Command::KeyDialogAccept]);

    // Of two fields the first leads to the second.
    let (mut shell, log) = window(NEW_PIN);
    type_text(&mut shell, "4829");
    shell.key("Enter");
    shell.pass();
    assert_eq!(shell.focused().as_deref(), Some("key-new-pin-again-input"));
    assert!(sent(&log).is_empty());
    type_text(&mut shell, "482");
    shell.key("Enter");
    assert!(sent(&log).is_empty(), "the two are not the same");
    type_text(&mut shell, "9");
    shell.key("Enter");
    assert_eq!(sent(&log), [Command::KeyDialogAccept]);

    // The key is waited for: there is nothing to go on with.
    for step in [
        KeyStep::PlugIn { taken_out: false },
        KeyStep::Choose { keys: 2 },
        KeyStep::Replug { attempts_left: 5 },
        KeyStep::Finger { refused: None },
        KeyStep::Touch { second: false },
    ] {
        let (mut shell, log) = window(step);
        shell.key("Enter");
        assert!(sent(&log).is_empty(), "{step:?}");
    }
}

/// Escape and a press beside the dialog are "Cancel" in every step, also
/// while the key works on a PIN.
#[test]
fn escape_and_a_press_beside_cancel_every_step() {
    let steps = [
        KeyStep::PlugIn { taken_out: false },
        KeyStep::Choose { keys: 2 },
        PIN,
        NEW_PIN,
        KeyStep::Replug { attempts_left: 5 },
        KeyStep::Finger { refused: None },
        KeyStep::Touch { second: false },
    ];
    for step in steps {
        let (mut shell, log) = window(step);
        shell.key("Escape");
        assert_eq!(sent(&log), [Command::KeyDialogCancel], "{step:?}");
        press_beside(&mut shell);
        assert_eq!(sent(&log), [Command::KeyDialogCancel], "{step:?}");
        shell.click("key-dialog-cancel");
        assert_eq!(sent(&log), [Command::KeyDialogCancel], "{step:?}");
    }
    let (mut shell, log) = window(PIN);
    checking(&mut shell);
    shell.key("Escape");
    press_beside(&mut shell);
    shell.click("key-dialog-cancel");
    assert_eq!(sent(&log), vec![Command::KeyDialogCancel; 3]);
}

/// The key has the PIN and checks it.
fn checking(shell: &mut Harness) {
    change(shell, |state| match &mut state.key_dialog {
        Some(KeyDialog::Pin(pin)) => pin.checking = true,
        Some(KeyDialog::SetPin(pin)) => pin.checking = true,
        other => panic!("no PIN is asked for: {other:?}"),
    });
}

#[test]
fn while_the_key_checks_only_cancel_works() {
    for (step, field, eye) in [
        (PIN, "key-pin-input", "key-pin-show"),
        (NEW_PIN, "key-new-pin-input", "key-new-pin-show"),
    ] {
        let (mut shell, log) = window(step);
        checking(&mut shell);
        let now = shown(&mut shell).expect("the dialog stays");
        assert_eq!(
            now.buttons,
            [("Cancel".to_owned(), true), ("Checking".to_owned(), false)]
        );
        // An Enter too many goes nowhere, and not to "Cancel" either.
        assert_eq!(shell.focused(), None);
        shell.key("Enter");
        assert!(sent(&log).is_empty());
        type_text(&mut shell, "1");
        assert_eq!(typed(&shell, PinField::First), "");
        assert!(shell.has_class(eye, "inert"));
        shell.click(eye);
        assert!(sent(&log).is_empty());

        // The caret comes back with the answer.
        go_to(&mut shell, step, 2);
        assert_eq!(shell.focused().as_deref(), Some(field));
    }
}

/// The touch that follows a PIN is no place for the keyboard: the Enter
/// that ended the PIN may still be on its way.
#[test]
fn a_wait_after_a_pin_does_not_take_the_keyboard() {
    let (mut shell, log) = window(PIN);
    type_text(&mut shell, "482913");
    shell.key("Enter");
    assert_eq!(sent(&log), [Command::KeyDialogAccept]);
    checking(&mut shell);
    go_to(&mut shell, KeyStep::Touch { second: false }, 1);
    assert_eq!(shell.focused(), None);
    shell.key("Enter");
    assert!(sent(&log).is_empty());
    shell.key("Tab");
    assert_eq!(shell.focused().as_deref(), Some("key-dialog-cancel"));
}

// --- The PIN ---

#[test]
fn a_pin_is_hidden_at_every_opening() {
    let mut shell = answered(PIN);
    assert!(!shell.has_class("key-pin-show", "on"));
    shell.click("key-pin-show");
    assert!(shell.has_class("key-pin-show", "on"));
    let wrong = KeyStep::Pin {
        why: PinAsked::Wrong,
        attempts_left: 7,
    };
    go_to(&mut shell, wrong, 2);
    assert!(!shell.has_class("key-pin-show", "on"));

    // The two eyes of a new PIN show and hide both fields.
    let mut shell = answered(NEW_PIN);
    shell.click("key-new-pin-again-show");
    assert!(shell.has_class("key-new-pin-show", "on"));
    assert!(shell.has_class("key-new-pin-again-show", "on"));
    shell.click("key-new-pin-show");
    assert!(!shell.has_class("key-new-pin-again-show", "on"));
}

#[test]
fn the_field_is_empty_at_every_opening_and_after_the_dialog() {
    let (mut shell, _) = window(PIN);
    type_text(&mut shell, "482913");
    assert_eq!(typed(&shell, PinField::First), "482913");
    // The key was taken out; it is back and asks again.
    go_to(&mut shell, KeyStep::PlugIn { taken_out: true }, 1);
    assert_eq!(typed(&shell, PinField::First), "");
    go_to(&mut shell, PIN, 2);
    assert_eq!(shell.focused().as_deref(), Some("key-pin-input"));
    type_text(&mut shell, "482913");
    // Asked anew while it was being typed.
    go_to(&mut shell, PIN, 3);
    assert_eq!(typed(&shell, PinField::First), "");
    assert_eq!(shell.focused().as_deref(), Some("key-pin-input"));
    type_text(&mut shell, "482913");
    change(&mut shell, |state| state.key_dialog = None);
    assert_eq!(typed(&shell, PinField::First), "");
    assert_eq!(shown(&mut shell), None);
}

/// The toolkit keeps what a field held to undo it: the emptied field is
/// another one, and undo brings nothing back.
#[test]
fn undo_brings_no_pin_back() {
    let mut shell = answered(PIN);
    type_text(&mut shell, fixtures::WRONG_PIN);
    shell.key("Enter");
    assert_eq!(typed(&shell, PinField::First), "");
    assert_eq!(shell.focused().as_deref(), Some("key-pin-input"));
    edit_key(&mut shell, "z");
    assert_eq!(typed(&shell, PinField::First), "");
}

/// Ctrl and `key`, or Command where that is the key of the system.
fn edit_key(shell: &mut Harness, key: &str) {
    let apple = cfg!(target_os = "macos");
    let code = format!("Key{}", key.to_uppercase());
    let key = key.to_owned();
    shell
        .tree
        .key_down_with_meta(key.clone(), code.clone(), false, !apple, false, apple);
    shell
        .tree
        .key_up_with_meta(key, code, false, !apple, false, apple);
    shell.pass();
}

/// A clipboard of the test's own: the one of the computer is never touched.
#[derive(Default)]
struct Copied(Mutex<Vec<String>>);

impl ClipboardWriter for Copied {
    fn write_text(&self, text: &str) -> bool {
        self.0.lock().expect("the clipboard").push(text.to_owned());
        true
    }
}

#[test]
fn a_hidden_pin_cannot_be_copied_or_cut() {
    for (step, field) in [(PIN, PinField::First), (NEW_PIN, PinField::First)] {
        let mut shell = answered(step);
        let copied = Arc::new(Copied::default());
        let writer: Arc<dyn ClipboardWriter> = Arc::clone(&copied) as _;
        shell.tree.set_clipboard_writer(Some(writer));
        type_text(&mut shell, "482913");
        for key in ["a", "c", "x"] {
            edit_key(&mut shell, key);
        }
        assert!(copied.0.lock().expect("the clipboard").is_empty());
        assert_eq!(typed(&shell, field), "482913", "a cut takes nothing");
    }
    // The clipboard of the test does hear of a copy: a PIN that is shown is
    // a text like any other.
    let mut shell = answered(PIN);
    let copied = Arc::new(Copied::default());
    let writer: Arc<dyn ClipboardWriter> = Arc::clone(&copied) as _;
    shell.tree.set_clipboard_writer(Some(writer));
    type_text(&mut shell, "482913");
    shell.model.dispatch(Command::SetPinShown(true));
    shell.pass();
    for key in ["a", "c"] {
        edit_key(&mut shell, key);
    }
    assert_eq!(*copied.0.lock().expect("the clipboard"), ["482913"]);
}

/// The state is what the MCP interface reads and what a log could print: it
/// says that something is typed, and never what.
#[test]
fn the_state_never_has_the_pin() {
    let (mut shell, _) = window(PIN);
    type_text(&mut shell, "482913");
    let state = shell.model.snapshot();
    assert!(matches!(&state.key_dialog, Some(KeyDialog::Pin(pin)) if pin.typed));
    assert!(!format!("{state:?}").contains("482913"));

    let (mut shell, _) = window(NEW_PIN);
    for field in PinField::ALL {
        shell.model.pin_field(field).set("482913".to_owned());
    }
    shell.pass();
    let state = shell.model.snapshot();
    assert!(matches!(
        &state.key_dialog,
        Some(KeyDialog::SetPin(pin)) if pin.typed == [true; 2] && pin.check == NewPinCheck::Ready
    ));
    assert!(!format!("{state:?}").contains("482913"));
    assert!(!format!("{:?}", shell.model).contains("482913"));

    let typed = TypedPin::Pin(parties_identity::pin::Pin::new("482913".to_owned()));
    assert_eq!(format!("{typed:?}"), "Pin(Pin(..))");
}

/// What is longer than any PIN a key takes is not taken by the field:
/// bytes count here, as they do for the key.
#[test]
fn the_field_takes_63_bytes() {
    let (mut shell, _) = window(PIN);
    type_text(&mut shell, &"7".repeat(64));
    assert_eq!(typed(&shell, PinField::First), "7".repeat(63));
    let (mut shell, _) = window(PIN);
    type_text(&mut shell, &"\u{20ac}".repeat(22));
    assert_eq!(typed(&shell, PinField::First), "\u{20ac}".repeat(21));
}

/// A key that is touched while nothing waits for it types a code and Enter.
/// That is no PIN, and must not cost an attempt.
#[test]
fn the_code_of_a_key_is_taken_back_and_said() {
    let mut shell = answered(PIN);
    type_text(&mut shell, CODE);
    shell.key("Enter");
    assert_eq!(typed(&shell, PinField::First), "");
    assert_eq!(
        row(&mut shell),
        "That was a touch of the key, not a PIN. Type the PIN first."
    );
    assert!(!can_go_on(&mut shell));
    assert_eq!(shell.focused().as_deref(), Some("key-pin-input"));
    // The next letter takes the word back.
    type_text(&mut shell, "4");
    assert_eq!(row(&mut shell), "You touch the key after this.");

    // The same in either field of a new PIN.
    for field in PinField::ALL {
        let mut shell = answered(NEW_PIN);
        if field == PinField::Again {
            type_text(&mut shell, "4829");
            shell.key("Enter");
            shell.pass();
        }
        type_text(&mut shell, CODE);
        shell.key("Enter");
        shell.pass();
        assert_eq!(typed(&shell, field), "");
        assert_eq!(
            row(&mut shell),
            "That was a touch of the key, not a PIN. Type the PIN first."
        );
        let id = ["key-new-pin-input", "key-new-pin-again-input"][field.index()];
        assert_eq!(shell.focused().as_deref(), Some(id));
        assert!(matches!(
            shell.model.snapshot().key_dialog,
            Some(KeyDialog::SetPin(pin)) if !pin.checking
        ));
    }
}

/// The row of a new PIN follows what is typed and where the user is.
#[test]
fn a_new_pin_is_judged_as_it_is_typed() {
    const RULE: &str = "At least 6 characters: digits, letters or both.";
    let (mut shell, _) = window(KeyStep::NewPin {
        least: 6,
        refused: false,
    });
    assert_eq!(row(&mut shell), RULE);
    assert!(!can_go_on(&mut shell));
    type_text(&mut shell, "4829");
    assert_eq!(row(&mut shell), RULE, "still typing");
    shell.click("key-new-pin-again-input");
    assert_eq!(row(&mut shell), "Too short: at least 6 characters.");
    assert!(!can_go_on(&mut shell));

    shell.click("key-new-pin-input");
    shell.key("End");
    type_text(&mut shell, "13");
    assert_eq!(row(&mut shell), RULE);
    shell.click("key-new-pin-again-input");
    type_text(&mut shell, "48291");
    assert_eq!(row(&mut shell), RULE, "still typing");
    type_text(&mut shell, "4");
    assert_eq!(row(&mut shell), "The two PINs are not the same.");
    assert!(!can_go_on(&mut shell));
    shell.key("Backspace");
    type_text(&mut shell, "3");
    assert_eq!(row(&mut shell), RULE);
    assert!(can_go_on(&mut shell));

    // Refused by the key: both are empty, and the caret is in the first.
    checking(&mut shell);
    go_to(
        &mut shell,
        KeyStep::NewPin {
            least: 6,
            refused: true,
        },
        2,
    );
    assert_eq!(
        row(&mut shell),
        "The key does not take this PIN. Choose another."
    );
    assert_eq!(typed(&shell, PinField::First), "");
    assert_eq!(typed(&shell, PinField::Again), "");
    assert_eq!(shell.focused().as_deref(), Some("key-new-pin-input"));
}
