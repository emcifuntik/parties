//! The camera menu: which camera to turn on, and in which format. The
//! "Camera" row of the Stream menu opens it.
//!
//! A camera is a stream of its own, so it is not chosen in "Share your
//! screen". The menu lists the cameras of the machine, with the one that
//! was used last chosen, and the two formats of the Video and sharing
//! page. A machine without a camera says so here, and offers no start.
//!
//! `size` and `content` give the dialog layer what it needs.

use lurq::{
    components::{Column, Row, ScrollVertical, Spacer, TextOverflow},
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element},
};

use super::{
    icon::{Icon, icon},
    icon_button,
    list_popup::opens_list,
    party_settings::{list_field, plain_button, primary_button},
    settings_voice::field_label,
    surface::{FILL, scrollbar, surfaced},
};
use crate::{
    commands::Command,
    model::{CameraChoice, CameraMenu, ListField},
    theme::{
        Animated, Surface, TextRole, Tokens,
        tokens::{RADIUS_CHIP, RADIUS_CONTROL},
        typography::text,
    },
    view_model::ShellModel,
};

const WIDTH: f32 = 440.0;
const PADDING: f32 = 24.0;
/// A camera of the list, and the space between two.
const ROW: f32 = 44.0;
const ROW_GAP: f32 = 6.0;
/// What stands in place of the list while there is no camera to list.
const EMPTY: f32 = 92.0;
/// A list field and a button.
const FIELD: f32 = 40.0;
/// The label over a list field, and the space between the two.
const LABEL: f32 = 16.0 + 8.0;
/// The line that says who sees a still of the camera, and the space over
/// it.
const STILL_LINE: f32 = 4.0 + 18.0;

/// The height of the list of cameras: as many rows as there are, up to
/// [`CameraMenu::VISIBLE_ROWS`]; beyond that it scrolls.
fn list_height(menu: &CameraMenu) -> f32 {
    if menu.cameras.is_empty() {
        return EMPTY;
    }
    let rows = menu.cameras.len().min(CameraMenu::VISIBLE_ROWS) as f32;
    rows * ROW + (rows - 1.0) * ROW_GAP
}

/// The size of the dialog: it grows with its cameras, and has no formats
/// while there is no camera to turn on.
pub(crate) fn size(menu: &CameraMenu) -> (f32, f32) {
    let formats = if menu.cameras.is_empty() {
        0.0
    } else {
        16.0 + LABEL + FIELD
    };
    let height = PADDING
        + 24.0
        + 6.0
        + 20.0
        + STILL_LINE
        + 16.0
        + list_height(menu)
        + formats
        + 20.0
        + FIELD
        + PADDING;
    (WIDTH, height)
}

/// One camera: a row that chooses it.
fn camera_row(tokens: &Tokens, model: &ShellModel, camera: &CameraChoice, chosen: bool) -> Row {
    let hover = tokens.control_hover.fill;
    let surface = if chosen {
        tokens.control_lit
    } else {
        tokens.control
    };
    let row = surfaced!(
        Row::new()
            .id(format!("camera-{}", camera.id))
            .width(FILL)
            .height(ROW)
            .padding_horizontal(12.0)
            .spacing(10.0)
            .align_items(Alignment::Center)
            .cursor(CursorIcon::Pointer)
            .pressable()
            .on_click(model.command(Command::SelectCamera(camera.id))),
        Surface {
            radius: RADIUS_CONTROL,
            ..surface
        }
    )
    .child(icon(
        Icon::Camera,
        16.0,
        if chosen {
            tokens.accent
        } else {
            tokens.text_secondary
        },
    ))
    .child(
        text(TextRole::Label, tokens.text, &camera.name)
            .id(format!("camera-{}-name", camera.id))
            .text_overflow(TextOverflow::Elipsis)
            .flex(1.0)
            .flex_shrink(1.0),
    );
    if chosen {
        row.class("current")
            .child(icon(Icon::Check, 14.0, tokens.accent))
    } else {
        row.hover_tint(hover)
    }
}

