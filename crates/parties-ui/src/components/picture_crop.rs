//! The "Adjust your picture" dialog: the chosen picture under a round
//! frame, a zoom slider, what the result looks like at the sizes the window
//! draws avatars in, and the ways out.
//!
//! [`SIZE`] and [`content`] give the dialog layer what it needs. The slider
//! and the drag edit the zoom and the middle of the frame in place
//! ([`ShellModel::crop_zoom_signal`], [`ShellModel::crop_center_signal`]);
//! everything else is a command.

use lurq::{
    app::events::DragEvent,
    components::{Column, Rect, Row, Spacer, Stack},
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element},
    ui::PictureFit,
};

use super::{
    control::{Named, Off, control, dragged},
    icon::{Icon, icon},
    icon_button,
    party_settings::{BUTTON, plain_button, primary_button},
    picture::picture as pictured,
    settings_voice::slider,
    surface::{FILL, surfaced},
};
use crate::{
    commands::Command,
    model::PictureCrop,
    msg,
    theme::{
        Animated, TextRole, Tokens,
        tokens::RADIUS_CONTROL,
        typography::{paragraph, text},
    },
    view_model::ShellModel,
};

const WIDTH: f32 = 440.0;
const PADDING: f32 = 24.0;
const TITLE: f32 = 24.0;
/// The square the picture is adjusted in.
const FRAME: f32 = WIDTH - PADDING * 2.0;
/// The round frame inside it: what is kept.
const CIRCLE: f32 = 320.0;
/// The smallest the square is drawn: a picture cannot be placed in less.
const FRAME_LEAST: f32 = 200.0;
/// The line that draws the round frame.
const RING: f32 = 2.0;
/// How far an arrow moves the picture under the frame.
const KEY_STEP: f32 = 8.0;
/// The minus and the plus at the ends of the slider.
const STEP_BUTTON: f32 = 20.0;
/// The sizes the result is shown in: the identity card, a row of the
/// members panel, a member of a voice room.
const PREVIEWS: [f32; 3] = [72.0, 40.0, 24.0];
/// The longest side, in pixels, the picture is decoded at. One decode
/// serves the frame and the previews; twice the frame keeps it sharp on a
/// 200% display until it is zoomed in far.
const DECODE: u32 = 1024;

/// The height of the dialog without the square.
const AROUND_FRAME: f32 =
    PADDING * 2.0 + TITLE + 16.0 + 16.0 + BUTTON + 16.0 + PREVIEWS[0] + 20.0 + BUTTON;

/// The size of the dialog in a window that has `room` for its height: as
/// drawn, or with a square as large as the window lets it be, down to
/// [`FRAME_LEAST`].
pub(crate) fn size(room: f32) -> (f32, f32) {
    let frame = (room - AROUND_FRAME).clamp(FRAME_LEAST, FRAME);
    (WIDTH, AROUND_FRAME + frame)
}

/// What the dialog holds, in a dialog `height` high ([`size`]).
pub(crate) fn content(
    tokens: &Tokens,
    model: &ShellModel,
    crop: &PictureCrop,
    height: f32,
) -> Column {
    // The square takes what the rest leaves; the circle keeps its
    // distance from the edge of the square.
    let side = (height - AROUND_FRAME).clamp(FRAME_LEAST, FRAME);
    Column::new()
        .width(FILL)
        .height(FILL)
        .padding(PADDING)
        .child(
            Row::new()
                .width(FILL)
                .height(TITLE)
                .align_items(Alignment::Center)
                .child(
                    text(
                        TextRole::HeadingPage,
                        tokens.text,
                        if crop.for_party {
                            msg::crop_title_party()
                        } else {
                            msg::crop_title()
                        },
                    )
                    .id("crop-title"),
                ),
        )
        .child(Spacer::new().height(16.0))
        .child(
            Row::new()
                .width(FILL)
                .justify(Justify::Center)
                .child(frame(tokens, model, crop, side)),
        )
        .child(Spacer::new().height(16.0))
        .child(zoom_row(tokens, model, crop))
        .child(Spacer::new().height(16.0))
        .child(previews(tokens, crop))
        .child(Spacer::new().height(20.0))
        .child(
            Row::new()
                .width(FILL)
                .height(BUTTON)
                .spacing(8.0)
                .child(
                    plain_button(tokens, "crop-choose-another", msg::crop_another())
                        .on_click(model.command(Command::ChooseAnotherPicture)),
                )
                .child(Spacer::new().flex(1.0))
                .child(
                    plain_button(tokens, "crop-cancel", msg::common_cancel())
                        .on_click(model.command(Command::CancelCrop)),
                )
                .child(
                    primary_button(tokens, "crop-save", None, msg::crop_save())
                        .on_click(model.command(Command::SaveCrop)),
                ),
        )
}

/// The picture drawn so that the kept square of `crop` is `square` wide
/// and starts `origin` right of and below the corner of its parent.
fn picture(crop: &PictureCrop, square: f32, origin: f32) -> Stack {
    let region = crop.region();
    let scale = square / region.side;
    let (width, height) = (crop.width as f32 * scale, crop.height as f32 * scale);
    Stack::new()
        .absolute(
            origin - region.x * scale,
            origin - region.y * scale,
            width,
            height,
        )
        .pointer_events_none()
        .child(
            pictured(&crop.source)
                .downscale_to(DECODE, DECODE)
                .fit(PictureFit::Fill)
                .size_px(width, height),
        )
}

