//! Watching a stream: the stream fills the middle panel, with who shares it
//! and its format at the top left, the diagnostics card at the top right, a
//! bar of controls along the bottom, and the people of the room in a strip
//! under it.
//!
//! The picture is the live picture of the stream while it has one
//! ([`stream_picture`]), else the last frame the room has of it.
//! Picture-in-picture and full screen send their commands and nothing
//! opens yet.

use lurq::{
    components::{Column, Image, Rect, Row, Slider, Spacer, Stack, Video},
    images::{ImageKey, ImageSource},
    layout::Alignment,
    node::{CursorIcon, Element},
};

use super::{
    avatar::{AvatarLook, avatar},
    icon::{Icon, icon},
    icon_button,
    surface::{FILL, surfaced},
};
use crate::{
    commands::Command,
    model::{RoomActivity, RoomMember, RoomStream, StreamStats, StreamView, UserId, VoiceRoom},
    theme::{
        Surface, TextRole, Tokens,
        tokens::{RADIUS_BLOCK, RADIUS_CHIP, RADIUS_CONTROL, RADIUS_MENU},
        typography::{paragraph, text},
    },
    view_model::ShellModel,
};

/// The gap between the stream and the strip, and between tiles of the strip.
const GAP: f32 = 12.0;
/// Height of the strip of people under the stream.
const STRIP: f32 = 116.0;
/// Distance of the overlays from the edge of the picture.
const INSET: f32 = 12.0;
/// Height of the chip at the top left and of the bar along the bottom.
const CHIP: f32 = 34.0;
const BAR: f32 = 46.0;
/// Width of the diagnostics card and of the volume slider.
const DIAGNOSTICS_WIDTH: f32 = 228.0;
const VOLUME_WIDTH: f32 = 112.0;
/// Side of a button of the bar.
const BAR_BUTTON: f32 = 34.0;

/// The picture of a stream, filling its box: the live picture while the
/// stream has one ([`ShellModel::stream_surface`]), which shows whatever
/// frame its owner drew into it last, else the recent frame the room has
/// of the stream. `whole` fits the whole picture into the box; without it
/// the picture covers the box and is cropped, as on a tile.
///
/// The live picture is lurq's `Video` node: the toolkit draws it again
/// with every frame of the display while it is on screen, and takes the
/// pixels the surface holds then. Nothing of the component is built again
/// for a frame.
pub(crate) fn stream_picture(
    model: &ShellModel,
    stream: &RoomStream,
    whole: bool,
) -> Option<Element> {
    let slug = stream.source.label().to_lowercase();
    if let Some(live) = model.stream_surface(stream.owner, stream.source) {
        let video = Video::new(live);
        let video = if whole {
            video.contain()
        } else {
            video.cover()
        };
        return Some(
            video
                .id(format!("stream-live-{}-{slug}", stream.owner.0))
                .width(FILL)
                .height(FILL)
                .into(),
        );
    }
    let preview = stream.preview.as_ref()?;
    Some(
        Image::from_source(
            ImageSource::Bytes(preview.bytes.clone()),
            ImageKey::new(preview.key),
        )
        .cover()
        .id(format!("stream-still-{}-{slug}", stream.owner.0))
        .width(FILL)
        .height(FILL)
        .into(),
    )
}

/// The middle panel while a stream is watched: the stream and the strip.
pub(crate) fn stream_view(
    tokens: &Tokens,
    model: &ShellModel,
    room: &VoiceRoom,
    stream: &RoomStream,
    view: &StreamView,
    me: UserId,
) -> Column {
    let owner = room
        .members
        .iter()
        .find(|member| member.user == stream.owner);
    // Whoever is speaking comes first, as among the tiles of the room.
    let others = || {
        room.members
            .iter()
            .filter(|member| member.user != stream.owner)
    };
    let speaking = |member: &&RoomMember| member.activity == RoomActivity::Speaking;
    let mut strip = Row::new().width(FILL).height(STRIP).spacing(GAP);
    for member in others()
        .filter(speaking)
        .chain(others().filter(|member| !speaking(member)))
    {
        strip = strip.child(strip_tile(tokens, member, member.user == me));
    }
    Column::new()
        .width(FILL)
        .flex(1.0)
        .spacing(GAP)
        .child(picture(tokens, model, stream, owner, view))
        .child(strip)
}