/// The cameras, or what the menu says while it has none to list.
fn cameras(tokens: &Tokens, model: &ShellModel, menu: &CameraMenu) -> Element {
    if let Some(said) = menu.empty_line() {
        let mut lines = Column::new()
            .id("camera-empty")
            .width(FILL)
            .height(EMPTY)
            .spacing(4.0)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .child(icon(
                if menu.looking {
                    Icon::Camera
                } else {
                    Icon::CameraOff
                },
                20.0,
                tokens.text_muted,
            ))
            .child(Spacer::new().height(4.0))
            .child(text(TextRole::Label, tokens.text, said).id("camera-empty-line"));
        if !menu.looking {
            lines = lines.child(
                text(
                    TextRole::Caption,
                    tokens.text_muted,
                    "Connect one, then look again.",
                )
                .id("camera-empty-hint"),
            );
        }
        return surfaced!(
            lines,
            Surface {
                radius: RADIUS_CONTROL,
                ..tokens.well
            }
        )
        .into();
    }
    let mut rows = Column::new().width(FILL).spacing(ROW_GAP);
    for camera in &menu.cameras {
        rows = rows.child(camera_row(
            tokens,
            model,
            camera,
            menu.selected == Some(camera.id),
        ));
    }
    let list: Element = if menu.cameras.len() > CameraMenu::VISIBLE_ROWS {
        ScrollVertical::new(rows)
            .scrollbar(scrollbar(tokens))
            .width(FILL)
            .height(list_height(menu))
            .into()
    } else {
        rows.into()
    };
    Column::new()
        .id("camera-list")
        .width(FILL)
        .height(list_height(menu))
        .child(list)
        .into()
}

/// The two formats of the Video and sharing page, each a list.
fn formats(tokens: &Tokens, model: &ShellModel, menu: &CameraMenu) -> Row {
    let field = |label: &str, id: &'static str, list: ListField, value: &str| {
        Column::new()
            .flex(1.0)
            .child(field_label(tokens, label))
            .child(Spacer::new().height(8.0))
            .child(opens_list(
                model,
                list,
                list_field(tokens, id, None, value)
                    .width(FILL)
                    .height(FIELD),
            ))
    };
    Row::new()
        .width(FILL)
        .spacing(12.0)
        .child(field(
            "Resolution",
            "camera-resolution",
            ListField::MenuCameraResolution,
            &menu.resolution,
        ))
        .child(field(
            "Frame rate",
            "camera-frame-rate",
            ListField::MenuCameraFrameRate,
            &menu.frame_rate,
        ))
}

/// What the dialog holds.
pub(crate) fn content(tokens: &Tokens, model: &ShellModel, menu: &CameraMenu) -> Column {
    let mut column = Column::new()
        .width(FILL)
        .height(FILL)
        .padding(PADDING)
        .child(
            Row::new()
                .width(FILL)
                .height(24.0)
                .align_items(Alignment::Center)
                .child(
                    text(TextRole::HeadingPage, tokens.text, "Turn on your camera")
                        .id("camera-title"),
                )
                .child(Spacer::new().flex(1.0))
                .child(
                    icon_button(
                        Icon::Refresh,
                        15.0,
                        tokens.text_secondary,
                        (28.0, 28.0),
                        RADIUS_CHIP,
                        tokens.row_hover.fill,
                    )
                    .id("camera-refresh")
                    .on_click(model.command(Command::RefreshCameras)),
                ),
        )
        .child(Spacer::new().height(6.0))
        .child(
            Row::new()
                .height(20.0)
                .align_items(Alignment::Center)
                .child(
                    text(
                        TextRole::Body,
                        tokens.text_secondary,
                        &format!("Everyone in {} will see it.", menu.room),
                    )
                    .id("camera-room"),
                ),
        )
        .child(Spacer::new().height(4.0))
        .child(
            Row::new()
                .height(18.0)
                .align_items(Alignment::Center)
                .child(
                    text(
                        TextRole::Caption,
                        tokens.text_muted,
                        &super::share_picker::still_line(&menu.room),
                    )
                    .id("camera-still"),
                ),
        )
        .child(Spacer::new().height(16.0))
        .child(cameras(tokens, model, menu));
    // Without a camera there is nothing to start, and no format to choose.
    let can_start = menu.chosen().is_some();
    if !menu.cameras.is_empty() {
        column = column
            .child(Spacer::new().height(16.0))
            .child(formats(tokens, model, menu));
    }
    let mut buttons = Row::new()
        .width(FILL)
        .height(FIELD)
        .spacing(11.0)
        .justify(Justify::End)
        .child(
            plain_button(
                tokens,
                "camera-cancel",
                if menu.cameras.is_empty() {
                    "Close"
                } else {
                    "Cancel"
                },
            )
            .height(FIELD)
            .on_click(model.command(Command::CloseCameraMenu)),
        );
    if can_start {
        buttons = buttons.child(
            primary_button(tokens, "camera-start", Some(Icon::Camera), "Start camera")
                .height(FIELD)
                .on_click(model.command(Command::StartCamera)),
        );
    }
    column.child(Spacer::new().height(20.0)).child(buttons)
}
