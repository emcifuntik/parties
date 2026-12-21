//! Watching a stream: the stream fills the middle panel, with who shares it
//! and its format at the top left, the diagnostics card at the top right
//! ([`super::diagnostics`]), a bar of controls along the bottom, and the
//! people of the room in a strip under it.
//!
//! The picture is the live picture of the stream while it has one
//! ([`stream_picture`]), else the preview picture the room has of it. A stream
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
//! picture (who shares it, the bar of controls) fades in when the pointer
//! moves and fades out [`FULLSCREEN_BAR_LINGER`] after it stopped, and the
//! pointer of the mouse is hidden with it; Escape and the button of the
//! bar go back into the window.
//!
//! Beside the right end of the bar, in the corner of the screen, is the
//! *cursor parking slot*: a faint dashed square. A pointer that comes to
//! rest in it is hidden at once, and so is everything on the picture,
//! without the wait; it all comes back when the pointer leaves the square.
//! The slot reaches into the very corner, so a pointer thrown there lands
//! in it.
//!
//! A stream that was moved to a window of its own
//! ([`PopOut`](super::pop_out::PopOut)) is not drawn here: its place says
//! where it is, and brings it back.

use core::time::Duration;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use lurq::{
    app::{
        component::Component,
        ctx::{Ctx, Timeout},
        events::{DragEvent, MouseEvent},
    },
    components::{Column, Rect, Row, Slider, Spacer, Stack, Video},
    core::Signal,
    layout::{
        Alignment,
        layout_kind::{Justify, ShrinkLimit},
    },
    node::{
        BoxShadow, CursorIcon, Element, HitTestBehavior,
        border::{Border, BorderPlacement},
        color::Color,
    },
    ui::{Length, PictureFit},
};

