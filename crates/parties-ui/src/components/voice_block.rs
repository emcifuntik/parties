//! The block at the bottom of the left panel: the mini profile (picture
//! with presence, name, the room the user is in, latency), the call
//! controls (Mic, Sound, Leave) and the Stream button.
//!
//! The room, the controls and the Stream button are those of the user's
//! voice, which may be in another party than the one in front: the line
//! under the name then says which ("In Lounge \u{b7} Night Shift"). A
//! button a moderator holds off is drawn off and does nothing, and a line
//! under the controls says so.
//!
//! Two menus open upwards from it and are never open together: the
//! presence menu (from the profile line) and the Stream menu (from the
//! Stream button). They live in [`super::voice_menus`].

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Button, Column, Placement, Row},
    core::ElementRef,
    layout::{Alignment, layout_kind::Justify},
    node::{Element, color::Color},
};

use super::{
    avatar::{AvatarLook, avatar},
    control::{Grouped, Off, Said, control, hangs},
    icon::{Icon, icon},
    menu_above,
    surface::{FILL, surfaced},
    tokens,
    voice_menus::{presence_menu, stream_menu},
};
use crate::{
    commands::Command,
    model::{SelfState, StreamSource},
    msg,
    theme::{
        Animated, Surface, TextRole, Tokens,
        tokens::RADIUS_CHIP,
        typography::{figures, fixed, text},
    },
    view_model::ShellModel,
};

/// Height of a button of the block.
const BUTTON: f32 = 34.0;
/// Padding inside the block.
const PADDING: f32 = 10.0;
/// Space between the block (or the Stream button) and a menu above it.
const MENU_GAP: f32 = 6.0;
/// Opacity of a control that has nothing to act on (no room joined).
const INERT: f32 = 0.4;

/// The figures the place of the latency holds: what a line has short of
/// that many moves nothing beside it.
const LATENCY_FIGURES: usize = 3;
/// A space as wide as a figure where the figures are all of one width.
const FIGURE_SPACE: &str = "\u{2007}";

/// "24 ms", as wide as "124 ms": the name gives way to it, and the mark
/// beside it stays where it is.
fn latency_text(milliseconds: u32) -> String {
    let figures = milliseconds.to_string().len();
    let short = LATENCY_FIGURES.saturating_sub(figures);
    FIGURE_SPACE.repeat(short) + &msg::common_milliseconds(milliseconds)
}

pub(crate) struct VoiceBlock {
    /// The profile line: trigger and anchor of the presence menu.
    profile: ElementRef,
    /// The Stream button: trigger and anchor of the Stream menu.
    stream: ElementRef,
}

impl Component for VoiceBlock {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            profile: ElementRef::new(),
            stream: ElementRef::new(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let me = model.me();

        let mut block = surfaced!(
            Column::new()
                .id("voice-block")
                .width(FILL)
                .padding(PADDING)
                .spacing(10.0),
            tokens.block
        )
        .child(self.profile_line(&tokens, &model, &me))
        .child(call_controls(&tokens, &model, &me));
        // Why a button is off that the user cannot turn on.
        if let Some(held) = me.held_by_moderator() {
            block = block
                .child(text(TextRole::Caption, tokens.text_muted, held).id("held-by-moderator"));
        }
        block
            .child(self.stream_button(&tokens, &model, &me))
            // The profile line sits `PADDING` inside the block; the menu is as
            // wide as the block and starts `MENU_GAP` above it.
            .child(
                hangs(
                    ctx,
                    &model,
                    self.profile.clone(),
                    model.presence_menu_signal(),
                    menu_above(&tokens, presence_menu(&tokens, &model, me.presence)),
                )
                .placement(Placement::TopStart)
                .offset(-PADDING, PADDING + MENU_GAP),
            )
            .child(
                hangs(
                    ctx,
                    &model,
                    self.stream.clone(),
                    model.stream_menu_signal(),
                    menu_above(&tokens, stream_menu(&tokens, &model, me.streams)),
                )
                .placement(Placement::Top)
                .match_anchor_width(true)
                .offset(0.0, MENU_GAP),
            )
    }
}

