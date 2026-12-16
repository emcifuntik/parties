//! Watching a stream: the stream fills the middle panel, with who shares it
//! and its format at the top left, the diagnostics card at the top right, a
//! bar of controls along the bottom, and the people of the room in a strip
//! under it.
//!
//! The picture is the live picture of the stream while it has one
//! ([`stream_picture`]), else the last frame the room has of it. A stream
//! that cannot be shown right now says why in one quiet line where its
//! picture would be ([`StreamView::problem`]).
//!
//! A stream is watched as it is sent: the bar has no choice of quality.
//!
//! When the one who shares the screen on show has a camera on as well, the
//! camera is a small picture in a corner of the stream (`camera_layer`):
//! it can be dragged, goes to the nearest corner when it is let go, and a
//! button of the bar puts it away and brings it back.
//!
//! On the whole screen ([`StreamFullscreen`]) the stream is all the window
//! draws: no title bar, no lists, no strip of people. What lies on the
//! picture (who shares it, the bar of controls) comes when the pointer
//! moves and leaves [`FULLSCREEN_BAR_LINGER`] after it stopped; Escape and
//! the button of the bar go back into the window.
//!
//! A stream that was moved to a window of its own
//! ([`PopOut`](super::pop_out::PopOut)) is not drawn here: its place says
//! where it is, and brings it back.

use core::time::Duration;

use lurq::{
    app::{
        component::Component,
        ctx::{Ctx, Timeout},
        events::{DragEvent, KeyboardEvent, MouseEvent},
    },
    components::{Column, Image, Rect, Row, Slider, Spacer, Stack, Video},
    core::Signal,
    images::{ImageKey, ImageSource},
    layout::{Alignment, layout_kind::Justify},
    node::{BoxShadow, CursorIcon, Element, HitTestBehavior, color::Color},
};

