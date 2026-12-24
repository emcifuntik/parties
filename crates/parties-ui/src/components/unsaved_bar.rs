//! The bar under a page whose changes are saved with a button: what is not
//! saved, "Reset" and "Save changes".

use lurq::{
    components::{Button, Rect, Row, Stack},
    layout::Alignment,
    node::padding::Padding,
};

use super::{
    control::Off,
    party_settings::{plain_button, primary_button},
    surface::{FILL, glass},
    swapped,
};
use crate::{
    commands::AdminCommand,
    msg,
    theme::{
        Enter, TextRole, Tokens,
        typography::{fixed, text},
    },
    view_model::ShellModel,
};

const HEIGHT: f32 = 56.0;
/// How much of a button shows while a press on it does nothing.
const IDLE: f32 = 0.45;

/// What the page holds that is not saved, in one line.
pub(crate) enum Unsaved {
    Change(String),
    /// A change while a save is under way: it cannot be saved until then.
    Saving(String),
    /// Something that would not be taken, and why: it cannot be saved.
    Problem(String),
}

impl Unsaved {
    /// The change `line` tells of, while a save is under way or not.
    pub(crate) fn change(line: String, saving: bool) -> Self {
        if saving {
            Self::Saving(line)
        } else {
            Self::Change(line)
        }
    }
}

/// The bar of the page whose elements have ids that start with `page`.
/// `reset` and `save` are what its buttons do.
///
/// It is there while nothing is changed too, with its buttons at rest: a
/// bar that came with the first change took the place of the last rows in
/// view, the switch that had just been pressed among them, and put "Save
/// changes" where that switch had been.
pub(crate) fn unsaved_bar(
    tokens: &Tokens,
    model: &ShellModel,
    page: &str,
    unsaved: Option<Unsaved>,
    (reset, save): (AdminCommand, AdminCommand),
) -> Stack {
    let row = |state: &str| {
        Row::new()
            .id(format!("{page}-{state}"))
            .width(FILL)
            .height(FILL)
            .padding_custom(Padding::new().left(20.0).right(10.0))
            .spacing(12.0)
            .align_items(Alignment::Center)
    };
    let dot = |color| Rect::new(8.0, 8.0).rounded(4.0).background(color);
    let words = || {
        Row::new()
            .flex(1.0)
            .spacing(12.0)
            .align_items(Alignment::Center)
    };
    let reset_button =
        |state: &str| plain_button(tokens, format!("{page}-reset{state}"), msg::common_reset());
    let save_button = |state: &str| {
        primary_button(
            tokens,
            format!("{page}-save{state}"),
            None,
            msg::common_save_changes(),
        )
    };
    let (key, row) = match unsaved {
        None => (
            "saved",
            row("saved")
                .child(dot(tokens.text_muted))
                .child(words().child(text(
                    TextRole::Body,
                    tokens.text_muted,
                    msg::common_no_unsaved(),
                )))
                .child(at_rest(reset_button("-idle")))
                .child(at_rest(save_button("-idle"))),
        ),
        Some(unsaved) => {
            let (color, line, save_button) = match &unsaved {
                Unsaved::Change(line) => (
                    tokens.text_secondary,
                    line,
                    save_button("").on_click(model.admin(save)),
                ),
                Unsaved::Saving(line) => {
                    (tokens.text_secondary, line, at_rest(save_button("-idle")))
                }
                Unsaved::Problem(line) => {
                    (tokens.danger_label, line, at_rest(save_button("-idle")))
                }
            };
            let title = fixed(TextRole::LabelStrong, tokens.text, msg::common_unsaved());
            let line = text(TextRole::Body, color, line).id(format!("{page}-unsaved-summary"));
            let row = row("unsaved")
                .child(dot(tokens.accent))
                .child(words().child(title).child(line))
                .child(reset_button("").on_click(model.admin(reset)))
                .child(save_button);
            ("unsaved", row)
        }
    };
    glass(&tokens.panel, swapped(tokens.motion, key, Enter::Fade, row))
        .id(format!("{page}-bar"))
        .width(FILL)
        .height(HEIGHT)
}

/// A button that is drawn and takes no press.
fn at_rest(button: Button) -> Button {
    button.opacity(IDLE).off().pointer_events_none()
}
