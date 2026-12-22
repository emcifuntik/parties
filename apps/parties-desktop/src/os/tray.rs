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
//! menu never has to be told about the engine. The icon is drawn here, a
//! plain violet disc; the icon of the executable (`build.rs`) is another.

use std::cell::RefCell;
use std::sync::Arc;

use parties_l10n::Language;

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::l10n::msg;
use crate::services::{ServiceError, TrayEvent};

/// The side of the icon, in pixels.
const ICON_SIDE: u32 = 32;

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

/// The picture of the icon: a disc, as RGBA rows from the top.
#[must_use]
pub fn icon_pixels(side: u32) -> Vec<u8> {
    // A violet, opaque inside the disc.
    const COLOUR: [u8; 3] = [0x7C, 0x6C, 0xF0];
    let centre = (side as f32 - 1.0) / 2.0;
    let radius = side as f32 / 2.0 - 1.0;
    let mut pixels = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            let distance = ((x as f32 - centre).powi(2) + (y as f32 - centre).powi(2)).sqrt();
            // One pixel of soft edge.
            let cover = (radius + 0.5 - distance).clamp(0.0, 1.0);
            pixels.extend_from_slice(&COLOUR);
            pixels.push((cover * 255.0).round() as u8);
        }
    }
    pixels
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

    let icon = Icon::from_rgba(icon_pixels(ICON_SIDE), ICON_SIDE, ICON_SIDE)
        .map_err(ServiceError::failed)?;
    let tray = TrayIconBuilder::new()
        .with_tooltip(parties_ui::l10n::APP)
        .with_icon(icon)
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

    #[test]
    fn the_icon_is_a_disc_on_nothing() {
        let pixels = icon_pixels(ICON_SIDE);
        assert_eq!(pixels.len(), (ICON_SIDE * ICON_SIDE * 4) as usize);
        let alpha = |x: u32, y: u32| pixels[((y * ICON_SIDE + x) * 4 + 3) as usize];
        assert_eq!(alpha(0, 0), 0, "the corner is clear");
        assert_eq!(alpha(ICON_SIDE - 1, ICON_SIDE - 1), 0);
        assert_eq!(
            alpha(ICON_SIDE / 2, ICON_SIDE / 2),
            255,
            "the middle is solid"
        );
        // The picture is one the tray takes.
        assert!(Icon::from_rgba(pixels, ICON_SIDE, ICON_SIDE).is_ok());
    }
}
