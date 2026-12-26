//! Which application the main window has, that of a desktop or that of a
//! phone ([`Form`]), and what follows from it.

use lurq::{
    app::{
        App,
        ctx::Ctx,
        events::{HistoryEvent, NavigationSource},
        winit_shell::WinitWindow,
    },
    components::Stack,
    node::Element,
};

use super::OnBack;
use crate::{
    PhoneShell, ShellModel,
    components::surface::FILL,
    l10n, theme,
    theme::metrics::{WINDOW_HEIGHT, WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH, WINDOW_WIDTH},
};

/// The size the phone is drawn at, upright, in logical pixels.
const PHONE_SIZE: (u32, u32) = (390, 844);

/// The form of the device the main window is made for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Form {
    /// [`Shell`](crate::Shell), and a window of its own for a stream that
    /// is popped out.
    #[default]
    Desktop,
    /// [`PhoneShell`]: one page at a time, texts at the sizes of a phone,
    /// and one window whatever happens.
    Phone,
}

/// A lurq app with the Parties fonts and typography roles installed.
pub fn app() -> App {
    let mut app = App::new();
    theme::install(&mut app);
    app
}

/// Applies the main window's settings: title, the design's size, the
/// smallest size the three-panel layout supports, and no system frame (the
/// shell draws the title bar and asks the system for rounded corners).
pub fn frameless(window: WinitWindow) -> WinitWindow {
    window
        .with_title(l10n::APP)
        .with_size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .with_min_size(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT)
        .with_decorations(false)
        .with_rounded_corners(true)
}

impl Form {
    /// An application with the fonts and the typography of the form.
    pub(super) fn app(self) -> App {
        match self {
            Self::Desktop => app(),
            Self::Phone => {
                let mut app = App::new();
                theme::install_for_phone(&mut app);
                app
            }
        }
    }

    /// The size the window has when nobody says another. On a phone the window
    /// is the screen, and this is the size until it is known.
    pub(super) const fn size(self) -> (u32, u32) {
        match self {
            Self::Desktop => (WINDOW_WIDTH, WINDOW_HEIGHT),
            Self::Phone => PHONE_SIZE,
        }
    }

    /// Applies what the form asks of the system's window.
    pub(super) fn framed(self, window: WinitWindow) -> WinitWindow {
        match self {
            Self::Desktop => frameless(window),
            Self::Phone => {
                let window = window.with_title(l10n::APP).with_decorations(false);
                // A phone's window is its screen, and iOS would take a
                // smaller size at its word.
                if cfg!(any(target_os = "ios", target_os = "android")) {
                    window
                } else {
                    window.with_size(PHONE_SIZE.0, PHONE_SIZE.1)
                }
            }
        }
    }
}

/// The phone, and around it what hears of a way back it has no use for.
pub(super) fn phone(ctx: &mut Ctx, model: ShellModel, on_back: Option<OnBack>) -> Element {
    let phone = ctx.mount::<PhoneShell>(model);
    let Some(on_back) = on_back else {
        return phone;
    };
    Stack::new()
        .size(FILL, FILL)
        .on_history_back(move |event: HistoryEvent| {
            // A finger from the edge is a way back between pages only.
            if event.source() == NavigationSource::Key {
                on_back();
            } else {
                event.pass_on();
            }
        })
        .child(phone)
        .into()
}
