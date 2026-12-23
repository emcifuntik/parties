//! The dialog of features: the test builds on the feed that this computer
//! could install, and which of them the client follows. "Features" in the
//! Updates card opens it.
//!
//! A press on a row follows that feature and closes the dialog. While the
//! feed is asked, when it has none and when it does not answer, a box stands
//! in place of the rows.
//!
//! `size` and `content` give the dialog layer what it needs.

use lurq::{
    components::{Button, Column, Row, ScrollVertical, Spacer},
    core::ElementRef,
    layout::{Alignment, layout_kind::Justify},
    node::Element,
};

use super::{
    control::{Grouped, Role, Said, control},
    icon::{Icon, icon},
    party_settings::{BUTTON, plain_button, primary_button},
    surface::{FILL, scrollbar, sentence, surfaced},
};
use crate::{
    commands::Command,
    model::{FeatureList, FeatureRow, Updates},
    msg,
    theme::{
        Animated, Surface, TextRole, Tokens,
        tokens::RADIUS_CONTROL,
        typography::{excerpt, fixed, paragraph, text},
    },
    view_model::ShellModel,
};

const WIDTH: f32 = 440.0;
const PADDING: f32 = 24.0;
const TITLE: f32 = 24.0;
/// Two lines of the sentence under the title.
const HINT: f32 = 34.0;
/// A feature of the list, and the space between two.
const ROW: f32 = 52.0;
const ROW_GAP: f32 = 6.0;
/// The most rows that are in view: beyond them the list scrolls.
const VISIBLE_ROWS: usize = 6;
/// What stands in place of the rows.
const STATE_BOX: f32 = 92.0;

/// The controls the keyboard starts on.
pub(crate) struct Starts {
    /// The first row, or "Try again".
    main: ElementRef,
    /// "Close", while there is nothing else.
    close: ElementRef,
}

impl Starts {
    pub(crate) fn new() -> Self {
        Self {
            main: ElementRef::new(),
            close: ElementRef::new(),
        }
    }

    /// The one for `list`.
    pub(crate) fn of(&self, list: &FeatureList) -> &ElementRef {
        match list {
            FeatureList::Looking => &self.close,
            FeatureList::Listed(rows) if rows.is_empty() => &self.close,
            FeatureList::Listed(_) | FeatureList::Failed => &self.main,
        }
    }
}

/// The name of the dialog in this state: the keyboard is given anew when it
/// changes.
pub(crate) fn name(list: &FeatureList) -> &'static str {
    match list {
        FeatureList::Looking => "features-looking",
        FeatureList::Failed => "features-failed",
        FeatureList::Listed(rows) if rows.is_empty() => "features-none",
        FeatureList::Listed(_) => "features",
    }
}

fn list_height(list: &FeatureList) -> f32 {
    match list {
        FeatureList::Listed(rows) if !rows.is_empty() => {
            let rows = rows.len().min(VISIBLE_ROWS) as f32;
            rows * ROW + (rows - 1.0) * ROW_GAP
        }
        _ => STATE_BOX,
    }
}

/// The size of the dialog: it grows with its rows.
pub(crate) fn size(list: &FeatureList) -> (f32, f32) {
    let around = PADDING + TITLE + 6.0 + HINT + 16.0 + 20.0 + BUTTON + PADDING;
    (WIDTH, around + list_height(list))
}

/// One feature: a row that follows it.
fn feature_row(tokens: &Tokens, model: &ShellModel, row: &FeatureRow, followed: bool) -> Button {
    let surface = if followed {
        tokens.control_lit
    } else {
        tokens.control
    };
    let name = row.name.as_str();
    // The muted text does not stand out enough on the surface of the followed
    // row and of one under the pointer, in some of the lights.
    let caption = tokens.text_secondary;
    let line = surfaced!(
        control(tokens)
            .role(Role::Choice)
            .chosen(followed)
            .called(&msg::features_row_name(name, &row.version, &row.when))
            .id(format!("feature-{name}"))
            .width(FILL)
            .height(ROW)
            .padding_horizontal(12.0)
            .spacing(10.0)
            .align_items(Alignment::Center)
            .on_click(model.command(Command::FollowFeature(row.name.clone()))),
        Surface {
            radius: RADIUS_CONTROL,
            ..surface
        }
    )
    .child(
        Column::new()
            .flex(1.0)
            .spacing(2.0)
            .child(text(TextRole::Label, tokens.text, name).id(format!("feature-{name}-name")))
            .child(
                Row::new()
                    .width(FILL)
                    // The card shows the whole of it once it is followed.
                    .child(
                        excerpt(TextRole::Caption, caption, &row.version)
                            .id(format!("feature-{name}-version")),
                    )
                    .child(
                        fixed(
                            TextRole::Caption,
                            caption,
                            &msg::features_row_when(&row.when),
                        )
                        .id(format!("feature-{name}-when")),
                    ),
            ),
    );
    if followed {
        line.class("current")
            .child(icon(Icon::Check, 14.0, tokens.accent))
    } else {
        line.hover_tint(tokens.control_hover.fill)
    }
}

