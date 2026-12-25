//! The streams on the page of the room: the stage, on which one is watched
//! where it stands, and the stills of the others under it.

use lurq::{
    components::{Button, Column, Row, ScrollHorizontal, Stack},
    layout::{Alignment, layout_kind::Justify, scrollbar::ScrollBarStyle},
    node::{Element, HitTestBehavior},
};

use super::{
    camera_inset::{CameraInset, CameraInsetProps},
    frame::{GAP, ICON, TARGET},
    over_picture::{chip, over_button, part, problem, sign_of, starting},
    own_room::{OwnRoom, Watched},
};
use crate::{
    commands::Command,
    components::{
        control::{Named, control},
        icon::{Icon, icon},
        stream_picture::{live_picture, still_picture},
        surface::{FILL, surfaced},
    },
    model::{InsetMargins, RoomMember, RoomStream},
    msg,
    theme::{
        Animated, Surface, TextRole, Tokens,
        tokens::{RADIUS_BLOCK, RADIUS_CONTROL},
        typography::{fixed, text},
    },
    view_model::ShellModel,
};

/// The parts keep this to the edges of the stage.
const EDGE: f32 = 8.0;
/// Height of the chip of who shares, and the icon in it.
const OWNER: f32 = 28.0;
const OWNER_SIGN: f32 = 16.0;
/// The sign of a stream without a still.
const NO_STILL: f32 = 28.0;
/// How much of its width the camera of the one who shares takes.
const CAMERA_SHARE: f32 = 0.27;
/// How much of the last still shows until the first live picture is there.
const BEFORE: f32 = 0.5;

/// A still beside the stage, and the row they stand in.
const STILL: (f32, f32) = (120.0, 68.0);
pub(super) const STILLS: f32 = 76.0;
const STILL_OWNER: f32 = 20.0;
const STILL_EDGE: f32 = 4.0;

/// The proportions of the stage.
pub(super) const SHAPE: f32 = 9.0 / 16.0;
/// The lowest stage its two buttons have room on, one over the other.
pub(super) const LEAST: f32 = 2.0 * TARGET + 3.0 * EDGE;

/// The stage, `size` large, with what is on it. Nothing where there is no
/// stream to watch.
pub(super) fn stage(
    tokens: &Tokens,
    model: &ShellModel,
    own: &OwnRoom,
    size: (f32, f32),
) -> Option<Stack> {
    let (stream, owner) = own.on_stage()?;
    let stage = surfaced!(
        Stack::new().id("phone-stage").size(size.0, size.1).clip(),
        Surface {
            radius: RADIUS_BLOCK,
            ..tokens.well
        }
    );
    Some(match own.watched() {
        Some(watched) => with_parts(tokens, model, stage, &watched, size),
        None => stage
            .child(if own.is_ahead {
                before_watching(tokens, stream, None).key("offers").into()
            } else {
                Element::from(offers(tokens, model, stream).key("offers"))
            })
            .child(owner_line(tokens, model, stream, owner, size, false)),
    })
}

/// The whole stage as the button that begins to watch.
fn offers(tokens: &Tokens, model: &ShellModel, stream: &RoomStream) -> Button {
    let watch = chip(tokens, TARGET, 16.0, GAP)
        .id("phone-stream-watch")
        .child(icon(Icon::Play, 18.0, tokens.text))
        .child(fixed(TextRole::Control, tokens.text, msg::room_watch()));
    control(tokens)
        .id("phone-stage-press")
        .size(FILL, FILL)
        .rounded(RADIUS_BLOCK)
        .on_click(model.command(Command::WatchStream(stream.owner, stream.source)))
        .child(before_watching(tokens, stream, Some(watch)))
}

/// The still of a stream nobody watches here, with what `offers` to.
fn before_watching(tokens: &Tokens, stream: &RoomStream, offers: Option<Row>) -> Stack {
    let mut picture = Stack::new().size(FILL, FILL);
    let mut middle = Column::new()
        .size(FILL, FILL)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .spacing(GAP);
    match still_picture(stream) {
        Some(still) => picture = picture.child(still),
        None => middle = middle.child(no_still(tokens, stream, NO_STILL)),
    }
    if let Some(offers) = offers {
        middle = middle.child(offers);
    }
    picture.child(middle)
}

fn no_still(tokens: &Tokens, stream: &RoomStream, size: f32) -> Element {
    icon(sign_of(stream.source), size, tokens.text_faint).into()
}

/// The picture of a watched stream in its box: the live one; until there is
/// one the last still, half gone, and that it is on its way. A problem is said
/// over the picture that was last there.
pub(super) fn watched_picture(
    tokens: &Tokens,
    model: &ShellModel,
    watched: &Watched<'_>,
    live: impl FnOnce(Element) -> Element,
    still: impl FnOnce(Element) -> Element,
) -> Stack {
    let mut picture = Stack::new().size(FILL, FILL);
    let shown = live_picture(model, watched.stream);
    let has_live = shown.is_some();
    if let Some(shown) = shown {
        picture = picture.child(live(shown));
    } else if let Some(shown) = still_picture(watched.stream) {
        let before = Stack::new().size(FILL, FILL).class("dim").opacity(BEFORE);
        picture = picture.child(before.id("phone-stream-before").child(still(shown)));
    }
    if !watched.view.problem.is_empty() {
        picture.child(problem(tokens, &watched.view.problem))
    } else if has_live {
        picture
    } else {
        picture.child(starting(tokens))
    }
}