use super::{
    avatar::{AvatarLook, avatar},
    icon::{Icon, icon},
    icon_button,
    party_settings::primary_button,
    picture::picture as pictured,
    surface::{FILL, surfaced},
    tokens,
};
use crate::{
    commands::Command,
    model::{
        CameraInset, InsetFrame, InsetMargins, Picture, RoomActivity, RoomMember, RoomStream,
        StreamSource, StreamView, UserId, VoiceRoom,
    },
    theme::{
        Animated, Enter, Exit, Surface, TextRole, Tokens,
        tokens::{RADIUS_BLOCK, RADIUS_CHIP, RADIUS_CONTROL, RADIUS_MENU},
        typography::{fixed, paragraph, text},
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
/// The width the chip of who shares keeps beside a diagnostics card of
/// two columns: where the picture has less, the card has one column.
const CHIP_ROOM: f32 = 240.0;
const BAR: f32 = 46.0;
/// Width of the volume slider.
const VOLUME_WIDTH: f32 = 112.0;
/// The least the slider of the volume is, on a bar that is short.
const VOLUME_LEAST: f32 = 56.0;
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

/// Between the bar of controls and the cursor parking slot beside it.
const SLOT_GAP: f32 = 8.0;
/// Between the dashed square of the slot and the edges of the screen.
const SLOT_EDGE: f32 = 4.0;
/// The corner the slot takes the pointer in: from the top of the bar to
/// the edges of the screen. It lies in the band the bar has along the
/// bottom, which the small picture of a camera keeps clear of.
const SLOT_CORNER: f32 = BAR + INSET;
/// The dashed square drawn in that corner.
const SLOT: f32 = SLOT_CORNER - SLOT_EDGE;
/// What the slot says, a word to a line.
const SLOT_LABEL: [&str; 3] = ["Cursor", "parking", "slot"];

/// What the cursor parking slot does when the pointer comes into it and
/// when it leaves again. Only a stream on the whole screen has the slot.
pub(crate) struct Parking {
    enter: Arc<dyn Fn() + Send + Sync>,
    leave: Arc<dyn Fn() + Send + Sync>,
}

/// The picture of a stream in its box: the live picture while the stream
/// has one ([`ShellModel::stream_surface`]), which shows whatever frame
/// its owner drew into it last, else the still the room has of the stream
/// ([`RoomStream::preview`]): the preview picture its owner sends for
/// those who do not watch.
///
/// One rule sizes the live picture wherever it is drawn, on a tile of the
/// room as in the stream view: the whole picture, as large as fits the
/// box, in its middle, with what the box is filled with around it. Nothing
/// of a shared window is cut off, whatever the shape of the box; a picture
/// in the proportions of its box fills it.
///
/// The still follows the other rule, in both places: it fills its box and
/// is never squeezed. It is scaled the same in both directions until it
/// covers the box, and what reaches past the box is cut off, the same on
/// both sides ([`cover`](crate::model::cover) says which part is drawn;
/// the toolkit's `PictureFit::Cover` draws that part). A preview twice as
/// wide as its tile loses its left and its right quarter. The toolkit
/// decodes a picture on a thread of its own and draws nothing of it until
/// then, so a still that takes the place of another is drawn over the one
/// before it ([`RoomStream::preview_before`]), which stays until the new
/// one is decoded: a tile does not go empty whenever its still changes
/// ([`Still`]).
///
/// The live picture is lurq's `Video` node: the toolkit draws the window
/// again when the picture has a frame it has not drawn, and takes the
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
    Some(Element::component::<Still>(StillProps {
        id: format!("stream-still-{}-{slug}", stream.owner.0),
        shown: stream.preview.clone()?,
        before: stream.preview_before.clone(),
    }))
}

/// The still of a stream, covering its box: the one from before under it
/// until it is decoded, and then it alone.
struct Still {
    /// Counted on when the still's pixels come: what has the one from
    /// before taken away.
    loaded: Signal<u64>,
}

#[derive(Clone, PartialEq)]
struct StillProps {
    id: String,
    shown: Picture,
    before: Option<Picture>,
}

impl Component for Still {
    type Props = StillProps;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            loaded: ctx.signal(0),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let props = ctx.props::<StillProps>().clone();
        let _loaded = self.loaded.get();
        // Keyed by the picture: the still that becomes the one from before
        // keeps its pixels.
        let still = |picture: &Picture| {
            pictured(picture)
                .key(picture.key.to_string())
                .fit(PictureFit::Cover)
                .width(Length::Fill)
                .height(Length::Fill)
        };
        let loaded = self.loaded.clone();
        let shown =
            still(&props.shown).on_load(move || loaded.set(loaded.get_untracked().wrapping_add(1)));
        let before = props
            .before
            .as_ref()
            .filter(|_| shown.pixels().is_none())
            .map(still);
        let mut layers = Stack::new().id(props.id).width(FILL).height(FILL);
        if let Some(before) = before {
            layers = layers.child(before);
        }
        layers.child(shown)
    }
}

/// The middle panel while a stream is watched: the stream and the strip,
/// in a stage of `size`.
pub(crate) fn stream_view(
    tokens: &Tokens,
    model: &ShellModel,
    room: &VoiceRoom,
    stream: &RoomStream,
    view: &StreamView,
    (me, size): (UserId, (f32, f32)),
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
            picture(
                tokens,
                model,
                stream,
                owner,
                view,
                (true, None, (size.0, size.1 - STRIP - GAP)),
            )
            .width(FILL)
            .flex(1.0),
        )
        .child(strip)
}

