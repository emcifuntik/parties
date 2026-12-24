//! The Voice and audio page of Settings: the microphone (device, level,
//! sensitivity, how it opens, what cleans it up) and the output (device,
//! volume).
//!
//! The two sliders edit their values in place, as text inputs do; everything
//! else leaves as a [`Command`]. The device fields show the device in use
//! and open the list to pick another from.
//!
//! The two tests in the heads of the cards say that they run: "Test
//! microphone" reads "Stop test" while the user hears their microphone
//! ([`VoiceSettings::microphone_test`]), and "Test output" reads "Playing"
//! while the test sound plays ([`VoiceSettings::output_test`]).
//!
//! Without a microphone ([`VoiceSettings::no_microphone`]) the field of the
//! input device says so and opens nothing, and what only a microphone gives
//! (its test, its level, the sensitivity) is dimmed and inert, as controls
//! with nothing to act on are elsewhere in the window. The output is not
//! touched by it.

use lurq::{
    components::{Button, Column, Rect, Row, Slider, Spacer, Stack, Text},
    core::Signal,
    layout::{Alignment, layout_kind::Justify},
    node::{Element, color::Color},
};

use super::{
    control::{Grouped, Off, Said, control, still},
    icon::{Icon, icon},
    list_popup::opens_list,
    settings::{card, switch},
    split,
    surface::{FILL, surfaced},
};
use crate::{
    commands::Command,
    model::{InputMode, ListField, VoiceSettings},
    msg,
    theme::{
        Animated, Surface, TextRole, Tokens,
        tokens::RADIUS_CONTROL,
        typography::{paragraph, text},
    },
    view_model::ShellModel,
};

/// Space between the two columns of a card.
const COLUMN_GAP: f32 = 48.0;
/// Height of a field label, and from it to the control under it.
const LABEL: f32 = 16.0;
const LABEL_GAP: f32 = 10.0;
/// Height of a device field.
const FIELD: f32 = 42.0;
/// The level meter: its bars and its height.
const METER_BARS: usize = 40;
const METER_HEIGHT: f32 = 44.0;
/// Height of a slider's row; the thumb is as tall.
const SLIDER: f32 = 16.0;
/// Height of an input mode card.
const MODE_CARD: f32 = 70.0;
/// Height of a row with a switch: two lines of text.
const SWITCH_ROW: f32 = 36.0;
/// Heights of the two cards' bodies: both columns of "Input" are as tall.
const INPUT_BODY: f32 = 320.0;
const OUTPUT_BODY: f32 = LABEL + LABEL_GAP + FIELD;
/// How much of a control shows that has nothing to act on: what the window
/// dims such controls to everywhere.
pub(crate) const UNAVAILABLE: f32 = 0.45;

/// The cards of the page, top to bottom.
pub(crate) fn voice_cards(tokens: &Tokens, model: &ShellModel) -> [Stack; 2] {
    let voice = model.voice();
    [
        input_card(tokens, model, &voice),
        output_card(tokens, model, &voice),
    ]
}

/// A neutral button with an icon: in the head of a card, or at the end of a
/// row.
pub(crate) fn icon_text_button(tokens: &Tokens, glyph: Icon, label: &str) -> Button {
    let hover = tokens.control_hover.fill;
    surfaced!(
        control(tokens)
            .height(34.0)
            .padding_horizontal(12.0)
            .spacing(7.0)
            .align_items(Alignment::Center)
            .hover_tint(hover),
        tokens.control
    )
    .child(icon(glyph, 13.0, tokens.text))
    .child(text(TextRole::Label, tokens.text, label))
}

