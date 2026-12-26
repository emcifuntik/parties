//! The user's own pages of Settings: Profile (picture, display name, the
//! names in each party) and Keys (the fingerprint and the keys that sign the
//! user in).
//!
//! The flows these pages start (pick and crop a picture, rename in a party,
//! add a passkey or a hardware key, show the recovery phrase) are not built
//! yet: their buttons send their commands and nothing opens.

use lurq::{
    components::{Button, Column, Rect, Row, Spacer, Stack},
    layout::Alignment,
    node::Element,
};

use super::{
    avatar::{AvatarLook, avatar},
    control::{Named, Said, Waits, control, filled},
    enter_does,
    icon::{Icon, icon},
    icon_button,
    settings::{CARD_PADDING, card},
    settings_voice::{field_label, icon_text_button},
    split,
    surface::{FILL, glass, surfaced},
    swapped,
    unavailable::UNAVAILABLE,
};
use crate::{
    commands::Command,
    model::{
        IdentityCard, KeyEntry, KeyKind, KeyStorage, Keys, PartyIcon, PartyName, Profile, SelfState,
    },
    msg,
    theme::{
        Animated, Enter, Exit, Surface, TextRole, Tokens,
        tokens::{RADIUS_CHIP, RADIUS_CONTROL},
        typography::{fixed, paragraph, text, text_input},
    },
    view_model::ShellModel,
};

/// Space between the two columns of a card.
const COLUMN_GAP: f32 = 48.0;
/// Height of a field label, and from it to the field under it.
const LABEL: f32 = 16.0;
const LABEL_GAP: f32 = 9.0;
/// Height of a field and of the button next to one.
const FIELD: f32 = 44.0;
/// Height of a button inside a card, and of one next to a card's title.
const BUTTON: f32 = 36.0;
const HEAD_BUTTON: f32 = 34.0;
/// Side of the user's picture on the Profile page, and the card around it.
const PICTURE: f32 = 72.0;
const PICTURE_CARD: f32 = PICTURE + 2.0 * CARD_PADDING;
/// Height of a row of "Names in your parties" and of "Your keys".
const NAME_ROW: f32 = 48.0;
/// The least a name of that row keeps when the other one is long.
const NAME_LEAST: f32 = 100.0;
const KEY_ROW: f32 = 60.0;
/// Height of the notice beside the keys.
const NOTICE: f32 = 38.0;

const fn party_icon(icon: PartyIcon) -> Icon {
    match icon {
        PartyIcon::Moon => Icon::PartyMoon,
        PartyIcon::Film => Icon::PartyFilm,
        PartyIcon::Shield => Icon::PartyShield,
        PartyIcon::Server => Icon::PartyServer,
    }
}

/// A plain button inside a card.
fn button(tokens: &Tokens, label: &str) -> Button {
    let hover = tokens.control_hover.fill;
    surfaced!(
        control(tokens)
            .height(BUTTON)
            .padding_horizontal(12.0)
            .align_items(Alignment::Center)
            .hover_tint(hover),
        tokens.control
    )
    .child(text(TextRole::Label, tokens.text, label))
}

/// A list inside a card: rows of `row_height` with a hairline between them.
fn boxed_list(tokens: &Tokens, id: &'static str, rows: Vec<Row>) -> Column {
    let mut list = surfaced!(Column::new().id(id).width(FILL), tokens.card);
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            list = list.child(Rect::new(FILL, 1.0).background(tokens.hairline));
        }
        list = list.child(row);
    }
    list
}

/// The height of a [`boxed_list`] of `rows` rows.
fn boxed_list_height(rows: usize, row_height: f32) -> f32 {
    rows as f32 * row_height + rows.saturating_sub(1) as f32
}

// --- Profile ---

/// The cards of the Profile page, top to bottom.
pub(crate) fn profile_cards(tokens: &Tokens, model: &ShellModel) -> [Stack; 2] {
    let profile = model.profile();
    [
        picture_card(tokens, model, &model.me(), &profile),
        name_card(tokens, model, &profile),
    ]
}

