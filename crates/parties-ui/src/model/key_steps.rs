//! The steps of a security key that Parties says itself, on a system that
//! has no dialog for one: what the key waits for, and the dialog that says
//! it.
//!
//! The authenticator behind the core tells the steps
//! ([`crate::live::authenticator`]); what follows which is up to the key.
//! Its numbers are taken for what they are, numbers from outside:
//! [`KeyStep::bounded`] is what is shown of them.

use core::ops::RangeInclusive;

use parties_identity::pin::LEAST_PIN_LENGTHS;

use super::{KeyDialog, KeyKind, KeyPin, KeyTask, KeyWait, NewKeyPin, WaitInstead, WaitSign};
use crate::msg;

/// How many wrong PINs a key may still allow, as far as it is shown.
pub const SHOWN_ATTEMPTS: RangeInclusive<u32> = 1..=8;

/// How many keys can be plugged in where one of them is to be chosen, as
/// far as it is said.
pub const SHOWN_KEYS: RangeInclusive<u32> = 2..=99;

/// What a security key, or the way to it, waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyStep {
    /// No key is plugged in. `taken_out`: one was, and was taken out in
    /// the middle.
    PlugIn { taken_out: bool },
    /// Several keys are plugged in: a touch chooses one.
    Choose { keys: u32 },
    /// The key asks for its PIN.
    Pin { why: PinAsked, attempts_left: u32 },
    /// The key has no PIN yet: a new one is asked for, of at least `least`
    /// characters. `refused`: the key did not take the one it was given.
    NewPin { least: u32, refused: bool },
    /// The key takes no PIN before it was taken out and put back.
    Replug { attempts_left: u32 },
    /// The key waits for a finger on its reader. `refused`: it did not
    /// recognise the last one, and how many tries it leaves.
    Finger { refused: Option<u32> },
    /// The key waits for a touch. `second`: a new key, which is touched
    /// once more to be read.
    Touch { second: bool },
}

/// Why a key asks for its PIN.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinAsked {
    /// It has not been asked for in this request, or the user would rather
    /// give it than a finger.
    First,
    /// The one before was wrong.
    Wrong,
    /// The key recognised no finger.
    FingerFailed,
}

/// `value`, or the end of `range` that is nearest to it.
fn within(value: u32, range: &RangeInclusive<u32>) -> u32 {
    value.clamp(*range.start(), *range.end())
}

impl KeyStep {
    /// The step with its numbers within what a key can mean.
    #[must_use]
    pub fn bounded(self) -> Self {
        let attempts = |left| within(left, &SHOWN_ATTEMPTS);
        match self {
            Self::Choose { keys } => Self::Choose {
                keys: within(keys, &SHOWN_KEYS),
            },
            Self::Pin { why, attempts_left } => Self::Pin {
                why,
                attempts_left: attempts(attempts_left),
            },
            Self::NewPin { least, refused } => Self::NewPin {
                least: within(least, &LEAST_PIN_LENGTHS),
                refused,
            },
            Self::Replug { attempts_left } => Self::Replug {
                attempts_left: attempts(attempts_left),
            },
            Self::Finger { refused } => Self::Finger {
                refused: refused.map(attempts),
            },
            step @ (Self::PlugIn { .. } | Self::Touch { .. }) => step,
        }
    }
}

/// "Take the key out and put it back", after three wrong PINs in a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyReplug {
    pub attempts_left: u32,
}

impl KeyReplug {
    /// What to know meanwhile, one line each.
    pub fn points(self) -> [String; 3] {
        [
            msg::key_replug_goes_on().to_owned(),
            msg::key_replug_left(self.attempts_left),
            msg::key_replug_look_up().to_owned(),
        ]
    }
}

impl KeyDialog {
    /// The dialog that says `step` of a request for `task`. `opening` is
    /// another number for each one that asks for a PIN: its fields begin
    /// empty and hidden.
    pub fn of_step(kind: KeyKind, task: KeyTask, step: KeyStep, opening: u32) -> Self {
        match step.bounded() {
            KeyStep::Pin { why, attempts_left } => {
                Self::Pin(KeyPin::new(why, attempts_left, opening))
            }
            KeyStep::NewPin { least, refused } => {
                Self::SetPin(NewKeyPin::new(least, refused, opening))
            }
            KeyStep::Replug { attempts_left } => Self::Replug(KeyReplug { attempts_left }),
            step => Self::Waiting(KeyWait::of_step(kind, task, step)),
        }
    }
}

