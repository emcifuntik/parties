//! The menu bar of the application on macOS. No other system draws it.

use lurq::app::{
    App,
    events::EditCommand,
    menu::{ApplicationMenu, Menu, MenuBar, MenuItem},
};

use super::Host;
use crate::l10n;

/// Gives the application its name in the menu bar of macOS, and "Quit"
/// there its meaning: the application ends, where a close of its window may
/// only hide it.
pub(super) fn name_the_menu(app: &App, host: Host) {
    let menu = ApplicationMenu {
        name: l10n::APP.into(),
        ..ApplicationMenu::default()
    };
    let quit = menu.quit.id.clone();
    app.set_menu_bar(MenuBar {
        application: menu,
        menus: vec![edit_menu()],
    });
    app.menu_controller().on_activate(move |item| {
        if *item == *quit {
            host.close();
        }
    });
}

/// The Edit menu of the toolkit, with no key beside "Paste". macOS gives a
/// key that stands in the menu bar to the menu and to nothing else, and the
/// menu pastes into what has the keyboard only. Without it Cmd+V reaches
/// the window as Ctrl+V does elsewhere: the same paste into a field, and a
/// picture is pasted into the chat although no field has the keyboard.
fn edit_menu() -> Menu {
    let mut menu = Menu::edit();
    for item in &mut menu.items {
        if let MenuItem::Item(action) = item
            && action.edit_command() == Some(EditCommand::Paste)
        {
            action.accelerator = None;
        }
    }
    menu
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_edit_menu_has_every_command_and_leaves_the_key_of_paste_to_the_window() {
        let menu = edit_menu();
        // The toolkit adds an Edit menu of its own to a bar without one.
        assert!(menu.has_edit_items());
        let keys: Vec<(EditCommand, bool)> = menu
            .items
            .iter()
            .filter_map(|item| match item {
                MenuItem::Item(action) => {
                    Some((action.edit_command()?, action.accelerator.is_some()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            keys,
            [
                (EditCommand::Undo, true),
                (EditCommand::Redo, true),
                (EditCommand::Cut, true),
                (EditCommand::Copy, true),
                (EditCommand::Paste, false),
                (EditCommand::SelectAll, true),
            ]
        );
    }
}
