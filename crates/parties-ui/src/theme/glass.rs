//! The glass surfaces of the design: what they are made of, and how one is
//! turned into another.

use lurq::node::color::Color;

use super::{
    color::{over, rgba},
    tokens::{BLUR_GLASS, BLUR_ON_BACKDROP},
};

/// A drop shadow below a floating surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub color: Color,
    pub offset_y: f32,
    pub blur: f32,
}

/// A glass surface: a translucent fill under a faint vertical sheen, a border
/// that fades from top to bottom, and a blur of what is behind. What floats
/// over content throws a shadow; a panel, which lies beside others on the
/// backdrop, throws none.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    /// Fill with the sheen flattened into it, at the top edge.
    pub fill_top: Color,
    /// Fill with the sheen flattened into it, at the bottom edge.
    pub fill_bottom: Color,
    pub border_top: Color,
    pub border_bottom: Color,
    pub radius: f32,
    pub shadow: Option<Shadow>,
    /// Radius of the blur of what is behind the surface; 0 is no blur.
    pub backdrop_blur: f32,
}

impl Glass {
    pub(super) fn new(fill: u32, sheen: (u32, u32), border: (u32, u32), radius: f32) -> Self {
        Self {
            fill_top: over(rgba(sheen.0), rgba(fill)),
            fill_bottom: over(rgba(sheen.1), rgba(fill)),
            border_top: rgba(border.0),
            border_bottom: rgba(border.1),
            radius,
            shadow: None,
            backdrop_blur: BLUR_GLASS,
        }
    }

    /// This surface floating over content: with `shadow` below it.
    pub(super) const fn throwing(mut self, shadow: Shadow) -> Self {
        self.shadow = Some(shadow);
        self
    }

    /// This surface without its blur.
    pub(super) const fn unblurred(mut self) -> Self {
        self.backdrop_blur = 0.0;
        self
    }

    /// This surface as one that rests directly on the window backdrop: it
    /// blurs only if [`BLUR_ON_BACKDROP`] says so.
    pub(super) const fn resting_on_backdrop(self) -> Self {
        if BLUR_ON_BACKDROP {
            self
        } else {
            self.unblurred()
        }
    }

    /// This surface with nothing showing through it.
    pub fn opaque(mut self) -> Self {
        self.fill_top = opaque(self.fill_top);
        self.fill_bottom = opaque(self.fill_bottom);
        self
    }

    /// This surface as a solid one of the colour it has over black: what a
    /// panel looks like where the backdrop behind it is darkest.
    pub(super) fn solid(mut self) -> Self {
        let black = rgba(0x0000_00FF);
        self.fill_top = over(self.fill_top, black);
        self.fill_bottom = over(self.fill_bottom, black);
        self
    }
}

pub(super) fn opaque(color: Color) -> Color {
    Color::new(color.r(), color.g(), color.b(), 255)
}