impl KeyWait {
    /// What the dialog says while the key waits for the user, at a step
    /// that asks for nothing to be typed.
    fn of_step(kind: KeyKind, task: KeyTask, step: KeyStep) -> Self {
        let mut wait = Self {
            kind,
            sign: WaitSign::Key,
            title: msg::key_wait_touch().to_owned(),
            line: msg::key_touch_line().to_owned(),
            refused: false,
            note: msg::key_touch_note().to_owned(),
            instead: None,
        };
        match step {
            KeyStep::PlugIn { taken_out } => {
                wait.sign = WaitSign::Plug;
                msg::key_plug_in().clone_into(&mut wait.title);
                let (line, note) = if taken_out {
                    (msg::key_taken_out(), msg::key_goes_on())
                } else {
                    (msg::key_plug_in_line(), plug_in_note(task))
                };
                line.clone_into(&mut wait.line);
                note.clone_into(&mut wait.note);
            }
            KeyStep::Choose { keys } => {
                msg::key_choose().clone_into(&mut wait.title);
                wait.line = msg::key_choose_line(keys);
                msg::key_choose_note().clone_into(&mut wait.note);
            }
            KeyStep::Finger { refused } => {
                wait.sign = WaitSign::Finger;
                msg::key_finger().clone_into(&mut wait.title);
                wait.instead = Some(WaitInstead::Pin);
                if let Some(left) = refused {
                    wait.refused = true;
                    wait.line = msg::key_finger_refused(left);
                    msg::key_finger_lift().clone_into(&mut wait.note);
                } else {
                    msg::key_finger_line().clone_into(&mut wait.line);
                }
            }
            KeyStep::Touch { second: true } => {
                msg::key_touch_again().clone_into(&mut wait.title);
                msg::key_touch_again_line().clone_into(&mut wait.line);
            }
            KeyStep::Touch { second: false }
            | KeyStep::Pin { .. }
            | KeyStep::NewPin { .. }
            | KeyStep::Replug { .. } => {}
        }
        wait
    }

    /// "Plug in your security key" for so long that the key may be in and
    /// not be seen: the note says what to do then.
    pub fn no_key_seen(&mut self) {
        msg::key_plug_in_again().clone_into(&mut self.note);
    }
}

/// What a key is plugged in for.
fn plug_in_note(task: KeyTask) -> &'static str {
    match task {
        KeyTask::Create => msg::key_plug_in_new(),
        KeyTask::Restore => msg::key_try_key_made_with(),
        KeyTask::Unlock => msg::key_wait_each_start(),
        KeyTask::Add => msg::key_wait_one_more_key(),
        KeyTask::Reveal => msg::key_wait_words_show(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(task: KeyTask, step: KeyStep) -> KeyWait {
        match KeyDialog::of_step(KeyKind::HardwareKey, task, step, 1) {
            KeyDialog::Waiting(wait) => wait,
            other => panic!("not a wait: {other:?}"),
        }
    }

    /// The numbers come from outside: what a key cannot mean is not shown.
    #[test]
    fn a_number_no_key_can_mean_is_brought_within_bounds() {
        for (given, shown) in [(0, 1), (1, 1), (8, 8), (9, 8), (u32::MAX, 8)] {
            let pin = KeyStep::Pin {
                why: PinAsked::Wrong,
                attempts_left: given,
            };
            assert_eq!(
                pin.bounded(),
                KeyStep::Pin {
                    why: PinAsked::Wrong,
                    attempts_left: shown
                }
            );
            let replug = KeyStep::Replug {
                attempts_left: given,
            };
            assert_eq!(
                replug.bounded(),
                KeyStep::Replug {
                    attempts_left: shown
                }
            );
            let finger = KeyStep::Finger {
                refused: Some(given),
            };
            assert_eq!(
                finger.bounded(),
                KeyStep::Finger {
                    refused: Some(shown)
                }
            );
        }
        for (given, shown) in [(0, 4), (4, 4), (6, 6), (63, 63), (64, 63), (u32::MAX, 63)] {
            let new = KeyStep::NewPin {
                least: given,
                refused: false,
            };
            assert_eq!(
                new.bounded(),
                KeyStep::NewPin {
                    least: shown,
                    refused: false
                }
            );
        }
        for (given, shown) in [(0, 2), (3, 3), (u32::MAX, 99)] {
            assert_eq!(
                KeyStep::Choose { keys: given }.bounded(),
                KeyStep::Choose { keys: shown }
            );
        }
    }

    #[test]
    fn a_key_is_plugged_in_for_the_task() {
        for (task, note) in [
            (KeyTask::Create, "It will hold your identity."),
            (KeyTask::Restore, "Use the key you made the identity with."),
            (KeyTask::Unlock, "Needed each time Parties starts."),
            (KeyTask::Add, "It becomes one more key of your identity."),
        ] {
            let wait = wait(task, KeyStep::PlugIn { taken_out: false });
            assert_eq!(wait.sign, WaitSign::Plug);
            assert_eq!(wait.title, "Plug in your security key");
            assert_eq!(wait.line, "Put it into a USB port of your Mac.");
            assert_eq!(wait.note, note);
        }
    }

    /// One line for each text of a wait, at a fixed width.
    #[test]
    fn every_text_of_a_step_fits_its_line() {
        let steps = [
            KeyStep::PlugIn { taken_out: false },
            KeyStep::PlugIn { taken_out: true },
            KeyStep::Choose { keys: 99 },
            KeyStep::Finger { refused: None },
            KeyStep::Finger { refused: Some(8) },
            KeyStep::Touch { second: false },
            KeyStep::Touch { second: true },
        ];
        for step in steps {
            let mut wait = wait(KeyTask::Add, step);
            for _ in 0..2 {
                assert!(wait.title.len() <= 40, "{}", wait.title);
                assert!(wait.line.len() <= 58, "{}", wait.line);
                assert!(wait.note.len() <= 60, "{}", wait.note);
                wait.no_key_seen();
            }
        }
        for attempts_left in SHOWN_ATTEMPTS {
            for point in (KeyReplug { attempts_left }).points() {
                assert!(point.len() <= 54, "{point}");
            }
        }
    }
}
