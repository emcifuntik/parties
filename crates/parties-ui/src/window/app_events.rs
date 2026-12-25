//! What the system tells the running application, for the host of the window:
//! the links it opens it with, and whether the user sees it.

use std::sync::Arc;

use lurq::app::window::{AppEvent, WindowHandle};

/// Given a link the system opens the application with.
pub type OnLink = Arc<dyn Fn(String) + Send + Sync>;

/// Told where the application stands.
pub type OnAppState = Arc<dyn Fn(AppState) + Send + Sync>;

/// Where the application stands on a phone, as its system says it. A desktop
/// says nothing of the kind: there the window is asked ([`Host`](super::Host)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppState {
    /// It comes back onto the screen, and takes no input yet.
    Foreground,
    /// It is in front and takes input.
    Active,
    /// Something of the system lies over it, or it is on its way out: it is
    /// seen and takes no input.
    Inactive,
    /// It is not seen any more.
    Background,
}

impl AppState {
    const fn of(event: &AppEvent) -> Option<Self> {
        match event {
            AppEvent::Foreground => Some(Self::Foreground),
            AppEvent::Active => Some(Self::Active),
            AppEvent::Inactive => Some(Self::Inactive),
            AppEvent::Background => Some(Self::Background),
            _ => None,
        }
    }
}

/// What of it the host wants to hear.
#[derive(Clone, Default)]
pub(super) struct AppListener {
    pub(super) on_link: Option<OnLink>,
    pub(super) on_state: Option<OnAppState>,
}

impl AppListener {
    /// Hears everything of it from now on, on the thread of `window`.
    pub(super) fn listen(self, window: &WindowHandle) {
        if self.on_link.is_some() || self.on_state.is_some() {
            window.on_app_event(move |event| self.hear(event));
        }
    }

    fn hear(&self, event: &AppEvent) {
        if let (Some(on_link), AppEvent::OpenUrl(link)) = (&self.on_link, event) {
            on_link(link.clone());
        }
        if let (Some(on_state), Some(state)) = (&self.on_state, AppState::of(event)) {
            on_state(state);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// lurq gives an event of the system to a window of the system only, so
    /// the listener is told here what the window would tell it.
    #[test]
    fn the_host_hears_the_states_in_their_order_and_each_link_once() {
        let states = Arc::new(Mutex::new(Vec::new()));
        let links = Arc::new(Mutex::new(Vec::new()));
        let (hears, opens) = (Arc::clone(&states), Arc::clone(&links));
        let listener = AppListener {
            on_link: Some(Arc::new(move |link| opens.lock().unwrap().push(link))),
            on_state: Some(Arc::new(move |state| hears.lock().unwrap().push(state))),
        };
        for event in [
            AppEvent::OpenUrl("parties://first".to_owned()),
            AppEvent::Active,
            AppEvent::WindowAsked { external: true },
            AppEvent::Inactive,
            AppEvent::Background,
            AppEvent::Foreground,
            AppEvent::Shortcut("parties://none".to_owned()),
            AppEvent::OpenUrl("parties://second".to_owned()),
            AppEvent::Active,
        ] {
            listener.hear(&event);
        }
        assert_eq!(
            *states.lock().unwrap(),
            [
                AppState::Active,
                AppState::Inactive,
                AppState::Background,
                AppState::Foreground,
                AppState::Active,
            ]
        );
        assert_eq!(
            *links.lock().unwrap(),
            ["parties://first", "parties://second"]
        );
    }
}