/// The button of a device test, in the head of its card: what starts the
/// test (`idle`), and while the test runs what it says then (`running`),
/// with its icon in the accent colour and the class `on`.
fn test_button(tokens: &Tokens, on: bool, idle: (Icon, &str), running: (Icon, &str)) -> Button {
    if !on {
        return icon_text_button(tokens, idle.0, idle.1);
    }
    let hover = tokens.control_hover.fill;
    surfaced!(
        control(tokens)
            .class("on")
            .height(34.0)
            .padding_horizontal(12.0)
            .spacing(7.0)
            .align_items(Alignment::Center)
            .hovered(move |style| style.background(hover)),
        tokens.control
    )
    .child(icon(running.0, 13.0, tokens.accent))
    .child(text(TextRole::Label, tokens.text, running.1))
}

pub(crate) fn field_label(tokens: &Tokens, label: &str) -> Row {
    Row::new()
        .height(LABEL)
        .align_items(Alignment::Center)
        .child(text(TextRole::Control, tokens.text_secondary, label))
}

/// A label on the left and a read-out on the right, on one line.
pub(crate) fn labelled(tokens: &Tokens, label: &str, read_out: impl Into<Element>) -> Row {
    Row::new()
        .width(FILL)
        .height(LABEL)
        .align_items(Alignment::Center)
        .child(text(TextRole::Control, tokens.text_secondary, label))
        .child(Spacer::new().flex(1.0))
        .child(read_out)
}

/// The value in use, drawn as the closed field of a list: a device here, a
/// format or a sound on other pages.
pub(crate) fn device_field(tokens: &Tokens, id: &'static str, glyph: Icon, device: &str) -> Button {
    surfaced!(
        control(tokens)
            .id(id)
            .width(FILL)
            .height(FIELD)
            .padding_horizontal(14.0)
            .spacing(10.0)
            .align_items(Alignment::Center),
        tokens.field
    )
    .child(icon(glyph, 16.0, tokens.text_muted))
    .child(text(TextRole::Body, tokens.text, device))
    .child(Spacer::new().flex(1.0))
    .child(icon(Icon::CaretDown, 13.0, tokens.text_muted))
}

/// What stands in the place of a device field where there is no device:
/// the same field, which says so. It has no caret and opens no list:
/// there is nothing to choose from.
fn no_device_field(tokens: &Tokens, id: &'static str, glyph: Icon, said: &str) -> Button {
    surfaced!(
        still()
            .id(id)
            .class("no-device")
            .width(FILL)
            .height(FIELD)
            .padding_horizontal(14.0)
            .spacing(10.0)
            .align_items(Alignment::Center),
        tokens.field
    )
    .child(icon(glyph, 16.0, tokens.text_muted))
    .child(text(TextRole::Body, tokens.text_secondary, said).id(format!("{id}-value")))
}

/// A part of the page that has nothing to act on: dimmed, and deaf to the
/// pointer and the keyboard, as the sound controls of a stream without
/// sound are.
fn unavailable(part: Column) -> Column {
    part.opacity(UNAVAILABLE)
        .class("inert")
        .inert(true)
        .pointer_events_none()
}

