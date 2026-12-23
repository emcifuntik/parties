//! What the user does in a voice room: the microphone, the sound, and the way
//! out. The row stands in the place of the voice strip while the room is in
//! front.

use lurq::{
    app::{component::Component, ctx::Ctx, window::Haptic},
    components::{Button, Column, Row},
    layout::{Alignment, layout_kind::Justify, text_style::TextAlign},
    node::{Element, color::Color},
};

use super::{
    buttons::deaf,
    frame::{BAR_HEIGHT, GAP, ICON},
    navigation::Navigation,
    voice_strip::{felt, is_lost},
};
use crate::{
    commands::Command,
    components::{
        control::{Said, control},
        icon::{Icon, icon},
        surface::{FILL, surfaced},
        tokens,
    },
    model::SelfState,
    msg,
    theme::{
        Surface, TextRole, Tokens,
        tokens::RADIUS_CONTROL,
        typography::{paragraph, text},
    },
};

/// Height of the line that says a moderator holds something off, where it
/// takes one line.
pub(super) const HELD: f32 = 16.0;

/// Something of the user that is on or off, and what turns it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Switched {
    Mic,
    Sound,
}

impl Switched {
    pub(super) const fn is_on(self, me: &SelfState) -> bool {
        match self {
            Self::Mic => !me.muted && !me.server_muted,
            Self::Sound => !me.deafened && !me.server_deafened,
        }
    }

    /// Whether a moderator holds it off.
    pub(super) const fn is_held(self, me: &SelfState) -> bool {
        match self {
            Self::Mic => me.server_muted,
            Self::Sound => me.server_deafened,
        }
    }

    pub(super) const fn icon(self, on: bool) -> Icon {
        match (self, on) {
            (Self::Mic, true) => Icon::Mic,
            (Self::Mic, false) => Icon::MicOff,
            (Self::Sound, true) => Icon::Headphones,
            (Self::Sound, false) => Icon::SpeakerOff,
        }
    }

    /// The colour of its icon while it is on.
    pub(super) const fn color(self, tokens: &Tokens) -> Color {
        match self {
            Self::Mic => tokens.accent,
            Self::Sound => tokens.text,
        }
    }

    pub(super) const fn command(self) -> Command {
        match self {
            Self::Mic => Command::ToggleMute,
            Self::Sound => Command::ToggleDeafen,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Mic => msg::voice_mic(),
            Self::Sound => msg::voice_sound(),
        }
    }
}

/// The row of the controls.
pub(super) struct Controls;

impl Component for Controls {
    type Props = Navigation;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let window = ctx.window();
        let model = ctx.props::<Navigation>().model().clone();
        let me = model.me();
        let lost = is_lost(&model, &me);
        let off = (tokens.control_danger, tokens.danger_label);
        let mut row = Row::new()
            .id("phone-controls")
            .width(FILL)
            .height(BAR_HEIGHT)
            .spacing(GAP);
        for what in [Switched::Mic, Switched::Sound] {
            let on = what.is_on(&me);
            let look = match (what, on) {
                (_, false) => off,
                (Switched::Mic, true) => (tokens.control_lit, tokens.accent),
                (Switched::Sound, true) => (tokens.control, tokens.text),
            };
            let button = talk_button(&tokens, look, what.icon(on), what.label())
                .id(match what {
                    Switched::Mic => "phone-mic",
                    Switched::Sound => "phone-sound",
                })
                .switched(on);
            row = row.child(if lost || what.is_held(&me) {
                deaf(button)
            } else {
                let act = felt(&model, &window, what.command(), Haptic::Selection);
                button.on_click(act)
            });
        }
        let leave = talk_button(&tokens, off, Icon::Leave, msg::voice_leave()).id("phone-leave");
        // As on the strip: the engine comes back to the room by itself.
        row.child(if lost {
            deaf(leave)
        } else {
            leave.on_click(felt(&model, &window, Command::LeaveRoom, Haptic::Light))
        })
    }
}

fn talk_button(
    tokens: &Tokens,
    (surface, color): (Surface, Color),
    glyph: Icon,
    label: &str,
) -> Button {
    surfaced!(
        control(tokens).flex(1.0).height(FILL),
        Surface {
            radius: RADIUS_CONTROL,
            ..surface
        }
    )
    .child(
        Column::new()
            .size(FILL, FILL)
            .spacing(4.0)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .child(icon(glyph, ICON, color))
            .child(text(TextRole::Micro, color, label)),
    )
}

/// That a moderator holds the microphone or the sound off, for the place over
/// the controls.
pub(super) fn held_line(tokens: &Tokens, me: &SelfState) -> Option<Column> {
    let said = me.held_by_moderator()?;
    Some(
        Column::new().key("held").width(FILL).child(
            paragraph(TextRole::Caption, tokens.text_secondary, said)
                .id("phone-held")
                .width(FILL)
                .text_align(TextAlign::Center),
        ),
    )
}
