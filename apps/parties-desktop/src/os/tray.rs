//! The tray icon and its menu.
//!
//! The icon belongs to the thread that made it, and that thread must run
//! the window's event loop: `main` makes it right before the window, and
//! on macOS once the loop runs, because the menu bar takes no icon before.
//! What the user does with it comes back as a [`TrayEvent`], on that
//! thread.
//!
//! | The user | The event |
//! |---|---|
//! | Clicks the icon | [`TrayEvent::Open`] |
//! | "Open Parties" | [`TrayEvent::Open`] |
//! | "Mute or unmute" | [`TrayEvent::ToggleMute`] |
//! | "Deafen or undeafen" | [`TrayEvent::ToggleDeafen`] |
//! | "Quit" | [`TrayEvent::Quit`] |
//!
//! The entries say what they do, not what state the user is in, so the
//! menu never has to be told about the engine. Nor does the icon: it is the
//! mark of the title bar, as in the icon of the executable (`build.rs`).
//! `packaging/icons/make.py` makes its pictures, as plain pixels.

use std::cell::RefCell;
use std::sync::Arc;

use parties_l10n::Language;

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::l10n::msg;
use crate::services::{ServiceError, TrayEvent};

/// The side of a picture in pixels, and its RGBA rows from the top.
pub type Picture = (u32, &'static [u8]);

/// The icon at every size the tray of Windows has from 100 to 300 %, the
/// smallest first.
const PICTURES: [Picture; 8] = [
    (16, include_bytes!("../../res/tray/16.rgba")),
    (20, include_bytes!("../../res/tray/20.rgba")),
    (24, include_bytes!("../../res/tray/24.rgba")),
    (28, include_bytes!("../../res/tray/28.rgba")),
    (32, include_bytes!("../../res/tray/32.rgba")),
    (36, include_bytes!("../../res/tray/36.rgba")),
    (40, include_bytes!("../../res/tray/40.rgba")),
    (48, include_bytes!("../../res/tray/48.rgba")),
];

/// The mark alone, for the menu bar of macOS: 18 points at two pixels to
/// the point. The system takes the shape and gives it the colour of the bar.
const MENU_BAR: Picture = (36, include_bytes!("../../res/tray/menu-bar.rgba"));

/// The side of the icon where the system does not say which it wants.
const USUAL_SIDE: u32 = 32;

/// The ids of the entries of the menu.
const OPEN: &str = "parties-open";
const MUTE: &str = "parties-mute";
const DEAFEN: &str = "parties-deafen";
const QUIT: &str = "parties-quit";

/// Where the events of the tray go. Called on the thread of the icon.
pub type OnTray = Arc<dyn Fn(TrayEvent) + Send + Sync>;

/// The tray icon. Dropping it removes the icon.
struct Tray {
    _icon: TrayIcon,
    /// The entries of the menu, in the order of [`entries`].
    items: [MenuItem; 4],
    /// The language the entries are written in.
    language: Language,
}

thread_local! {
    /// The icon of this process, on the thread that made it: the menu of a
    /// tray belongs to its thread, and so does every change of it.
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

/// The entries of the menu: the id of each and its text.
fn entries() -> [(&'static str, &'static str); 4] {
    [
        (OPEN, msg::tray_open()),
        (MUTE, msg::tray_mute()),
        (DEAFEN, msg::tray_deafen()),
        (QUIT, msg::tray_quit()),
    ]
}

/// The event of an entry of the menu, by its id.
#[must_use]
pub fn event_of(id: &str) -> Option<TrayEvent> {
    match id {
        OPEN => Some(TrayEvent::Open),
        MUTE => Some(TrayEvent::ToggleMute),
        DEAFEN => Some(TrayEvent::ToggleDeafen),
        QUIT => Some(TrayEvent::Quit),
        _ => None,
    }
}

/// The picture for an icon of `side` pixels, with its own side: the one of
/// that size, or the next larger one, which the system then makes smaller.
/// Above the largest it is the largest, which the system stretches.
#[must_use]
pub fn picture(side: u32) -> Picture {
    let [.., largest] = PICTURES;
    PICTURES
        .into_iter()
        .find(|(own, _)| *own >= side)
        .unwrap_or(largest)
}

/// The side the system draws the icon with, in pixels.
#[cfg(windows)]
fn side_in_use() -> u32 {
    super::windows::win32::taskbar::icon_side().unwrap_or(USUAL_SIDE)
}

/// The side the system draws the icon with, in pixels.
#[cfg(not(windows))]
const fn side_in_use() -> u32 {
    USUAL_SIDE
}

/// Puts the icon into the tray. Must be called on the thread that will
/// run the window's event loop, which is also the one that calls
/// [`follow_language`] and [`remove`]. There is one tray per process: the
/// events of a second one would go to the first one's `on`.
///
/// # Errors
///
/// What the system reports; the client then runs without a tray, and a
/// close of its window quits.
pub fn create(on: OnTray) -> Result<(), ServiceError> {
    let language = parties_l10n::language();
    let items = entries().map(|(id, text)| MenuItem::with_id(id, text, true, None));
    let menu = Menu::new();
    let [open, mute, deafen, quit] = &items;
    menu.append(open)
        .and_then(|()| menu.append(&PredefinedMenuItem::separator()))
        .and_then(|()| menu.append(mute))
        .and_then(|()| menu.append(deafen))
        .and_then(|()| menu.append(&PredefinedMenuItem::separator()))
        .and_then(|()| menu.append(quit))
        .map_err(ServiceError::failed)?;

    MenuEvent::set_event_handler(Some({
        let on = Arc::clone(&on);
        move |event: MenuEvent| {
            if let Some(event) = event_of(&event.id.0) {
                on(event);
            }
        }
    }));
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        {
            on(TrayEvent::Open);
        }
    }));

    let in_menu_bar = cfg!(target_os = "macos");
    let (side, pixels) = if in_menu_bar {
        MENU_BAR
    } else {
        picture(side_in_use())
    };
    let icon = Icon::from_rgba(pixels.to_vec(), side, side).map_err(ServiceError::failed)?;
    let tray = TrayIconBuilder::new()
        .with_tooltip(parties_ui::l10n::APP)
        .with_icon(icon)
        .with_icon_as_template(in_menu_bar)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()
        .map_err(ServiceError::failed)?;
    TRAY.set(Some(Tray {
        _icon: tray,
        items,
        language,
    }));
    Ok(())
}

