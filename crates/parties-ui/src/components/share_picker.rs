//! "Share your screen": the dialog that asks what to share into the voice
//! room, a screen or a window, and how. A camera is not here: it is a
//! stream of its own, with a menu of its own (`camera_menu`).
//!
//! [`SIZE`] and [`content`] give the dialog layer what it needs.

use lurq::{
    components::{Column, Image, Rect, Row, ScrollVertical, Spacer, Stack, TextOverflow},
    images::{ImageData, ImageKey, ImageSource},
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element},
};

use super::{
    icon::{Icon, icon},
    icon_button,
    list_popup::opens_list,
    party_settings::{list_field, plain_button, primary_button},
    settings::switch,
    settings_voice::field_label,
    surface::{FILL, scrollbar, surfaced},
};
use crate::{
    commands::Command,
    model::{ListField, ShareKind, SharePicker, ShareSource},
    theme::{
        Animated, Surface, TextRole, Tokens,
        tokens::{RADIUS_CHIP, RADIUS_CONTROL},
        typography::text,
    },
    view_model::ShellModel,
};

/// The dialog as it is drawn. Its grid then has room for two rows of
/// three sources, and scrolls when there are more.
const SIZE: (f32, f32) = (720.0, 660.0);
/// The least the grid shows of its sources: most of one row.
const GRID_LEAST: f32 = 128.0;

/// The size of the dialog in a window that has `room` for its height: as
/// drawn, or as high as the window lets it be, down to a grid of
/// [`GRID_LEAST`].
pub(crate) fn size(room: f32) -> (f32, f32) {
    let least = SIZE.1 - (TILE.1 * 2.0 + GAP) + GRID_LEAST;
    (SIZE.0, SIZE.1.min(room.max(least)))
}
const PADDING: f32 = 24.0;
const GAP: f32 = 12.0;
/// A source: its picture, its name and what it shows.
const TILE: (f32, f32) = (216.0, 172.0);
const PREVIEW: f32 = 112.0;
/// The side of a picture as it is decoded.
const PREVIEW_DECODE: u32 = 432;
/// The icon of a source's application, before its name.
const ICON: f32 = 16.0;
/// The same icon where it stands in for the picture.
const ICON_ALONE: f32 = 40.0;
const FIELD: f32 = 40.0;
/// How many sources the grid shows before it scrolls.
const GRID: usize = 6;
/// The sources of a row of the grid.
const PER_ROW: usize = 3;

const fn kind_icon(kind: ShareKind) -> Icon {
    match kind {
        ShareKind::Screen => Icon::Screen,
        ShareKind::Window => Icon::Window,
    }
}

/// The two kinds of source, as one control.
fn tabs(tokens: &Tokens, model: &ShellModel, current: ShareKind) -> Row {
    let mut tabs = surfaced!(
        Row::new()
            .id("share-tabs")
            .height(36.0)
            .padding(3.0)
            .spacing(2.0)
            .align_items(Alignment::Center),
        tokens.field
    );
    for kind in ShareKind::ALL {
        let chosen = kind == current;
        let color = if chosen {
            tokens.text
        } else {
            tokens.text_secondary
        };
        let tab = Row::new()
            .id(format!("share-tab-{}", kind.slug()))
            .height(30.0)
            .padding_horizontal(10.0)
            .spacing(8.0)
            .align_items(Alignment::Center)
            .cursor(CursorIcon::Pointer)
            .pressable()
            .on_click(model.command(Command::SetShareKind(kind)))
            .child(icon(kind_icon(kind), 15.0, color))
            .child(text(TextRole::Label, color, kind.label()));
        // The lit surface blends from one tab to the other.
        let tab = tab.selectable(
            chosen,
            Surface {
                radius: RADIUS_CONTROL - 3.0,
                ..tokens.control_lit
            },
            tokens.row_hover.fill,
        );
        tabs = tabs.child(if chosen { tab.class("current") } else { tab });
    }
    tabs
}

