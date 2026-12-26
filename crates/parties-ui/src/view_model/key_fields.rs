//! What is typed into the dialogs about a key.
//!
//! A PIN is in the fields of the window and in no state: not in the one the
//! core keeps, nor in [`ShellModel::snapshot`], which the MCP interface
//! reads. The state says that a field is there and whether it is empty.
//! The PIN leaves its field once, as the user goes on
//! ([`ShellModel::take_typed_pin`]), and is wiped where it was. The undo
//! steps the toolkit keeps of a field go with it: each time one is emptied
//! it is another field for the toolkit ([`PinPlace::round`]).
//!
//! What the toolkit measured does not go with the field. A hidden PIN is
//! laid out as its mask. One that is shown with the eye is laid out as it
//! is, and lurq 0.88.0 keeps laid out texts, by their text, for the whole
//! window: `layout_text_input`
//! (`src/layout/layout_engine/input_layout.rs`) asks the glyph engine
//! (`caret_positions`, `src/app/glyph_engine.rs`), whose cache
//! (`src/app/glyph_engine/text_cache.rs`) looks for unused entries only
//! once it holds 1024, and which keeps short texts shaped besides, up to
//! 4 MiB (`src/app/glyph_engine/shaped_texts.rs`). Nothing here reaches
//! those copies.

use lurq::core::{ElementRef, Signal};
use parties_identity::pin::Pin;

use super::{ShellModel, set_if_changed};
use crate::{
    commands::Command,
    model::{KeyDialog, NewPinCheck, PinField, TypedPin, typed_by_a_key},
};

/// One field for a PIN.
#[derive(Clone)]
pub(crate) struct PinPlace {
    pub text: Signal<String>,
    /// How often it was emptied, and the field on show since then. Each has
    /// a handle of its own: the caret is sent to the new field, and by the
    /// handle of the one before it would go to that one, which may be off.
    pub round: Signal<(u32, ElementRef)>,
    /// The user was in it and left it with something in it.
    left: Signal<bool>,
}

impl PinPlace {
    fn new() -> Self {
        Self {
            text: Signal::new(String::new()),
            round: Signal::new((0, ElementRef::new())),
            left: Signal::new(false),
        }
    }

    /// The field on show.
    pub fn node(&self) -> ElementRef {
        self.round.with_untracked(|(_, node)| node.clone())
    }

    /// The field lost the keyboard in `round`. A field that was emptied
    /// loses it as it goes, and was not left by the user.
    pub fn leave(&self, round: u32) {
        let is_on_show = self.round.with_untracked(|(now, _)| *now == round);
        if is_on_show && !self.text.with_untracked(String::is_empty) {
            set_if_changed(&self.left, true);
        }
    }

    /// Takes the text out of the field, which is another one from now on.
    fn take(&self) -> Pin {
        let mut taken = String::new();
        self.text.update(|text| taken = core::mem::take(text));
        self.left.set(false);
        self.round
            .update(|(round, node)| (*round, *node) = (round.wrapping_add(1), ElementRef::new()));
        Pin::new(taken)
    }
}

/// The fields for a PIN, and which of them is to have the caret.
pub(super) struct KeyFields {
    pins: [PinPlace; PinField::ALL.len()],
    /// The time a PIN is asked for that the fields are of
    /// ([`KeyDialog::pin_opening`]).
    opening: Signal<Option<u32>>,
    /// How often the caret was sent to a field while its dialog stayed
    /// open, and to which one the last time.
    caret: Signal<(u64, PinField)>,
}

impl KeyFields {
    pub(super) fn new(dialog: Option<&KeyDialog>) -> Self {
        Self {
            pins: [PinPlace::new(), PinPlace::new()],
            opening: Signal::new(dialog.and_then(KeyDialog::pin_opening)),
            caret: Signal::new((0, PinField::First)),
        }
    }

    fn place(&self, field: PinField) -> &PinPlace {
        &self.pins[field.index()]
    }

    fn send_caret(&self, field: PinField) {
        self.caret.update(|(count, to)| {
            *count += 1;
            *to = field;
        });
    }

    /// Follows the dialog on show: the fields are emptied as a PIN is asked
    /// for anew, and as the dialog goes.
    pub(super) fn follow(&self, dialog: Option<&KeyDialog>) {
        let opening = dialog.and_then(KeyDialog::pin_opening);
        if self.opening.get_untracked() == opening {
            return;
        }
        self.opening.set(opening);
        for place in &self.pins {
            place.take();
        }
        if opening.is_some() {
            self.send_caret(PinField::First);
        }
    }

