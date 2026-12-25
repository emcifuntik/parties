//! The Profile card of the party settings: the party's picture, its name
//! and its description, and the bar that holds what is not saved of them.
//!
//! Enter in the name field saves both texts. In the description Enter is a
//! new line, and Ctrl + Enter (Command + Enter on a Mac) saves.

use lurq::{
    app::events::KeyboardEvent,
    components::{Column, Row, Spacer, Stack, TextInput},
    core::ElementRef,
    layout::{Alignment, layout_kind::Justify},
    node::{Element, padding::Padding},
};

use super::{
    avatar::party_picture,
    control::{Said, control},
    enter_does,
    icon::icon,
    party_settings::{FIELD, party_icon},
    settings::card as titled_card,
    settings_voice::{caption, field_label},
    surface::{FILL, surfaced},
    unsaved_bar::{Unsaved, unsaved_bar},
};
use crate::{
    ON_A_MAC,
    commands::{AdminCommand, Command},
    model::PartyAdmin,
    msg,
    theme::{
        Animated, Surface, TextRole, Tokens,
        typography::{paragraph, text, text_area, text_input},
    },
    view_model::ShellModel,
};

/// Height of the description box.
const DESCRIPTION: f32 = 110.0;
/// Side of the picture.
const PICTURE: f32 = 64.0;
/// Space above the label of a field.
const FIELD_GAP: f32 = 21.0;
/// How tall the content of the card is.
pub(crate) const BODY: f32 = PICTURE
    + (FIELD_GAP + 16.0 + 9.0 + FIELD)
    + (FIELD_GAP + 16.0 + 9.0 + DESCRIPTION)
    + 9.0
    + 16.0;

/// The bar under the page: what of the profile is not saved, or why the
/// party would not take it.
pub(crate) fn save_bar(tokens: &Tokens, model: &ShellModel, admin: &PartyAdmin) -> Stack {
    let unsaved = admin.profile_change().map(|change| match change {
        Ok(change) => Unsaved::change(change.summary().to_owned(), admin.profile_saving),
        Err(problem) => Unsaved::Problem(problem.text()),
    });
    unsaved_bar(
        tokens,
        model,
        "party-profile",
        unsaved,
        (
            AdminCommand::ResetPartyProfile,
            AdminCommand::CommitPartyProfile,
        ),
    )
}

fn saves(model: &ShellModel) -> impl Fn() + Send + Sync + 'static {
    let model = model.clone();
    move || model.dispatch(Command::Admin(AdminCommand::CommitPartyProfile))
}

/// Makes Ctrl + Enter in `input`, Command + Enter on a Mac, do `act`: Enter
/// alone is a new line there.
fn command_enter_does(input: TextInput, act: impl Fn() + Send + Sync + 'static) -> TextInput {
    let focus = ElementRef::new();
    input
        .ref_element(focus.clone())
        .on_key_down(move |event: KeyboardEvent| {
            let command = if ON_A_MAC { event.meta } else { event.ctrl };
            if event.key == "Enter"
                && command
                && !event.composing
                && focus.focus_signal().get_untracked()
            {
                event.prevent_default();
                act();
            }
        })
}

/// The card, `height` tall inside.
pub(crate) fn card(tokens: &Tokens, model: &ShellModel, admin: &PartyAdmin, height: f32) -> Stack {
    let hover = tokens.control_hover.fill;
    let party = model.party();
    let tile = Surface {
        radius: 14.0,
        ..tokens.tile_party
    };
    let button = |id: &'static str, label: &str, command: AdminCommand| {
        surfaced!(
            control(tokens)
                .id(id)
                .height(36.0)
                .padding_horizontal(14.0)
                .align_items(Alignment::Center)
                .hover_tint(hover)
                .on_click(model.admin(command)),
            tokens.control
        )
        .child(text(TextRole::Label, tokens.text, label))
    };
    let mut picture = Row::new()
        .width(FILL)
        .min_height(PICTURE)
        .spacing(16.0)
        .align_items(Alignment::Center)
        .child(
            surfaced!(
                Row::new()
                    .id("party-picture-tile")
                    .size(PICTURE, PICTURE)
                    .align_items(Alignment::Center)
                    .justify(Justify::Center),
                tile
            )
            .child(match &party.picture {
                Some(picture) => party_picture(picture, PICTURE, tile.radius)
                    .id("party-picture-shown")
                    .into(),
                None => Element::from(icon(party_icon(party.icon), 28.0, tokens.text)),
            }),
        )
        .child(
            Column::new()
                .flex(1.0)
                .spacing(4.0)
                .child(text(TextRole::Label, tokens.text, msg::party_picture()))
                .child(
                    paragraph(
                        TextRole::Caption,
                        tokens.text_muted,
                        msg::party_picture_hint(),
                    )
                    .width(FILL),
                ),
        );
    // A party that has a picture can go back to having none.
    if party.picture.is_some() {
        picture = picture.child(button(
            "party-remove-picture",
            msg::common_remove(),
            AdminCommand::RemovePartyPicture,
        ));
    }
    let picture = picture.child(button(
        "party-change-picture",
        msg::common_change(),
        AdminCommand::ChangePartyPicture,
    ));
    let name = surfaced!(
        Row::new()
            .id("party-name")
            .width(FILL)
            .height(FIELD)
            .padding_horizontal(12.0)
            .align_items(Alignment::Center),
        tokens.field
    )
    .child(enter_does(
        text_input(
            TextRole::Body,
            tokens.text,
            tokens.text_muted,
            model.admin_texts().name.clone(),
        )
        .id("party-name-input")
        .called(msg::party_name())
        .placeholder(msg::party_name_placeholder())
        .caret_color(tokens.accent)
        .selection_color(tokens.accent_line)
        .flex(1.0),
        saves(model),
    ));
    let description = surfaced!(
        Row::new()
            .id("party-description")
            .width(FILL)
            .height(DESCRIPTION)
            .padding_custom(Padding::new().top(11.0).right(12.0).bottom(11.0).left(12.0)),
        tokens.field
    )
    .child(command_enter_does(
        text_area(
            TextRole::Body,
            tokens.text,
            tokens.text_muted,
            model.admin_texts().description.clone(),
        )
        .id("party-description-input")
        .called(msg::party_description())
        .placeholder(msg::party_description_placeholder())
        .caret_color(tokens.accent)
        .selection_color(tokens.accent_line)
        .flex(1.0)
        .height(FILL),
        saves(model),
    ));
    let count = admin.description_chars();
    titled_card(
        tokens,
        "party-profile",
        msg::party_profile(),
        None,
        None,
        height,
        Column::new()
            .width(FILL)
            .child(picture)
            .child(Spacer::new().height(FIELD_GAP))
            .child(field_label(tokens, msg::party_name()))
            .child(Spacer::new().height(9.0))
            .child(name)
            .child(Spacer::new().height(FIELD_GAP))
            .child(field_label(tokens, msg::party_description()))
            .child(Spacer::new().height(9.0))
            .child(description)
            .child(Spacer::new().height(9.0))
            .child(
                Row::new()
                    .width(FILL)
                    .justify(Justify::SpaceBetween)
                    .child(caption(tokens.text_muted, msg::party_description_hint()))
                    .child(
                        text(
                            TextRole::Caption,
                            if count > PartyAdmin::DESCRIPTION_MAX {
                                tokens.danger_label
                            } else {
                                tokens.text_muted
                            },
                            &format!("{count} / {}", PartyAdmin::DESCRIPTION_MAX),
                        )
                        .id("party-description-count"),
                    ),
            ),
    )
}
