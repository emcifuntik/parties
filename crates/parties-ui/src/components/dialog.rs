//! The layer a dialog lies in: a scrim over the window and the dialog in its
//! middle.
//!
//! The title bar under the scrim keeps working (the window can still be
//! moved and closed); a press on the scrim over the rest sends the dialog's
//! way out. One dialog is open at a time: the join dialog, the check of a
//! party's key that follows it, a dialog about a key, the picture being
//! adjusted, the share dialog, the camera menu, or one of the small dialogs
//! of a party.
//!
//! As the join dialog opens, the caret goes into its field: a join code on
//! the clipboard is one paste away.

use std::sync::atomic::{AtomicBool, Ordering};

use lurq::{
    app::{component::Component, ctx::Ctx, events::MouseEvent},
    components::{Rect, Stack},
    core::ElementRef,
    node::Element,
};

use super::{
    camera_menu, join_dialog, key_dialog, layer_host, music_menu, picture_crop, prompts,
    share_picker,
    surface::{FILL, glass},
    tokens, trust_dialog,
};
use crate::{
    commands::Command,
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
    /// The text input of the join dialog's code.
    join_code: ElementRef,
    /// The join dialog was open at the last render: the focus is given
    /// once as it opens, not on every keystroke, which would take it from
    /// the field of the name.
    join_open: AtomicBool,
}

impl Component for DialogLayer {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            join_code: ElementRef::new(),
            join_open: AtomicBool::new(false),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let window = ctx.window();
        let window = (window.logical_width(), window.logical_height());
        let join = model.join_dialog();
        let opens = !self.join_open.swap(join.is_some(), Ordering::Relaxed);
        let shown = if let Some(dialog) = join {
            if opens {
                ctx.focus(&self.join_code);
            }
            layer(
                &tokens,
                &model,
                window,
                ("join-dialog", join_dialog::size(&dialog)),
                join_dialog::content(&tokens, &model, &dialog, &self.join_code),
                Command::CancelJoin,
            )
        } else if let Some(trust) = model.trust() {
            layer(
                &tokens,
                &model,
                window,
                ("trust-dialog", trust_dialog::size(&trust)),
                trust_dialog::content(&tokens, &model, &trust),
                Command::CancelTrust,
            )
        } else if let Some(dialog) = model.key_dialog() {
            layer(
                &tokens,
                &model,
                window,
                ("key-dialog", key_dialog::size(&dialog)),
                key_dialog::content(&tokens, &model, &dialog),
                Command::KeyDialogCancel,
            )
        } else if let Some(crop) = model.crop() {
            layer(
                &tokens,
                &model,
                window,
                ("picture-crop", picture_crop::SIZE),
                picture_crop::content(&tokens, &model, &crop),
                Command::CancelCrop,
            )
        } else if let Some(share) = model.share() {
            layer(
                &tokens,
                &model,
                window,
                ("share-dialog", share_picker::SIZE),
                share_picker::content(&tokens, &model, &share),
                Command::CancelShare,
            )
        } else if let Some(menu) = model.camera_menu() {
            layer(
                &tokens,
                &model,
                window,
                ("camera-menu", camera_menu::size(&menu)),
                camera_menu::content(&tokens, &model, &menu),
                Command::CloseCameraMenu,
            )
        } else if let Some(menu) = model.music_menu() {
            layer(
                &tokens,
                &model,
                window,
                ("music-menu", music_menu::size(&menu)),
                music_menu::content(&tokens, &model, &menu),
                Command::CloseMusicMenu,
            )
        } else if let Some(prompt) = model.prompt() {
            let roles = model.party_admin().roles.list;
            layer(
                &tokens,
                &model,
                window,
                ("prompt", prompts::size(&prompt)),
                prompts::content(&tokens, &model, &prompt, &roles),
                Command::CancelPrompt,
            )
        } else {
            // No dialog: the one that was open leaves from the host.
            return layer_host(None);
        };
        layer_host(Some(shown.into()))
    }
}

/// The scrim and a dialog of `size` around `content` in the middle of a
/// window of `window` logical pixels. A press on the scrim sends `way_out`.
fn layer(
    tokens: &Tokens,
    model: &ShellModel,
    window: (f32, f32),
    (id, size): (&'static str, (f32, f32)),
    content: impl Into<Element>,
    way_out: Command,
) -> Stack {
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
                .on_click(model.command(way_out)),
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