/// The box in place of the rows: a mark, a line, and what more there is to
/// say.
fn state_box(tokens: &Tokens, (glyph, line, hint): (Icon, &str, Option<&str>)) -> Element {
    let mut lines = Column::new()
        .width(FILL)
        .height(STATE_BOX)
        .spacing(4.0)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .child(icon(glyph, 20.0, tokens.text_muted))
        .child(Spacer::new().height(4.0))
        .child(text(TextRole::Label, tokens.text, line).id("features-line"));
    if let Some(hint) = hint {
        lines =
            lines.child(text(TextRole::Caption, tokens.text_muted, hint).id("features-line-hint"));
    }
    surfaced!(
        lines,
        Surface {
            radius: RADIUS_CONTROL,
            ..tokens.well
        }
    )
    .into()
}

/// The features, or what the dialog says while it has none to list. The
/// first of them, which is the followed one where there is one, is `start`.
fn features(
    tokens: &Tokens,
    model: &ShellModel,
    (updates, list): (&Updates, &FeatureList),
    start: &ElementRef,
) -> Element {
    let rows = match list {
        FeatureList::Looking => {
            return state_box(tokens, (Icon::Refresh, msg::features_looking(), None));
        }
        FeatureList::Failed => {
            let hint = Some(msg::features_failed_hint());
            return state_box(tokens, (Icon::Warning, msg::features_failed(), hint));
        }
        FeatureList::Listed(rows) if rows.is_empty() => {
            let hint = Some(msg::features_none_hint());
            return state_box(tokens, (Icon::Info, msg::features_none(), hint));
        }
        FeatureList::Listed(rows) => rows,
    };
    let mut column = Column::new().width(FILL).spacing(ROW_GAP).arrows();
    for (index, row) in rows.iter().enumerate() {
        let followed = updates.feature.as_ref() == Some(&row.name);
        let mut line = feature_row(tokens, model, row, followed);
        if index == 0 {
            line = line.ref_element(start.clone());
        }
        column = column.child(line);
    }
    if rows.len() <= VISIBLE_ROWS {
        return column.into();
    }
    ScrollVertical::new(column)
        .scrollbar(scrollbar(tokens))
        .width(FILL)
        .height(list_height(list))
        .into()
}

/// What the dialog holds.
pub(crate) fn content(
    tokens: &Tokens,
    model: &ShellModel,
    (updates, list): (&Updates, &FeatureList),
    starts: &Starts,
) -> Column {
    let close = plain_button(tokens, "features-close", msg::common_close())
        .ref_element(starts.close.clone())
        .on_click(model.command(Command::CloseFeatures));
    let mut buttons = Row::new()
        .width(FILL)
        .height(BUTTON)
        .spacing(8.0)
        .justify(Justify::End)
        .child(close);
    if *list == FeatureList::Failed {
        buttons = buttons.child(
            primary_button(tokens, "features-try-again", None, msg::common_try_again())
                .autofocus(true)
                .ref_element(starts.main.clone())
                .on_click(model.command(Command::LoadFeatures)),
        );
    }
    Column::new()
        .width(FILL)
        .padding(PADDING)
        .child(
            Row::new()
                .width(FILL)
                .height(TITLE)
                .align_items(Alignment::Center)
                .child(
                    text(TextRole::HeadingPage, tokens.text, msg::features_title())
                        .id("features-title"),
                ),
        )
        .child(Spacer::new().height(6.0))
        .child(sentence(
            HINT,
            paragraph(
                TextRole::Detail,
                tokens.text_secondary,
                msg::features_hint(),
            )
            .id("features-hint"),
        ))
        .child(Spacer::new().height(16.0))
        .child(
            Column::new()
                .id("features-list")
                .width(FILL)
                .height(list_height(list))
                .child(features(tokens, model, (updates, list), &starts.main)),
        )
        .child(Spacer::new().height(20.0))
        .child(buttons)
}