/// The picture, what is known about its file, and the two things to do
/// with it.
fn picture_card(tokens: &Tokens, model: &ShellModel, me: &SelfState, profile: &Profile) -> Stack {
    // What is said about the picture takes the room the buttons leave,
    // and wraps in it.
    let mut about = Column::new().flex(1.0).spacing(4.0).child(text(
        TextRole::HeadingPage,
        tokens.text,
        msg::profile_picture(),
    ));
    // "Remove" is there only while there is a picture. It stands before
    // the other button and fades as it comes and goes: the button that
    // stays keeps its place at the edge of the card.
    let mut buttons = Row::new().spacing(8.0).keeps_leaving();
    let change = icon_text_button(tokens, Icon::Image, msg::profile_change_picture())
        .id("profile-change-picture")
        .key("change")
        .height(BUTTON)
        .on_click(model.command(Command::ChangePicture));
    match &profile.picture {
        Some(file) => {
            about = about
                .child(
                    paragraph(
                        TextRole::Detail,
                        tokens.text_muted,
                        msg::profile_picture_hint(),
                    )
                    .width(FILL),
                )
                .child(text(TextRole::Code, tokens.text_muted, file).id("profile-picture-file"));
            buttons = buttons.child(
                button(tokens, msg::common_remove())
                    .id("profile-remove-picture")
                    .key("remove")
                    .entering(tokens.motion, Enter::Fade)
                    .leaving(tokens.motion, Exit::Fade)
                    .on_click(model.command(Command::RemovePicture)),
            );
        }
        None => {
            about = about.child(
                paragraph(
                    TextRole::Detail,
                    tokens.text_muted,
                    msg::profile_no_picture(),
                )
                .id("profile-no-picture")
                .width(FILL),
            );
        }
    }
    glass(
        &tokens.panel_reading,
        Row::new()
            .width(FILL)
            .min_height(PICTURE_CARD)
            .padding(CARD_PADDING)
            .spacing(20.0)
            .align_items(Alignment::Center)
            // The picture and the initials that stand for it change
            // places through a fade.
            .child(Stack::new().size(PICTURE, PICTURE).child(swapped(
                tokens.motion,
                if profile.picture.is_some() {
                    "picture"
                } else {
                    "initials"
                },
                Enter::Fade,
                avatar(tokens, &me.avatar, AvatarLook::plain(PICTURE)),
            )))
            .child(about)
            .child(buttons.child(change)),
    )
    .id("settings-picture")
    .width(FILL)
}

/// One party and the name the user goes by in it.
fn party_name_row(tokens: &Tokens, model: &ShellModel, profile: &Profile, name: &PartyName) -> Row {
    let (tile, tile_icon) = if name.connected {
        (tokens.tile_party, tokens.accent)
    } else {
        (tokens.card, tokens.text_secondary)
    };
    let (kind, value) = match &name.nickname {
        Some(nickname) => (msg::profile_nickname(), nickname.as_str()),
        None => (msg::profile_display_name(), profile.display_name.as_str()),
    };
    Row::new()
        .id(format!("profile-party-{}", name.party.0))
        .width(FILL)
        .height(NAME_ROW)
        .padding_left(12.0)
        .padding_right(8.0)
        .spacing(12.0)
        .align_items(Alignment::Center)
        .child(
            surfaced!(
                Row::new()
                    .size(28.0, 28.0)
                    .align_items(Alignment::Center)
                    .justify(lurq::layout::layout_kind::Justify::Center),
                Surface {
                    radius: RADIUS_CHIP,
                    ..tile
                }
            )
            .child(icon(party_icon(name.icon), 14.0, tile_icon)),
        )
        // The two names share the row: each gives way to the other
        // before it leaves it.
        .child(text(TextRole::Label, tokens.text, &name.party_name).min_width(NAME_LEAST))
        .child(Spacer::new().flex(1.0))
        .child(fixed(TextRole::Caption, tokens.text_muted, kind))
        .child(
            text(TextRole::Label, tokens.text, value)
                .id(format!("profile-party-{}-name", name.party.0))
                .min_width(NAME_LEAST),
        )
        .child(
            icon_button(
                tokens,
                Icon::Edit,
                14.0,
                tokens.text_secondary,
                (28.0, 28.0),
                RADIUS_CHIP,
                tokens.row_hover.fill,
            )
            .id(format!("profile-party-{}-edit", name.party.0))
            .on_click(model.command(Command::EditPartyName(name.party)))
            .named(&msg::control_edit_name_in(&name.party_name)),
        )
}

