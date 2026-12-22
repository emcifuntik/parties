//! What can be shared on a Mac: the lists of the picker.

use objc2_core_foundation::CGRect;
use objc2_core_graphics::{
    CGDisplayBounds, CGDisplayCopyDisplayMode, CGDisplayMode, CGError, CGGetActiveDisplayList,
    CGMainDisplayID,
};

use super::Content;
use crate::source::SourceError;
use crate::source::targets::{
    ScreenInfo, ScreenTarget, WindowInfo, WindowTarget, arrange_screens, filter_windows,
};

/// The part of a display a window covers at least when it is a window in
/// full screen: beside a camera notch the system leaves it the rest.
const FULL_SCREEN: f64 = 0.9;

/// The displays and the windows that can be shared, the windows front to
/// back.
///
/// A window is offered when it is on the screen, or when it is in full
/// screen on a desktop of its own: a presentation is shared from there, and
/// nobody sees it and the picker at the same time. The others on other
/// desktops are not: the system does not tell them from the minimised and
/// the hidden ones, nor from those a program keeps for itself.
///
/// # Errors
///
/// [`SourceError::NotAllowed`] while the user does not let the program
/// record the screen, and why the system gave no list.
pub fn targets() -> Result<(Vec<ScreenTarget>, Vec<WindowTarget>), SourceError> {
    let content = Content::now()?;
    let main = CGMainDisplayID();
    let mut displays = Vec::new();
    let screens = content.displays().into_iter().map(|display| {
        // SAFETY: a getter without arguments.
        #[allow(unsafe_code)]
        let id = unsafe { display.displayID() };
        let bounds = CGDisplayBounds(id);
        displays.push(bounds);
        let (width, height) = pixels(id);
        ScreenInfo {
            id: u64::from(id),
            device: String::new(),
            x: bounds.origin.x as i32,
            y: bounds.origin.y as i32,
            width,
            height,
            primary: id == main,
        }
    });
    let screens = arrange_screens(screens);
    let windows = content.windows().into_iter().map(|window| {
        // SAFETY: getters without arguments.
        #[allow(unsafe_code)]
        let (id, title, layer, on_screen, frame, owner) = unsafe {
            (
                window.windowID(),
                window.title(),
                window.windowLayer(),
                window.isOnScreen(),
                window.frame(),
                window.owningApplication(),
            )
        };
        // SAFETY: getters without arguments.
        #[allow(unsafe_code)]
        let owner =
            owner.map(|owner| unsafe { (owner.applicationName().to_string(), owner.processID()) });
        WindowInfo {
            id: u64::from(id),
            title: title.map(|title| title.to_string()).unwrap_or_default(),
            process_id: owner
                .as_ref()
                .and_then(|(_, id)| u32::try_from(*id).ok())
                .unwrap_or_default(),
            process_name: owner.map(|(name, _)| name).filter(|name| !name.is_empty()),
            visible: on_screen || displays.iter().any(|display| fills(frame, *display)),
            cloaked: false,
            // The menu bar, the Dock and what floats over the windows are
            // on layers of their own.
            tool_window: layer != 0,
        }
    });
    let windows = filter_windows(windows, std::process::id());
    Ok((screens, windows))
}

/// The size of the picture of display `id`, in its own pixels. A size of
/// nothing for a display that is gone.
#[must_use]
pub fn pixels(id: u32) -> (u32, u32) {
    let mode = CGDisplayCopyDisplayMode(id);
    let side = |length: usize| u32::try_from(length).unwrap_or(u32::MAX);
    (
        side(CGDisplayMode::pixel_width(mode.as_deref())),
        side(CGDisplayMode::pixel_height(mode.as_deref())),
    )
}

/// The displays that are drawn on now.
pub(super) fn displays() -> Vec<u32> {
    let mut ids = [0_u32; 16];
    let mut count = 0_u32;
    // SAFETY: the places for the numbers and for their count are valid, and
    // the system writes no more numbers than it is told there is room for.
    #[allow(unsafe_code)]
    let error =
        unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &raw mut count) };
    if error == CGError::Success {
        ids[..(count as usize).min(ids.len())].to_vec()
    } else {
        Vec::new()
    }
}

/// Whether a window with `frame` is in full screen on `display`.
fn fills(frame: CGRect, display: CGRect) -> bool {
    (frame.size.width - display.size.width).abs() < 1.0
        && frame.size.height >= display.size.height * FULL_SCREEN
        && frame.size.height <= display.size.height + 1.0
        && (frame.origin.x - display.origin.x).abs() < 1.0
}

#[cfg(test)]
mod tests {
    use objc2_core_foundation::{CGPoint, CGSize};

    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(width, height))
    }

    #[test]
    fn a_window_in_full_screen_fills_its_display() {
        let laptop = rect(0.0, 0.0, 1470.0, 956.0);
        assert!(fills(laptop, laptop));
        assert!(fills(rect(0.0, 33.0, 1470.0, 923.0), laptop), "a notch");
        assert!(!fills(rect(0.0, 33.0, 1470.0, 800.0), laptop));
        assert!(!fills(rect(10.0, 33.0, 1400.0, 923.0), laptop));
        let beside = rect(1470.0, 0.0, 1470.0, 956.0);
        assert!(!fills(beside, laptop));
        assert!(fills(beside, beside));
    }
}