/// The stream itself with everything that lies on it.
fn picture(
    tokens: &Tokens,
    model: &ShellModel,
    stream: &RoomStream,
    owner: Option<&RoomMember>,
    view: &StreamView,
) -> Stack {
    let mut stack = surfaced!(
        Stack::new().id("stream-view").width(FILL).flex(1.0).clip(),
        Surface {
            radius: RADIUS_MENU,
            ..tokens.well
        }
    );
    // The whole picture of a stream that is watched: a shared screen is not
    // cropped.
    if let Some(picture) = stream_picture(model, stream, true) {
        stack = stack.child(picture);
    }
    // One layer over the picture holds everything that lies on it, so that
    // no overlay covers another's buttons: the chip and the diagnostics card
    // along the top, the bar along the bottom.
    let mut top = Row::new()
        .width(FILL)
        .align_items(Alignment::Start)
        .child(owner_chip(tokens, stream, owner))
        .child(Spacer::new().flex(1.0));
    if view.diagnostics_open {
        top = top.child(diagnostics(tokens, model, &view.stats, &stream.note));
    }
    stack.child(
        Column::new()
            .width(FILL)
            .height(FILL)
            .padding(INSET)
            .child(top)
            .child(Spacer::new().flex(1.0))
            .child(control_bar(tokens, model, stream, view)),
    )
}

/// Who shares the stream, that it is live, and its format.
fn owner_chip(tokens: &Tokens, stream: &RoomStream, owner: Option<&RoomMember>) -> Row {
    let mut chip = surfaced!(
        Row::new()
            .height(CHIP)
            .padding_left(6.0)
            .padding_right(10.0)
            .spacing(8.0)
            .align_items(Alignment::Center),
        Surface {
            radius: RADIUS_CONTROL,
            ..tokens.overlay_chip
        }
    );
    if let Some(owner) = owner {
        chip = chip
            .child(avatar(tokens, &owner.avatar, AvatarLook::plain(22.0)))
            .child(text(TextRole::Label, tokens.text, &owner.name).id("stream-view-owner"));
    }
    chip.child(
        Row::new()
            .height(20.0)
            .padding_horizontal(7.0)
            .spacing(5.0)
            .align_items(Alignment::Center)
            .rounded(RADIUS_CHIP)
            .background(tokens.accent)
            .child(
                Rect::new(6.0, 6.0)
                    .rounded(3.0)
                    .background(tokens.on_accent),
            )
            .child(text(TextRole::CaptionStrong, tokens.on_accent, "Live")),
    )
    .child(text(TextRole::Code, tokens.text_secondary, &stream.quality))
}

