//! The language of the interface is chosen in Settings and changes while
//! the program runs. The second language is the made-up one of
//! `parties_l10n::pseudo`, which only a test offers.
//!
//! The language is one of the whole program, so this file has one test.

#![cfg(feature = "live")]

mod live_support;

use live_support::Live;
use lurq::app::{App, Tree};
use parties_l10n::{Language, pseudo};
use parties_ui::model::{ListField, SettingsPage, View};
use parties_ui::{Command, Shell, theme};

#[tokio::test]
async fn the_interface_changes_its_language_while_it_runs() {
    pseudo::offer();
    let live = Live::start().await;
    // The system asks for nothing the program has.
    assert_eq!(parties_l10n::language(), Language::ENGLISH);

    let mut app = App::new();
    theme::install(&mut app);
    let mut tree = Tree::new();
    theme::motion::install(&mut tree);
    app.theme().set_reduced_motion(Some(true));
    tree.resize(1440, 900);
    tree.mount_root::<Shell>(&mut app, live.model.clone());
    let mut title = move || {
        tree.pass_headless(&mut app);
        let title = tree
            .get_element_by_id("settings-title")
            .expect("the settings are open");
        title.text_content().unwrap_or_default().to_owned()
    };

    live.dispatch(Command::ShowView(View::Settings));
    live.dispatch(Command::ShowSettingsPage(SettingsPage::AppAndNotifications));
    assert_eq!(title(), "App and notifications");

    // With two languages there is a choice: that of the system, and each
    // language under the name it gives itself.
    let field = live.state().app.language;
    assert_eq!(field.as_deref(), Some("Same as the system"));
    live.dispatch(Command::OpenList(ListField::Language));
    let list = live.state().open_list.expect("the list is open");
    assert_eq!(list.options.len(), 3);
    assert_eq!(list.options[1].label, "English");
    assert!(list.options[0].selected);

    live.dispatch(Command::ChooseListOption(2));
    live.settled().await;
    assert_eq!(parties_l10n::language(), Language::PSEUDO);
    let foreign = title();
    assert!(foreign.starts_with(pseudo::MARKS.0), "{foreign}");
    assert_eq!(pseudo::outside(&foreign), "");
    // It is on record for the next start.
    let kept = live.store(|store| store.settings()).await;
    assert_eq!(
        kept.expect("the settings").app.language.as_deref(),
        Some("qps")
    );

    live.dispatch(Command::OpenList(ListField::Language));
    live.dispatch(Command::ChooseListOption(1));
    live.settled().await;
    assert_eq!(title(), "App and notifications");
    live.core.stop().await;
}
