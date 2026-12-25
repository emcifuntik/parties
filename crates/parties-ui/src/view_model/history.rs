//! Going back and forward with the side buttons of the mouse, the keys and
//! whatever else the toolkit takes for it. Where that leads is state
//! ([`crate::model::History`]); here is what comes before it: a layer over
//! the place, and a button that is a shortcut.

use std::sync::{Mutex, PoisonError};

use lurq::app::events::{HistoryEvent, MouseEvent, NavigationCommand, NavigationSource};

use super::ShellModel;
use crate::model::{Direction, View};

/// What the window knows of the side button that is down.
#[derive(Default)]
pub(super) struct SideButton {
    /// Which way it goes, and whether it is a shortcut and goes nowhere.
    down: Mutex<Option<(NavigationCommand, bool)>>,
}

impl ShellModel {
    /// The toolkit goes back or forward. It does so as a side button comes
    /// up; what the button is was decided as it went down.
    pub(crate) fn navigates(&self, event: &HistoryEvent) {
        let command = event.command();
        if event.source() == NavigationSource::Mouse && self.side_button_is_shortcut(command) {
            return;
        }
        self.go(match command {
            NavigationCommand::Back => Direction::Back,
            NavigationCommand::Forward => Direction::Forward,
        });
    }

    /// Goes back or forward. Back first closes what lies over the place,
    /// as Escape does, and stays; forward does nothing under such a layer.
    pub fn go(&self, direction: Direction) {
        let state = self.snapshot();
        // The first run is gone through by its own steps.
        if state.onboarding.is_some() {
            return;
        }
        let over = state.over_place();
        let covered = over.is_some() || self.inner.signals.emoji_open.get_untracked();
        match direction {
            Direction::Back if self.close_emoji_picker() => {}
            Direction::Back if let Some(layer) = over => {
                self.leave(&state, layer);
            }
            Direction::Forward if covered => {}
            _ => self.dispatch(direction.command()),
        }
    }

    /// Notes a side button that goes down: with it the modifiers, and a
    /// page that waits for a shortcut, which has it by the time the button
    /// comes up. Heard by the root of the window, and by what keeps its
    /// presses from the root: the title bar, a menu, the card of a member
    /// and a dialog.
    pub(crate) fn note_side_button(&self, event: &MouseEvent) {
        let Some(command) = NavigationCommand::of_button(event.button) else {
            return;
        };
        let with = [event.ctrl, event.shift, event.alt, event.meta];
        *self.side_button() = Some((command, self.claims_side_button(command, with)));
    }

    /// Whether the side button that came up is a shortcut. One that nobody
    /// saw go down, outside the window, is asked about now.
    fn side_button_is_shortcut(&self, command: NavigationCommand) -> bool {
        match self.side_button().take() {
            Some((noted, claimed)) if noted == command => claimed,
            _ => self.claims_side_button(command, [false; 4]),
        }
    }

    fn claims_side_button(&self, command: NavigationCommand, with: [bool; 4]) -> bool {
        let number = match command {
            NavigationCommand::Back => 4,
            NavigationCommand::Forward => 5,
        };
        let signals = &self.inner.signals;
        let mode = signals.voice.with_untracked(|voice| voice.input_mode);
        let on_settings = signals
            .switcher
            .with_untracked(|switcher| switcher.view == View::Settings);
        signals.hotkeys.with_untracked(|hotkeys| {
            (on_settings && hotkeys.capturing.is_some())
                || hotkeys.claims_button(number, with, mode)
        })
    }

    fn side_button(&self) -> std::sync::MutexGuard<'_, Option<(NavigationCommand, bool)>> {
        let down = &self.inner.side_button.down;
        down.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
