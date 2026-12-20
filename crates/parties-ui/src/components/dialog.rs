//! The layer a dialog lies in: a scrim over the window and the dialog in its
//! middle.
//!
//! The title bar under the scrim keeps working (the window can still be
//! moved and closed); a press on the scrim over the rest leaves the dialog
//! the way Escape does (`model::layer`). One dialog is open at a time: the join dialog, the check of a
//! party's key that follows it, a dialog about a key, the picture being
//! adjusted, the share dialog, the camera menu, or one of the small dialogs
//! of a party.
//!
//! As a dialog opens, the keyboard is the dialog's: the caret goes into
//! its text field where it has one (a join code on the clipboard is one
//! paste away), and leaves the field it was in where it has none, so
//! that nothing typed lands under the scrim. Enter and Escape are not
//! handled here: the root of the window has the one handler for them
//! (`model::layer`).

use std::sync::{Mutex, PoisonError};

use lurq::{
    app::{component::Component, ctx::Ctx, events::MouseEvent},
    components::{Rect, Stack},
    node::Element,
};

use super::{
    camera_menu, join_dialog, key_dialog, layer_host, music_menu, picture_crop, prompts,
    share_picker,
    surface::{FILL, glass},
    tokens, trust_dialog,
};
use crate::{
    theme::{
        Animated, Enter, Exit, Glass, Tokens, metrics::TITLE_BAR_HEIGHT, tokens::RADIUS_PANEL,
    },
    view_model::ShellModel,
};

/// How far above the middle of the window a dialog sits.
const LIFT: f32 = 20.0;

/// The layer over the window while a dialog is open. The shell mounts it
/// once and for all; it follows the dialog's state itself, so that typing
/// in a dialog redraws the dialog and not the window, and so that a dialog
/// that closes can leave: the scrim fades and the dialog sinks back while
/// the window under them already takes the pointer.
pub(crate) struct DialogLayer {
    /// The dialog the last render showed, by its name: the keyboard is
    /// given once as a dialog opens, not on every keystroke, which would
    /// take it from a second field.
    shown: Mutex<Option<&'static str>>,
}

impl Component for DialogLayer {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            shown: Mutex::new(None),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let window = ctx.window();
        let window = (window.logical_width(), window.logical_height());
        let field = model.dialog_field();
        let join = model.join_dialog();
        let key = model.key_dialog();
        let prompt = model.prompt();
        // What is on show, by a name that changes when its fields do.
        let now = if join.is_some() {
            Some("join")
        } else if model.trust().is_some() {
            Some("trust")
        } else if let Some(dialog) = &key {
            Some(key_dialog::name(dialog))
        } else if model.crop().is_some() {
            Some("crop")
        } else if model.share().is_some() {
            Some("share")
        } else if model.camera_menu().is_some() {
            Some("camera")
        } else if model.music_menu().is_some() {
            Some("music")
        } else {
            prompt.as_ref().map(prompts::name)
        };
        let before = core::mem::replace(
            &mut *self.shown.lock().unwrap_or_else(PoisonError::into_inner),
            now,
        );
        if let Some(name) = now.filter(|_| now != before) {
            // The keyboard goes into the field of the dialog, and where
            // it has none it leaves the field it was in.
            if has_field(name) {
                ctx.focus(&field);
            } else {
                ctx.blur();
            }
        }
        let shown = if let Some(dialog) = join {
            layer(
                &tokens,
                &model,
                window,
                ("join-dialog", join_dialog::size(&dialog)),
                join_dialog::content(&tokens, &model, &dialog, &field),
            )
        } else if let Some(trust) = model.trust() {
            layer(
                &tokens,
                &model,
                window,
                ("trust-dialog", trust_dialog::size(&trust)),
                trust_dialog::content(&tokens, &model, &trust),
            )
        } else if let Some(dialog) = key {
            layer(
                &tokens,
                &model,
                window,
                ("key-dialog", key_dialog::size(&dialog)),
                key_dialog::content(&tokens, &model, &dialog),
            )
        } else if let Some(crop) = model.crop() {
            layer(
                &tokens,
                &model,
                window,
                ("picture-crop", picture_crop::SIZE),
                picture_crop::content(&tokens, &model, &crop),
            )
        } else if let Some(share) = model.share() {
            layer(
                &tokens,
                &model,
                window,
                ("share-dialog", share_picker::SIZE),
                share_picker::content(&tokens, &model, &share),
            )
        } else if let Some(menu) = model.camera_menu() {
            layer(
                &tokens,
                &model,
                window,
                ("camera-menu", camera_menu::size(&menu)),
                camera_menu::content(&tokens, &model, &menu),
            )
        } else if let Some(menu) = model.music_menu() {
            layer(
                &tokens,
                &model,
                window,
                ("music-menu", music_menu::size(&menu)),
                music_menu::content(&tokens, &model, &menu),
            )
        } else if let Some(prompt) = prompt {
            let roles = model.party_admin().roles.list;
            layer(
                &tokens,
                &model,
                window,
                ("prompt", prompts::size(&prompt)),
                prompts::content(&tokens, &model, &prompt, &roles),
            )
        } else {
            // No dialog: the one that was open leaves from the host.
            return layer_host(None);
        };
        layer_host(Some(shown.into()))
    }
}