/// "Name": the display name, and the names in each party.
fn name_card(tokens: &Tokens, model: &ShellModel, profile: &Profile) -> Stack {
    let commit = model.clone();
    let input = surfaced!(
        Row::new()
            .id("profile-display-name")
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
            model.display_name_signal(),
        )
        .id("profile-display-name-input")
        .called(msg::profile_display_name())
        .placeholder(msg::profile_name_placeholder())
        .caret_color(tokens.accent)
        .selection_color(tokens.accent_line)
        .flex(1.0),
        move || commit.dispatch(Command::CommitDisplayName),
    ));
    let display_name = Column::new()
        .child(field_label(tokens, msg::profile_display_name()))
        .child(Spacer::new().height(LABEL_GAP))
        .child(input)
        .child(Spacer::new().height(8.0))
        .child(
            paragraph(
                TextRole::Caption,
                tokens.text_muted,
                msg::profile_rename_tip(),
            )
            .width(FILL)
            .min_height(LABEL),
        );

    let rows: Vec<Row> = profile
        .party_names
        .iter()
        .map(|name| party_name_row(tokens, model, profile, name))
        .collect();
    let list_height = boxed_list_height(rows.len(), NAME_ROW);
    let names = Column::new()
        .child(field_label(tokens, msg::profile_party_names()))
        .child(Spacer::new().height(LABEL_GAP))
        .child(boxed_list(tokens, "profile-party-names", rows));

    let body = (LABEL + LABEL_GAP + FIELD + 8.0 + LABEL).max(LABEL + LABEL_GAP + list_height);
    card(
        tokens,
        "settings-name",
        msg::profile_name(),
        None,
        None,
        body,
        split(tokens, COLUMN_GAP, [display_name, names]),
    )
}

// --- Keys ---

/// The cards of the Keys page, top to bottom.
pub(crate) fn keys_cards(tokens: &Tokens, model: &ShellModel) -> [Stack; 2] {
    [
        identity_card(tokens, model, &model.identity()),
        keys_card(tokens, model, &model.keys()),
    ]
}

const fn storage_icon(storage: KeyStorage) -> Icon {
    match storage {
        KeyStorage::Device => Icon::Chip,
        KeyStorage::HardwareKey => Icon::Key,
        KeyStorage::Passkey => Icon::Fingerprint,
    }
}

/// "Your identity": the fingerprint, and where the key is kept.
fn identity_card(tokens: &Tokens, model: &ShellModel, identity: &IdentityCard) -> Stack {
    let hover = tokens.control_hover.fill;
    let fingerprint = Column::new()
        .child(field_label(tokens, msg::keys_fingerprint()))
        .child(Spacer::new().height(LABEL_GAP))
        .child(
            Row::new()
                .width(FILL)
                .spacing(8.0)
                .child(
                    surfaced!(
                        Row::new()
                            .flex(1.0)
                            .height(FIELD)
                            .padding_horizontal(13.0)
                            .align_items(Alignment::Center),
                        tokens.field
                    )
                    .child(
                        text(TextRole::CodeBody, tokens.text, &identity.fingerprint)
                            .id("keys-fingerprint"),
                    ),
                )
                .child(
                    surfaced!(
                        icon_button(
                            tokens,
                            Icon::Copy,
                            16.0,
                            tokens.text,
                            (FIELD, FIELD),
                            RADIUS_CONTROL,
                            hover,
                        )
                        .id("keys-copy-fingerprint")
                        .on_click(model.command(Command::CopyFingerprint)),
                        tokens.control
                    )
                    .named(msg::control_copy_fingerprint()),
                ),
        );
    let storage = Column::new()
        .child(field_label(tokens, msg::keys_storage()))
        .child(Spacer::new().height(LABEL_GAP))
        .child(
            Row::new()
                .width(FILL)
                .height(FIELD)
                .spacing(10.0)
                .align_items(Alignment::Center)
                .child(icon(storage_icon(identity.key), 16.0, tokens.text_muted))
                .child(
                    text(TextRole::Body, tokens.text, identity.key.label())
                        .id("keys-storage")
                        .flex(1.0),
                )
                .child(
                    button(tokens, msg::keys_show_phrase())
                        .id("keys-show-recovery-phrase")
                        .on_click(model.command(Command::ShowRecoveryPhrase)),
                ),
        );
    card(
        tokens,
        "settings-identity",
        msg::keys_identity(),
        Some(msg::keys_identity_hint()),
        Some(
            button(tokens, msg::keys_use_another())
                .id("keys-use-another-identity")
                .on_click(model.command(Command::UseAnotherIdentity))
                .into(),
        ),
        LABEL + LABEL_GAP + FIELD,
        split(tokens, COLUMN_GAP, [fingerprint, storage]),
    )
}

