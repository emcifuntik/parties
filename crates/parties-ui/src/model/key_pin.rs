//! The two dialogs that ask for the PIN of a security key: the PIN it has,
//! and one for a key that has none.
//!
//! What is typed is no part of them, nor of any other state: the fields of
//! the window hold it ([`crate::view_model::ShellModel::pin_field`]), and
//! here is only what may be known of it, whether there is something and
//! whether it will do. It leaves the fields once, as a [`TypedPin`], and
//! goes to the key as a [`KeyReply`].

use parties_identity::pin::Pin;

use super::{KeyDialog, PinAsked, SHOWN_ATTEMPTS};
use crate::msg;

/// How many letters a security key types when it is touched while nothing
/// waits for it: a one-time code, followed by Enter.
const CODE_LETTERS: usize = 44;

/// The letters of such a code: those that are in the same place on every
/// layout of a keyboard.
const CODE_ALPHABET: &str = "cbdefghijklnrtuv";

/// Whether `typed` is a code that a security key typed itself, and no PIN.
pub fn typed_by_a_key(typed: &str) -> bool {
    typed.len() == CODE_LETTERS && typed.chars().all(|letter| CODE_ALPHABET.contains(letter))
}

/// A field that takes a PIN.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinField {
    /// The PIN; the new one, where one is set.
    First,
    /// The new one once more.
    Again,
}

impl PinField {
    pub const ALL: [Self; 2] = [Self::First, Self::Again];

    pub const fn index(self) -> usize {
        match self {
            Self::First => 0,
            Self::Again => 1,
        }
    }
}

/// What was in the fields as the user went on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypedPin {
    /// The PIN of the key.
    Pin(Pin),
    /// A new PIN, typed the same twice.
    New(Pin),
    /// This field held the code of a key: it was emptied, and nothing of it
    /// is a PIN.
    Code(PinField),
}

/// What the user answers a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyReply {
    /// The PIN of the key.
    Pin(Pin),
    /// The PIN a key without one is to get.
    NewPin(Pin),
    /// The PIN is asked for in place of a finger.
    UsePin,
}

/// The row under the fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinRow {
    /// It says why something was not taken.
    pub refused: bool,
    pub text: String,
}

impl PinRow {
    fn said(text: impl Into<String>) -> Self {
        Self {
            refused: false,
            text: text.into(),
        }
    }

    fn refused(text: impl Into<String>) -> Self {
        Self {
            refused: true,
            text: text.into(),
        }
    }
}

/// "Enter the PIN of your key". The key itself checks it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyPin {
    pub why: PinAsked,
    /// How many wrong tries the key still allows.
    pub attempts_left: u32,
    /// Which time a PIN is asked for this is: with another number the
    /// field begins empty.
    pub opening: u32,
    /// Something is in the field. The window knows it, not the core.
    pub typed: bool,
    /// The PIN is shown as typed.
    pub shown: bool,
    /// The key has the PIN and checks it.
    pub checking: bool,
    /// What was typed last was the code of a key.
    pub was_code: bool,
}

impl KeyPin {
    pub const fn new(why: PinAsked, attempts_left: u32, opening: u32) -> Self {
        Self {
            why,
            attempts_left,
            opening,
            typed: false,
            shown: false,
            checking: false,
            was_code: false,
        }
    }

    /// Why the PIN is asked for, or whose it is.
    pub fn line(&self) -> &'static str {
        match self.why {
            PinAsked::First | PinAsked::Wrong => msg::key_pin_line(),
            PinAsked::FingerFailed => msg::key_pin_finger_failed(),
        }
    }

    pub fn row(&self) -> PinRow {
        if self.was_code && !self.typed {
            PinRow::refused(msg::key_pin_was_code())
        } else if self.why == PinAsked::Wrong {
            PinRow::refused(msg::key_pin_refused(self.attempts_left))
        } else if self.attempts_left >= *SHOWN_ATTEMPTS.end() {
            PinRow::said(msg::key_pin_touch_after())
        } else {
            PinRow::said(msg::key_pin_attempts(self.attempts_left))
        }
    }

    /// Whether "Continue" goes on.
    pub const fn can_go_on(&self) -> bool {
        self.typed && !self.checking
    }
}

/// What can be said about the two fields of a new PIN.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NewPinCheck {
    /// Nothing yet: the user is still typing.
    #[default]
    Unfinished,
    TooShort,
    NotTheSame,
    Ready,
}

