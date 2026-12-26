//! Ctrl and a letter on a keyboard that is connected to the phone.
//!
//! What such a key does in a text field is lurq's to know, but it never
//! learns that Ctrl was held: winit tells no modifiers on Android. So Java
//! hands the key over before anything else takes it for a letter
//! (`MainActivity.dispatchKeyEvent`), and the window is given the command.

use std::sync::{Mutex, MutexGuard, PoisonError};

use parties_ui::window::{EditCommand, shortcut};

/// `KeyEvent.KEYCODE_A`: the letters follow it in their order.
const KEYCODE_A: i32 = 29;

/// The command of the key Java names by its number `key`, which types the
/// character `types` without Ctrl.
#[must_use]
pub fn command(types: i32, key: i32, shift: bool) -> Option<EditCommand> {
    // A dead key has a bit of its own and is no character.
    let says = u32::try_from(types).ok().and_then(char::from_u32);
    let place = key
        .checked_sub(KEYCODE_A)
        .and_then(|index| u8::try_from(index).ok())
        .filter(|index| *index < 26)
        .map(|index| char::from(b'A' + index));
    shortcut(says, place, shift)
}

type EditWindow = Box<dyn Fn(EditCommand) + Send>;

/// The way of the commands into the window.
#[derive(Default)]
pub struct Keys(Mutex<Option<EditWindow>>);

impl Keys {
    fn window(&self) -> MutexGuard<'_, Option<EditWindow>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The window is there, and `edit` runs a command in it.
    pub fn window_opens(&self, edit: impl Fn(EditCommand) + Send + 'static) {
        *self.window() = Some(Box::new(edit));
    }

    /// A key was pressed with Ctrl. On the main thread of Java, which does not
    /// wait for what comes of it. Before there is a window it does nothing.
    pub fn pressed(&self, types: i32, key: i32, shift: bool) {
        if let (Some(command), Some(edit)) = (command(types, key, shift), &*self.window()) {
            edit(command);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    /// The numbers of `KeyEvent`.
    #[test]
    fn the_keys_of_editing_are_its_commands() {
        let is = |types: char, key: i32| command(types as i32, key, false);
        assert_eq!(is('a', 29), Some(EditCommand::SelectAll));
        assert_eq!(is('c', 31), Some(EditCommand::Copy));
        assert_eq!(is('v', 50), Some(EditCommand::Paste));
        assert_eq!(is('x', 52), Some(EditCommand::Cut));
        assert_eq!(is('z', 54), Some(EditCommand::Undo));
        assert_eq!(command('Z' as i32, 54, true), Some(EditCommand::Redo));
        assert_eq!(is('b', 30), None);
    }

    #[test]
    fn a_letter_that_is_not_latin_and_a_dead_key_count_by_their_place() {
        assert_eq!(
            command('\u{43c}' as i32, 50, false),
            Some(EditCommand::Paste)
        );
        assert_eq!(command(i32::MIN | 0x60, 52, false), Some(EditCommand::Cut));
        for key in [i32::MIN, 0, 28, 55, i32::MAX] {
            assert_eq!(command('\u{43c}' as i32, key, false), None, "{key}");
        }
    }

    #[test]
    fn a_key_reaches_the_window_once_there_is_one() {
        let keys = Keys::default();
        keys.pressed('v' as i32, 50, false);
        let run = Arc::new(Mutex::new(Vec::new()));
        keys.window_opens({
            let run = Arc::clone(&run);
            move |command| run.lock().expect("one thread").push(command)
        });
        keys.pressed('c' as i32, 31, false);
        keys.pressed('k' as i32, 39, false);
        assert_eq!(*run.lock().expect("one thread"), [EditCommand::Copy]);
    }
}
