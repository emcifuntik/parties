//! The App and notifications page of Settings: sounds, notifications,
//! language, updates, start-up and window, diagnostics.
//!
//! Its cards stand in two columns. Every card is a list of settings: a name
//! and a line about it on the left, the control on the right, a hairline
//! between two settings.
//!
//! Sounds and Notifications stand side by side, and their first three rows
//! are level: an event is read across, heard on the left and shown on the
//! right. The line under their titles says what holds for all of the card:
//! that "Do not disturb", chosen in the presence menu, silences it, or
//! that the sound is "Off". With "Off" the other rows of Sounds have
//! nothing to act on; the switches go on showing what they are set to.

use lurq::{
    components::{Button, Column, Rect, Row, Spacer, Stack},
    layout::Alignment,
    node::Element,
};

use super::{
    control::{Said, control},
    icon::Icon,
    list_popup::opens_list,
    settings::{card, switch},
    settings_voice::{device_field, icon_text_button},
    slider::{percent_behind, slider},
    split,
    surface::FILL,
    unavailable::Unavailable,
    updates_card::updates_card,
};
use crate::{
    commands::Command,
    model::{AppSettings, AppSwitch, ListField},
    msg,
    theme::{
        TextRole, Tokens,
        metrics::PANEL_GAP,
        typography::{figures, paragraph, text},
    },
    view_model::ShellModel,
};

/// Height of a setting: two lines of text.
pub(crate) const ROW: f32 = 36.0;
/// Height of a setting whose control is a list or a pair of choices, and
/// the width of a list.
pub(crate) const TALL_ROW: f32 = 44.0;
const LIST_WIDTH: f32 = 200.0;
/// The most a line of the build takes: a version of a feature is longer.
const BUILD_WIDTH: f32 = 250.0;
/// Space above and below the hairline between two settings.
const DIVIDER_GAP: (f32, f32) = (15.0, 16.0);

/// One setting of a card and its height.
pub(crate) type Setting = (Element, f32);

/// The cards of the page: in two columns where the window has the width
/// for them, under each other where it does not. `features` is the place of
/// the button over the Updates card.
pub(crate) fn app_cards(tokens: &Tokens, model: &ShellModel, features: Element) -> Column {
    let app = model.app();
    let sounds = sounds(tokens, model, &app);
    let notifications = notifications(tokens, model, &app);
    // Only a program with more than one language has a choice to offer.
    let language = app
        .language
        .as_ref()
        .map(|language| language_card(tokens, model, language));
    let updates = app
        .updates
        .as_ref()
        .map(|has| updates_card(tokens, model, &app.version, has, features));
    let start_up = start_up(tokens, model, &app);
    let diagnostics = diagnostics(tokens, model, &app);

    let page = Column::new().id("settings-app").width(FILL);
    // One column is not the two of them under each other: that would part
    // Sounds from Notifications.
    if tokens.fit.narrow {
        return cards_under(
            page,
            [Some(sounds), Some(notifications), language, updates]
                .into_iter()
                .chain([Some(start_up), Some(diagnostics)]),
        );
    }
    let columns = [
        [Some(sounds), language, Some(diagnostics)],
        [Some(notifications), updates, Some(start_up)],
    ];
    page.child(split(
        tokens,
        PANEL_GAP,
        columns.map(|cards| cards_under(Column::new(), cards)),
    ))
}

/// `column` with the cards that there are, under each other.
fn cards_under(column: Column, cards: impl IntoIterator<Item = Option<Stack>>) -> Column {
    cards
        .into_iter()
        .flatten()
        .fold(column.spacing(PANEL_GAP), Column::child)
}

fn language_card(tokens: &Tokens, model: &ShellModel, language: &str) -> Stack {
    settings_card(
        tokens,
        "settings-language",
        msg::app_language(),
        vec![list_setting(
            tokens,
            model,
            ("app-language", ListField::Language),
            (msg::app_language_name(), msg::app_language_hint()),
            Icon::Globe,
            language,
        )],
    )
}

/// A card that is a list of settings with a hairline between them.
pub(crate) fn settings_card(
    tokens: &Tokens,
    id: &'static str,
    title: &str,
    settings: Vec<Setting>,
) -> Stack {
    described_settings_card(tokens, id, (title, None), settings)
}

