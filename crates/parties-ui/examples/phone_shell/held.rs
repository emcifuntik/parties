//! How the example of the phone is held: what that makes of its window, and
//! of what the system covers of it.

use lurq::app::{
    Tree,
    window::{SafeAreaInsets, WindowHandle},
};

/// What the keyboard of such a phone covers of its window, from the lower
/// edge.
const KEYBOARD: f32 = 291.0;

/// How the phone is held.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pose {
    Upright,
    /// Upright, with the keyboard up.
    Writing,
    /// On its side.
    Turned,
}

/// The phone in the hand: its size and what the system covers, upright.
#[derive(Clone, Copy)]
pub struct Held {
    pub size: (f32, f32),
    pub safe_area: (f32, f32),
}

impl Held {
    pub fn safe_area(self) -> SafeAreaInsets {
        SafeAreaInsets {
            top: self.safe_area.0,
            bottom: self.safe_area.1,
            ..SafeAreaInsets::default()
        }
    }

    /// Whether the window stands as the phone does held upright: the system
    /// changes its size in its own time. It is asked of the page that fills
    /// it, as the handle of the window does not follow its size.
    pub fn is_upright(self, tree: &mut Tree) -> bool {
        let page = tree.get_element_by_id_mut("phone-front");
        let page = page.and_then(|page| page.bounds());
        page.is_some_and(|page| (page.width < page.height) == (self.size.0 < self.size.1))
    }

    /// Gives the window the size and the covered edges of `pose`.
    pub fn hold(self, tree: &Tree, window: &WindowHandle, pose: Pose) {
        let scale = tree.scale_factor();
        let (width, height) = (self.size.0 * scale, self.size.1 * scale);
        let upright = self.safe_area();
        let (size, safe_area) = match pose {
            Pose::Upright => ((width, height), upright),
            Pose::Writing => {
                let bottom = KEYBOARD.max(upright.bottom);
                let raised = SafeAreaInsets {
                    bottom,
                    keyboard: bottom - upright.bottom,
                    ..upright
                };
                ((width, height), raised)
            }
            Pose::Turned => {
                let on_its_side = SafeAreaInsets {
                    left: upright.top,
                    right: upright.top,
                    top: 0.0,
                    ..upright
                };
                ((height, width), on_its_side)
            }
        };
        window.resize(size.0 as u32, size.1 as u32);
        tree.window().set_safe_area(safe_area);
    }
}