/// Whether the dialog of this name has a text field for the keyboard
/// ([`ShellModel::dialog_field`]).
fn has_field(name: &str) -> bool {
    matches!(name, "join" | "key-name" | "key-pin") || prompts::has_field(name)
}

/// The scrim and a dialog of `size` around `content` in the middle of a
/// window of `window` logical pixels. A press on the scrim leaves the
/// dialog the way Escape does, by the one rule of the layers
/// ([`ShellModel::press_beside_dialog`]): a dialog that stays for Escape
/// stays for the press.
fn layer(
    tokens: &Tokens,
    model: &ShellModel,
    window: (f32, f32),
    (id, size): (&'static str, (f32, f32)),
    content: impl Into<Element>,
) -> Stack {
    let beside = model.clone();
    let (width, height) = size;
    let x = ((window.0 - width) / 2.0).max(0.0);
    // On whole pixels: a dialog as high as its content may be odd.
    let y = ((window.1 - height) / 2.0 - LIFT)
        .round()
        .max(TITLE_BAR_HEIGHT);
    let motion = tokens.motion;
    Stack::new()
        .id("dialog-layer")
        .absolute(0.0, 0.0, FILL, FILL)
        // The scrim fades; the dialog rises into place on it. A dialog
        // that follows another (the check of a key after a code) comes in
        // over the one that leaves.
        .entering(motion, Enter::Layer)
        .leaving(motion, Exit::Layer)
        .keeps_leaving()
        // Over the title bar the scrim only dims: presses go through to it.
        .child(
            Rect::new(FILL, TITLE_BAR_HEIGHT)
                .absolute(0.0, 0.0, FILL, TITLE_BAR_HEIGHT)
                .background(tokens.scrim)
                .pointer_events_none(),
        )
        .child(
            Rect::new(FILL, FILL)
                .id("dialog-scrim")
                .absolute(0.0, TITLE_BAR_HEIGHT, FILL, FILL)
                .background(tokens.scrim)
                .on_click(move |event: MouseEvent| {
                    event.stop_propagation();
                    beside.press_beside_dialog();
                }),
        )
        .child(
            glass(
                &Glass {
                    radius: RADIUS_PANEL,
                    ..tokens.menu
                },
                content,
            )
            .id(id)
            .key(id)
            .absolute(x, y, width, height)
            .entering(motion, Enter::Dialog)
            .leaving(motion, Exit::Dialog)
            // A press inside the dialog is not a press on the scrim.
            .on_click(|event: MouseEvent| event.stop_propagation()),
        )
}