/// The same, with a line under its title that says what the card is about.
pub(crate) fn described_settings_card(
    tokens: &Tokens,
    id: &'static str,
    (title, hint): (&str, Option<&str>),
    settings: Vec<Setting>,
) -> Stack {
    let mut list = Column::new().width(FILL);
    let mut height = 0.0;
    for (index, (setting, setting_height)) in settings.into_iter().enumerate() {
        if index > 0 {
            list = list
                .child(Spacer::new().height(DIVIDER_GAP.0))
                .child(Rect::new(FILL, 1.0).background(tokens.hairline))
                .child(Spacer::new().height(DIVIDER_GAP.1));
            height += DIVIDER_GAP.0 + 1.0 + DIVIDER_GAP.1;
        }
        list = list.child(setting);
        height += setting_height;
    }
    card(tokens, id, title, hint, None, height, list)
}

/// Lays `$row` out as a setting: its name and a line about it, and
/// `$end` at the end. The row is a [`control`] where the whole of the
/// setting is pressed.
macro_rules! laid_out {
    ($row:expr, $tokens:expr, ($title:expr, $hint:expr), $hint_role:expr, $end:expr, $height:expr) => {
        // The line about the setting is a sentence: it wraps where the
        // card is narrow, and the setting is as high as it then needs.
        $row.width(FILL)
            .min_height($height)
            .spacing(16.0)
            .align_items(Alignment::Center)
            .child(
                Column::new()
                    .flex(1.0)
                    .spacing(3.0)
                    .child(text(TextRole::Label, $tokens.text, $title))
                    .child(paragraph($hint_role, $tokens.text_muted, $hint).width(FILL)),
            )
            .child($end)
    };
}

/// A setting: its name and a line about it, and what sets it at the end.
/// `hint_role` is the role of the line: a caption, or code for a version.
pub(crate) fn setting(
    tokens: &Tokens,
    (title, hint): (&str, &str),
    hint_role: TextRole,
    end: impl Into<Element>,
    height: f32,
) -> Row {
    laid_out!(Row::new(), tokens, (title, hint), hint_role, end, height)
}

/// A setting that is on or off.
fn switch_setting(
    tokens: &Tokens,
    model: &ShellModel,
    app: &AppSettings,
    which: AppSwitch,
) -> Setting {
    let row = switch_row(tokens, model, app, which);
    (row.into(), ROW)
}

fn switch_row(tokens: &Tokens, model: &ShellModel, app: &AppSettings, which: AppSwitch) -> Button {
    let on = app.is_on(which);
    let row = laid_out!(
        control(tokens).switched(on),
        tokens,
        (which.title(), which.hint()),
        TextRole::Caption,
        switch(tokens, on),
        ROW
    )
    .id(format!("app-{}", which.slug()))
    .on_click(model.command(Command::SetAppSwitch(which, !on)));
    let row = match which.spoken_name() {
        Some(name) => row.called(&name),
        None => row,
    };
    if on { row.class("on") } else { row }
}

