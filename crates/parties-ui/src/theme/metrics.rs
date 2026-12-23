//! Sizes of the window frame, in logical pixels. Sizes that belong to one
//! component (a row height, an icon size) stay next to that component.

/// The size the design is drawn at.
pub const WINDOW_WIDTH: u32 = 1440;
pub const WINDOW_HEIGHT: u32 = 900;
/// The smallest window the three-panel layout is meant for
/// (docs/design/README.md, "Smaller windows": below this the layout changes).
pub const WINDOW_MIN_WIDTH: u32 = 1020;
pub const WINDOW_MIN_HEIGHT: u32 = 640;

/// The width of the window from which a page puts two cards, or the two
/// halves of a card, side by side. Below it they stand under each other
/// and each takes the width of the page: at the smallest window that is
/// more than one of two columns has at the size the design is drawn at,
/// so what is drawn for a column there holds at every width.
pub const TWO_COLUMNS_FROM: f32 = 1360.0;
/// The widest a page of Settings or of the settings of a party is. In a
/// wider window the page keeps this width beside its navigation: a row
/// with its name at one end and its switch at the other is read as one
/// thing only while the two are in one glance.
pub const PAGE_MOST: f32 = 1720.0;
/// The least space between a dialog and the edge of the window. A dialog
/// that would need more than the window less this scrolls inside itself.
pub const DIALOG_MARGIN: f32 = 16.0;

/// How much room the window gives what is in it. It travels with the
/// tokens, so that every view can lay itself out by it and is rendered
/// again when the window crosses one of the widths that matter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fit {
    /// The window is narrower than [`TWO_COLUMNS_FROM`]: what would stand
    /// side by side stands under each other.
    pub narrow: bool,
    /// The window is at least as wide as the design is drawn: a table
    /// keeps all its columns with a panel standing beside it.
    pub roomy: bool,
}

impl Fit {
    /// The room of a window of the size the design is drawn at.
    pub const DESIGN: Self = Self {
        narrow: false,
        roomy: true,
    };

    /// The room of a window `width` logical pixels wide.
    #[must_use]
    pub fn of_width(width: f32) -> Self {
        Self {
            narrow: width < TWO_COLUMNS_FROM,
            roomy: width >= WINDOW_WIDTH as f32,
        }
    }
}

/// Height of the custom title bar.
pub const TITLE_BAR_HEIGHT: f32 = 52.0;
/// Whether the buttons of a window are at the left end of its title bar,
/// close first, as macOS has them.
pub const WINDOW_BUTTONS_LEFT: bool = crate::ON_A_MAC;
/// Space between the window edge and the panels, and between panels.
pub const PANEL_GAP: f32 = 12.0;
/// Width of the left panel and of the members panel.
pub const SIDE_PANEL_WIDTH: f32 = 264.0;
/// Padding inside a side panel.
pub const PANEL_PADDING: f32 = 8.0;
/// Width of a block that spans a side panel.
pub const SIDE_BLOCK_WIDTH: f32 = SIDE_PANEL_WIDTH - 2.0 * PANEL_PADDING;
/// Thickness of the invisible resize zones along the window edge.
pub const RESIZE_ZONE: f32 = 6.0;

/// The space under a notice in the column of notices.
pub const TOAST_GAP: f32 = 8.0;
/// The heights a notice has: of one, two and three lines, and the banner
/// of a reconnect. The column and the motion of a notice
/// ([`NoticeLines`](super::motion::NoticeLines)) both go by them.
pub const TOAST_HEIGHTS: [f32; 4] = [44.0, 62.0, 80.0, 56.0];

/// The size of the panel beside the side panel (the chat, the room, a
/// page) in a window of `window` logical pixels, with the members panel
/// beside it or without. What lies over that panel (a diagnostics card, a
/// drawer) is given this to fit itself in.
pub fn main_panel(window: (f32, f32), members: bool) -> (f32, f32) {
    let beside = if members {
        SIDE_PANEL_WIDTH + PANEL_GAP
    } else {
        0.0
    };
    (
        (window.0 - 3.0 * PANEL_GAP - SIDE_PANEL_WIDTH - beside).max(0.0),
        (window.1 - TITLE_BAR_HEIGHT - PANEL_GAP).max(0.0),
    )
}

/// The heights of the rows that give their place back as they leave a
/// list ([`super::motion::ListRow`], in its order): a member under the
/// voice room the user is in, where the rows touch; a member under
/// another room, with the 2 px that part the rows of the panel; a row of
/// the members panel with the same 2 px.
pub const LIST_ROW_SLOTS: [f32; 3] = [28.0, 30.0, 46.0];