/// The picture under the round frame. What the frame leaves out is dimmed,
/// so the picture is drawn twice: dimmed in the square, and as it is in
/// the circle. Dragging moves the picture under the frame, and so do the
/// arrows.
fn frame(tokens: &Tokens, model: &ShellModel, crop: &PictureCrop, side: f32) -> Element {
    let inset = (FRAME - CIRCLE) / 2.0;
    let circle = side - 2.0 * inset;
    let (zoom, center) = (model.crop_zoom_signal(), model.crop_center_signal());
    let picture_now = {
        // The render that captured the crop may be a move behind: the
        // signals say where the picture is now.
        let (crop, zoom, center) = (crop.clone(), zoom, center.clone());
        move || {
            crop.clone()
                .at(zoom.get_untracked(), center.get_untracked())
        }
    };
    let (by_key, key_center) = (picture_now.clone(), center.clone());
    dragged(tokens, Stack::new(), move |right, down| {
        let by = (right * KEY_STEP, down * KEY_STEP);
        key_center.set(by_key().dragged(by, circle));
    })
    .id("crop-frame")
    .size(side, side)
    .rounded(RADIUS_CONTROL)
    .background(tokens.crop_backdrop)
    .clip()
    .cursor(CursorIcon::Move)
    .on_drag_move(move |event: DragEvent| {
        center.set(picture_now().dragged((event.delta_x, event.delta_y), circle));
    })
    .child(picture(crop, circle, inset))
    .child(
        Rect::new(side, side)
            .absolute(0.0, 0.0, side, side)
            .background(tokens.crop_dim)
            .pointer_events_none(),
    )
    .child(
        Stack::new()
            .id("crop-circle")
            .absolute(inset, inset, circle, circle)
            .rounded(circle / 2.0)
            .clip()
            .pointer_events_none()
            .child(picture(crop, circle, 0.0).id("crop-picture")),
    )
    .child(
        Rect::new(circle, circle)
            .absolute(inset, inset, circle, circle)
            .rounded(circle / 2.0)
            .border_inside(RING, tokens.crop_ring)
            .pointer_events_none(),
    )
    .child(
        Rect::new(side, side)
            .absolute(0.0, 0.0, side, side)
            .rounded(RADIUS_CONTROL)
            .border_inside(1.0, tokens.image_border)
            .pointer_events_none(),
    )
    .named(msg::control_crop_frame())
}

/// The zoom: a step out, the slider, a step in, and back to the whole
/// picture.
fn zoom_row(tokens: &Tokens, model: &ShellModel, crop: &PictureCrop) -> Row {
    let step = |id: &'static str, name: &str, glyph: Icon, by: i32| {
        icon_button(
            tokens,
            glyph,
            14.0,
            tokens.text_muted,
            (STEP_BUTTON, STEP_BUTTON),
            STEP_BUTTON / 2.0,
            tokens.control_hover.fill,
        )
        .id(id)
        .on_click(model.command(Command::NudgeCropZoom(by)))
        .named(name)
    };
    let adjusted = crop.adjusted();
    let reset = surfaced!(
        control(tokens)
            .id("crop-reset")
            .size(BUTTON, BUTTON)
            .align_items(Alignment::Center)
            .justify(Justify::Center),
        tokens.control
    )
    .opacity(if adjusted { 1.0 } else { 0.45 })
    .child(icon(Icon::ArrowClockwise, 16.0, tokens.text));
    let reset: Element = if adjusted {
        let hover = tokens.control_hover.fill;
        reset
            .hover_tint(hover)
            .on_click(model.command(Command::ResetCrop))
            .named(msg::control_reset_crop())
    } else {
        // Nothing was adjusted: nothing to take back.
        reset.off().into()
    };
    Row::new()
        .width(FILL)
        .height(BUTTON)
        .align_items(Alignment::Center)
        .child(step(
            "crop-zoom-out",
            msg::control_zoom_out(),
            Icon::Minus,
            -PictureCrop::ZOOM_STEP,
        ))
        .child(Spacer::new().width(8.0))
        .child(
            slider(
                tokens,
                ("crop-zoom", msg::control_zoom()),
                model.crop_zoom_signal(),
                (PictureCrop::ZOOM_MIN, PictureCrop::ZOOM_MAX),
            )
            .flex(1.0),
        )
        .child(Spacer::new().width(8.0))
        .child(step(
            "crop-zoom-in",
            msg::control_zoom_in(),
            Icon::Plus,
            PictureCrop::ZOOM_STEP,
        ))
        .child(Spacer::new().width(10.0))
        .child(reset)
}

/// The result at the sizes the window draws avatars in, and what is done
/// with it.
fn previews(tokens: &Tokens, crop: &PictureCrop) -> Row {
    let mut row = Row::new()
        .width(FILL)
        .height(PREVIEWS[0])
        .spacing(10.0)
        .align_items(Alignment::End);
    for size in PREVIEWS {
        row = row.child(
            Stack::new()
                .id(format!("crop-preview-{size}"))
                .size(size, size)
                .rounded(size / 2.0)
                .background(tokens.crop_backdrop)
                .clip()
                .child(picture(crop, size, 0.0)),
        );
    }
    let side = PictureCrop::SAVED_SIDE;
    row.child(Spacer::new().width(6.0)).child(
        Row::new()
            .flex(1.0)
            .height(FILL)
            .align_items(Alignment::Center)
            .child(
                paragraph(
                    TextRole::Caption,
                    tokens.text_muted,
                    &if crop.for_party {
                        msg::crop_note_party(side)
                    } else {
                        msg::crop_note(side)
                    },
                )
                .id("crop-note")
                .width(FILL),
            ),
    )
}
