//! The button of the viewer that saves its picture. It says how far that is
//! and what became of it.

use std::sync::{Mutex, PoisonError};

use lurq::{
    app::{
        ctx::{Ctx, Timeout},
        window::Haptic,
    },
    components::{Button, Stack},
    core::Signal,
    layout::Alignment,
    node::color::Color,
};

use crate::{
    commands::Command,
    components::{
        control::{Said, control},
        icon::{Icon, icon},
        phone::{
            buttons::{able, wide_button},
            frame::{GAP, ICON, TARGET},
            over_picture::over_button,
            ring::{RING, ring},
        },
        stream_fullscreen::FULLSCREEN_BAR_LINGER,
        surface::surfaced,
    },
    model::{PictureViewer, Transfer},
    msg,
    theme::{
        Surface, TextRole, Tokens,
        tokens::RADIUS_CONTROL,
        typography::{figures, fixed},
    },
    view_model::ShellModel,
};

/// The cross in the ring.
const CROSS: f32 = 16.0;
/// Beside a word, and beside the sign after it.
const BESIDE_WORD: f32 = 14.0;
const BESIDE_SIGN: f32 = 11.0;

/// Says for a while that the picture was saved, once that ended under the
/// eyes of who looks at it.
pub(super) struct JustSaved {
    says: Signal<bool>,
    goes: Timeout,
    /// The picture that was drawn last, and how far saving it was.
    before: Mutex<Option<(u64, Transfer)>>,
}

impl JustSaved {
    pub(super) fn new(ctx: &mut Ctx) -> Self {
        let says = ctx.signal(false);
        // As long as what lies over a picture stays by itself.
        let goes = ctx.create_timeout(FULLSCREEN_BAR_LINGER, {
            let says = says.clone();
            move || says.set(false)
        });
        Self {
            says,
            goes,
            before: Mutex::default(),
        }
    }

    /// Whether to say so of the picture in `viewer`. A render that asks
    /// follows it.
    pub(super) fn is_said(&self, ctx: &Ctx, viewer: &PictureViewer) -> bool {
        let now = (viewer.attachment, viewer.download);
        let mut before = self.before.lock().unwrap_or_else(PoisonError::into_inner);
        let before = before.replace(now);
        let ended = before.is_some_and(|(picture, download)| {
            picture == now.0 && download != Transfer::Done && now.1 == Transfer::Done
        });
        if ended {
            self.goes.restart();
            self.says.set(true);
            ctx.window().haptic(Haptic::Light);
        } else if before != Some(now) && self.says.get_untracked() {
            self.goes.cancel();
            self.says.set(false);
        }
        self.says.get()
    }
}

/// What the button says and does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Saving {
    /// Saves the picture, also once more.
    Offered,
    /// Stops it.
    Running(u8),
    /// It is here since a moment. There is nothing to do.
    Said,
    /// Saves it again.
    BrokeOff,
}

impl Saving {
    pub(super) const fn of(viewer: &PictureViewer, is_just_saved: bool) -> Self {
        match viewer.download {
            Transfer::Running(percent) => Self::Running(percent),
            Transfer::Failed => Self::BrokeOff,
            Transfer::Done if is_just_saved => Self::Said,
            Transfer::Done | Transfer::Idle => Self::Offered,
        }
    }

    /// Whether the button answers. Nothing comes from a party that is lost, but
    /// what is on its way can be stopped.
    pub(super) const fn is_able(self, is_lost: bool) -> bool {
        match self {
            Self::Offered | Self::BrokeOff => !is_lost,
            Self::Running(_) | Self::Said => true,
        }
    }

    /// `button`, which shows this, with what a press does.
    fn acts(
        self,
        button: Button,
        model: &ShellModel,
        viewer: &PictureViewer,
        is_lost: bool,
    ) -> Button {
        let save = model.command(Command::DownloadAttachment(viewer.attachment));
        match self {
            Self::Offered | Self::BrokeOff => able(
                button.called(&msg::control_download(&viewer.name)),
                self.is_able(is_lost),
                save,
            ),
            Self::Running(_) => button
                .called(&msg::control_stop_download(&viewer.name))
                .on_click(model.command(Command::CancelDownload(viewer.attachment))),
            Self::Said => button.called(msg::phone_picture_saved()),
        }
    }
}

/// The button among what lies over the picture.
pub(super) fn save_button(
    tokens: &Tokens,
    model: &ShellModel,
    viewer: &PictureViewer,
    (saving, is_lost): (Saving, bool),
) -> Button {
    let button = match saving {
        Saving::Offered => over_button(tokens, tokens.text, Icon::Download),
        Saving::Running(percent) => {
            let inside = (RING - CROSS) / 2.0;
            let cross = icon(Icon::Close, CROSS, tokens.text);
            let ring = Stack::new()
                .id("phone-viewer-ring")
                .size(RING, RING)
                .child(ring(percent, tokens.switch_track, tokens.accent))
                .child(
                    cross
                        .id("phone-viewer-cross")
                        .absolute(inside, inside, CROSS, CROSS),
                );
            let after = (TARGET - RING) / 2.0;
            worded(tokens, tokens.text, &msg::common_percent(percent), after)
                .class("running")
                .child(ring)
        }
        Saving::Said => worded(tokens, tokens.text, msg::phone_picture_saved(), BESIDE_SIGN)
            .class("done")
            .child(icon(Icon::Check, ICON, tokens.accent)),
        Saving::BrokeOff => {
            let color = tokens.danger_label;
            worded(tokens, color, msg::phone_picture_not_saved(), BESIDE_SIGN)
                .class("failed")
                .child(icon(Icon::Retry, ICON, color))
        }
    };
    saving
        .acts(button, model, viewer, is_lost)
        .id("phone-viewer-save")
}

/// A button that says `word` before the sign it is given.
fn worded(tokens: &Tokens, color: Color, word: &str, after: f32) -> Button {
    let surface = Surface {
        radius: RADIUS_CONTROL,
        ..tokens.overlay_chip
    };
    let button = control(tokens)
        .height(TARGET)
        .padding_left(BESIDE_WORD)
        .padding_right(after)
        .spacing(GAP)
        .align_items(Alignment::Center);
    surfaced!(button, surface).child(figures(fixed(TextRole::Control, color, word)))
}

/// The same in the card that says that the picture cannot be shown.
pub(super) fn save_instead(
    tokens: &Tokens,
    model: &ShellModel,
    viewer: &PictureViewer,
    (saving, is_lost): (Saving, bool),
) -> Button {
    let percent;
    let (glyph, color, word) = match saving {
        Saving::Offered => (Icon::Download, tokens.text, msg::common_save()),
        Saving::Running(done) => {
            percent = msg::common_percent(done);
            (Icon::Close, tokens.text, percent.as_str())
        }
        Saving::Said => (Icon::Check, tokens.text, msg::phone_picture_saved()),
        Saving::BrokeOff => (
            Icon::Retry,
            tokens.danger_label,
            msg::phone_picture_not_saved(),
        ),
    };
    let button = wide_button(tokens, (tokens.control, color), Some(glyph), word);
    saving
        .acts(button, model, viewer, is_lost)
        .id("phone-viewer-save")
}
