//! The switch of the crash reports on the App and notifications page.

mod common;

use common::Harness;
use parties_ui::fixtures::{self, Pictures};
use parties_ui::model::{AppSwitch, SettingsPage};

/// The page of a client that has somebody to send reports to, or nobody.
fn page(reports_crashes: bool) -> Harness {
    let page = SettingsPage::AppAndNotifications;
    let mut state = fixtures::glass_settings(&Pictures::none(), page);
    state.app.reports_crashes = reports_crashes;
    Harness::with(state)
}

#[test]
fn the_switch_says_what_is_sent_and_what_never_is() {
    let mut shell = page(true);
    assert!(shell.has_class("app-crash-reports", "on"));
    let hint = AppSwitch::CrashReports.hint();
    for said in [
        "version",
        "system",
        "graphics card",
        "Never messages, names or addresses",
    ] {
        assert!(hint.contains(said), "{hint}");
    }
    // The sentence is longer than the card is wide: it wraps, the setting
    // grows with it, and the ones under it make room.
    let (_, y, _, height) = shell.bounds("app-crash-reports");
    assert!(height > 50.0, "{height}");
    let (_, logs, _, _) = shell.bounds("app-open-logs");
    assert!(logs > y + height);
    let (_, card_y, _, card_height) = shell.bounds("settings-diagnostics");
    let (_, build_y, _, build_height) = shell.bounds("app-build");
    assert!(build_y + build_height < card_y + card_height);

    shell.click("app-crash-reports");
    assert!(!shell.has_class("app-crash-reports", "on"));
    assert!(!shell.model.app().is_on(AppSwitch::CrashReports));
}

#[test]
fn a_client_that_sends_none_has_no_switch() {
    let mut shell = page(false);
    assert!(shell.exists("app-open-logs"));
    assert!(!shell.exists("app-crash-reports"));
}
