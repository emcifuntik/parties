//! The window's own part of the updates: the key that shows "Features", the
//! keys that open its dialog, and what of the updates is on show.

use std::sync::atomic::{AtomicBool, Ordering};

use lurq::{
    app::events::{KeyboardEvent, MouseEvent},
    core::{ElementRef, Signal},
};

use super::{ShellModel, set_if_changed};
use crate::{
    ON_A_MAC,
    commands::Command,
    model::{FeatureList, KeyName, SettingsPage, Updates, View},
};

/// What the Updates card has that is no state of the client.
pub(super) struct UpdatesPlace {
    /// Whether the key that shows "Features" is down.
    key_held: Signal<bool>,
    /// Whether the window has the keyboard, as far as this heard.
    has_keyboard: AtomicBool,
    /// The button of the version row: "Check now", or "Restart to update".
    button: ElementRef,
}

impl UpdatesPlace {
    pub(super) fn new() -> Self {
        Self {
            key_held: Signal::new(false),
            has_keyboard: AtomicBool::new(true),
            button: ElementRef::new(),
        }
    }
}

/// Whether `event` is about the key that shows "Features": Ctrl, or Command
/// on a Mac, on either side of the keyboard.
fn is_features_key(event: &KeyboardEvent) -> bool {
    if ON_A_MAC {
        matches!(event.key.as_str(), "Super" | "Meta")
    } else {
        event.key == "Control"
    }
}

impl ShellModel {
    /// The version a restart installs, when an update is ready.
    pub fn update_ready(&self) -> Option<String> {
        let updates = self.inner.signals.app.get().updates?;
        updates.state.ready().map(str::to_owned)
    }

    /// The dialog of features, while it is open.
    pub(crate) fn features_dialog(&self) -> Option<(Updates, FeatureList)> {
        let updates = self.inner.signals.app.get().updates?;
        let list = updates.features.clone()?;
        Some((updates, list))
    }

    /// Whether the dialog of features is open.
    pub(crate) fn features_open(&self) -> bool {
        let app = &self.inner.signals.app;
        app.with(|app| {
            app.updates
                .as_ref()
                .is_some_and(|has| has.features.is_some())
        })
    }

    /// [`Self::features_open`] without following it.
    pub(super) fn features_open_untracked(&self) -> bool {
        let app = &self.inner.signals.app;
        app.with_untracked(|app| {
            app.updates
                .as_ref()
                .is_some_and(|has| has.features.is_some())
        })
    }

    /// The button of the version row of the Updates card.
    pub(crate) fn update_button(&self) -> ElementRef {
        self.inner.updates.button.clone()
    }

    /// Whether the key that shows "Features" is down.
    pub fn features_key_held(&self) -> bool {
        self.inner.updates.key_held.get()
    }

    /// The window has the keyboard, or has it no more. A key that is held as it
    /// goes comes up over another window, which this one does not hear: it
    /// counts as up from then on.
    pub fn window_has_keyboard(&self, has: bool) {
        let had = &self.inner.updates.has_keyboard;
        if had.swap(has, Ordering::Relaxed) && !has {
            self.hold_features_key(false);
            self.end_hold();
        }
    }

    /// The key that shows "Features" went down or up.
    pub fn hold_features_key(&self, held: bool) {
        set_if_changed(&self.inner.updates.key_held, held);
    }

    /// Follows the key through `event`: the system says that it went down or
    /// up, and with every other key whether it is down.
    pub(crate) fn follow_features_key(&self, event: &KeyboardEvent, down: bool) {
        self.hold_features_key(if is_features_key(event) {
            down
        } else if ON_A_MAC {
            event.meta
        } else {
            event.ctrl
        });
    }

    /// The same for the mouse: a key that came up over another window was
    /// not heard of.
    pub(crate) fn features_key_under(&self, event: &MouseEvent) {
        self.hold_features_key(if ON_A_MAC { event.meta } else { event.ctrl });
    }

    /// Ctrl + F, or Command + F on a Mac: opens the dialog of features from
    /// the page with the Updates card, while nothing lies over it and no
    /// text field has the keyboard. Whether it did.
    pub(crate) fn opens_features(&self, event: &KeyboardEvent) -> bool {
        if event.text_input_focused || !KeyName::is_command(event, 'F') {
            return false;
        }
        let state = self.snapshot();
        let on_page = state.onboarding.is_none()
            && state.switcher.view == View::Settings
            && state.settings_page == SettingsPage::AppAndNotifications
            && state.app.updates.is_some();
        if on_page && state.topmost().is_none() {
            self.dispatch(Command::OpenFeatures);
            return true;
        }
        false
    }
}