/// A slider over `value` from `min` to `max`, called `name`. The arrows
/// move it, Home and End go to its ends.
pub(crate) fn slider(
    tokens: &Tokens,
    (id, name): (&'static str, &str),
    value: Signal<i32>,
    (min, max): (i32, i32),
) -> Row {
    let (track, fill, thumb) = (tokens.switch_track, tokens.accent, tokens.slider_thumb);
    Row::new()
        .id(id)
        .width(FILL)
        .height(SLIDER)
        .align_items(Alignment::Center)
        .child(
            Slider::new(value)
                .range(min, max)
                .tab_index(0)
                .id(format!("{id}-slider"))
                .called(name)
                .ringed_apart(tokens.focus_ring)
                .track(move |part| part.height(3.0).rounded(1.5).background(track))
                .fill(move |part| part.height(3.0).rounded(1.5).background(fill))
                .thumb(move |part| {
                    part.size(SLIDER, SLIDER)
                        .rounded(SLIDER / 2.0)
                        .background(thumb)
                })
                .width(FILL)
                .height(SLIDER),
        )
}

/// The microphone level as bars. The bars under the sensitivity are dim:
/// sound that quiet is not sent. Without a microphone no bar is lit.
fn meter(tokens: &Tokens, voice: &VoiceSettings) -> Row {
    let bars = METER_BARS as f32;
    let level = if voice.no_microphone {
        0.0
    } else {
        voice.input_level.clamp(0.0, 1.0)
    };
    let lit = (level * bars).round() as usize;
    let gate = (voice.sensitivity_position() * bars).round() as usize;
    let mut row = Row::new()
        .id("voice-meter")
        .width(FILL)
        .height(METER_HEIGHT)
        .spacing(4.0);
    for bar in 0..METER_BARS {
        let color = if bar >= lit {
            tokens.meter_off
        } else if bar < gate {
            tokens.meter_below
        } else {
            tokens.meter_above
        };
        row = row.child(
            Rect::new(FILL, FILL)
                .flex(1.0)
                .rounded(2.0)
                .background(color),
        );
    }
    row
}

/// The mark of a choice among a few: a ring, filled when it is the one
/// taken. One element in both states: the ring blends and the dot fades.
pub(crate) fn radio_mark(tokens: &Tokens, current: bool) -> Element {
    let (ring, shown) = if current {
        (tokens.accent, 1.0)
    } else {
        (tokens.text_muted, 0.0)
    };
    Row::new()
        .size(16.0, 16.0)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .rounded(8.0)
        .border_inside(if current { 2.0 } else { 1.5 }, ring)
        .follows_state()
        .child(
            Row::new()
                .size(8.0, 8.0)
                .rounded(4.0)
                .background(tokens.accent)
                .opacity(shown)
                .follows_state(),
        )
        .into()
}

/// One way of opening the microphone, as a card with a radio mark.
fn mode_card(tokens: &Tokens, model: &ShellModel, mode: InputMode, current: bool) -> Button {
    let surface = if current {
        Surface {
            radius: RADIUS_CONTROL,
            ..tokens.block_lit
        }
    } else {
        tokens.card
    };
    let mark = radio_mark(tokens, current);
    let slug = match mode {
        InputMode::VoiceActivity => "voice-mode-activity",
        InputMode::PushToTalk => "voice-mode-push-to-talk",
    };
    let card = surfaced!(
        control(tokens)
            .radio(current)
            .id(slug)
            .flex(1.0)
            .min_height(MODE_CARD)
            .padding(16.0)
            .spacing(10.0)
            .on_click(model.command(Command::SetInputMode(mode))),
        surface
    )
    .child(mark)
    .child(
        Column::new()
            .flex(1.0)
            .spacing(3.0)
            .child(text(TextRole::Label, tokens.text, mode.label()))
            .child(paragraph(TextRole::Caption, tokens.text_muted, mode.hint()).width(FILL)),
    );
    if current { card.class("current") } else { card }
}

/// A setting that is on or off: its name, what it does, and the switch.
pub(crate) fn switch_row(
    tokens: &Tokens,
    model: &ShellModel,
    id: &'static str,
    (title, hint): (&str, &str),
    on: bool,
    command: Command,
) -> Button {
    // What the setting does is a sentence: it wraps where the row is
    // narrow, and the row is as high as it then needs.
    let row = control(tokens)
        .switched(on)
        .id(id)
        .width(FILL)
        .min_height(SWITCH_ROW)
        .spacing(16.0)
        .align_items(Alignment::Center)
        .on_click(model.command(command))
        .child(
            Column::new()
                .flex(1.0)
                .spacing(3.0)
                .child(text(TextRole::Label, tokens.text, title))
                .child(paragraph(TextRole::Caption, tokens.text_muted, hint).width(FILL)),
        )
        .child(switch(tokens, on));
    if on { row.class("on") } else { row }
}

fn divider(tokens: &Tokens) -> Column {
    Column::new()
        .width(FILL)
        .child(Spacer::new().height(19.0))
        .child(Rect::new(FILL, 1.0).background(tokens.hairline))
        .child(Spacer::new().height(20.0))
}

/// A sentence under a control, in the role of a caption: it takes the
/// width of what it is under and wraps in it.
pub(crate) fn note(color: Color, content: &str) -> Text {
    paragraph(TextRole::Caption, color, content)
        .width(FILL)
        .min_height(LABEL)
}

/// A few words in the role of a caption, on one line.
pub(crate) fn caption(color: Color, content: &str) -> Row {
    Row::new()
        .height(LABEL)
        .align_items(Alignment::Center)
        .child(text(TextRole::Caption, color, content))
}

/// "Input": the microphone.
fn input_card(tokens: &Tokens, model: &ShellModel, voice: &VoiceSettings) -> Stack {
    let detected: Element = if voice.voice_detected() && !voice.no_microphone {
        Row::new()
            .id("voice-detected")
            .spacing(6.0)
            .align_items(Alignment::Center)
            .child(icon(Icon::Speaking, 14.0, tokens.accent))
            .child(text(
                TextRole::Control,
                tokens.accent_text,
                msg::voice_detected(),
            ))
            .into()
    } else {
        Spacer::new().into()
    };
    let sensitivity = text(
        TextRole::Caption,
        tokens.text_muted,
        &msg::common_decibels(voice.sensitivity_db),
    )
    .id("voice-sensitivity-value");

    let device = if voice.no_microphone {
        no_device_field(
            tokens,
            "voice-input-device",
            Icon::MicOff,
            &voice.input_device,
        )
    } else {
        opens_list(
            model,
            ListField::InputDevice,
            device_field(tokens, "voice-input-device", Icon::Mic, &voice.input_device),
        )
        .called(msg::voice_input_device())
    };
    // The level and the sensitivity are the microphone's: each is one part
    // of the column, so that it can be shown as not available as a whole.
    let level = Column::new()
        .id("voice-level")
        .width(FILL)
        .child(labelled(tokens, msg::voice_input_level(), detected))
        .child(Spacer::new().height(8.0))
        .child(meter(tokens, voice))
        .child(Spacer::new().height(8.0))
        .child(
            Row::new()
                .width(FILL)
                .justify(Justify::SpaceBetween)
                .child(caption(
                    tokens.text_muted,
                    &msg::common_decibels(VoiceSettings::METER_FLOOR_DB),
                ))
                .child(caption(tokens.text_muted, &msg::common_decibels(0))),
        );
    let gate = Column::new()
        .id("voice-gate")
        .width(FILL)
        .child(labelled(tokens, msg::voice_sensitivity(), sensitivity))
        .child(Spacer::new().height(11.0))
        .child(slider(
            tokens,
            ("voice-sensitivity", msg::voice_sensitivity()),
            model.sensitivity_signal(),
            VoiceSettings::SENSITIVITY_RANGE,
        ))
        .child(Spacer::new().height(10.0))
        .child(note(tokens.text_muted, msg::voice_sensitivity_hint()));
    let (level, gate) = if voice.no_microphone {
        (unavailable(level), unavailable(gate))
    } else {
        (level, gate)
    };
    let device_and_level = Column::new()
        .child(field_label(tokens, msg::voice_input_device()))
        .child(Spacer::new().height(LABEL_GAP))
        .child(device)
        .child(Spacer::new().height(46.0))
        .child(level)
        .child(Spacer::new().height(45.0))
        .child(gate);

    let mut modes = Row::new().width(FILL).spacing(8.0).arrows();
    for mode in InputMode::ALL {
        modes = modes.child(mode_card(tokens, model, mode, mode == voice.input_mode));
    }
    let mode_and_cleanup = Column::new()
        .child(field_label(tokens, msg::voice_input_mode()))
        .child(Spacer::new().height(LABEL_GAP))
        .child(modes)
        .child(Spacer::new().height(36.0))
        .child(switch_row(
            tokens,
            model,
            "voice-noise-suppression",
            (
                msg::voice_noise_suppression(),
                msg::voice_noise_suppression_hint(),
            ),
            voice.noise_suppression,
            Command::SetNoiseSuppression(!voice.noise_suppression),
        ))
        .child(divider(tokens))
        .child(switch_row(
            tokens,
            model,
            "voice-echo-cancellation",
            (
                msg::voice_echo_cancellation(),
                msg::voice_echo_cancellation_hint(),
            ),
            voice.echo_cancellation,
            Command::SetEchoCancellation(!voice.echo_cancellation),
        ))
        .child(divider(tokens))
        .child(switch_row(
            tokens,
            model,
            "voice-automatic-gain",
            (
                msg::voice_automatic_gain(),
                msg::voice_automatic_gain_hint(),
            ),
            voice.automatic_gain,
            Command::SetAutomaticGain(!voice.automatic_gain),
        ));

    // There is nothing to test without a microphone. While the test runs
    // the button says how to end it.
    let test = test_button(
        tokens,
        voice.microphone_test,
        (Icon::Play, msg::voice_test_microphone()),
        (Icon::Mic, msg::voice_stop_test()),
    )
    .id("voice-test-microphone");
    let test = if voice.no_microphone {
        test.opacity(UNAVAILABLE).off()
    } else {
        test.on_click(model.command(Command::TestMicrophone))
    };
    // While the test runs the user hears their microphone. It is not in
    // the reference of echo cancellation (their own voice is no echo to
    // remove), so loudspeakers feed it back into the microphone.
    let mut action = Row::new().spacing(12.0).align_items(Alignment::Center);
    if voice.microphone_test {
        action = action.child(
            text(
                TextRole::Caption,
                tokens.text_muted,
                msg::voice_test_headphones(),
            )
            .id("voice-test-hint"),
        );
    }
    let action = action.child(test);
    card(
        tokens,
        "settings-input",
        msg::voice_input(),
        None,
        Some(action.into()),
        INPUT_BODY,
        split(tokens, COLUMN_GAP, [device_and_level, mode_and_cleanup]),
    )
}

/// "Output": what the user hears through, and how loud.
fn output_card(tokens: &Tokens, model: &ShellModel, voice: &VoiceSettings) -> Stack {
    let volume = text(
        TextRole::Caption,
        tokens.text_muted,
        &format!("{}%", voice.output_volume),
    )
    .id("voice-output-volume-value");
    card(
        tokens,
        "settings-output",
        msg::voice_output(),
        None,
        Some(
            test_button(
                tokens,
                voice.output_test,
                (Icon::Play, msg::voice_test_output()),
                (Icon::Speaker, msg::voice_test_playing()),
            )
            .id("voice-test-output")
            .on_click(model.command(Command::TestOutput))
            .into(),
        ),
        OUTPUT_BODY,
        split(
            tokens,
            COLUMN_GAP,
            [
                Column::new()
                    .child(field_label(tokens, msg::voice_output_device()))
                    .child(Spacer::new().height(LABEL_GAP))
                    .child(
                        opens_list(
                            model,
                            ListField::OutputDevice,
                            device_field(
                                tokens,
                                "voice-output-device",
                                Icon::Speaker,
                                &voice.output_device,
                            ),
                        )
                        .called(msg::voice_output_device()),
                    ),
                Column::new()
                    .child(labelled(tokens, msg::voice_output_volume(), volume))
                    // The slider is level with the middle of the device field.
                    .child(Spacer::new().height(LABEL_GAP + (FIELD - SLIDER) / 2.0))
                    .child(slider(
                        tokens,
                        ("voice-output-volume", msg::voice_output_volume()),
                        model.output_volume_signal(),
                        VoiceSettings::OUTPUT_VOLUME_RANGE,
                    )),
            ],
        ),
    )
}
