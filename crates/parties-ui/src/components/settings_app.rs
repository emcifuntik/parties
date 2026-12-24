//! The App and notifications page of Settings: notifications, updates,
//! start-up and window, diagnostics.
//!
//! Its cards stand in two columns. Every card is a list of settings: a name
//! and a line about it on the left, the control on the right, a hairline
//! between two settings. "Do not disturb", chosen in the presence menu,
//! is said under the title of Notifications: nothing of the card plays or
//! shows while it is on.

use lurq::{
    components::{Column, Rect, Row, Spacer, Stack},
    layout::Alignment,
    node::Element,
};

use super::{
    control::{Said, control},
    icon::Icon,
    list_popup::opens_list,
    settings::{card, switch},
    settings_voice::{device_field, icon_text_button, slider},
    split,
    surface::FILL,
    updates_card::updates_card,
};
use crate::{
    commands::Command,
    model::{AppSettings, AppSwitch, ListField},
    msg,
    theme::{
        TextRole, Tokens,
        metrics::PANEL_GAP,
        typography::{paragraph, text},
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
    let mut first = Column::new()
        .spacing(PANEL_GAP)
        .overflow_visible()
        .child(notifications(tokens, model, &app));
    // Only a program with more than one language has a choice to offer.
    if let Some(language) = &app.language {
        first = first.child(settings_card(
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
        ));
    }
    if let Some(has) = &app.updates {
        first = first.child(updates_card(tokens, model, &app.version, has, features));
    }
    // lurq clips a container's children to it; the shadow of a card reaches
    // past the column the card stands in.
    Column::new()
        .id("settings-app")
        .width(FILL)
        .overflow_visible()
        .child(split(
            tokens,
            PANEL_GAP,
            [
                first,
                Column::new()
                    .spacing(PANEL_GAP)
                    .overflow_visible()
                    .child(start_up(tokens, model, &app))
                    .child(diagnostics(tokens, model, &app)),
            ],
        ))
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
    let row = if on { row.class("on") } else { row };
    (row.into(), ROW)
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
pub(crate) const SOUND_VOLUME_RANGE: (i32, i32) = (0, 200);

fn notifications(tokens: &Tokens, model: &ShellModel, app: &AppSettings) -> Stack {
    let volume = text(
        TextRole::Caption,
        tokens.text_muted,
        &msg::common_percent(app.sound_volume),
    )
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
        .child(volume);
    described_settings_card(
        tokens,
        "settings-notifications",
        (
            msg::app_notifications(),
            app.do_not_disturb.then(msg::app_do_not_disturb),
        ),
        vec![
            switch_setting(tokens, model, app, AppSwitch::NotifyMentions),
            switch_setting(tokens, model, app, AppSwitch::NotifyRoomJoins),
            switch_setting(tokens, model, app, AppSwitch::NotifyStreams),
            list_setting(
                tokens,
                model,
                ("app-sound", ListField::NotificationSound),
                (msg::app_sound(), msg::app_sound_hint()),
                Icon::Speaker,
                &app.notification_sound,
            ),
            (
                setting(
                    tokens,
                    (msg::app_sound_volume(), msg::app_sound_volume_hint()),
                    TextRole::Caption,
                    slider,
                    ROW,
                )
                .id("app-sound-volume-row")
                .into(),
                ROW,
            ),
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
    settings_card(
        tokens,
        "settings-diagnostics",
        msg::app_diagnostics(),
        vec![
            switch_setting(tokens, model, app, AppSwitch::DiagnosticsOverlay),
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
        ],
    )
}