/// The diagnostics card: the numbers of the stream as it arrives. Under
/// them, for a share of the user that goes out lower than it was set,
/// `note` says what holds it ([`RoomStream::note`]), on as many lines as
/// it takes.
fn diagnostics(tokens: &Tokens, model: &ShellModel, stats: &StreamStats, note: &str) -> Column {
    let row = |label: &str, value: &str| {
        Row::new()
            .width(FILL)
            .height(21.0)
            .align_items(Alignment::Center)
            .child(text(TextRole::Code, tokens.text_muted, label))
            .child(Spacer::new().flex(1.0))
            .child(text(TextRole::Code, tokens.text, value))
    };
    let (dot, health) = if stats.freezes.is_empty() {
        (tokens.online, "No freezes in the last 5 min".to_owned())
    } else {
        (tokens.idle, stats.freezes.clone())
    };
    let card = surfaced!(
        Column::new()
            .id("stream-diagnostics")
            .width(DIAGNOSTICS_WIDTH)
            .padding(12.0),
        Surface {
            radius: RADIUS_BLOCK,
            ..tokens.overlay_panel
        }
    )
    .child(
        Row::new()
            .width(FILL)
            .height(20.0)
            .spacing(8.0)
            .align_items(Alignment::Center)
            .child(icon(Icon::Speaking, 14.0, tokens.accent))
            .child(text(TextRole::LabelStrong, tokens.text, "Diagnostics"))
            .child(Spacer::new().flex(1.0))
            .child(
                icon_button(
                    Icon::Close,
                    12.0,
                    tokens.text_muted,
                    (20.0, 20.0),
                    RADIUS_CHIP,
                    tokens.row_hover.fill,
                )
                .id("stream-diagnostics-close")
                .on_click(model.command(Command::SetStreamDiagnostics(false))),
            ),
    )
    .child(Spacer::new().height(8.0))
    .child(row("fps", &stats.fps.to_string()))
    .child(row("bitrate", &stats.bitrate))
    .child(row("jitter", &stats.jitter))
    .child(row("loss", &stats.loss))
    .child(row("decode", &stats.decode))
    .child(row("RTT", &stats.rtt))
    .child(Spacer::new().height(8.0))
    .child(Rect::new(FILL, 1.0).background(tokens.hairline))
    .child(Spacer::new().height(8.0))
    .child(
        Row::new()
            .height(16.0)
            .spacing(8.0)
            .align_items(Alignment::Center)
            .child(Rect::new(6.0, 6.0).rounded(3.0).background(dot))
            .child(text(TextRole::Caption, tokens.text_secondary, &health)),
    );
    if note.is_empty() {
        return card;
    }
    card.child(Spacer::new().height(6.0)).child(
        paragraph(TextRole::Caption, tokens.text_secondary, note)
            .id("stream-diagnostics-note")
            .width(FILL),
    )
}

/// A button of the bar; lit while what it shows is on.
fn bar_button(tokens: &Tokens, glyph: Icon, lit: bool) -> Row {
    let (surface, color, hover) = if lit {
        (tokens.control_lit, tokens.accent, tokens.control_lit.fill)
    } else {
        (tokens.control, tokens.text, tokens.control_hover.fill)
    };
    surfaced!(
        icon_button(
            glyph,
            16.0,
            color,
            (BAR_BUTTON, BAR_BUTTON),
            RADIUS_CONTROL,
            hover,
        ),
        Surface {
            radius: RADIUS_CONTROL,
            ..surface
        }
    )
}