/// The stage while its stream is watched: the picture and all that lies on
/// it.
fn with_parts(
    tokens: &Tokens,
    model: &ShellModel,
    stage: Stack,
    watched: &Watched<'_>,
    size: (f32, f32),
) -> Stack {
    let Watched {
        stream,
        owner,
        view,
    } = *watched;
    let target = (TARGET, TARGET);
    let right = size.0 - EDGE - TARGET;
    let close = over_button(tokens, tokens.text, Icon::Close)
        .id("phone-stream-close")
        .on_click(model.command(Command::CloseStream))
        .named(msg::common_close());
    let fill = over_button(tokens, tokens.text, Icon::Fullscreen)
        .id("phone-stream-fill")
        .on_click(model.command(Command::SetStreamFullscreen(true)))
        .named(msg::control_fullscreen());
    let hidden = view.camera.is_some_and(|inset| inset.hidden);
    let mut stage = stage
        .child(watched_picture(tokens, model, watched, |live| live, |still| still).key("picture"));
    if let Some(inset) = view.camera.filter(|inset| !inset.hidden) {
        let props = CameraInsetProps {
            model: model.clone(),
            owner: stream.owner,
            corner: inset.corner,
            area: size,
            share: CAMERA_SHARE,
            // Clear of the two buttons at the right and of the chip.
            margins: InsetMargins {
                left: EDGE,
                top: EDGE,
                right: 2.0 * EDGE + TARGET,
                bottom: 2.0 * EDGE + OWNER,
            },
        };
        stage = stage.child(part(
            "camera",
            (0.0, 0.0),
            size,
            Element::component::<CameraInset>(props),
        ));
    }
    stage
        .child(owner_line(tokens, model, stream, owner, size, hidden))
        .child(part("close", (right, EDGE), target, close))
        .child(part("fill", (right, size.1 - EDGE - TARGET), target, fill))
}

/// Who shares, at the lower edge, and beside it the button that brings the
/// camera back once it was put away.
fn owner_line(
    tokens: &Tokens,
    model: &ShellModel,
    stream: &RoomStream,
    owner: &RoomMember,
    (width, height): (f32, f32),
    camera_hidden: bool,
) -> Stack {
    let owner = chip(tokens, OWNER, 10.0, 6.0)
        .id("phone-stream-owner")
        .flex_shrink(1.0)
        .pointer_events_none()
        .child(icon(sign_of(stream.source), OWNER_SIGN, tokens.text))
        .child(text(TextRole::Caption, tokens.text, &owner.name).id("phone-stream-owner-name"));
    let mut line = Row::new()
        .size(FILL, FILL)
        .spacing(GAP)
        .align_items(Alignment::End)
        .hit_test(HitTestBehavior::ContentOnly)
        .child(owner);
    if camera_hidden {
        let camera = over_button(tokens, tokens.text, Icon::Camera)
            .id("phone-stream-camera")
            .on_click(model.command(Command::SetStreamCameraShown(true)))
            .named(msg::control_show_camera());
        line = line.child(camera);
    }
    // At the right it leaves the place of the button that fills the phone.
    let room = width - 3.0 * EDGE - TARGET;
    let top = height - EDGE - TARGET;
    part("owner", (EDGE, top), (room, TARGET), line)
}

/// The stills of the streams beside the one on the stage, in a row that
/// scrolls sideways; nothing where there is no other.
pub(super) fn stills(
    tokens: &Tokens,
    model: &ShellModel,
    own: &OwnRoom,
    comes: impl Fn(&RoomStream, Stack) -> Stack,
) -> Option<ScrollHorizontal> {
    let mut row = Row::new()
        .height(STILLS)
        .spacing(GAP)
        .align_items(Alignment::Center)
        .keeps_leaving();
    let mut count = 0;
    for (stream, owner) in own.beside_stage() {
        count += 1;
        let place = Stack::new()
            .key(format!("{}-{}", stream.owner.0, stream.source.slug()))
            .size(STILL.0, STILL.1)
            .child(still(tokens, model, (stream, owner), own.is_ahead));
        row = row.child(comes(stream, place));
    }
    (count > 0).then(|| {
        ScrollHorizontal::new(row)
            .scrollbar(ScrollBarStyle::hidden())
            .width(FILL)
            .height(STILLS)
            .id("phone-stills")
    })
}

/// The still of a stream beside the stage. A press watches it, unless `is_deaf`.
fn still(
    tokens: &Tokens,
    model: &ShellModel,
    (stream, owner): (&RoomStream, &RoomMember),
    is_deaf: bool,
) -> Element {
    let mut picture = Stack::new().size(FILL, FILL);
    picture = match still_picture(stream) {
        Some(still) => picture.child(still),
        None => picture.child(
            Row::new()
                .size(FILL, FILL)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .child(no_still(tokens, stream, ICON)),
        ),
    };
    let name = chip(tokens, STILL_OWNER, 6.0, 0.0)
        .flex_shrink(1.0)
        .child(text(TextRole::Micro, tokens.text, &owner.name));
    let line = Row::new().size(FILL, FILL).child(name);
    let picture = picture.child(part(
        "owner",
        (STILL_EDGE, STILL.1 - STILL_EDGE - STILL_OWNER),
        (STILL.0 - 2.0 * STILL_EDGE, STILL_OWNER),
        line,
    ));
    let id = format!("phone-still-{}-{}", stream.owner.0, stream.source.slug());
    let surface = Surface {
        radius: RADIUS_CONTROL,
        ..tokens.well
    };
    if is_deaf {
        let still = Stack::new().id(id).size(FILL, FILL).clip().child(picture);
        return surfaced!(still, surface).into();
    }
    let button = control(tokens)
        .id(id)
        .size(FILL, FILL)
        .clip()
        .on_click(model.command(Command::WatchStream(stream.owner, stream.source)))
        .child(picture);
    surfaced!(button, surface).into()
}
