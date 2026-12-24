//! "Appearance": the light, and what of the look somebody may not want.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Button, Column, Rect, Row, Stack},
    layout::{Alignment, layout_kind::Justify},
    node::{Element, Gradient},
};

use super::{inside, scrolls};
use crate::{
    commands::Command,
    components::{
        control::{InGrid, Said, control, grid, grid_row},
        phone::{
            frame::{Frame, GAP, TARGET},
            navigation::Navigation,
            panel::{panel, panels},
            setting_rows::{SETTING, rows_panel, switch_row},
        },
        surface::FILL,
        tokens,
    },
    msg,
    theme::{LightId, TextRole, Tokens, tokens::RADIUS_CONTROL, typography::text},
    view_model::ShellModel,
};

/// The lights side by side.
const IN_A_ROW: usize = 4;
/// The circle of a light, and the ring around the chosen one with the space
/// between the two.
const LIGHT: f32 = TARGET;
const RING: f32 = 2.0;
const PLACE: f32 = LIGHT + 2.0 * (RING + 2.0);

pub(super) struct Appearance;

impl Component for Appearance {
    type Props = Navigation;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let model = ctx.props::<Navigation>().model().clone();
        // The command names what the glass does; the switch its opposite.
        let is_solid = !model.backdrop_blur();
        let (is_still, shows_images) = (model.reduce_motion(), model.show_chat_images());
        let switches = [
            (
                "phone-reduce-transparency",
                msg::settings_reduce_transparency(),
                is_solid,
                Command::SetBackdropBlur(is_solid),
            ),
            (
                "phone-reduce-motion",
                msg::settings_reduce_motion(),
                is_still,
                Command::SetReduceMotion(!is_still),
            ),
            (
                "phone-chat-images",
                msg::settings_chat_images(),
                shows_images,
                Command::SetShowChatImages(!shows_images),
            ),
        ];
        let switches = switches.map(|(id, name, on, command)| {
            switch_row(&tokens, None, (name, None), on, SETTING)
                .id(id)
                .on_click(model.command(command))
                .into()
        });
        let page = panels()
            .child(panel(&tokens, inside(lights(&tokens, &model))).id("phone-lights"))
            .child(rows_panel(&tokens, switches).id("phone-looks"));
        scrolls(&tokens, &frame, page)
    }
}

fn lights(tokens: &Tokens, model: &ShellModel) -> Column {
    let current = model.light();
    let rows = LightId::ALL.len().div_ceil(IN_A_ROW);
    let mut lines = grid(Column::new().width(FILL), rows);
    for (line, lights) in LightId::ALL.chunks(IN_A_ROW).enumerate() {
        let mut row = grid_row(Row::new().width(FILL));
        for (place, light) in lights.iter().enumerate() {
            let light = light_button(tokens, *light, *light == current)
                .cell(line, place)
                .on_click(model.command(Command::SetLight(*light)));
            row = row.child(light);
        }
        lines = lines.child(row);
    }
    lines
}

/// A light in its own colours, and its name.
fn light_button(tokens: &Tokens, light: LightId, is_current: bool) -> Button {
    let colors = Tokens::for_light(light);
    let circle = Rect::new(LIGHT, LIGHT)
        .rounded(LIGHT / 2.0)
        .background_gradient(Gradient::linear(
            135.0,
            [colors.accent, colors.backdrop.base],
        ))
        .border_inside(1.0, tokens.hairline);
    let mut place = Row::new()
        .size(PLACE, PLACE)
        .rounded(PLACE / 2.0)
        .align_items(Alignment::Center)
        .justify(Justify::Center);
    let mut color = tokens.text_secondary;
    if is_current {
        place = place.border_inside(RING, tokens.accent);
        color = tokens.text;
    }
    let words = Column::new()
        .width(FILL)
        .spacing(4.0)
        .align_items(Alignment::Center)
        .child(Stack::new().child(place.child(circle)))
        .child(text(TextRole::Control, color, light.label()));
    control(tokens)
        .radio(is_current)
        .id(format!("phone-light-{}", light.name().to_ascii_lowercase()))
        .flex(1.0)
        .padding_vertical(GAP)
        .rounded(RADIUS_CONTROL)
        .child(words)
}