/// The bar along the bottom: volume, who watches, quality and the buttons.
fn control_bar(tokens: &Tokens, model: &ShellModel, stream: &RoomStream, view: &StreamView) -> Row {
    let (track, fill, thumb) = (tokens.switch_track, tokens.accent, tokens.slider_thumb);
    let watching = super::room_stage::watching_label(stream);
    let quality: Element = surfaced!(
        Row::new()
            .id("stream-quality")
            .height(BAR_BUTTON)
            .padding_horizontal(12.0)
            .spacing(8.0)
            .align_items(Alignment::Center),
        tokens.control
    )
    .child(text(TextRole::Label, tokens.text_muted, "Quality"))
    .child(text(TextRole::Label, tokens.text, &view.quality))
    .child(icon(Icon::CaretDown, 12.0, tokens.text_muted))
    .into();
    let diagnostics = bar_button(tokens, Icon::Speaking, view.diagnostics_open)
        .id("stream-diagnostics-toggle")
        .on_click(model.command(Command::SetStreamDiagnostics(!view.diagnostics_open)));
    let diagnostics = if view.diagnostics_open {
        diagnostics.class("on")
    } else {
        diagnostics
    };

    let bar = surfaced!(
        Row::new()
            .id("stream-bar")
            .width(FILL)
            .height(BAR)
            .padding_left(14.0)
            .padding_right(6.0)
            .spacing(10.0)
            .align_items(Alignment::Center),
        Surface {
            radius: RADIUS_BLOCK,
            ..tokens.overlay_panel
        }
    )
    .child(icon(Icon::Speaker, 16.0, tokens.text_secondary))
    .child(
        Row::new()
            .id("stream-volume")
            .width(VOLUME_WIDTH)
            .height(16.0)
            .align_items(Alignment::Center)
            .child(
                Slider::new(model.stream_volume_signal())
                    .range(0, 100)
                    .track(move |part| part.height(3.0).rounded(1.5).background(track))
                    .fill(move |part| part.height(3.0).rounded(1.5).background(fill))
                    .thumb(move |part| part.size(16.0, 16.0).rounded(8.0).background(thumb))
                    .width(FILL)
                    .height(16.0),
            ),
    )
    .child(
        text(
            TextRole::Code,
            tokens.text_secondary,
            &format!("{}%", view.volume),
        )
        .id("stream-volume-value"),
    )
    .child(Spacer::new().flex(1.0));
    // How many watch, where the party told: it tells the one who shares.
    let bar = match &watching {
        Some(watching) => bar
            .child(icon(Icon::Watching, 14.0, tokens.text_muted))
            .child(text(TextRole::Caption, tokens.text_secondary, watching).id("stream-watching")),
        None => bar,
    };
    bar.child(quality)
        .child(diagnostics)
        .child(
            bar_button(tokens, Icon::PopOut, false)
                .id("stream-pop-out")
                .on_click(model.command(Command::PopOutStream)),
        )
        .child(
            bar_button(tokens, Icon::Fullscreen, false)
                .id("stream-fullscreen")
                .on_click(model.command(Command::FullscreenStream)),
        )
}

/// A person of the room in the strip under the stream.
fn strip_tile(tokens: &Tokens, member: &RoomMember, is_self: bool) -> Row {
    let speaking = member.activity == RoomActivity::Speaking;
    let surface = Surface {
        radius: RADIUS_MENU,
        ..if speaking {
            tokens.block_lit
        } else {
            tokens.block
        }
    };
    let (status, status_color, mark) = match member.activity {
        RoomActivity::Speaking => (
            "Speaking",
            tokens.accent_text,
            Some((Icon::Speaking, tokens.accent)),
        ),
        RoomActivity::Muted => (
            "Muted",
            tokens.text_muted,
            Some((Icon::MicOff, tokens.text_muted)),
        ),
        RoomActivity::Deafened => (
            "Deafened",
            tokens.text_muted,
            Some((Icon::SpeakerOff, tokens.text_muted)),
        ),
        RoomActivity::Listening | RoomActivity::SharingScreen => {
            ("Listening", tokens.text_muted, None)
        }
    };
    let mut name = Row::new()
        .spacing(8.0)
        .align_items(Alignment::Center)
        .child(text(TextRole::Title, tokens.text, &member.name));
    if is_self {
        name = name.child(text(TextRole::Caption, tokens.text_muted, "you"));
    }
    let mut tile = surfaced!(
        Row::new()
            .id(format!("strip-person-{}", member.user.0))
            .flex(1.0)
            .height(FILL)
            .padding_horizontal(16.0)
            .spacing(12.0)
            .align_items(Alignment::Center)
            .cursor(CursorIcon::Default),
        surface
    )
    .child(avatar(
        tokens,
        &member.avatar,
        AvatarLook::plain(44.0).speaking(speaking),
    ))
    .child(Column::new().flex(1.0).spacing(2.0).child(name).child(text(
        TextRole::Caption,
        status_color,
        status,
    )));
    if let Some((glyph, color)) = mark {
        tile = tile.child(icon(glyph, 16.0, color));
    }
    if speaking {
        tile.class("speaking")
    } else {
        tile
    }
}
