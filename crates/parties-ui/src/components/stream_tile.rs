//! The tile of a stream in the strip under the one that is watched
//! ([`super::stream_strip`]): its still, what it is, who shares it, and
//! whether it is the one on show. The whole tile is the control.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Row, Stack},
    core::{ElementRef, Signal},
    layout::{Alignment, layout_kind::Justify},
    node::{CursorIcon, Element, color::Color, padding::Padding},
};

use super::{
    avatar::{AvatarLook, avatar},
    card_place::OpensCard,
    control::{Said, control_around, stop_around},
    icon::{Icon, icon},
    room_stage::{badge, camera_badge, live_badge},
    stream_still::stream_still,
    stream_strip::{STREAM, STRIP},
    surface::{FILL, surfaced},
    tokens,
};
use crate::{
    commands::Command,
    model::{RoomActivity, RoomMember, RoomStream, StreamSource, UserId},
    msg,
    theme::{
        Animated, Enter, Exit, Surface, TextRole, Tokens,
        motion::stroke,
        tokens::{RADIUS_CHIP, RADIUS_MENU},
        typography::{fixed, text},
    },
    view_model::{CardSide, ShellModel},
};

/// How far the chips and the plate stand from the edge of the tile.
const INSET: f32 = 8.0;
/// The plate with who shares.
const PLATE: f32 = 26.0;
/// "Watch" and "Watching".
const MIDDLE: f32 = 28.0;

/// Who shares a stream, and what it is.
pub(super) type StreamName = (UserId, StreamSource);

/// The id of the tile of a stream: `strip-stream-4-screen`.
pub(super) fn stream_id((owner, source): StreamName) -> String {
    format!("strip-stream-{}-{}", owner.0, source.slug())
}

/// Whether the stream of a tile is on show, and where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shown {
    No,
    Here,
    InItsOwnWindow,
}

impl Shown {
    pub(super) const fn of(on_show: bool, popped_out: bool) -> Self {
        match (on_show, popped_out) {
            (false, _) => Self::No,
            (true, false) => Self::Here,
            (true, true) => Self::InItsOwnWindow,
        }
    }
}

/// The control of a tile, which the strip keeps: always the one of its
/// stream, so that no two of them differ.
#[derive(Clone)]
pub(super) struct Control(pub(super) ElementRef);

impl PartialEq for Control {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct StreamTileProps {
    pub(super) model: ShellModel,
    pub(super) stream: RoomStream,
    pub(super) owner: RoomMember,
    pub(super) is_self: bool,
    pub(super) shown: Shown,
    pub(super) button: Control,
}

pub(super) struct StreamTile {
    hovered: Signal<bool>,
}

impl Component for StreamTile {
    type Props = StreamTileProps;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            hovered: ctx.signal(false),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let props = ctx.props::<StreamTileProps>().clone();
        let StreamTileProps { model, stream, .. } = &props;
        let id = stream_id((stream.owner, stream.source));
        let on_show = props.shown != Shown::No;
        let ringed = props.button.0.focus_visible();
        let offered = !on_show && (self.hovered.get() || ringed);

        let tile = if on_show {
            stop_around().cursor(CursorIcon::Default).class("on-show")
        } else {
            let watch = Command::WatchStream(stream.owner, stream.source);
            control_around().on_click(model.command(watch))
        };
        let hovers = |to: bool| {
            let hovered = self.hovered.clone();
            move || {
                if hovered.get_untracked() != to {
                    hovered.set(to);
                }
            }
        };
        let tile = tile
            .id(id.clone())
            .width(FILL)
            .height(FILL)
            .rounded(RADIUS_MENU)
            .clip()
            .background(tokens.well.fill)
            .on_mouse_enter(hovers(true))
            .on_mouse_leave(hovers(false))
            .opens_card_as(model, stream.owner, CardSide::Tile, props.button.0.clone())
            .shows_page(on_show)
            .called(&name(&props));

        let mut layers = Stack::new().width(FILL).height(FILL).keeps_leaving();
        if let Some(still) = stream_still("strip", stream) {
            layers = layers.child(still);
        }
        if on_show || offered {
            layers = layers.child(
                Row::new()
                    .id(format!("{id}-scrim"))
                    .absolute(0.0, 0.0, FILL, FILL)
                    .background(tokens.scrim)
                    .entering(tokens.motion, Enter::Fade)
                    .leaving(tokens.motion, Exit::Fade),
            );
        }
        layers = layers.child(chips(&tokens, stream));
        let words = match props.shown {
            Shown::No if offered => Some(("watch", watch(&tokens))),
            Shown::No => None,
            Shown::Here => Some((
                "watching",
                on_show_chip(&tokens, Icon::Watching, msg::strip_watching()),
            )),
            Shown::InItsOwnWindow => Some((
                "own-window",
                on_show_chip(&tokens, Icon::PopOut, msg::strip_own_window()),
            )),
        };
        if let Some((what, chip)) = words {
            layers = layers.child(
                Row::new()
                    .key(format!("{id}-{what}-place"))
                    .absolute(0.0, 0.0, FILL, FILL)
                    .align_items(Alignment::Center)
                    .justify(Justify::Center)
                    .pointer_events_none()
                    .entering(tokens.motion, Enter::Fade)
                    .leaving(tokens.motion, Exit::Fade)
                    .child(chip.id(format!("{id}-{what}"))),
            );
        }
        let edge = if on_show {
            tokens.control_lit.border
        } else if offered {
            tokens.control_hover.border
        } else {
            tokens.block.border
        };
        tile.child(
            layers
                .child(plate(&tokens, &id, &props.owner, props.is_self))
                .child(edge_of(&tokens, &id, edge, ringed)),
        )
    }
}

