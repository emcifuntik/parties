//! The card of a member: who they are in this party, their volume for the
//! user, and what a moderator can do to them.
//!
//! It opens from a row of the members panel and stands next to the panel,
//! at the top of the stage, in a layer of the shell. A press outside it
//! closes it and does nothing else, as with a menu. It is not a lurq popup:
//! a picture inside a popup was not drawn when this was built (lurq 0.61).
//! A card that a key opened takes the keyboard as a dialog does, and gives
//! it back to the row it was opened from.

use std::sync::{Mutex, PoisonError};

use lurq::{
    app::{component::Component, ctx::Ctx, events::MouseEvent},
    components::{Button, Column, Modal, Rect, Row, Spacer, Stack},
    layout::{Alignment, layout_kind::Justify},
    node::{Element, padding::Padding},
};

use super::{
    avatar::{AvatarLook, avatar},
    control::{Grouped, Named, Said, control, entered_by_keys},
    icon::{Icon, icon},
    icon_button, layer_host,
    party_settings::{Tall, role_color},
    settings_voice::slider,
    surface::{FILL, glass, surfaced},
    tokens,
};
use crate::{
    commands::{AdminCommand, Command},
    model::{MemberKey, Presence, ProfileCard, Role},
    msg,
    theme::{
        Animated, Enter, Exit, Surface, TextRole, Tokens,
        metrics::{PANEL_GAP, SIDE_PANEL_WIDTH, TITLE_BAR_HEIGHT},
        typography::text,
    },
    view_model::ShellModel,
};

pub(crate) const WIDTH: f32 = 310.0;
/// Space between the card and the members panel, and between the title bar
/// and the card.
const GAP: f32 = 9.0;
const TOP: f32 = 69.0;
const PADDING: f32 = 16.0;
/// Side of the picture at the top of the card.
const PICTURE: f32 = 64.0;
/// Height of a fact about the member: a name and its value.
const FACT: f32 = 26.0;
/// Width of the names of the facts.
const FACT_NAME: f32 = 101.0;
const BUTTON: f32 = 36.0;

/// A hairline with the space above and below it.
fn rule(tall: Tall, tokens: &Tokens, above: f32, below: f32) -> Tall {
    tall.gap(above)
        .push(Rect::new(FILL, 1.0).background(tokens.hairline), 1.0)
        .gap(below)
}

fn fact(tokens: &Tokens, name: &str, value: impl Into<Element>) -> Row {
    Row::new()
        .width(FILL)
        .height(FACT)
        .align_items(Alignment::Center)
        .child(Row::new().min_width(FACT_NAME).child(text(
            TextRole::Caption,
            tokens.text_muted,
            name,
        )))
        .child(value)
}

/// A button of the card with a glyph and a word.
fn action(tokens: &Tokens, id: &'static str, glyph: Icon, label: &str, danger: bool) -> Button {
    let hover = tokens.control_hover.fill;
    let (surface, color) = if danger {
        (tokens.control_danger, tokens.danger_label)
    } else {
        (tokens.control, tokens.text)
    };
    let button = surfaced!(
        control(tokens)
            .id(id)
            .height(BUTTON)
            .padding_horizontal(12.0)
            .spacing(8.0)
            .align_items(Alignment::Center)
            .justify(Justify::Center),
        surface
    )
    .child(icon(glyph, 14.0, color))
    .child(text(TextRole::Label, color, label));
    if danger {
        button
    } else {
        button.hover_tint(hover)
    }
}

/// The layer the card lies in. The shell mounts it while a card is open.
pub(crate) struct ProfileCardLayer {
    /// Whether a key opened the card on show; `None` while none is.
    by_key: Mutex<Option<bool>>,
}