    /// Writes into `dialog` what may be known of its fields. `read` reads
    /// a text, following it or not.
    fn describe(&self, dialog: &mut KeyDialog, follow: bool) {
        fn look<T: Clone + Send + Sync + 'static, R>(
            signal: &Signal<T>,
            follow: bool,
            read: impl FnOnce(&T) -> R,
        ) -> R {
            if follow {
                signal.with(read)
            } else {
                signal.with_untracked(read)
            }
        }
        let [first, again] = &self.pins;
        match dialog {
            KeyDialog::Pin(pin) => {
                pin.typed = look(&first.text, follow, |text| !text.is_empty());
            }
            KeyDialog::SetPin(pin) => {
                let left =
                    [first, again].map(|place| look(&place.left, follow, |left: &bool| *left));
                (pin.typed, pin.check) = look(&first.text, follow, |first| {
                    look(&again.text, follow, |again| {
                        (
                            [!first.is_empty(), !again.is_empty()],
                            NewPinCheck::of(first, again, left, pin.least),
                        )
                    })
                });
            }
            _ => {}
        }
    }

    /// The first of the fields on show that holds the code of a key.
    fn code_in(&self, dialog: &KeyDialog) -> Option<PinField> {
        let shown: &[PinField] = match dialog {
            KeyDialog::Pin(pin) if !pin.checking => &[PinField::First],
            KeyDialog::SetPin(pin) if !pin.checking => &PinField::ALL,
            _ => &[],
        };
        shown.iter().copied().find(|field| {
            self.place(*field)
                .text
                .with_untracked(|text| typed_by_a_key(text))
        })
    }

    /// What the user goes on with in `dialog`, taken out of its fields.
    fn take(&self, dialog: &KeyDialog) -> Option<TypedPin> {
        if let Some(field) = self.code_in(dialog) {
            self.place(field).take();
            self.send_caret(field);
            return Some(TypedPin::Code(field));
        }
        let first = self.place(PinField::First);
        match dialog {
            KeyDialog::Pin(pin) if pin.can_go_on() => Some(TypedPin::Pin(first.take())),
            KeyDialog::SetPin(pin) if pin.can_go_on() => {
                self.place(PinField::Again).take();
                Some(TypedPin::New(first.take()))
            }
            _ => None,
        }
    }
}

impl ShellModel {
    /// The stored dialog about a key with what its fields hold: a name as
    /// it is, and of a PIN only what may be known.
    pub(super) fn key_dialog_now(&self, follow: bool) -> Option<KeyDialog> {
        let signals = &self.inner.signals;
        let (stored, name) = if follow {
            (signals.key_dialog.get(), signals.key_dialog_text.get())
        } else {
            (
                signals.key_dialog.get_untracked(),
                signals.key_dialog_text.get_untracked(),
            )
        };
        stored.map(|mut dialog| {
            dialog.set_text(name);
            self.inner.key_fields.describe(&mut dialog, follow);
            dialog
        })
    }

    /// The dialog about a key, with what its fields hold right now.
    pub fn key_dialog(&self) -> Option<KeyDialog> {
        self.key_dialog_now(true)
    }

    /// The name in the dialog about a key. The text input edits it in
    /// place.
    pub fn key_dialog_text_signal(&self) -> Signal<String> {
        self.inner.signals.key_dialog_text.clone()
    }

    /// The text of a field for a PIN: the text input edits it in place, and
    /// nothing else reads it.
    pub fn pin_field(&self, field: PinField) -> Signal<String> {
        self.pin_place(field).text
    }

    pub(crate) fn pin_place(&self, field: PinField) -> PinPlace {
        self.inner.key_fields.place(field).clone()
    }

    /// How often the caret was sent to a field for a PIN while the dialog
    /// stayed open, and to which one the last time.
    pub(crate) fn pin_caret(&self) -> (u64, PinField) {
        self.inner.key_fields.caret.get()
    }

    /// What was typed as a PIN, for whoever carries out
    /// [`Command::KeyDialogAccept`]: it is gone from the window with this.
    pub(crate) fn take_typed_pin(&self) -> Option<TypedPin> {
        let dialog = self.key_dialog_now(false)?;
        self.inner.key_fields.take(&dialog)
    }

    /// Enter while a PIN is typed, where it is not simply the button of the
    /// dialog: a key that types its code ends it with Enter, which is taken
    /// back; and from the first field of two it goes to the second. Returns
    /// whether it was one of the two.
    pub(super) fn enter_in_pin(&self, dialog: Option<&KeyDialog>) -> bool {
        let Some(dialog) = dialog else {
            return false;
        };
        let fields = &self.inner.key_fields;
        if fields.code_in(dialog).is_some() {
            self.dispatch(Command::KeyDialogAccept);
            return true;
        }
        let moves_on = matches!(dialog, KeyDialog::SetPin(pin) if !pin.checking)
            && fields.place(PinField::First).node().focused();
        if moves_on {
            fields.send_caret(PinField::Again);
        }
        moves_on
    }
}