/// What a screen reader calls the tile.
fn name(props: &StreamTileProps) -> String {
    let (owner, camera) = (
        &props.owner.name,
        props.stream.source == StreamSource::Camera,
    );
    match (props.is_self, camera) {
        (true, true) => msg::room_your_camera().to_owned(),
        (true, false) => msg::control_strip_your_screen().to_owned(),
        (false, true) => msg::control_strip_camera(owner),
        (false, false) => msg::control_strip_screen(owner),
    }
}

/// What the stream is, at the top left.
fn chips(tokens: &Tokens, stream: &RoomStream) -> Row {
    let chips = Row::new()
        .absolute(INSET, INSET, STREAM - 2.0 * INSET, FILL)
        .align_items(Alignment::Start)
        .spacing(6.0)
        .pointer_events_none();
    if stream.source == StreamSource::Camera {
        return chips.child(camera_badge(tokens));
    }
    let screen = icon(Icon::Screen, 13.0, tokens.text_secondary);
    chips
        .child(live_badge(tokens))
        .child(badge(tokens.overlay_chip, screen))
}

/// "Watch", under the pointer and the keyboard: the whole tile is the
/// control.
fn watch(tokens: &Tokens) -> Row {
    Row::new()
        .height(MIDDLE)
        .padding_horizontal(12.0)
        .spacing(8.0)
        .align_items(Alignment::Center)
        .rounded(RADIUS_CHIP)
        .background(tokens.accent)
        .child(icon(Icon::Screen, 14.0, tokens.on_accent))
        .child(fixed(
            TextRole::LabelStrong,
            tokens.on_accent,
            msg::room_watch(),
        ))
}

/// That the stream is on show, in words.
fn on_show_chip(tokens: &Tokens, glyph: Icon, words: &str) -> Row {
    surfaced!(
        Row::new()
            .height(MIDDLE)
            .max_width(STREAM - 2.0 * INSET)
            .padding_horizontal(10.0)
            .spacing(6.0)
            .align_items(Alignment::Center),
        Surface {
            fill: tokens.overlay_chip.fill,
            border: tokens.control_lit.border,
            radius: RADIUS_CHIP,
        }
    )
    .child(icon(glyph, 14.0, tokens.accent))
    .child(text(TextRole::Label, tokens.accent_text, words))
}

/// Who shares the stream and what they do, at the bottom left. The name
/// gives way, and nothing beside it.
fn plate(tokens: &Tokens, id: &str, owner: &RoomMember, is_self: bool) -> Row {
    let speaking = owner.activity == RoomActivity::Speaking;
    let mut plate = surfaced!(
        Row::new()
            .id(format!("{id}-plate"))
            .height(PLATE)
            .padding_custom(Padding::new().left(4.0).right(8.0))
            .spacing(6.0)
            .align_items(Alignment::Center)
            .flex_shrink(1.0),
        Surface {
            radius: RADIUS_CHIP,
            ..tokens.overlay_chip
        }
    )
    .child(avatar(
        tokens,
        &owner.avatar,
        AvatarLook::plain(18.0).speaking(speaking),
    ))
    .child(text(TextRole::Label, tokens.text, &owner.name).id(format!("{id}-name")));
    if is_self {
        plate = plate.child(fixed(
            TextRole::Caption,
            tokens.text_muted,
            msg::common_you(),
        ));
    }
    let sign = match owner.activity {
        RoomActivity::Speaking => Some((Icon::Speaking, tokens.accent, "speaking")),
        RoomActivity::Muted => Some((Icon::MicOff, tokens.text_muted, "muted")),
        RoomActivity::Deafened => Some((Icon::SpeakerOff, tokens.text_muted, "deafened")),
        RoomActivity::Listening | RoomActivity::SharingScreen => None,
    };
    if let Some((glyph, color, what)) = sign {
        plate = plate.child(icon(glyph, 14.0, color).id(format!("{id}-{what}")));
    }
    // As wide as it may be: the plate in it is as wide as what it says.
    Row::new()
        .absolute(INSET, STRIP - INSET - PLATE, STREAM - 2.0 * INSET, PLATE)
        .pointer_events_none()
        .child(plate)
}

/// The edge of the tile, over the picture that fills it, and the ring of
/// the keyboard inside it.
fn edge_of(tokens: &Tokens, id: &str, edge: Color, ringed: bool) -> Row {
    Row::new()
        .id(format!("{id}-edge"))
        .absolute(0.0, 0.0, FILL, FILL)
        .pointer_events_none()
        .rounded(RADIUS_MENU)
        .border_inside(1.0, edge)
        .transition(stroke())
        .ringed_while(ringed, tokens.focus_ring)
}