/// What stands where a source has no picture: the outline of a window.
fn placeholder(tokens: &Tokens) -> Column {
    let bar = |width: f32, color| Rect::new(width, 4.0).rounded(2.0).background(color);
    Column::new()
        .width(FILL)
        .height(FILL)
        .padding(14.0)
        .spacing(8.0)
        .background(tokens.well.fill)
        .child(bar(64.0, tokens.accent_line))
        .child(bar(112.0, tokens.switch_track))
        .child(bar(88.0, tokens.switch_track))
        .child(bar(128.0, tokens.switch_track))
        .child(bar(56.0, tokens.accent_line))
}

/// The icon of a source's application, alone where its picture would be:
/// what a window shows that has none (it is minimised and was not seen
/// yet, or its content is kept out of captures).
fn icon_alone(tokens: &Tokens, id: u32, application: ImageData) -> Row {
    Row::new()
        .id(format!("share-source-{id}-icon-alone"))
        .width(FILL)
        .height(FILL)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .background(tokens.well.fill)
        .child(Image::new(application).width(ICON_ALONE).height(ICON_ALONE))
}

fn tile(tokens: &Tokens, model: &ShellModel, source: &ShareSource, chosen: bool) -> Stack {
    // What the source shows right now, taken while the dialog is open;
    // else the picture the state carries; else the icon of its
    // application; else the outline of a window.
    let live = model.share_thumbnail(source.id);
    let (now, application) = live.map_or((None, None), |live| (live.picture, live.icon));
    let picture: Element = match (now, &source.preview, application.clone()) {
        (Some(now), _, _) => {
            let now = Image::new(now);
            // A screen fills its tile; a window is shown whole, whatever
            // its shape.
            let now = match source.kind {
                ShareKind::Screen => now.cover(),
                ShareKind::Window => now.contain(),
            };
            Row::new()
                .id(format!("share-source-{}-picture", source.id))
                .width(FILL)
                .height(FILL)
                .background(tokens.well.fill)
                .child(now.width(FILL).height(FILL))
                .into()
        }
        (None, Some(picture), _) => Image::from_source(
            ImageSource::Bytes(picture.bytes.clone()),
            ImageKey::new(picture.key),
        )
        .downscale_to(PREVIEW_DECODE, PREVIEW_DECODE)
        .cover()
        .width(FILL)
        .height(FILL)
        .into(),
        (None, None, Some(application)) => icon_alone(tokens, source.id, application).into(),
        (None, None, None) => placeholder(tokens).into(),
    };
    let title = text(TextRole::Label, tokens.text, &source.title)
        .id(format!("share-source-{}-title", source.id));
    let title: Element = match application {
        Some(application) => Row::new()
            .width(FILL)
            .spacing(6.0)
            .align_items(Alignment::Center)
            .child(
                Image::new(application)
                    .id(format!("share-source-{}-icon", source.id))
                    .width(ICON)
                    .height(ICON),
            )
            .child(title.text_overflow(TextOverflow::Elipsis).flex_shrink(1.0))
            .into(),
        None => title.into(),
    };
    let hover = tokens.control_hover.fill;
    let surface = if chosen {
        tokens.control_lit
    } else {
        tokens.control
    };
    let card = surfaced!(
        Column::new()
            .width(FILL)
            .height(FILL)
            .padding(6.0)
            .cursor(CursorIcon::Pointer)
            .pressable()
            .on_click(model.command(Command::SelectShareSource(source.id))),
        surface
    )
    .child(
        Row::new()
            .width(FILL)
            .height(PREVIEW)
            .rounded(RADIUS_CHIP)
            .clip()
            .child(picture),
    )
    .child(Spacer::new().height(10.0))
    .child(
        Column::new()
            .width(FILL)
            .padding_horizontal(6.0)
            .spacing(2.0)
            .child(title)
            .child(
                text(TextRole::Caption, tokens.text_muted, &source.detail)
                    .id(format!("share-source-{}-detail", source.id)),
            ),
    );
    let card = if chosen { card } else { card.hover_tint(hover) };
    let mut tile = Stack::new()
        .id(format!("share-source-{}", source.id))
        .size(TILE.0, TILE.1)
        .child(card);
    // The mark of the choice, in the corner of the picture: there in both
    // states, so that it fades in and out with the choice.
    tile = tile.child(
        Row::new()
            .absolute(TILE.0 - 34.0, 12.0, 22.0, 22.0)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .rounded(11.0)
            .background(tokens.accent)
            .opacity(if chosen { 1.0 } else { 0.0 })
            .follows_state()
            .pointer_events_none()
            .child(icon(Icon::Check, 12.0, tokens.on_accent)),
    );
    if chosen {
        tile = tile.class("current");
    }
    tile
}

