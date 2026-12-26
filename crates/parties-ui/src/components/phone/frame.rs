//! The room the window of a phone has: what its edges take, and how the
//! parts share the rest.

use lurq::app::ctx::Ctx;

use crate::model::MAX_TOASTS;

/// Space between a part and the edge of the window.
pub(super) const MARGIN: f32 = 12.0;
/// Space between two parts under or beside each other.
pub(super) const GAP: f32 = 8.0;
/// Height of the voice strip and of the tabs.
pub(super) const BAR_HEIGHT: f32 = 60.0;
/// Side of a button that shows an icon, and the least of every target.
pub(super) const TARGET: f32 = 44.0;
/// The icon in it.
pub(super) const ICON: f32 = 20.0;

/// A page starts this far down where the system draws nothing at the top.
const TOP: f32 = 8.0;
/// Space between the end of the page and the keyboard under it.
const OVER_KEYBOARD: f32 = 8.0;
/// How far the bars may reach into the room the system asks for at the
/// lower edge.
const INTO_BOTTOM: f32 = 4.0;
/// Space between a button at the lower edge and what the system asks for.
const OVER_BOTTOM: f32 = 4.0;
/// A window lower than this is one turned sideways.
const LOW: f32 = 480.0;
/// In one lower than this a message being written leaves less room to the
/// others, and so do the names of a mention and the space over a first title.
const TIGHT: f32 = 700.0;
/// A row of bars narrower than this gives the one beside the tabs more than
/// half: what it says needs that, and the tabs do not.
const HALVES: f32 = 600.0;
const BESIDE_TABS: f32 = 1.25;
/// The most notices a low window draws at once.
const NOTICES_LOW: usize = 1;

/// The window, less what the device and the system cover of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Frame {
    pub(super) width: f32,
    pub(super) height: f32,
    /// What the device takes at the top.
    pub(super) covered_top: f32,
    /// Where a page starts.
    pub(super) top: f32,
    /// What the device takes at the sides.
    pub(super) left: f32,
    pub(super) right: f32,
    /// What the system asks for at the lower edge, the keyboard included.
    pub(super) bottom: f32,
    pub(super) keyboard_up: bool,
    /// Turned sideways: what stood under each other stands side by side.
    pub(super) low: bool,
}

impl Frame {
    /// The frame of the window of `ctx`, which renders again when it
    /// changes.
    pub(super) fn of(ctx: &mut Ctx) -> Self {
        let window = ctx.window();
        let (width, height) = (window.logical_width(), window.logical_height());
        let safe = window.info().safe_area;
        Self {
            width,
            height,
            covered_top: safe.top,
            top: if safe.top > 0.0 { safe.top } else { TOP },
            left: safe.left,
            right: safe.right,
            bottom: safe.bottom,
            keyboard_up: safe.keyboard > 0.0,
            low: height < LOW,
        }
    }

    /// The space under the tabs.
    pub(super) fn under_bars(&self) -> f32 {
        (self.bottom - INTO_BOTTOM).max(MARGIN)
    }

    /// Width of the bars at the lower edge.
    pub(super) fn bars(&self) -> f32 {
        self.width - self.left - self.right - 2.0 * MARGIN
    }

    /// How much of the bars in a low window the strip or the controls take, the
    /// tabs taking one part.
    pub(super) fn beside_tabs(&self) -> f32 {
        if self.bars() < HALVES {
            BESIDE_TABS
        } else {
            1.0
        }
    }

    /// The space the page leaves at the lower edge of what it is given:
    /// with the keyboard up nothing but it is under the page.
    pub(super) fn under_page(&self) -> f32 {
        if self.keyboard_up {
            self.bottom + OVER_KEYBOARD
        } else {
            0.0
        }
    }

    /// The space under the buttons of a page that has the whole window. They
    /// stay over the keyboard.
    pub(super) fn under_foot(&self) -> f32 {
        if self.keyboard_up {
            self.under_page()
        } else {
            (self.bottom + OVER_BOTTOM).max(MARGIN)
        }
    }

    /// Whether what is high has to give some of its room away.
    pub(super) const fn is_tight(&self) -> bool {
        self.height < TIGHT
    }

    /// Space left over the highest sheet.
    pub(super) const OVER_SHEET: f32 = 8.0;

    /// The room the content of a sheet has at most, clear of what the system
    /// covers at both ends.
    pub(super) fn sheet(&self) -> f32 {
        (self.height - self.covered_top - Self::OVER_SHEET - self.bottom).max(0.0)
    }

    /// Height of the head of a page.
    pub(super) const fn head(&self) -> f32 {
        if self.low { 48.0 } else { 60.0 }
    }

    /// The lines a message being written grows to before it scrolls.
    pub(super) const fn lines_to_write(&self) -> usize {
        if self.low {
            2
        } else if self.is_tight() {
            4
        } else {
            6
        }
    }

    /// The most names of a mention seen at once.
    pub(super) const fn names_seen(&self) -> usize {
        if self.is_tight() { 2 } else { 4 }
    }

    /// The most notices drawn at once.
    pub(super) const fn notices(&self) -> usize {
        if self.low { NOTICES_LOW } else { MAX_TOASTS }
    }
}
