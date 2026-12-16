//! The Storage page of Settings: what Parties keeps on this computer.
//!
//! One card so far, the picture cache: the profile pictures of others and
//! the images of chats, kept so that they are not fetched again. It says
//! how much room they may take (a list, like every setting that is one of
//! a few values), how much they take now, and it has the one control that
//! removes them all. The last line says what keeping them means for
//! somebody who can read the disk: the files are sealed with a key their
//! party gives at sign-in, which is never written down
//! (`docs/rust-rewrite/08-client-design.md` section 6.4).

use lurq::{
    components::{Row, Stack},
    layout::Alignment,
    node::Element,
};

use super::{
    icon::Icon,
    list_popup::opens_list,
    settings_app::{TALL_ROW, described_settings_card, setting},
    settings_voice::{UNAVAILABLE, device_field, icon_text_button},
    surface::FILL,
};
use crate::{
    commands::Command,
    model::{ListField, StorageSettings},
    theme::{TextRole, Tokens, typography::text},
    view_model::ShellModel,
};

/// Width of the list of limits: a limit is a few characters.
const LIMIT_WIDTH: f32 = 148.0;
/// Height of the line under the settings of the card.
const FOOTNOTE: f32 = 16.0;

/// The cards of the page.
pub(crate) fn storage_cards(tokens: &Tokens, model: &ShellModel) -> Vec<Element> {
    vec![picture_cache(tokens, model, &model.storage()).into()]
}

/// "Picture cache": the limit, what is kept now, and "Clear".
fn picture_cache(tokens: &Tokens, model: &ShellModel, storage: &StorageSettings) -> Stack {
    // A client that keeps nothing has nothing to choose and nothing to
    // clear: both controls are dimmed and deaf, as everywhere.
    let unavailable = |control: Row| {
        control
            .opacity(UNAVAILABLE)
            .class("inert")
            .pointer_events_none()
    };

    let limit = device_field(
        tokens,
        "storage-picture-limit",
        Icon::Storage,
        &storage.picture_limit,
    )
    .width(LIMIT_WIDTH)
    .height(TALL_ROW);
    let limit = if storage.keeps_pictures {
        opens_list(model, ListField::PictureCacheLimit, limit)
    } else {
        unavailable(limit)
    };

    let clear = icon_text_button(tokens, Icon::Trash, "Clear").id("storage-clear-pictures");
    let clear = if storage.can_clear {
        clear.on_click(model.command(Command::ClearPictureCache))
    } else {
        unavailable(clear)
    };

    let footnote = Row::new()
        .width(FILL)
        .height(FOOTNOTE)
        .align_items(Alignment::Center)
        .child(
            text(
                TextRole::Caption,
                tokens.text_muted,
                "Encrypted with a key each party gives when you enter. Without the party they cannot be read.",
            )
            .id("storage-pictures-note"),
        );

    described_settings_card(
        tokens,
        "settings-picture-cache",
        (
            "Picture cache",
            Some(
                "Profile pictures and chat images you have seen, kept so they show at once next time.",
            ),
        ),
        vec![
            (
                setting(
                    tokens,
                    (
                        "Keep up to",
                        "When full, the pictures you have not seen for the longest go first.",
                    ),
                    TextRole::Caption,
                    limit,
                    TALL_ROW,
                )
                .into(),
                TALL_ROW,
            ),
            (
                setting(
                    tokens,
                    ("In use", &storage.pictures_kept),
                    TextRole::Caption,
                    clear,
                    TALL_ROW,
                )
                .id("storage-pictures-kept")
                .into(),
                TALL_ROW,
            ),
            (footnote.into(), FOOTNOTE),
        ],
    )
}