impl VoiceBlock {
    fn profile_line(&self, tokens: &Tokens, model: &ShellModel, me: &SelfState) -> Row {
        let place = me.place();
        let mut line = Row::new()
            .width(FILL)
            .spacing(8.0)
            .align_items(Alignment::Center)
            // lurq clips a container's children to it. The presence dot
            // hangs a pixel over the picture, which is as high as these two
            // rows: without this they cut the dot's lower edge off.
            .overflow_visible()
            .child(
                control(tokens)
                    .id("profile-line")
                    .flex(1.0)
                    .spacing(8.0)
                    .align_items(Alignment::Center)
                    .overflow_visible()
                    // Rounded for the ring the keyboard's focus draws; it
                    // has no fill of its own.
                    .corner_radius(RADIUS_CHIP)
                    .ref_element(self.profile.clone())
                    .on_click(model.command(Command::TogglePresenceMenu))
                    .child(avatar(
                        tokens,
                        &me.avatar,
                        AvatarLook::plain(34.0).presence(me.presence),
                    ))
                    .child(
                        // The rest of the line, and no more: a long name is
                        // cut here, now that the line itself cuts nothing.
                        Column::new()
                            .flex(1.0)
                            .child(text(TextRole::HeadingSmall, tokens.text, &me.name))
                            .child(
                                text(TextRole::Caption, tokens.text_muted, &place)
                                    .id("voice-place"),
                            ),
                    ),
            );
        if let Some(latency) = me.latency_ms {
            line = line.child(
                Row::new()
                    .spacing(6.0)
                    .align_items(Alignment::Center)
                    .child(icon(Icon::Signal, 16.0, tokens.online).id("voice-latency-mark"))
                    .child(
                        figures(fixed(
                            TextRole::Control,
                            tokens.text_secondary,
                            &latency_text(latency),
                        ))
                        .id("voice-latency"),
                    ),
            );
        }
        line
    }

    fn stream_button(&self, tokens: &Tokens, model: &ShellModel, me: &SelfState) -> Button {
        let live: Vec<StreamSource> = StreamSource::ALL
            .into_iter()
            .filter(|source| me.streams.is_live(*source))
            .collect();
        let label = match live.as_slice() {
            [] => msg::voice_stream().to_owned(),
            [StreamSource::Screen] => msg::voice_screen_live().to_owned(),
            [StreamSource::Camera] => msg::voice_camera_live().to_owned(),
            [StreamSource::Music] => msg::voice_music_live().to_owned(),
            many => msg::voice_streams_live(many.len()),
        };
        let (surface, icon_color, label_color) = if live.is_empty() {
            (tokens.control, tokens.text, tokens.text)
        } else {
            (tokens.control_lit, tokens.accent, tokens.accent_text)
        };
        let button = button(tokens, surface, live.is_empty())
            .id("stream-button")
            .width(FILL)
            .spacing(6.0)
            .ref_element(self.stream.clone())
            .child(icon(Icon::Stream, 16.0, icon_color))
            .child(text(TextRole::Control, label_color, &label))
            .child(icon(Icon::CaretUp, 11.0, tokens.text_muted));
        if me.room.is_some() {
            button.on_click(model.command(Command::ToggleStreamMenu))
        } else {
            button.opacity(INERT).off()
        }
    }
}

/// A labelled button of the block. `hover` adds the neutral hover fill;
/// tinted buttons keep their tint.
fn button(tokens: &Tokens, surface: Surface, hover: bool) -> Button {
    let row = surfaced!(
        control(tokens)
            .height(BUTTON)
            .align_items(Alignment::Center)
            .justify(Justify::Center),
        surface
    );
    if hover {
        let fill = tokens.control_hover.fill;
        row.hover_tint(fill)
    } else {
        row
    }
}

fn call_controls(tokens: &Tokens, model: &ShellModel, me: &SelfState) -> Row {
    // `held`: a moderator holds it off, and the user cannot turn it on.
    let toggle = |id: &'static str,
                  (off, held): (bool, bool),
                  glyphs: (Icon, Icon),
                  label: &str,
                  command: Command| {
        let off = off || held;
        let (surface, glyph, icon_color, label_color): (Surface, Icon, Color, Color) = if off {
            (
                tokens.control_danger,
                glyphs.1,
                tokens.danger_icon,
                tokens.danger_label,
            )
        } else {
            (tokens.control, glyphs.0, tokens.text, tokens.text)
        };
        let mut control = button(tokens, surface, !off)
            .id(id)
            .switched(!off)
            .flex(1.0)
            .spacing(5.0)
            .child(icon(glyph, 16.0, icon_color))
            .child(text(TextRole::Control, label_color, label));
        control = if held {
            control.class("held").opacity(INERT).off()
        } else {
            control.on_click(model.command(command))
        };
        if off {
            control = control.class("off");
        }
        control
    };

    let leave = button(tokens, tokens.control_danger, false)
        .id("leave-button")
        .flex(1.0)
        .spacing(5.0)
        .child(icon(Icon::Leave, 16.0, tokens.danger_icon))
        .child(text(
            TextRole::Control,
            tokens.danger_label,
            msg::voice_leave(),
        ));
    let leave = if me.room.is_some() {
        leave.on_click(model.command(Command::LeaveRoom))
    } else {
        leave.opacity(INERT).off()
    };

    Row::new()
        .width(FILL)
        .spacing(6.0)
        .arrows()
        .child(toggle(
            "mic-button",
            (me.muted, me.server_muted),
            (Icon::Mic, Icon::MicOff),
            msg::voice_mic(),
            Command::ToggleMute,
        ))
        .child(toggle(
            "sound-button",
            (me.deafened, me.server_deafened),
            (Icon::Headphones, Icon::SpeakerOff),
            msg::voice_sound(),
            Command::ToggleDeafen,
        ))
        .child(leave)
}
