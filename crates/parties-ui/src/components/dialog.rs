//! The layer a dialog lies in: a scrim over the window and the dialog in its
//! middle.
//!
//! The title bar under the scrim keeps working (the window can still be
//! moved and closed); a press on the scrim over the rest sends the dialog's
//! way out. One dialog is open at a time: the join dialog, the check of a
//! party's key that follows it, a dialog about a key, the picture being
//! adjusted, the share dialog, the camera menu, or one of the small dialogs
//! of a party.

use lurq::{
    app::{component::Component, ctx::Ctx, events::MouseEvent},
    components::{Rect, Stack},
    node::Element,
};

use super::{
    camera_menu, join_dialog, key_dialog, picture_crop, prompts, share_picker,
    surface::{FILL, glass},
    tokens, trust_dialog,
};
use crate::{
    commands::Command,
    theme::{Glass, Tokens, metrics::TITLE_BAR_HEIGHT, tokens::RADIUS_PANEL},
    view_model::ShellModel,
};

/// How far above the middle of the window a dialog sits.
const LIFT: f32 = 20.0;

/// The layer over the window while a dialog is open. The shell mounts it;
/// it follows the dialog's state itself, so that typing in a dialog redraws
/// the dialog and not the window.
pub(crate) struct DialogLayer;

impl Component for DialogLayer {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let window = ctx.window();
        let window = (window.logical_width(), window.logical_height());
        if let Some(dialog) = model.join_dialog() {
            layer(
                &tokens,
                &model,
                window,
                ("join-dialog", join_dialog::size(&dialog)),
                join_dialog::content(&tokens, &model, &dialog),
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
            // Closed between two state updates: nothing to draw.
            Stack::new()
        }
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
    let y = ((window.1 - height) / 2.0 - LIFT).max(TITLE_BAR_HEIGHT);
    Stack::new()
        .id("dialog-layer")
        .absolute(0.0, 0.0, FILL, FILL)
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
            .absolute(x, y, width, height)
            // A press inside the dialog is not a press on the scrim.
            .on_click(|event: MouseEvent| event.stop_propagation()),
        )
}