/// One key: what it is, when it was added, and the button that removes it,
/// which waits while it does.
fn key_row(tokens: &Tokens, model: &ShellModel, key: &KeyEntry, removing: bool) -> Row {
    let glyph = match key.kind {
        KeyKind::Passkey => Icon::Fingerprint,
        KeyKind::HardwareKey => Icon::Key,
    };
    let remove = button(tokens, msg::common_remove()).id(format!("key-{}-remove", key.id));
    let remove = if removing {
        remove.opacity(UNAVAILABLE).waits()
    } else {
        remove.on_click(model.command(Command::RemoveKey(key.id)))
    };
    Row::new()
        .id(format!("key-{}", key.id))
        .width(FILL)
        .min_height(KEY_ROW)
        .padding_horizontal(12.0)
        .padding_vertical(10.0)
        .spacing(12.0)
        .align_items(Alignment::Center)
        .child(
            surfaced!(
                Row::new()
                    .size(32.0, 32.0)
                    .align_items(Alignment::Center)
                    .justify(lurq::layout::layout_kind::Justify::Center),
                Surface {
                    radius: RADIUS_CHIP,
                    ..tokens.card
                }
            )
            .child(icon(glyph, 16.0, tokens.text_secondary)),
        )
        .child(
            Column::new()
                .flex(1.0)
                .spacing(3.0)
                .child(text(TextRole::Label, tokens.text, &key.name))
                .child(paragraph(TextRole::Caption, tokens.text_muted, &key.detail).width(FILL)),
        )
        .child(remove)
}

/// "Your keys": the keys, the ways to add one, and the hardware key rule.
fn keys_card(tokens: &Tokens, model: &ShellModel, keys: &Keys) -> Stack {
    let offer = keys.offer;
    let mut add = Row::new().spacing(8.0);
    if offer.passkeys {
        // As tall as the line of the card's title, which clips them.
        add = add.child(
            filled(tokens)
                .id("keys-add-passkey")
                .height(HEAD_BUTTON)
                .padding_horizontal(12.0)
                .spacing(8.0)
                .align_items(Alignment::Center)
                .rounded(RADIUS_CONTROL)
                .on_click(model.command(Command::AddPasskey))
                .child(icon(Icon::Plus, 14.0, tokens.on_accent))
                .child(text(
                    TextRole::LabelStrong,
                    tokens.on_accent,
                    msg::keys_add_passkey(),
                )),
        );
    }
    if offer.hardware_keys {
        add = add.child(
            icon_text_button(tokens, Icon::Plus, msg::keys_add_hardware())
                .id("keys-add-hardware-key")
                .height(HEAD_BUTTON)
                .on_click(model.command(Command::AddHardwareKey)),
        );
    }
    let add: Element = add.into();

    let rows: Vec<Row> = keys
        .keys
        .iter()
        .map(|key| key_row(tokens, model, key, keys.removing.contains(&key.id)))
        .collect();
    let list_height = boxed_list_height(rows.len(), KEY_ROW);
    let rule = Column::new().child(
        surfaced!(
            Row::new()
                .width(FILL)
                .min_height(NOTICE)
                .padding_horizontal(12.0)
                .padding_vertical(10.0)
                .spacing(10.0)
                .align_items(Alignment::Center),
            tokens.card
        )
        .child(icon(Icon::Info, 14.0, tokens.text_secondary))
        .child(
            paragraph(
                TextRole::Caption,
                tokens.text_secondary,
                msg::keys_keep_two(),
            )
            .flex(1.0),
        ),
    );

    card(
        tokens,
        "settings-keys",
        msg::keys_title(),
        Some(msg::keys_hint()),
        Some(add),
        list_height.max(NOTICE),
        split(
            tokens,
            COLUMN_GAP,
            [
                Column::new().child(boxed_list(tokens, "keys-list", rows)),
                rule,
            ],
        ),
    )
}