impl Component for ProfileCardLayer {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            by_key: Mutex::new(None),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let mut by_key = self.by_key.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(open) = model.profile_card() else {
            *by_key = None;
            // Closed: the card that was open leaves from the host.
            return layer_host(None);
        };
        let by_key = *by_key.get_or_insert_with(|| model.pressed_by_key());
        let motion = tokens.motion;
        let roles = model.party_admin().roles;
        let role = open.role.and_then(|role| roles.get(role));
        let (content, height) = card(&tokens, &model, &open, role);
        // Next to the members panel, or at the edge when the panel is hidden.
        let width = ctx.window().logical_width();
        let panel = if model.members_panel_open() {
            SIDE_PANEL_WIDTH
        } else {
            0.0
        };
        let x = (width - PANEL_GAP - panel - GAP - WIDTH).max(0.0);
        let layer = Stack::new()
            .id("profile-card-layer")
            .absolute(0.0, 0.0, FILL, FILL)
            .leaving(motion, Exit::Fade)
            .keeps_leaving()
            .child(
                Rect::new(FILL, FILL)
                    .id("profile-card-outside")
                    .absolute(0.0, TITLE_BAR_HEIGHT, FILL, FILL)
                    .on_click(model.command(Command::CloseMenus)),
            )
            .child(
                content
                    // The card of another member comes in anew.
                    .key(format!("profile-card-{}", open.user.0))
                    .absolute(x, TITLE_BAR_HEIGHT + TOP, WIDTH, height)
                    .entering(motion, Enter::MenuBelow)
                    .leaving(motion, Exit::Fade)
                    // A press inside the card is not a press outside it.
                    .on_click(|event: MouseEvent| event.stop_propagation()),
            );
        layer_host(Some(if by_key {
            Modal::new(layer)
                .dismiss_on_escape(false)
                .takes_focus(true)
                .into()
        } else {
            entered_by_keys(ctx, move || model.profile_card_user().is_some(), layer).into()
        }))
    }
}

