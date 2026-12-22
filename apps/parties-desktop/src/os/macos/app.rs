//! The application among the others on the screen.
//!
//! AppKit belongs to the main thread, which runs the window: what is asked
//! of it from another thread is not done, and says so with its answer.

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSEventType};
use objc2_core_graphics::{
    CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMode, CGMainDisplayID,
};
use objc2_foundation::{NSBundle, NSLocale, NSProcessInfo};

use super::native;
use crate::services::{LinkHandler, ServiceError};

/// Whether this client runs as a bundle, with an identifier the system
/// knows it by.
#[must_use]
pub fn is_bundled() -> bool {
    NSBundle::mainBundle().bundleIdentifier().is_some()
}

/// Brings the client in front of the other applications. The system may
/// refuse: since macOS 14 the application in front has a say. On the main
/// thread.
#[expect(
    deprecated,
    reason = "its successor is not there before macOS 14; from then on this one is the same"
)]
pub fn bring_to_front() {
    if let Some(main) = MainThreadMarker::new() {
        NSApplication::sharedApplication(main).activateIgnoringOtherApps(true);
    }
}

/// How long ago what the user did may lie for a close to be of their hand.
const BY_HAND_WITHIN_SECONDS: f64 = 1.0;

/// Whether the close of the window that is asked for right now is one of
/// the user at the window: a click of its red light. "Quit" in the Dock and
/// the end of the session reach the client as the same request, and mean
/// the whole client. On the main thread; `true` elsewhere.
#[must_use]
pub fn closed_by_hand() -> bool {
    let Some(main) = MainThreadMarker::new() else {
        return true;
    };
    let Some(event) = NSApplication::sharedApplication(main).currentEvent() else {
        return false;
    };
    let age = NSProcessInfo::processInfo().systemUptime() - event.timestamp();
    is_by_hand(event.r#type(), age)
}

/// Whether the last event of the application, `age` seconds old, is what
/// closes a window: the mouse or a key.
fn is_by_hand(kind: NSEventType, age: f64) -> bool {
    let of_the_user = [
        NSEventType::LeftMouseDown,
        NSEventType::LeftMouseUp,
        NSEventType::KeyDown,
        NSEventType::KeyUp,
    ];
    of_the_user.contains(&kind) && age <= BY_HAND_WITHIN_SECONDS
}

/// The languages the user set in the system, as tags, best first.
#[must_use]
pub fn preferred_languages() -> Vec<String> {
    NSLocale::preferredLanguages()
        .iter()
        .map(|language| language.to_string())
        .collect()
}

/// A screen: where it is among the others, in the points the system lays
/// them out in, and how many pixels make a point.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Screen {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    scale: f64,
}

impl Screen {
    /// Whether a point, in pixels of this screen, is on it. A window keeps
    /// its place in pixels, which are its place in points times the scale
    /// of the screen it was on.
    fn has(&self, x: i32, y: i32) -> bool {
        let (x, y) = (f64::from(x) / self.scale, f64::from(y) / self.scale);
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }
}

/// Whether a place the window had, in pixels, is on a screen that is there
/// now. From any thread.
#[must_use]
pub fn point_on_screen(x: i32, y: i32) -> bool {
    screens().iter().any(|screen| screen.has(x, y))
}

/// The screens that are in use.
fn screens() -> Vec<Screen> {
    let mut displays = native::active_displays();
    if displays.is_empty() {
        displays.push(CGMainDisplayID());
    }
    displays
        .into_iter()
        .map(|display| {
            let bounds = CGDisplayBounds(display);
            let mode = CGDisplayCopyDisplayMode(display);
            let points = CGDisplayMode::width(mode.as_deref()).max(1);
            let pixels = CGDisplayMode::pixel_width(mode.as_deref()).max(points);
            Screen {
                x: bounds.origin.x,
                y: bounds.origin.y,
                width: bounds.size.width,
                height: bounds.size.height,
                scale: pixels as f64 / points as f64,
            }
        })
        .collect()
}

/// The links of `parties://`. The `Info.plist` of the bundle names the
/// scheme, and the system learns of it when it first sees the bundle: there
/// is nothing to register. A link comes as an event of the application
/// (`parties_ui::window::StartOptions::on_link`), not as an argument.
#[derive(Clone, Copy, Debug, Default)]
pub struct BundleLinks;

impl LinkHandler for BundleLinks {
    fn register(&self) -> Result<(), ServiceError> {
        if is_bundled() {
            Ok(())
        } else {
            Err(ServiceError::Unsupported)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_found_on_the_screen_it_was_on() {
        // A laptop's own screen, and one without small pixels to its left.
        let own = Screen {
            x: 0.0,
            y: 0.0,
            width: 1512.0,
            height: 982.0,
            scale: 2.0,
        };
        let left = Screen {
            x: -1920.0,
            y: -98.0,
            width: 1920.0,
            height: 1080.0,
            scale: 1.0,
        };
        assert!(own.has(0, 0) && own.has(3023, 1963));
        assert!(!own.has(3024, 0) && !own.has(0, 1964) && !own.has(-1, 0));
        assert!(left.has(-1920, -98) && left.has(-1, 981));
        assert!(!left.has(0, 0) && !left.has(-1921, 0));
    }

    #[test]
    fn only_a_fresh_click_or_key_closes_by_hand() {
        assert!(is_by_hand(NSEventType::LeftMouseUp, 0.01));
        assert!(is_by_hand(NSEventType::KeyDown, 0.2));
        // A click long ago, and then "Quit" in the Dock.
        assert!(!is_by_hand(NSEventType::LeftMouseUp, 5.0));
        assert!(!is_by_hand(NSEventType::AppKitDefined, 0.0));
        assert!(!is_by_hand(NSEventType::MouseMoved, 0.0));
    }

    #[test]
    fn a_test_is_no_bundle_and_registers_nothing() {
        assert!(!is_bundled());
        assert_eq!(BundleLinks.register(), Err(ServiceError::Unsupported));
    }

    #[test]
    fn the_languages_are_tags() {
        for tag in preferred_languages() {
            assert!(!tag.is_empty() && !tag.contains(' '), "{tag}");
        }
    }
}