/// A setting whose value comes from a list.
fn list_setting(
    tokens: &Tokens,
    model: &ShellModel,
    (id, field): (&'static str, ListField),
    labels: (&str, &str),
    glyph: Icon,
    value: &str,
) -> Setting {
    let list = opens_list(
        model,
        field,
        device_field(tokens, id, glyph, value)
            .width(LIST_WIDTH)
            .height(TALL_ROW),
    )
    .called(labels.0);
    (
        setting(tokens, labels, TextRole::Caption, list, TALL_ROW).into(),
        TALL_ROW,
    )
}

/// The volume of the sounds, in percent: as loud as voices can be.
const SOUND_VOLUME_RANGE: (i32, i32) = (0, 200);

/// What the client plays, and how loud.
fn sounds(tokens: &Tokens, model: &ShellModel, app: &AppSettings) -> Stack {
    // "Off" is the stronger of the two: not even the user's own actions
    // are heard then.
    let hint = if !app.sounds {
        msg::app_sounds_off()
    } else if app.do_not_disturb {
        msg::app_sounds_do_not_disturb()
    } else {
        msg::app_sounds_hint()
    };
    let switch = |which| {
        let row = switch_row(tokens, model, app, which).unavailable_if(!app.sounds);
        (row.into(), ROW)
    };
    described_settings_card(
        tokens,
        "settings-sounds",
        (msg::app_sounds(), Some(hint)),
        vec![
            switch(AppSwitch::SoundMentions),
            switch(AppSwitch::SoundRoom),
            switch(AppSwitch::SoundStreams),
            list_setting(
                tokens,
                model,
                ("app-sound", ListField::NotificationSound),
                (msg::app_sound(), msg::app_sound_hint()),
                Icon::Speaker,
                &app.notification_sound,
            ),
            sound_volume(tokens, model, app),
        ],
    )
}

fn sound_volume(tokens: &Tokens, model: &ShellModel, app: &AppSettings) -> Setting {
    let volume = figures(text(
        TextRole::Caption,
        tokens.text_muted,
        &msg::common_percent(app.sound_volume),
    ))
    .id("app-sound-volume-value");
    let slider = Row::new()
        .width(LIST_WIDTH)
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(
            slider(
                tokens,
                ("app-sound-volume", msg::app_sound_volume()),
                model.sound_volume_signal(),
                SOUND_VOLUME_RANGE,
            )
            .flex(1.0),
        )
        .child(percent_behind(volume));
    let labels = (msg::app_sound_volume(), msg::app_sound_volume_hint());
    let row = setting(tokens, labels, TextRole::Caption, slider, ROW)
        .id("app-sound-volume-row")
        .unavailable_if(!app.sounds);
    (row.into(), ROW)
}

/// What the system shows while the window is not the one in front.
fn notifications(tokens: &Tokens, model: &ShellModel, app: &AppSettings) -> Stack {
    let hint = if app.do_not_disturb {
        msg::app_notifications_do_not_disturb()
    } else {
        msg::app_notifications_hint()
    };
    described_settings_card(
        tokens,
        "settings-notifications",
        (msg::app_notifications(), Some(hint)),
        vec![
            switch_setting(tokens, model, app, AppSwitch::NoticeMentions),
            switch_setting(tokens, model, app, AppSwitch::NoticeRoom),
            switch_setting(tokens, model, app, AppSwitch::NoticeStreams),
            switch_setting(tokens, model, app, AppSwitch::NoticeOwnStream),
        ],
    )
}

fn start_up(tokens: &Tokens, model: &ShellModel, app: &AppSettings) -> Stack {
    settings_card(
        tokens,
        "settings-start-up",
        msg::app_start_up(),
        vec![
            switch_setting(tokens, model, app, AppSwitch::StartWithSystem),
            switch_setting(tokens, model, app, AppSwitch::StartMinimised),
            switch_setting(tokens, model, app, AppSwitch::CloseToTray),
        ],
    )
}

fn diagnostics(tokens: &Tokens, model: &ShellModel, app: &AppSettings) -> Stack {
    let mut settings = vec![switch_setting(
        tokens,
        model,
        app,
        AppSwitch::DiagnosticsOverlay,
    )];
    if app.reports_crashes {
        settings.push(switch_setting(tokens, model, app, AppSwitch::CrashReports));
    }
    settings.extend([
        (
            setting(
                tokens,
                (msg::app_logs(), msg::app_logs_hint()),
                TextRole::Caption,
                icon_text_button(tokens, Icon::Folder, msg::app_open_logs())
                    .id("app-open-logs")
                    .on_click(model.command(Command::OpenLogsFolder)),
                ROW,
            )
            .into(),
            ROW,
        ),
        (
            setting(
                tokens,
                (msg::app_build(), msg::app_build_hint()),
                TextRole::Caption,
                // Whole, on a second line where it has to be: a bug
                // report quotes it.
                paragraph(TextRole::Code, tokens.text_secondary, &app.build)
                    .id("app-build")
                    .max_width(BUILD_WIDTH),
                ROW,
            )
            .into(),
            ROW,
        ),
    ]);
    settings_card(
        tokens,
        "settings-diagnostics",
        msg::app_diagnostics(),
        settings,
    )
}