/// Rows of three sources, two in view; what is missing leaves its place
/// empty. Every source is listed: past six the grid scrolls, and so it
/// does where a low window leaves it less than its two rows (`height`
/// is what the dialog has, [`size`]).
fn grid(tokens: &Tokens, model: &ShellModel, picker: &SharePicker, dialog: f32) -> Column {
    let listed = picker.listed();
    let two_rows = TILE.1 * 2.0 + GAP;
    let height = two_rows - (SIZE.1 - dialog).max(0.0);
    let grid = Column::new().id("share-grid").width(FILL).height(height);
    if listed.is_empty() {
        return grid.child(
            Row::new()
                .id("share-empty")
                .width(FILL)
                .height(FILL)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .child(text(
                    TextRole::Detail,
                    tokens.text_muted,
                    "Nothing of this kind to share.",
                )),
        );
    }
    let mut rows = Column::new().width(FILL).spacing(GAP);
    for row in listed.chunks(PER_ROW) {
        let mut line = Row::new().width(FILL).height(TILE.1).spacing(GAP);
        for source in row {
            line = line.child(tile(
                tokens,
                model,
                source,
                picker.selected == Some(source.id),
            ));
        }
        rows = rows.child(line);
    }
    if listed.len() > GRID || (height < two_rows && listed.len() > PER_ROW) {
        grid.child(
            ScrollVertical::new(rows)
                .id("share-grid-scroll")
                .scrollbar(scrollbar(tokens))
                .width(FILL)
                .height(height),
        )
    } else {
        grid.child(rows)
    }
}

fn labelled(tokens: &Tokens, label: &str, width: f32, control: impl Into<Element>) -> Column {
    Column::new()
        .width(width)
        .child(field_label(tokens, label))
        .child(Spacer::new().height(8.0))
        .child(control)
}