impl NewPinCheck {
    /// What `first` and `again` are, of a PIN of at least `least`
    /// characters; `left` says which of the fields the user has been in and
    /// left. Too short is said before not the same, and neither while the
    /// user can still be about to type what is missing.
    pub fn of(first: &str, again: &str, left: [bool; 2], least: u32) -> Self {
        let letters = first.chars().count();
        let [left_first, left_again] = left;
        if first.is_empty() && again.is_empty() {
            Self::Unfinished
        } else if letters < usize::try_from(least).unwrap_or(usize::MAX) {
            if left_first {
                Self::TooShort
            } else {
                Self::Unfinished
            }
        } else if first == again {
            Self::Ready
        } else if left_again || again.chars().count() >= letters {
            Self::NotTheSame
        } else {
            Self::Unfinished
        }
    }
}

/// "Set a PIN for your key", for a key that has none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewKeyPin {
    /// The least number of characters the key takes.
    pub least: u32,
    /// The key did not take the PIN before.
    pub refused: bool,
    /// As [`KeyPin::opening`].
    pub opening: u32,
    /// Which of the fields hold something, and what is to be said of the
    /// two. The window knows it, not the core.
    pub typed: [bool; 2],
    pub check: NewPinCheck,
    /// The PINs are shown as typed, both of them.
    pub shown: bool,
    /// The key is being given the PIN.
    pub checking: bool,
    /// What was typed last into this field was the code of a key.
    pub was_code: Option<PinField>,
}

impl NewKeyPin {
    pub const fn new(least: u32, refused: bool, opening: u32) -> Self {
        Self {
            least,
            refused,
            opening,
            typed: [false; 2],
            check: NewPinCheck::Unfinished,
            shown: false,
            checking: false,
            was_code: None,
        }
    }

    pub fn row(&self) -> PinRow {
        let was_code = self
            .was_code
            .is_some_and(|field| !self.typed[field.index()]);
        if was_code {
            return PinRow::refused(msg::key_pin_was_code());
        }
        match self.check {
            NewPinCheck::TooShort => PinRow::refused(msg::key_new_pin_short(self.least)),
            NewPinCheck::NotTheSame => PinRow::refused(msg::key_new_pin_differs()),
            NewPinCheck::Unfinished if self.refused && self.typed == [false; 2] => {
                PinRow::refused(msg::key_new_pin_refused())
            }
            NewPinCheck::Unfinished | NewPinCheck::Ready => {
                PinRow::said(msg::key_new_pin_rule(self.least))
            }
        }
    }

    /// Whether "Set PIN" goes on.
    pub fn can_go_on(&self) -> bool {
        self.check == NewPinCheck::Ready && !self.checking
    }
}

impl KeyDialog {
    /// Which time a PIN is asked for this is, where one is.
    pub const fn pin_opening(&self) -> Option<u32> {
        match self {
            Self::Pin(pin) => Some(pin.opening),
            Self::SetPin(pin) => Some(pin.opening),
            _ => None,
        }
    }

    /// Shows or hides what is typed as a PIN.
    pub const fn show_pin(&mut self, on: bool) {
        match self {
            Self::Pin(pin) => pin.shown = on,
            Self::SetPin(pin) => pin.shown = on,
            _ => {}
        }
    }