/// Writes the menu in the language in use, if it is in another.
pub fn follow_language() {
    TRAY.with_borrow_mut(|tray| {
        let language = parties_l10n::language();
        let Some(tray) = tray.as_mut().filter(|tray| tray.language != language) else {
            return;
        };
        for (item, (_, text)) in tray.items.iter().zip(entries()) {
            item.set_text(text);
        }
        tray.language = language;
    });
}

/// Takes the icon out of the tray.
pub fn remove() {
    TRAY.set(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_entry_of_the_menu_has_its_event() {
        assert_eq!(event_of(OPEN), Some(TrayEvent::Open));
        assert_eq!(event_of(MUTE), Some(TrayEvent::ToggleMute));
        assert_eq!(event_of(DEAFEN), Some(TrayEvent::ToggleDeafen));
        assert_eq!(event_of(QUIT), Some(TrayEvent::Quit));
        for (id, text) in entries() {
            assert!(event_of(id).is_some() && !text.is_empty(), "{id}");
        }
        assert_eq!(event_of("something-else"), None);
        assert_eq!(event_of(""), None);
    }

    /// A picture is one the tray takes, with corners that are clear.
    fn check((side, pixels): Picture) {
        assert_eq!(pixels.len(), (side * side * 4) as usize, "{side}");
        let last = pixels.len() - 1;
        for corner in [3, side as usize * 4 - 1, last - side as usize * 4 + 4, last] {
            assert_eq!(pixels[corner], 0, "{side}: the corners are clear");
        }
        assert!(Icon::from_rgba(pixels.to_vec(), side, side).is_ok());
    }

    #[test]
    fn the_icon_is_the_mark_on_its_square() {
        for (side, pixels) in PICTURES {
            check((side, pixels));
            let has = |colour: [u8; 4]| pixels.chunks_exact(4).any(|pixel| pixel == colour);
            assert!(has([0x8F, 0xDC, 0xFF, 0xFF]), "{side}: the square");
            assert!(has([0x0A, 0x0A, 0x0C, 0xFF]), "{side}: the mark");
        }
    }

    #[test]
    fn the_menu_bar_gets_the_mark_in_one_colour() {
        check(MENU_BAR);
        let (_, pixels) = MENU_BAR;
        assert!(pixels.chunks_exact(4).all(|pixel| pixel[..3] == [0; 3]));
        assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] == 0xFF));
    }

    #[test]
    fn every_scaling_gets_a_picture_that_is_large_enough() {
        for (wanted, given) in [(0, 16), (16, 16), (20, 20), (24, 24), (32, 32), (33, 36)] {
            assert_eq!(picture(wanted).0, given, "{wanted}");
        }
        assert_eq!(picture(64).0, 48, "the largest there is");
    }
}
