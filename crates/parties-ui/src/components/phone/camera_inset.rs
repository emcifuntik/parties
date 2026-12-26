//! The camera of the one who shares the watched screen: a small picture in a
//! corner of it. A finger drags it to another corner, and one that rests on
//! it puts it away.

use lurq::{
    app::{
        component::Component,
        ctx::Ctx,
        events::{DragEvent, LongPressEvent},
    },
    components::{Rect, Row, Stack, Video},
    core::Signal,
    layout::{Alignment, layout_kind::Justify},
    node::{Element, HitTestBehavior},
};

use super::{
    frame::{ICON, TARGET},
    rows::rests,
    stage::SHAPE,
};
use crate::{
    commands::Command,
    components::{
        control::{Said, dragged},
        icon::{Icon, icon},
        surface::FILL,
        tokens,
    },
    model::{Corner, InsetFrame, InsetMargins, StreamSource, UserId},
    msg,
    theme::tokens::RADIUS_CONTROL,
    view_model::ShellModel,
};

#[derive(Clone, PartialEq)]
pub(super) struct CameraInsetProps {
    pub(super) model: ShellModel,
    pub(super) owner: UserId,
    pub(super) corner: Corner,
    /// The picture it lies on, and how much of its width it takes.
    pub(super) area: (f32, f32),
    pub(super) share: f32,
    /// What it keeps to the edges at rest.
    pub(super) margins: InsetMargins,
}

impl CameraInsetProps {
    fn frame(&self) -> InsetFrame {
        // A finger has to get hold of it.
        let width = (self.area.0 * self.share).max(TARGET / SHAPE);
        InsetFrame {
            area: self.area,
            size: (width.round(), (width * SHAPE).round()),
            margins: self.margins,
        }
    }
}

pub(super) struct CameraInset {
    /// Where a finger holds it. It goes with the inset: one that is taken
    /// away in the middle of a drag comes back in its corner.
    held: Signal<Option<(f32, f32)>>,
}

impl Component for CameraInset {
    type Props = CameraInsetProps;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            held: ctx.signal(None),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let window = ctx.window();
        let props = ctx.props::<CameraInsetProps>().clone();
        let (frame, corner, model) = (props.frame(), props.corner, props.model);
        let rest = frame.rest(corner);
        let (x, y) = self.held.get().unwrap_or(rest);
        let (width, height) = frame.size;

        let picture: Element = match model.stream_surface(props.owner, StreamSource::Camera) {
            Some(live) => Video::new(live)
                .cover()
                .id("phone-camera-live")
                .size(FILL, FILL)
                .into(),
            None => Row::new()
                .size(FILL, FILL)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .child(icon(Icon::Camera, ICON, tokens.text_muted))
                .into(),
        };
        let to_corner = {
            let model = model.clone();
            move |to: Corner| {
                if to != corner {
                    model.dispatch(Command::MoveStreamCamera(to));
                }
            }
        };
        let (by_key, by_finger) = (to_corner.clone(), to_corner);
        let (moving, ending) = (self.held.clone(), self.held.clone());
        let put_away = rests(&model, &window, Command::SetStreamCameraShown(false));
        let small = dragged(&tokens, Stack::new(), move |right, down| {
            by_key(corner.beside((right, down)));
        })
        .id("phone-camera-inset")
        .class(corner.slug())
        .called(msg::control_stream_camera())
        .absolute(x, y, width, height)
        .rounded(RADIUS_CONTROL)
        .clip()
        .background(tokens.behind_video)
        // On a page that scrolls a finger would scroll it instead.
        .finger_drags(true)
        .on_drag_move(move |event: DragEvent| {
            // The render that made this handler may be a move behind.
            let from = moving.get_untracked().unwrap_or(rest);
            moving.set(Some(frame.moved(from, (event.delta_x, event.delta_y))));
        })
        .on_drag_end(move |_: DragEvent| {
            if let Some(at) = ending.get_untracked() {
                ending.set(None);
                by_finger(frame.nearest(at));
            }
        })
        .on_long_press(move |event: LongPressEvent| put_away(event))
        .child(picture)
        .child(
            Rect::new(FILL, FILL)
                .absolute(0.0, 0.0, FILL, FILL)
                .rounded(RADIUS_CONTROL)
                .border_inside(1.0, tokens.overlay_panel.border)
                .pointer_events_none(),
        );
        Stack::new()
            .size(FILL, FILL)
            // Around the small picture everything stays within reach.
            .hit_test(HitTestBehavior::ContentOnly)
            .child(small)
    }
}
