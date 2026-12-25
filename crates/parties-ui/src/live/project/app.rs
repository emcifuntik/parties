//! The App and notifications page.

use parties_store::settings as stored;

use super::super::lists;
use super::super::view::ViewState;
use super::updates;
use crate::l10n;
use crate::model::{AppSettings, AppSwitch};

/// Where the client database keeps a switch of the page: read here, written
/// where the command of the switch is carried out.
pub(in crate::live) fn stored_switch(
    app: &mut stored::AppSettings,
    switch: AppSwitch,
) -> &mut bool {
    match switch {
        AppSwitch::SoundMentions => &mut app.sound_mentions,
        AppSwitch::SoundRoom => &mut app.sound_room,
        AppSwitch::SoundStreams => &mut app.sound_streams,
        AppSwitch::NoticeMentions => &mut app.notice_mentions,
        AppSwitch::NoticeRoom => &mut app.notice_room,
        AppSwitch::NoticeStreams => &mut app.notice_streams,
        AppSwitch::NoticeOwnStream => &mut app.notice_own_stream,
        AppSwitch::StartWithSystem => &mut app.start_with_system,
        AppSwitch::StartMinimised => &mut app.start_minimised,
        AppSwitch::CloseToTray => &mut app.close_to_tray,
        AppSwitch::DiagnosticsOverlay => &mut app.diagnostics_overlay,
        AppSwitch::CrashReports => &mut app.crash_reports,
    }
}

/// What the page shows.
pub(super) fn app_settings(settings: &stored::Settings, view: &ViewState) -> AppSettings {
    let mut app = settings.app.clone();
    let version = env!("CARGO_PKG_VERSION");
    AppSettings {
        switches: AppSwitch::ALL
            .into_iter()
            .filter(|switch| *stored_switch(&mut app, *switch))
            .collect(),
        language: (l10n::languages().len() > 1)
            .then(|| lists::language_label(app.language.as_deref())),
        notification_sound: lists::sound_label(&app.notification_sound).to_owned(),
        sounds: app.notification_sound != stored::defaults::NO_SOUND,
        sound_volume: i32::from(app.notification_volume),
        do_not_disturb: app.do_not_disturb,
        version: version.to_owned(),
        build: format!("Parties {version}"),
        updates: (view.updates.as_ref()).map(|has| updates::updates(&settings.updates, has)),
        reports_crashes: view.reports_crashes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_switch_is_kept_in_a_place_of_its_own() {
        let mut settings = stored::Settings::default();
        for switch in AppSwitch::ALL {
            *stored_switch(&mut settings.app, switch) = false;
        }
        for switch in AppSwitch::ALL {
            *stored_switch(&mut settings.app, switch) = true;
            let shown = app_settings(&settings, &ViewState::new(true, ""));
            assert_eq!(shown.switches, [switch]);
            *stored_switch(&mut settings.app, switch) = false;
        }
    }

    /// The decision of the owner: on from the first start, and nobody is
    /// asked. The switch is there only where it does something.
    #[test]
    fn crash_reports_are_on_until_they_are_switched_off() {
        let mut settings = stored::Settings::default();
        let mut view = ViewState::new(true, "");
        assert!(!app_settings(&settings, &view).reports_crashes);
        view.reports_crashes = true;
        let shown = app_settings(&settings, &view);
        assert!(shown.reports_crashes && shown.is_on(AppSwitch::CrashReports));
        settings.app.crash_reports = false;
        assert!(!app_settings(&settings, &view).is_on(AppSwitch::CrashReports));
    }
}