/// Whose sound goes out with the share, beside the switch of "Share audio".
///
/// Where the scope can be chosen it is the closed field of its list
/// (`closed` draws one). Where it follows from what is shared
/// ([`SharePicker::audio_scope_fixed`]) there is nothing to open, and it is
/// drawn as what it is: a line of text, without the frame and the caret
/// that would promise a list. Without the sound either is dimmed.
fn audio_scope(
    tokens: &Tokens,
    model: &ShellModel,
    picker: &SharePicker,
    closed: &dyn Fn(&'static str, Option<Icon>, &str) -> Row,
) -> Element {
    if picker.audio_scope_fixed {
        let line = text(TextRole::Body, tokens.text_secondary, &picker.audio_scope)
            .id("share-audio-scope")
            .class("fixed")
            .text_overflow(TextOverflow::Elipsis)
            .flex_shrink(1.0);
        return if picker.share_audio {
            line.into()
        } else {
            line.opacity(0.45).class("inert").into()
        };
    }
    let scope = closed(
        "share-audio-scope",
        Some(Icon::Speaker),
        &picker.audio_scope,
    );
    // Without the sound there is nothing to choose.
    if picker.share_audio {
        opens_list(model, ListField::PickerAudioScope, scope).into()
    } else {
        scope.opacity(0.45).class("inert").into()
    }
}

/// The line that says who sees a still of the stream: the members who may
/// join the room see one before they open the stream.
pub(crate) fn still_line(room: &str) -> String {
    format!("Members who can join {room} see a still of it until they open it.")
}

/// What the dialog holds, in a dialog `height` high ([`size`]).
pub(crate) fn content(
    tokens: &Tokens,
    model: &ShellModel,
    picker: &SharePicker,
    height: f32,
) -> Column {
    let closed = |id: &'static str, glyph: Option<Icon>, value: &str| {
        list_field(tokens, id, glyph, value)
            .width(FILL)
            .height(FIELD)
    };
    let list = |id: &'static str, field: ListField, value: &str| {
        opens_list(model, field, closed(id, None, value))
    };
    let audio = Row::new()
        .width(FILL)
        .height(FIELD)
        .spacing(12.0)
        .align_items(Alignment::Center)
        .child({
            let toggle = Row::new()
                .id("share-audio")
                .cursor(CursorIcon::Pointer)
                .pressable()
                .on_click(model.command(Command::SetShareWithAudio(!picker.share_audio)))
                .child(switch(tokens, picker.share_audio));
            if picker.share_audio {
                toggle.class("on")
            } else {
                toggle
            }
        })
        .child(
            Row::new()
                .flex(1.0)
                .child(audio_scope(tokens, model, picker, &closed)),
        );
    let can_start = picker.chosen().is_some();
    let start = primary_button(tokens, "share-start", Some(Icon::Sharing), "Start sharing")
        .height(FIELD)
        .opacity(if can_start { 1.0 } else { 0.45 });
    let start = if can_start {
        start.on_click(model.command(Command::StartSharing))
    } else {
        start.class("inert")
    };

    Column::new()
        .width(FILL)
        .height(FILL)
        .padding(PADDING)
        .child(
            Row::new()
                .height(24.0)
                .align_items(Alignment::Center)
                .child(
                    text(TextRole::HeadingPage, tokens.text, "Share your screen").id("share-title"),
                ),
        )
        .child(Spacer::new().height(6.0))
        .child(
            Row::new()
                .height(20.0)
                .align_items(Alignment::Center)
                .child(text(
                    TextRole::Body,
                    tokens.text_secondary,
                    &format!(
                        "Pick what everyone in {} will see. Only what you select is shared.",
                        picker.room
                    ),
                )),
        )
        .child(Spacer::new().height(14.0))
        .child(
            Row::new()
                .width(FILL)
                .height(36.0)
                .spacing(8.0)
                .align_items(Alignment::Center)
                .child(tabs(tokens, model, picker.tab))
                .child(Spacer::new().flex(1.0))
                .child(
                    text(TextRole::Caption, tokens.text_muted, &picker.count_line())
                        .id("share-count"),
                )
                .child(
                    icon_button(
                        Icon::Refresh,
                        15.0,
                        tokens.text_secondary,
                        (28.0, 28.0),
                        RADIUS_CHIP,
                        tokens.row_hover.fill,
                    )
                    .id("share-refresh")
                    .on_click(model.command(Command::RefreshShareSources)),
                ),
        )
        .child(Spacer::new().height(16.0))
        .child(grid(tokens, model, picker, height))
        .child(Spacer::new().height(16.0))
        .child(
            Row::new()
                .width(FILL)
                .spacing(GAP)
                .child(labelled(
                    tokens,
                    "Resolution",
                    108.0,
                    list(
                        "share-resolution",
                        ListField::PickerResolution,
                        &picker.resolution,
                    ),
                ))
                .child(labelled(
                    tokens,
                    "Frame rate",
                    108.0,
                    list(
                        "share-frame-rate",
                        ListField::PickerFrameRate,
                        &picker.frame_rate,
                    ),
                ))
                .child(labelled(
                    tokens,
                    "Codec",
                    172.0,
                    list("share-codec", ListField::PickerCodec, &picker.codec),
                ))
                .child(
                    Column::new()
                        .flex(1.0)
                        .child(field_label(tokens, "Share audio"))
                        .child(Spacer::new().height(8.0))
                        .child(audio),
                ),
        )
        .child(Spacer::new().height(20.0))
        .child(
            Row::new()
                .width(FILL)
                .height(FIELD)
                .spacing(11.0)
                .align_items(Alignment::Center)
                .child(
                    text(
                        TextRole::Caption,
                        tokens.text_muted,
                        &still_line(&picker.room),
                    )
                    .id("share-still")
                    .flex_shrink(1.0),
                )
                .child(Spacer::new().flex(1.0))
                .child(
                    plain_button(tokens, "share-cancel", "Cancel")
                        .height(FIELD)
                        .on_click(model.command(Command::CancelShare)),
                )
                .child(start),
        )
}
