//! Where the window is to open the next time.

use std::sync::{Arc, Mutex};

use parties_store::WindowState;

use super::{UiQueue, lock};
use crate::services::WindowControl;

/// The place of the window, as the window last reported it.
///
/// While the window fills the screen for a stream, where it is and how
/// large is the screen's, not its own place: what it reports then is not
/// kept. It fills it from the moment that is asked for until its end was
/// carried out ([`WindowControl::set_full_screen`]), which a window that is
/// minimised or hidden puts off.
#[derive(Debug, Default)]
pub struct WindowPlace(Mutex<Place>);

#[derive(Debug, Default)]
struct Place {
    position: Option<(i32, i32)>,
    size: Option<(u32, u32)>,
    /// Whether the window is to fill the screen, as last asked for.
    asked_to_fill: bool,
    /// Whether it may still do.
    may_fill: bool,
}

impl WindowPlace {
    /// Where the window was when the client last ran. What it reports
    /// replaces this bit by bit: a window that only moved keeps its size.
    #[must_use]
    pub fn new(stored: Option<WindowState>) -> Self {
        Self(Mutex::new(Place {
            position: stored.and_then(|place| place.position),
            size: stored.map(|place| (place.width, place.height)),
            ..Place::default()
        }))
    }

    /// The window moved.
    pub fn moved(&self, x: i32, y: i32) {
        let mut place = lock(&self.0);
        if !place.may_fill {
            place.position = Some((x, y));
        }
    }

    /// The window changed its size.
    pub fn resized(&self, width: u32, height: u32) {
        let mut place = lock(&self.0);
        if !place.may_fill {
            place.size = Some((width, height));
        }
    }

    /// The place to store; `None` until both halves of it are known.
    #[must_use]
    pub fn to_store(&self) -> Option<WindowState> {
        let place = lock(&self.0);
        let (width, height) = place.size?;
        Some(WindowState {
            position: Some(place.position?),
            width,
            height,
            maximised: false,
        })
    }

    /// Makes `window` fill the screen, or go back to its place, by a job of
    /// its own thread.
    pub fn set_full_screen(
        self: &Arc<Self>,
        window: &Arc<dyn WindowControl>,
        ui: &Arc<UiQueue>,
        on: bool,
    ) {
        {
            let mut place = lock(&self.0);
            place.asked_to_fill = on;
            place.may_fill |= on;
        }
        let (place, window, jobs) = (Arc::clone(self), Arc::clone(window), Arc::clone(ui));
        ui.post(move || {
            let carried_out = move || {
                // By a job after this one: what the window reported while it
                // came back onto the screen may still be on its way.
                let place = Arc::clone(&place);
                jobs.post(move || place.carried_out());
            };
            window.set_full_screen(on, Box::new(carried_out));
        });
    }

    /// The window was told. If it was asked to fill the screen again
    /// meanwhile, it still does.
    fn carried_out(&self) {
        let mut place = lock(&self.0);
        place.may_fill = place.asked_to_fill;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window that is told of full screen when the test says so.
    #[derive(Default)]
    struct LateWindow(Mutex<Option<Box<dyn Fn() + Send>>>);

    impl LateWindow {
        fn back_on_the_screen(&self) {
            let told = lock(&self.0).take().expect("a change waits");
            told();
        }
    }

    impl WindowControl for LateWindow {
        fn show(&self, _activate: bool) {}
        fn hide(&self) {}
        fn is_in_front(&self) -> bool {
            false
        }
        fn is_visible(&self) -> bool {
            false
        }
        fn on_screen(&self, _x: i32, _y: i32) -> bool {
            true
        }
        fn set_full_screen(&self, _full_screen: bool, carried_out: Box<dyn Fn() + Send>) {
            *lock(&self.0) = Some(carried_out);
        }
        fn quit(&self) {}
    }

    /// The place, its window, and a queue without a window, which runs a
    /// job where it is posted.
    fn stand() -> (Arc<WindowPlace>, Arc<LateWindow>, impl Fn(bool)) {
        let place = Arc::new(WindowPlace::default());
        place.moved(300, 200);
        place.resized(1440, 900);
        let window = Arc::new(LateWindow::default());
        let ui = Arc::new(UiQueue::default());
        let fill = {
            let place = Arc::clone(&place);
            let window: Arc<dyn WindowControl> = Arc::clone(&window) as _;
            move |on| place.set_full_screen(&window, &ui, on)
        };
        (place, window, fill)
    }

    fn position(place: &WindowPlace) -> Option<(i32, i32)> {
        place.to_store().and_then(|state| state.position)
    }

    /// The stream ends while the window is minimised: what the window
    /// reports as it comes back is still the screen's corner and size.
    #[test]
    fn the_place_of_a_window_that_leaves_full_screen_late_is_not_the_screens() {
        let (place, window, fill) = stand();
        let before = place.to_store();
        fill(true);
        window.back_on_the_screen();
        fill(false);
        place.moved(0, 0);
        place.resized(1920, 1080);
        assert_eq!(place.to_store(), before);

        window.back_on_the_screen();
        place.moved(10, 20);
        assert_eq!(position(&place), Some((10, 20)), "its own place again");
    }

    /// The end of one stream is carried out after the next one was asked to
    /// fill the screen.
    #[test]
    fn a_window_asked_to_fill_the_screen_again_keeps_its_place() {
        let (place, window, fill) = stand();
        fill(true);
        fill(false);
        let end_of_the_first = lock(&window.0).take().expect("a change waits");
        fill(true);
        end_of_the_first();
        place.moved(0, 0);
        assert_eq!(position(&place), Some((300, 200)));
    }
}