/// The card of `card.user` and its height. `role` is the role its badge
/// names.
fn card(
    tokens: &Tokens,
    model: &ShellModel,
    card: &ProfileCard,
    role: Option<&Role>,
) -> (Stack, f32) {
    let user = card.user;
    let offline = card.presence == Presence::Offline;

    let mut name = Row::new()
        .spacing(8.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::HeadingLarge, tokens.text, &card.name).id("profile-card-name"));
    if let Some(role) = role {
        name = name.child(
            surfaced!(
                Row::new()
                    .id("profile-card-role")
                    .height(20.0)
                    .padding_horizontal(7.0)
                    .spacing(5.0)
                    .align_items(Alignment::Center),
                Surface {
                    radius: 6.0,
                    ..tokens.control
                }
            )
            .child(
                Rect::new(7.0, 7.0)
                    .rounded(3.5)
                    .background(role_color(tokens, role.color)),
            )
            .child(text(TextRole::Micro, tokens.text_secondary, &role.name)),
        );
    }
    let head = Row::new()
        .width(FILL)
        .height(PICTURE)
        .spacing(13.0)
        .align_items(Alignment::Center)
        .child(avatar(
            tokens,
            &card.avatar,
            AvatarLook::plain(PICTURE)
                .presence(card.presence)
                .dimmed(offline),
        ))
        .child(Column::new().flex(1.0).spacing(4.0).child(name).child(
            text(TextRole::Caption, tokens.text_secondary, &card.status).id("profile-card-status"),
        ));

    let (key_icon, key_color) = match card.key {
        MemberKey::Hardware => (Icon::ShieldCheck, tokens.accent),
        MemberKey::Software => (Icon::Key, tokens.text_muted),
    };
    let mut content = rule(Tall::new().push(head, PICTURE), tokens, 13.0, 10.0).push(
        fact(
            tokens,
            msg::member_since(),
            text(TextRole::Detail, tokens.text, &card.member_since),
        ),
        FACT,
    );
    // What the party does not tell about a member is not drawn: neither a
    // row without a value nor a button that would copy nothing. A party
    // of this protocol tells nothing of a member's key and of how they
    // joined.
    if !card.fingerprint.is_empty() {
        content = content
            .push(
                fact(
                    tokens,
                    msg::member_key(),
                    Row::new()
                        .spacing(8.0)
                        .align_items(Alignment::Center)
                        .child(icon(key_icon, 14.0, key_color))
                        .child(text(TextRole::Detail, tokens.text, card.key.label())),
                ),
                FACT,
            )
            .push(
                fact(
                    tokens,
                    msg::member_fingerprint(),
                    Row::new()
                        .flex(1.0)
                        .spacing(6.0)
                        .align_items(Alignment::Center)
                        .child(
                            text(TextRole::Code, tokens.text, &card.fingerprint)
                                .id("profile-card-fingerprint"),
                        )
                        .child(
                            icon_button(
                                tokens,
                                Icon::Copy,
                                12.0,
                                tokens.text_muted,
                                (22.0, 22.0),
                                6.0,
                                tokens.row_hover.fill,
                            )
                            .id("profile-card-copy")
                            .on_click(model.command(Command::CopyMemberFingerprint))
                            .named(msg::control_copy_fingerprint()),
                        ),
                ),
                FACT,
            );
    }
    if !card.joined_with.is_empty() {
        content = content.push(
            fact(
                tokens,
                msg::member_joined_with(),
                text(TextRole::Detail, tokens.text, &card.joined_with),
            ),
            FACT,
        );
    }

    if !card.is_self {
        let muted = card.muted_for_me;
        let mute = surfaced!(
            control(tokens)
                .switched(muted)
                .id("profile-card-mute")
                .width(FILL)
                .height(BUTTON)
                .spacing(8.0)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .on_click(model.command(Command::SetMutedForMe(!muted))),
            if muted {
                tokens.control_lit
            } else {
                tokens.control
            }
        )
        .child(icon(
            Icon::SpeakerOff,
            14.0,
            if muted { tokens.accent } else { tokens.text },
        ))
        .child(text(
            TextRole::Label,
            tokens.text,
            if muted {
                msg::member_muted_for_me()
            } else {
                msg::member_mute_for_me()
            },
        ));
        content = rule(content, tokens, 9.0, 14.0)
            .push(
                Row::new()
                    .width(FILL)
                    .height(20.0)
                    .align_items(Alignment::Center)
                    .child(text(TextRole::Label, tokens.text, msg::member_volume()))
                    .child(Spacer::new().flex(1.0))
                    .child(
                        text(
                            TextRole::Caption,
                            tokens.text_muted,
                            &format!("{}%", card.volume),
                        )
                        .id("profile-card-volume-value"),
                    ),
                20.0,
            )
            .gap(6.0)
            .push(
                slider(
                    tokens,
                    ("profile-card-volume", msg::member_volume()),
                    model.card_volume_signal(),
                    (0, ProfileCard::VOLUME_MAX),
                ),
                18.0,
            )
            .gap(15.0)
            .push(if muted { mute.class("on") } else { mute }, BUTTON);
    }

    // Only what the user may do to this member: nothing to the owner or to
    // anybody of the same rank or higher.
    let actions = card.actions;
    if actions.moderates() && !card.is_self {
        let server_muted = card.server_muted;
        let mut buttons = Row::new().width(FILL).height(BUTTON).spacing(8.0).arrows();
        if actions.mute {
            buttons = buttons.child(
                action(
                    tokens,
                    "profile-card-server-mute",
                    Icon::MicOff,
                    if server_muted {
                        msg::member_unmute()
                    } else {
                        msg::member_server_mute()
                    },
                    false,
                )
                .on_click(model.admin(AdminCommand::SetServerMute(user, !server_muted))),
            );
        }
        if actions.kick {
            buttons = buttons.child(
                action(
                    tokens,
                    "profile-card-kick",
                    Icon::Kick,
                    msg::member_kick(),
                    true,
                )
                .on_click(model.admin(AdminCommand::KickMember(user))),
            );
        }
        if actions.ban {
            buttons = buttons.child(
                action(
                    tokens,
                    "profile-card-ban",
                    Icon::Ban,
                    msg::member_ban(),
                    true,
                )
                .on_click(model.admin(AdminCommand::BanMember(user))),
            );
        }
        content = rule(content, tokens, 15.0, 14.0)
            .push(
                Row::new()
                    .height(16.0)
                    .align_items(Alignment::Center)
                    .child(text(
                        TextRole::Caption,
                        tokens.text_muted,
                        msg::member_moderation(),
                    )),
                16.0,
            )
            .gap(7.0)
            .push(buttons, BUTTON);
    }

    let (column, height) = content.finish();
    let height = PADDING * 2.0 - 3.0 + height;
    let card = glass(
        &tokens.menu,
        column.padding_custom(
            Padding::new()
                .top(PADDING)
                .right(PADDING)
                .bottom(PADDING - 3.0)
                .left(PADDING),
        ),
    )
    .id("profile-card")
    .width(WIDTH)
    .height(height);
    (card, height)
}
