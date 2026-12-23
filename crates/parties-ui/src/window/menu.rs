//! The menu of the application, which macOS alone shows.

use lurq::app::{
    App,
    menu::{ApplicationMenu, MenuBar},
};

use super::Host;
use crate::l10n;

/// Gives the application its name in the menu bar of macOS, and "Quit"
/// there its meaning: the application ends, where a close of its window may
/// only hide it. No other system draws this menu.
pub(super) fn name_the_menu(app: &App, host: Host) {
    let menu = ApplicationMenu {
        name: l10n::APP.into(),
        ..ApplicationMenu::default()
    };
    let quit = menu.quit.id.clone();
    app.set_menu_bar(MenuBar {
        application: menu,
        menus: Vec::new(),
    });
    app.menu_controller().on_activate(move |item| {
        if *item == *quit {
            host.close();
        }
    });
}
