//! The views of the main window, split the way the design is split.
//!
//! - [`shell`]: the root; backdrop, window chrome and the view in it.
//! - [`title_bar`]: brand, switcher, update notice, window buttons.
//! - [`onboarding`]: the first run; creating an identity, bringing one
//!   back, saving the recovery phrase.
//! - [`home`]: the Home view; the user's parties, identity, "Add a party".
//! - [`dialog`]: the layer a dialog lies in, over the window.
//!   [`join_dialog`]: "Join a party", which Home opens. [`trust_dialog`]:
//!   the check of a party's key, which follows it. [`prompts`]: the small
//!   dialogs of a party (a new channel, a new name, a join code, a
//!   question). [`share_picker`]: "Share your screen". [`camera_menu`]:
//!   which camera to turn on. [`key_dialog`]: a
//!   passkey or a hardware key being made, asked for or named.
//!   [`picture_crop`]: "Adjust your picture".
//! - [`settings`]: the Settings view; its navigation, the Appearance page
//!   and what its pages are built from. The other pages: [`settings_account`]
//!   (Profile and Keys), [`settings_voice`], [`settings_video`],
//!   [`settings_hotkeys`], [`settings_app`], [`settings_storage`].
//! - [`channel_list`]: party header, voice rooms, text channels.
//! - [`voice_block`] and [`voice_menus`]: the profile and voice block with
//!   its Stream and presence menus.
//! - [`chat_panel`], [`message_list`], [`composer`]: the chat.
//!   [`file_name`]: the name of a file where it is too long for its place.
//! - [`room_stage`]: the voice room in the middle panel; a tile for everyone
//!   in it and for every stream. [`stream_view`]: the same panel while a
//!   stream is watched. [`pop_out`]: what the window of a stream that was
//!   popped out draws.
//! - [`diagnostics`]: the diagnostics card of a stream and of a share of
//!   the user, and the overlay that shows the session as a whole.
//! - [`member_list`]: the members panel. [`profile_card`]: the card of a
//!   member, which opens next to their row.
//! - [`notices`]: the banner of a reconnect and the short notices, over the
//!   view.
//! - [`party_settings`]: the settings of a party, shown in place of its
//!   channels and chat; its navigation and the Overview page. The other
//!   pages: [`party_channels`], [`party_roles`], [`party_members`],
//!   [`party_codes`], [`party_audit`].
//! - [`surface`], [`avatar`], [`icon`]: the pieces they are built from.
//!
//! Views hold no state of their own beyond element references: everything
//! they show comes from [`ShellModel`](crate::view_model::ShellModel) and
//! everything the user does leaves as a
//! [`Command`](crate::commands::Command).

pub mod avatar;
pub mod camera_menu;
pub mod channel_list;
pub mod chat_drawer;
pub mod chat_panel;
pub mod composer;
pub mod diagnostics;
pub mod dialog;
pub mod file_name;
pub mod home;
pub mod icon;
pub mod join_dialog;
pub mod key_dialog;
pub mod list_popup;
pub mod member_list;
pub mod message_list;
pub mod notices;
pub mod onboarding;
pub mod party_audit;
pub mod party_channels;
pub mod party_codes;
pub mod party_members;
pub mod party_roles;
pub mod party_settings;
pub mod picture_crop;
pub mod pop_out;
pub mod profile_card;
pub mod prompts;
pub mod qr;
pub mod room_stage;
pub mod settings;
pub mod settings_account;
pub mod settings_app;
pub mod settings_hotkeys;
pub mod settings_storage;
pub mod settings_video;
pub mod settings_voice;
pub mod share_picker;
pub mod shell;
pub mod stream_view;
pub mod surface;
pub mod title_bar;
pub mod trust_dialog;
pub mod voice_block;
pub mod voice_menus;

use lurq::{
    app::{ctx::Ctx, events::MouseEvent},
    components::Row,
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, color::Color},
};

use self::icon::{Icon, icon};
use crate::theme::{LightId, Tokens};

/// The tokens the shell provided for the current light. Reading them
/// subscribes the component, so it renders again when the light changes.
pub(crate) fn tokens(ctx: &mut Ctx) -> Tokens {
    ctx.use_context::<Tokens>()
        .unwrap_or_else(|| Tokens::for_light(LightId::default()))
}

/// Keeps a press on a control inside the title bar from starting a window
/// drag: the title bar listens for presses on everything it contains.
pub(crate) fn swallow_press(event: MouseEvent) {
    event.prevent_default();
    event.stop_immediate_propagation();
}

/// A square or rectangular button that shows one icon, with a hover fill.
pub(crate) fn icon_button(
    glyph: Icon,
    icon_size: f32,
    color: Color,
    (width, height): (f32, f32),
    radius: f32,
    hover: Color,
) -> Row {
    Row::new()
        .size(width, height)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .rounded(radius)
        .cursor(CursorIcon::Pointer)
        .hovered(move |style| style.background(hover))
        .child(icon(glyph, icon_size, color))
}
