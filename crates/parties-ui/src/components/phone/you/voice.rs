//! "Voice and audio": from which loudness on the user is heard, with what the
//! microphone hears now under it, and how loud everybody else is.
//!
//! The state has the microphone listened to only while it is told that this
//! page is in front ([`places`](crate::components::phone::places)), and ends
//! a test once it is not.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Button, Column, Rect, Row, Stack},
    core::Signal,
    node::{Element, color::Color},
};

use super::{inside, scrolls};
use crate::{
    commands::Command,
    components::{
        icon::{Icon, icon},
        phone::{
            buttons::able,
            frame::{Frame, ICON},
            navigation::Navigation,
            panel::{panel, panels},
            setting_rows::{SETTING, grows, rows_panel, switch_row, words},
            slider::{KNOB, deaf_slider, slider},
        },
        surface::FILL,
        tokens,
    },
    model::VoiceSettings,
    msg,
    theme::{TextRole, Tokens, typography::paragraph},
    view_model::ShellModel,
};

/// Height of the bar of the level.
const LEVEL: f32 = 4.0;

pub(super) struct Voice {
    sensitivity_held: Signal<bool>,
    volume_held: Signal<bool>,
}

impl Component for Voice {
    type Props = Navigation;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            sensitivity_held: ctx.signal(false),
            volume_held: ctx.signal(false),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let model = ctx.props::<Navigation>().model().clone();
        let voice = model.voice();
        let mut content = inside(Column::new());
        if voice.no_microphone {
            // It says which: there is none, or the system does not let this
            // application hear one.
            let why = paragraph(TextRole::Detail, tokens.danger_label, &voice.input_device);
            content = content.child(why.id("phone-no-microphone").width(FILL));
        }
        let output = slider(
            &tokens,
            ("phone-output-volume", msg::voice_output_volume()),
            (
                model.output_volume_signal(),
                VoiceSettings::OUTPUT_VOLUME_RANGE,
            ),
            &msg::common_percent(voice.output_volume),
            &self.volume_held,
        );
        let content = content
            .child(self.sensitivity(&tokens, &model, &voice))
            .child(output);
        // Also while the user hears themselves: what it does is heard then.
        let is_on = voice.noise_suppression;
        let says = (
            msg::voice_noise_suppression(),
            Some(msg::voice_noise_suppression_hint()),
        );
        let noise = switch_row(&tokens, Some(Icon::Noise), says, is_on, SETTING)
            .id("phone-noise")
            .on_click(model.command(Command::SetNoiseSuppression(!is_on)));
        let test = test_row(&tokens, &voice).id("phone-test-microphone");
        let test = able(
            test,
            !voice.no_microphone,
            model.command(Command::TestMicrophone),
        );
        let page = panels()
            .child(panel(&tokens, content).id("phone-voice"))
            .child(rows_panel(&tokens, [noise.into(), test.into()]));
        scrolls(&tokens, &frame, page)
    }
}

impl Voice {
    fn sensitivity(&self, tokens: &Tokens, model: &ShellModel, voice: &VoiceSettings) -> Column {
        let sensitivity = slider(
            tokens,
            ("phone-sensitivity", msg::voice_sensitivity()),
            (model.sensitivity_signal(), VoiceSettings::SENSITIVITY_RANGE),
            &msg::common_decibels(voice.sensitivity_db),
            &self.sensitivity_held,
        );
        let hint = paragraph(
            TextRole::Detail,
            tokens.text_muted,
            msg::voice_sensitivity_hint(),
        );
        let part = Column::new()
            .width(FILL)
            .child(sensitivity)
            .child(level(tokens, voice))
            .child(hint.width(FILL).padding_top(8.0));
        if voice.no_microphone {
            deaf_slider(part)
        } else {
            part
        }
    }
}

/// What the microphone hears now, on the scale of the slider over it: what is
/// louder than that is lit.
fn level(tokens: &Tokens, voice: &VoiceSettings) -> Row {
    let heard = if voice.no_microphone {
        0.0
    } else {
        voice.input_level.clamp(0.0, 1.0)
    };
    let quiet = heard.min(voice.sensitivity_position());
    let part = |id: &'static str, share: f32, color: Color| {
        let place = Stack::new().id(id).height(LEVEL).flex(share);
        place.child(Rect::new(FILL, LEVEL).background(color))
    };
    let mut bar = Row::new()
        .width(FILL)
        .height(LEVEL)
        .rounded(LEVEL / 2.0)
        .clip()
        .background(tokens.switch_track);
    for (id, share, color) in [
        ("phone-level-quiet", quiet, tokens.text_muted),
        ("phone-level-heard", heard - quiet, tokens.accent),
        ("phone-level-rest", 1.0 - heard, tokens.switch_track),
    ] {
        if share > 0.0 {
            bar = bar.child(part(id, share, color));
        }
    }
    // The knob over it goes from half of itself to as much before the end.
    Row::new()
        .id("phone-level")
        .width(FILL)
        .padding_horizontal(KNOB / 2.0)
        .child(bar)
}

/// The row that lets the user hear themselves, and stops that.
fn test_row(tokens: &Tokens, voice: &VoiceSettings) -> Button {
    let row = grows(tokens, SETTING);
    if voice.microphone_test {
        let says = (msg::voice_stop_test(), tokens.accent);
        let warning = Some(msg::voice_test_headphones());
        row.child(icon(Icon::Mic, ICON, tokens.accent))
            .child(words(tokens, says, warning))
    } else {
        let says = (msg::voice_test_microphone(), tokens.text);
        row.child(icon(Icon::Play, ICON, tokens.text_secondary))
            .child(words(tokens, says, None))
    }
}