use super::{
    avatar::{AvatarLook, avatar},
    icon::{Icon, icon},
    icon_button,
    party_settings::primary_button,
    surface::{FILL, surfaced},
    tokens,
};
use crate::{
    commands::Command,
    model::{
        CameraInset, InsetFrame, InsetMargins, RoomActivity, RoomMember, RoomStream, StreamSource,
        StreamStats, StreamView, UserId, VoiceRoom,
    },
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
/// The widest the line gets that says why a stream has no picture, and
/// the room it keeps to the edges of the picture.
const PROBLEM_WIDTH: f32 = 420.0;
const PROBLEM_INSET: f32 = 24.0;
/// The room the small picture of a camera keeps to what lies along the top
/// and the bottom of the stream while it rests in a corner.
const CAMERA_CLEARANCE: f32 = 8.0;
/// Where that picture rests: beside the edges of the stream, under who
/// shares it and over the bar of controls.
const CAMERA_MARGINS: InsetMargins = InsetMargins {
    left: INSET,
    top: INSET + CHIP + CAMERA_CLEARANCE,
    right: INSET,
    bottom: INSET + BAR + CAMERA_CLEARANCE,
};

/// How long what lies on a stream on the whole screen stays after the
/// pointer last moved: who shares it, and the bar of controls.
pub const FULLSCREEN_BAR_LINGER: Duration = Duration::from_secs(3);

/// The picture of a stream in its box: the live picture while the stream
/// has one ([`ShellModel::stream_surface`]), which shows whatever frame
/// its owner drew into it last, else the recent frame the room has of the
/// stream.
///
/// One rule sizes the live picture wherever it is drawn, on a tile of the
/// room as in the stream view: the whole picture, as large as fits the
/// box, in its middle, with what the box is filled with around it. Nothing
/// of a shared window is cut off, whatever the shape of the box; a picture
/// in the proportions of its box fills it. The still of the design's
/// frames fills its box in both places, as the design draws it.
///
/// The live picture is lurq's `Video` node: the toolkit draws it again
/// with every frame of the display while it is on screen, and takes the
/// pixels the surface holds then. Nothing of the component is built again
/// for a frame.
pub(crate) fn stream_picture(model: &ShellModel, stream: &RoomStream) -> Option<Element> {
    let slug = stream.source.label().to_lowercase();
    if let Some(live) = model.stream_surface(stream.owner, stream.source) {
        return Some(
            Video::new(live)
                .contain()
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
        .child(
            picture(tokens, model, stream, owner, view, true)
                .width(FILL)
                .flex(1.0),
        )
        .child(strip)
}

/// The stream itself with everything that lies on it. Without `overlays`
/// the chip of who shares it and the bar of controls are left out: on the
/// whole screen they come and go with the pointer. The diagnostics card
/// stays while it is open: it was asked for.
fn picture(
    tokens: &Tokens,
    model: &ShellModel,
    stream: &RoomStream,
    owner: Option<&RoomMember>,
    view: &StreamView,
    overlays: bool,
) -> Stack {
    let mut stack = surfaced!(
        Stack::new()
            .id("stream-view")
            .clip()
            .ref_element(model.stream_area()),
        Surface {
            // On the whole screen the picture reaches the corners.
            radius: if view.fullscreen { 0.0 } else { RADIUS_MENU },
            ..tokens.well
        }
    );
    if view.popped_out {
        // The stream is drawn in its own window, once: here is where it
        // went, and the way back.
        return stack.child(in_own_window(tokens, model));
    }
    if view.problem.is_empty() {
        // The whole picture, as on a tile: a shared screen is not cropped.
        if let Some(picture) = stream_picture(model, stream) {
            stack = stack.child(picture);
        }
    } else {
        // No picture can be made right now: what the surface holds is the
        // last one from before, and is not shown as if it were live.
        stack = stack.child(problem(tokens, &view.problem));
    }
    // One layer over the picture holds everything that lies on it, so that
    // no overlay covers another's buttons: the chip and the diagnostics card
    // along the top, the bar along the bottom.
    let mut top = Row::new().width(FILL).align_items(Alignment::Start);
    if overlays {
        top = top.child(owner_chip(tokens, stream, owner));
    }
    top = top.child(Spacer::new().flex(1.0));
    if view.diagnostics_open {
        top = top.child(diagnostics(tokens, model, &view.stats, &stream.note));
    }
    let layer = Column::new()
        .width(FILL)
        .height(FILL)
        .padding(INSET)
        .child(top)
        .child(Spacer::new().flex(1.0));
    let stack = stack.child(if overlays {
        layer.child(control_bar(tokens, model, stream, view))
    } else {
        layer
    });
    // The camera of the one who shares lies over all of it, so that it can
    // be taken hold of wherever it is.
    match view.camera {
        Some(inset) if !inset.hidden => match camera_layer(tokens, model, stream, inset) {
            Some(layer) => stack.child(layer),
            None => stack,
        },
        _ => stack,
    }
}

/// What stands where the stream would be while it is in a window of its
/// own: that it is, and the way back.
fn in_own_window(tokens: &Tokens, model: &ShellModel) -> Column {
    Column::new()
        .id("stream-popped-out")
        .width(FILL)
        .height(FILL)
        .padding(PROBLEM_INSET)
        .spacing(6.0)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .child(icon(Icon::PopOut, 28.0, tokens.text_muted))
        .child(Spacer::new().height(6.0))
        .child(
            text(
                TextRole::Title,
                tokens.text,
                "This stream is in its own window",
            )
            .id("stream-popped-out-line"),
        )
        .child(text(
            TextRole::Detail,
            tokens.text_muted,
            "It stays on top of your other windows.",
        ))
        .child(Spacer::new().height(10.0))
        .child(
            primary_button(tokens, "stream-return", Some(Icon::PopIn), "Bring it back")
                .on_click(model.command(Command::ReturnStream)),
        )
}

/// The camera of the member whose screen is on show: a small picture in a
/// corner of the stream, with rounded corners and the edge of a panel.
///
/// It lies in a layer of its own over the stream, which takes no press
/// itself. A drag moves the picture with the pointer and never out of the
/// stream's area; let go, it goes to the nearest corner
/// ([`Command::MoveStreamCamera`]). The arithmetic is the model's
/// ([`InsetFrame`]); where the picture is during a drag is the toolkit's
/// ([`ShellModel::camera_drag_signal`]).
///
/// `None` until the area of the stream was laid out once: the picture is
/// placed by the size of the area.
fn camera_layer(
    tokens: &Tokens,
    model: &ShellModel,
    stream: &RoomStream,
    inset: CameraInset,
) -> Option<Stack> {
    let area = model.stream_area_size();
    if area.0 <= 0.0 || area.1 <= 0.0 {
        return None;
    }
    let live = model.stream_surface(stream.owner, StreamSource::Camera);
    let size = InsetFrame::size_in(
        area,
        live.as_ref().map(|image| (image.width(), image.height())),
    );
    let frame = InsetFrame {
        area,
        size,
        margins: CAMERA_MARGINS,
    };
    let drag = model.camera_drag_signal();
    let rest = frame.rest(inset.corner);
    let held = drag.get();
    let (x, y) = held.unwrap_or(rest);

    let picture: Element = match live {
        Some(live) => Video::new(live)
            .cover()
            .id(format!("stream-camera-live-{}", stream.owner.0))
            .width(FILL)
            .height(FILL)
            .into(),
        // Asked for, and no picture yet.
        None => Row::new()
            .width(FILL)
            .height(FILL)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .child(icon(Icon::Camera, 20.0, tokens.text_muted))
            .into(),
    };
    let shadow = tokens.menu.shadow;
    let let_go = model.clone();
    let (moving, ending) = (drag.clone(), drag);
    let small = Stack::new()
        .id("stream-camera")
        .class(inset.corner.slug())
        .absolute(x, y, size.0, size.1)
        .rounded(RADIUS_BLOCK)
        .clip()
        .background(tokens.well.fill)
        .box_shadow(BoxShadow::new(
            0.0,
            shadow.offset_y,
            shadow.blur,
            shadow.color,
        ))
        .cursor(CursorIcon::Move)
        .on_drag_move(move |event: DragEvent| {
            // The render that made this handler may be a move behind: the
            // signal says where the picture is now.
            let from = moving.get_untracked().unwrap_or(rest);
            moving.set(Some(frame.moved(from, (event.delta_x, event.delta_y))));
        })
        .on_drag_end(move |_: DragEvent| {
            if let Some(at) = ending.get_untracked() {
                ending.set(None);
                let_go.dispatch(Command::MoveStreamCamera(frame.nearest(at)));
            }
        })
        .child(picture)
        // The edge of a panel, over the picture.
        .child(
            Rect::new(FILL, FILL)
                .absolute(0.0, 0.0, FILL, FILL)
                .rounded(RADIUS_BLOCK)
                .border_inside(1.0, tokens.overlay_panel.border)
                .pointer_events_none(),
        );
    let small = if held.is_some() {
        small.class("dragged")
    } else {
        small
    };
    Some(
        Stack::new()
            .id("stream-camera-layer")
            .absolute(0.0, 0.0, FILL, FILL)
            // Only the small picture takes the pointer: everything else of
            // the stream stays within reach under the layer.
            .hit_test(HitTestBehavior::ContentOnly)
            .child(small),
    )
}

/// Why the stream has no picture right now, in the middle of where the
/// picture would be: one quiet line, wrapped where the picture is narrow.
pub(crate) fn problem(tokens: &Tokens, said: &str) -> Column {
    Column::new()
        .width(FILL)
        .height(FILL)
        .padding(PROBLEM_INSET)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .pointer_events_none()
        .child(
            paragraph(TextRole::Detail, tokens.text_muted, said)
                .id("stream-problem")
                .max_width(PROBLEM_WIDTH),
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
    .child(row("RTT", &stats.rtt));
    // Only a stream whose pictures keep time with its sound has the row:
    // how long after the sound they come, or before it.
    let card = if stats.sync.is_empty() {
        card
    } else {
        card.child(row("sync", &stats.sync).id("stream-diagnostics-sync"))
    };
    let card = card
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

/// The sound of the stream on show: the speaker that mutes it for the
/// user, the slider of its volume and the number the slider stands at.
///
/// A stream without sound the user can hear (a camera, a share without
/// sound, the user's own share) has the three dimmed and inert: there is
/// nothing for them to act on. A muted stream keeps its slider, which
/// then says how loud the stream is once it is heard again.
fn sound_controls(
    tokens: &Tokens,
    model: &ShellModel,
    view: &StreamView,
    (track, fill, thumb): (Color, Color, Color),
) -> Row {
    let silent = view.muted || !view.has_sound;
    let glyph = if silent {
        Icon::SpeakerOff
    } else {
        Icon::Speaker
    };
    let mute = Row::new()
        .id("stream-mute")
        .height(BAR_BUTTON)
        .align_items(Alignment::Center)
        .child(icon(glyph, 16.0, tokens.text_secondary));
    let mute = if view.has_sound {
        let mute = mute
            .cursor(CursorIcon::Pointer)
            .on_click(model.command(Command::SetStreamMuted(!view.muted)));
        if view.muted { mute.class("on") } else { mute }
    } else {
        mute
    };
    let controls = Row::new()
        .id("stream-sound")
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(mute)
        .child(
            Row::new()
                .id("stream-volume")
                .width(VOLUME_WIDTH)
                .height(16.0)
                .align_items(Alignment::Center)
                .child(
                    Slider::new(model.stream_volume_signal())
                        .range(0, StreamView::VOLUME_MAX)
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
        );
    if view.has_sound {
        controls
    } else {
        controls.opacity(0.45).class("inert").pointer_events_none()
    }
}

/// The bar along the bottom: volume, who watches, and the buttons. A
/// stream is watched as it is sent, so nothing here chooses a quality.
fn control_bar(tokens: &Tokens, model: &ShellModel, stream: &RoomStream, view: &StreamView) -> Row {
    let (track, fill, thumb) = (tokens.switch_track, tokens.accent, tokens.slider_thumb);
    let watching = super::room_stage::watching_label(stream);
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
    .child(sound_controls(tokens, model, view, (track, fill, thumb)))
    .child(Spacer::new().flex(1.0));
    // How many watch, where the party told: it tells the one who shares.
    let bar = match &watching {
        Some(watching) => bar
            .child(icon(Icon::Watching, 14.0, tokens.text_muted))
            .child(text(TextRole::Caption, tokens.text_secondary, watching).id("stream-watching")),
        None => bar,
    };
    // The camera of the one who shares: lit while its small picture is on
    // the stream; a press puts it away, or brings it back.
    let bar = match view.camera {
        Some(inset) => {
            let shown = !inset.hidden;
            let glyph = if shown { Icon::Camera } else { Icon::CameraOff };
            let toggle = bar_button(tokens, glyph, shown)
                .id("stream-camera-toggle")
                .on_click(model.command(Command::SetStreamCameraShown(inset.hidden)));
            bar.child(if shown { toggle.class("on") } else { toggle })
        }
        None => bar,
    };
    let bar = bar.child(diagnostics);
    // A window of its own is not for a stream that fills the screen.
    let bar = if view.fullscreen {
        bar
    } else {
        bar.child(
            bar_button(tokens, Icon::PopOut, false)
                .id("stream-pop-out")
                .on_click(model.command(Command::PopOutStream)),
        )
    };
    // The same button leaves the whole screen again.
    let glyph = if view.fullscreen {
        Icon::FullscreenExit
    } else {
        Icon::Fullscreen
    };
    bar.child(
        bar_button(tokens, glyph, false)
            .id("stream-fullscreen")
            .on_click(model.command(Command::SetStreamFullscreen(!view.fullscreen))),
    )
}

/// The watched stream on the whole screen: all the window draws.
///
/// Mounted by the shell in place of every panel while
/// [`ShellModel::stream_fullscreen`] holds. Who shares the stream and the
/// bar of controls are there when it opens, come back whenever the pointer
/// moves, and leave [`FULLSCREEN_BAR_LINGER`] after it stopped. Escape goes
/// back into the window, unless a dialog or a list is open over the
/// stream, which takes the key first.
pub(crate) struct StreamFullscreen {
    /// Whether what lies on the picture is shown.
    overlays: Signal<bool>,
    /// Hides it again.
    hide: Timeout,
}

impl Component for StreamFullscreen {
    type Props = ShellModel;

    fn create(ctx: &mut Ctx) -> Self {
        let overlays = ctx.signal(true);
        let hide = ctx.create_timeout(FULLSCREEN_BAR_LINGER, {
            let overlays = overlays.clone();
            move || overlays.set(false)
        });
        // They are there when the stream opens, to say how to get back.
        hide.start();
        Self { overlays, hide }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let me = model.me();
        let rooms = model.voice_rooms();
        let room = me
            .room
            .as_ref()
            .and_then(|own| rooms.iter().find(|room| room.id == own.id));
        let watched = model.stream_view().and_then(|view| {
            room?
                .streams
                .iter()
                .find(|stream| stream.owner == view.owner && stream.source == view.source)
                .map(|stream| (stream, view))
        });
        let stage = match (room, watched) {
            (Some(room), Some((stream, view))) => {
                let owner = room
                    .members
                    .iter()
                    .find(|member| member.user == stream.owner);
                picture(&tokens, &model, stream, owner, &view, self.overlays.get())
            }
            // Between two updates of the state there is nothing to draw.
            _ => Stack::new().id("stream-view").background(tokens.well.fill),
        };
        let (overlays, hide) = (self.overlays.clone(), self.hide.clone());
        let leave = model.clone();
        stage
            .width(FILL)
            .height(FILL)
            .on_mouse_move(move |_: MouseEvent| {
                if !overlays.get_untracked() {
                    overlays.set(true);
                }
                hide.restart();
            })
            .on_key_down(move |event: KeyboardEvent| {
                if event.key == "Escape" && !leave.dialog_open() && !leave.list_shown() {
                    event.prevent_default();
                    leave.dispatch(Command::SetStreamFullscreen(false));
                }
            })
    }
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