/// The stream itself with everything that lies on it. Without `overlays`
/// the chip of who shares it and the bar of controls are left out: on the
/// whole screen they come and go with the pointer, and fade as they do.
/// The diagnostics card stays while it is open: it was asked for. With
/// `parking`, the bar ends in the cursor parking slot. `size` is the size
/// of the picture: what lies on it fits itself in.
fn picture(
    tokens: &Tokens,
    model: &ShellModel,
    stream: &RoomStream,
    owner: Option<&RoomMember>,
    view: &StreamView,
    (overlays, parking, size): (bool, Option<&Parking>, (f32, f32)),
) -> Stack {
    let motion = tokens.motion;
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
    //
    // What comes and goes has a place of its own that stays (a stack as
    // large as what it holds): the one that fades out and the one that
    // fades in lie in it over each other, and nothing beside them moves.
    let mut chip_place = Stack::new().keeps_leaving().flex_shrink(1.0);
    if overlays {
        chip_place = chip_place.child(
            owner_chip(tokens, stream, owner)
                .key("stream-owner-chip")
                .entering(motion, Enter::Fade)
                .leaving(motion, Exit::Linger),
        );
    }
    let mut top = Row::new()
        .width(FILL)
        .align_items(Alignment::Start)
        .child(chip_place)
        .child(Spacer::new().flex(1.0));
    if view.diagnostics_open
        && let Some(card) = super::diagnostics::stream_card(
            tokens,
            model,
            &stream.note,
            // Between the edges of the picture, above the bar, beside
            // the chip of who shares.
            (size.0 - 2.0 * INSET - CHIP_ROOM, size.1 - 3.0 * INSET - BAR),
        )
    {
        top = top.child(card);
    }
    let layer = Column::new()
        .width(FILL)
        .height(FILL)
        .padding(INSET)
        .child(top)
        .child(Spacer::new().flex(1.0));
    let mut bar_place = Stack::new().flex(1.0).height(BAR).keeps_leaving();
    if overlays {
        bar_place = bar_place.child(
            control_bar(tokens, model, stream, view)
                .entering(motion, Enter::Fade)
                .leaving(motion, Exit::Linger),
        );
    }
    let mut bottom = Row::new().width(FILL).height(BAR).child(bar_place);
    if parking.is_some() {
        // The bar ends before the corner the slot has.
        bottom = bottom.child(Spacer::new().width(SLOT_GAP + SLOT_CORNER - INSET));
    }
    let stack = stack.child(layer.child(bottom));
    let stack = match parking {
        Some(parking) => stack.child(
            Column::new()
                .absolute(0.0, 0.0, FILL, FILL)
                .align_items(Alignment::End)
                .justify(Justify::End)
                .hit_test(HitTestBehavior::ContentOnly)
                .child(parking_slot(tokens, parking, overlays)),
        ),
        None => stack,
    };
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

/// The cursor parking slot: the corner of the screen beside the bar, which
/// hides the pointer, and everything on the picture, while the pointer is
/// in it.
///
/// The corner itself is always there and takes the pointer, or a parked
/// pointer would be under nothing and count as gone. What is drawn of it
/// (a dashed square and three faint words) is shown with the bar,
/// `marked`, and fades with it.
fn parking_slot(tokens: &Tokens, parking: &Parking, marked: bool) -> Stack {
    let (enter, leave) = (Arc::clone(&parking.enter), Arc::clone(&parking.leave));
    let slot = Stack::new()
        .id("cursor-parking-slot")
        .size(SLOT_CORNER, SLOT_CORNER)
        .keeps_leaving()
        .on_mouse_enter(move || enter())
        .on_mouse_leave(move || leave());
    if !marked {
        return slot;
    }
    let mut words = Column::new()
        .id("cursor-parking-mark")
        .absolute(0.0, 0.0, SLOT, SLOT)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .rounded(RADIUS_CONTROL)
        .border(Border::new(1.0, tokens.parking_line, BorderPlacement::Inside).dashed())
        .entering(tokens.motion, Enter::Fade)
        .leaving(tokens.motion, Exit::Linger);
    for word in SLOT_LABEL {
        words = words.child(text(TextRole::Micro, tokens.parking_label, word));
    }
    slot.child(words)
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
    // Beside a diagnostics card on a narrow picture the chip gives way:
    // the format of the stream goes, then the name ends in an ellipsis.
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
            .child(fixed(TextRole::CaptionStrong, tokens.on_accent, "Live")),
    )
    .child(
        fixed(TextRole::Code, tokens.text_secondary, &stream.quality)
            .flex_shrink(1.0)
            .shrink_order(-1)
            .shrink_limit(ShrinkLimit::Drop),
    )
    .flex_shrink(1.0)
    .shrink_limit(ShrinkLimit::Content)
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
            .pressable()
            .on_click(model.command(Command::SetStreamMuted(!view.muted)));
        if view.muted { mute.class("on") } else { mute }
    } else {
        mute
    };
    // Where the bar is short the number goes, then the slider narrows.
    let controls = Row::new()
        .id("stream-sound")
        .spacing(10.0)
        .align_items(Alignment::Center)
        .flex_shrink(1.0)
        .shrink_order(-1)
        .child(mute)
        .child(
            Row::new()
                .id("stream-volume")
                .width(VOLUME_WIDTH)
                .min_width(VOLUME_LEAST)
                .flex_shrink(1.0)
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
            fixed(
                TextRole::Code,
                tokens.text_secondary,
                &format!("{}%", view.volume),
            )
            .id("stream-volume-value")
            .flex_shrink(1.0)
            .shrink_order(-1)
            .shrink_limit(ShrinkLimit::Drop),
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

    // The volume and who watches take what the buttons leave and give
    // way inside their own row, so the buttons stand at the right edge
    // whatever went. On a narrow picture the count of who watches is the
    // first to go (it is the one thing here that stands at the right, and
    // a row that had to give way does not grow a space again), and the
    // volume after it.
    let mut beside_buttons = Row::new()
        .flex(1.0)
        .spacing(10.0)
        .align_items(Alignment::Center)
        .child(sound_controls(tokens, model, view, (track, fill, thumb)))
        .child(Spacer::new().flex(1.0));
    // How many watch, where the party told: it tells the one who shares.
    if let Some(watching) = &watching {
        beside_buttons = beside_buttons.child(
            Row::new()
                .spacing(10.0)
                .align_items(Alignment::Center)
                .flex_shrink(1.0)
                .shrink_order(-2)
                .shrink_limit(ShrinkLimit::Drop)
                .child(icon(Icon::Watching, 14.0, tokens.text_muted))
                .child(
                    fixed(TextRole::Caption, tokens.text_secondary, watching).id("stream-watching"),
                ),
        );
    }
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
    // Back to the tiles of the room: the stream is not watched any more.
    .child(
        bar_button(tokens, Icon::Back, false)
            .id("stream-back")
            .on_click(model.command(Command::CloseStream)),
    )
    .child(beside_buttons);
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
/// bar of controls are there when it opens, fade in whenever the pointer
/// moves, and fade out [`FULLSCREEN_BAR_LINGER`] after it stopped, or at
/// once when it comes to rest in the cursor parking slot. Escape goes
/// back into the window, unless a dialog or a list is open over the
/// stream, which takes the key first.
///
/// The pointer of the mouse goes with them: it is hidden while nothing
/// lies on the picture and the pointer is over it, and shown again by
/// whatever brings the controls back, by leaving the window, and when the
/// stream leaves the whole screen. The pointer on the screen is the
/// shell's: this says [`Command::SetPointerHidden`] and no more.
pub(crate) struct StreamFullscreen {
    model: ShellModel,
    /// Whether what lies on the picture is shown.
    overlays: Signal<bool>,
    /// Hides it again.
    hide: Timeout,
    /// The pointer rests in the cursor parking slot.
    parked: Arc<AtomicBool>,
    pointer: Arc<Pointer>,
}

/// The pointer of the mouse over the stream: whether the shell was asked
/// to hide it, so that it is asked once for each change, and where the
/// pointer last was.
struct Pointer {
    model: ShellModel,
    hidden: AtomicBool,
    place: std::sync::Mutex<Option<(f32, f32)>>,
}

impl Pointer {
    fn hide(&self, hide: bool) {
        if self.hidden.swap(hide, Ordering::AcqRel) != hide {
            self.model.dispatch(Command::SetPointerHidden(hide));
        }
    }

    /// Whether the pointer is somewhere else than at the last report. A
    /// window is told that the pointer moved when nothing did (what is
    /// under it changed, another window went away): that brings nothing
    /// back.
    fn moved_to(&self, place: (f32, f32)) -> bool {
        let mut last = self
            .place
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let moved = *last != Some(place);
        *last = Some(place);
        moved
    }
}

impl Component for StreamFullscreen {
    type Props = ShellModel;

    fn create(ctx: &mut Ctx) -> Self {
        let model = ctx.props::<ShellModel>().clone();
        let overlays = ctx.signal(true);
        let parked = Arc::new(AtomicBool::new(false));
        let pointer = Arc::new(Pointer {
            model: model.clone(),
            hidden: AtomicBool::new(false),
            place: std::sync::Mutex::new(None),
        });
        let hide = ctx.create_timeout(FULLSCREEN_BAR_LINGER, {
            let (overlays, pointer) = (overlays.clone(), Arc::clone(&pointer));
            move || {
                overlays.set(false);
                pointer.hide(true);
            }
        });
        // They are there when the stream opens, to say how to get back.
        hide.start();
        Self {
            model,
            overlays,
            hide,
            parked,
            pointer,
        }
    }

    fn on_unmounted(&self) {
        // Back in the window, or the stream ended: the pointer is the
        // user's again wherever it is.
        self.pointer.hide(false);
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = self.model.clone();
        let window = {
            let window = ctx.window();
            (window.logical_width(), window.logical_height())
        };
        let me = model.me();
        let rooms = model.voice_rooms();
        let room = me
            .room_here()
            .and_then(|own| rooms.iter().find(|room| room.id == own.id));
        let watched = model.stream_view().and_then(|view| {
            room?
                .streams
                .iter()
                .find(|stream| stream.owner == view.owner && stream.source == view.source)
                .map(|stream| (stream, view))
        });
        let parking = Parking {
            enter: Arc::new({
                let (overlays, hide) = (self.overlays.clone(), self.hide.clone());
                let (parked, pointer) = (Arc::clone(&self.parked), Arc::clone(&self.pointer));
                move || {
                    parked.store(true, Ordering::Release);
                    hide.cancel();
                    overlays.set(false);
                    pointer.hide(true);
                }
            }),
            leave: Arc::new({
                let (overlays, hide) = (self.overlays.clone(), self.hide.clone());
                let (parked, pointer) = (Arc::clone(&self.parked), Arc::clone(&self.pointer));
                move || {
                    parked.store(false, Ordering::Release);
                    overlays.set(true);
                    hide.restart();
                    pointer.hide(false);
                }
            }),
        };
        let stage = match (room, watched) {
            (Some(room), Some((stream, view))) => {
                let owner = room
                    .members
                    .iter()
                    .find(|member| member.user == stream.owner);
                picture(
                    &tokens,
                    &model,
                    stream,
                    owner,
                    &view,
                    (self.overlays.get(), Some(&parking), window),
                )
            }
            // Between two updates of the state there is nothing to draw.
            _ => Stack::new().id("stream-view").background(tokens.well.fill),
        };
        let (overlays, hide) = (self.overlays.clone(), self.hide.clone());
        let (parked, pointer) = (Arc::clone(&self.parked), Arc::clone(&self.pointer));
        let gone = Arc::clone(&self.pointer);
        stage
            .width(FILL)
            .height(FILL)
            .on_mouse_move(move |event: MouseEvent| {
                // A parked pointer brings nothing back until it leaves
                // its slot, and neither does one that did not move.
                if !pointer.moved_to((event.x, event.y)) || parked.load(Ordering::Acquire) {
                    return;
                }
                if !overlays.get_untracked() {
                    overlays.set(true);
                }
                hide.restart();
                pointer.hide(false);
            })
            // Over another window, or another screen, the pointer is not
            // this window's to hide.
            .on_mouse_leave(move || gone.hide(false))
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
        name = name.child(fixed(TextRole::Caption, tokens.text_muted, "you"));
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
    ));
    // The name and what the member does take what the picture leaves and
    // give way inside their own row: on a narrow tile the mark at the
    // right goes first, and only then the name ends in an ellipsis.
    let mut who = Row::new()
        .flex(1.0)
        .spacing(12.0)
        .align_items(Alignment::Center)
        .child(
            Column::new()
                .flex_shrink(1.0)
                .spacing(2.0)
                .child(name)
                .child(text(TextRole::Caption, status_color, status)),
        )
        .child(Spacer::new().flex(1.0));
    if let Some((glyph, color)) = mark {
        who = who.child(
            Row::new()
                .flex_shrink(1.0)
                .shrink_order(-1)
                .shrink_limit(ShrinkLimit::Drop)
                .child(icon(glyph, 16.0, color)),
        );
    }
    tile = tile.child(who);
    if speaking {
        tile.class("speaking")
    } else {
        tile
    }
}