    /// Goes on with what was typed: the answer for the key, which the
    /// dialog then waits for, or nothing where there was no PIN.
    pub fn answer(&mut self, typed: TypedPin) -> Option<KeyReply> {
        match (self, typed) {
            (Self::Pin(dialog), TypedPin::Pin(pin)) if !dialog.checking => {
                dialog.checking = true;
                dialog.was_code = false;
                Some(KeyReply::Pin(pin))
            }
            (Self::SetPin(dialog), TypedPin::New(pin)) if !dialog.checking => {
                dialog.checking = true;
                dialog.was_code = None;
                Some(KeyReply::NewPin(pin))
            }
            (Self::Pin(dialog), TypedPin::Code(_)) => {
                dialog.was_code = true;
                None
            }
            (Self::SetPin(dialog), TypedPin::Code(field)) => {
                dialog.was_code = Some(field);
                None
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODE: &str = "cccccbdefghijklnrtuvcbdefghijklnrtuvcbdefghi";

    #[test]
    fn only_the_code_of_a_key_is_one() {
        assert!(typed_by_a_key(CODE));
        assert!(!typed_by_a_key(&CODE[1..]), "a letter less");
        assert!(!typed_by_a_key(&format!("{CODE}c")), "a letter more");
        assert!(!typed_by_a_key(&CODE.replace('v', "a")), "another letter");
        assert!(!typed_by_a_key(&CODE.to_uppercase()));
        assert!(!typed_by_a_key(""));
    }

    #[test]
    fn the_row_of_a_pin_says_what_the_key_said() {
        let row = |why, left| {
            let row = KeyPin::new(why, left, 1).row();
            (row.refused, row.text)
        };
        for (why, left, refused, text) in [
            (PinAsked::First, 8, false, "You touch the key after this."),
            (PinAsked::First, 5, false, "5 attempts left"),
            (PinAsked::First, 1, false, "1 attempt left"),
            (
                PinAsked::FingerFailed,
                8,
                false,
                "You touch the key after this.",
            ),
            (PinAsked::Wrong, 6, true, "Wrong PIN. 6 attempts left."),
            (
                PinAsked::Wrong,
                1,
                true,
                "Wrong PIN. 1 attempt left, then the key locks for good.",
            ),
        ] {
            assert_eq!(row(why, left), (refused, text.to_owned()));
        }
    }

    #[test]
    fn the_code_of_a_key_is_said_until_something_else_is_typed() {
        let mut pin = KeyPin::new(PinAsked::Wrong, 6, 1);
        pin.was_code = true;
        assert_eq!(
            pin.row().text,
            "That was a touch of the key, not a PIN. Type the PIN first."
        );
        pin.typed = true;
        assert_eq!(pin.row().text, "Wrong PIN. 6 attempts left.");
    }

    #[test]
    fn two_new_pins_are_judged_once_they_are_typed() {
        use NewPinCheck::{NotTheSame, Ready, TooShort, Unfinished};
        const NO: [bool; 2] = [false; 2];
        const FIRST: [bool; 2] = [true, false];
        const BOTH: [bool; 2] = [true; 2];
        for (first, again, left, least, expected) in [
            ("", "", BOTH, 4, Unfinished),
            // Too short is said once the first field is left.
            ("123", "", NO, 4, Unfinished),
            ("123", "", FIRST, 4, TooShort),
            ("1234", "", FIRST, 4, Unfinished),
            ("12345", "", FIRST, 6, TooShort),
            // It is said first.
            ("123", "124", BOTH, 4, TooShort),
            // Not the same, once the second is as long or is left.
            ("4829", "482", FIRST, 4, Unfinished),
            ("4829", "4828", FIRST, 4, NotTheSame),
            ("4829", "482", BOTH, 4, NotTheSame),
            ("4829", "4829", FIRST, 4, Ready),
            // Characters, not bytes: three of them, of nine bytes.
            ("\u{20ac}\u{20ac}\u{20ac}", "", FIRST, 4, TooShort),
            (
                "\u{e4}\u{f6}\u{fc}\u{df}",
                "\u{e4}\u{f6}\u{fc}\u{df}",
                FIRST,
                4,
                Ready,
            ),
        ] {
            assert_eq!(
                NewPinCheck::of(first, again, left, least),
                expected,
                "{first} {again} {left:?} {least}"
            );
        }
    }

    #[test]
    fn a_new_pin_the_key_did_not_take_is_said_until_another_is_typed() {
        let mut pin = NewKeyPin::new(6, true, 1);
        assert_eq!(
            pin.row(),
            PinRow::refused("The key does not take this PIN. Choose another.")
        );
        pin.typed = [true, false];
        assert_eq!(
            pin.row(),
            PinRow::said("At least 6 characters: digits, letters or both.")
        );
        pin.check = NewPinCheck::TooShort;
        assert_eq!(
            pin.row(),
            PinRow::refused("Too short: at least 6 characters.")
        );
        pin.check = NewPinCheck::NotTheSame;
        assert_eq!(pin.row().text, "The two PINs are not the same.");
    }

    /// A PIN is given to the key once: what comes while the key works on
    /// it is not another one.
    #[test]
    fn an_answer_is_given_once() {
        let mut dialog = KeyDialog::Pin(KeyPin::new(PinAsked::First, 8, 1));
        let typed = || TypedPin::Pin(Pin::new("482913".to_owned()));
        assert_eq!(
            dialog.answer(typed()),
            Some(KeyReply::Pin(Pin::new("482913".to_owned())))
        );
        assert_eq!(dialog.answer(typed()), None);
        // And a new PIN is none for a key that has one.
        let mut dialog = KeyDialog::Pin(KeyPin::new(PinAsked::First, 8, 1));
        let new = TypedPin::New(Pin::new("482913".to_owned()));
        assert_eq!(dialog.answer(new), None);
    }
}
