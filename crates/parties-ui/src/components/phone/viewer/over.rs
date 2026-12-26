//! What lies over the picture of the viewer: who sent it, the steps to the
//! pictures beside it, how close it is, and the two cards in the middle.

use lurq::{
    app::{component::Component, ctx::Ctx, events::MouseEvent},
    components::{Button, Column, Row},
    core::{ElementRef, Signal},
    layout::{Alignment, layout_kind::Justify},
    node::{Element, HitTestBehavior, color::Color},
};

use super::page::is_closer;
use crate::{
    components::{
        avatar::{AvatarLook, avatar},
        control::{Named, Role, Said},
        icon::{Icon, icon},
        icon_button,
        phone::{
            buttons::able,
            frame::{GAP, ICON, TARGET},
            over_picture::{chip, over_button},
        },
        picture_viewing::progress_line,
        surface::{FILL, glass, surfaced},
        tokens,
    },
    model::{PictureStep, PictureViewer},
    msg,
    theme::{
        Glass, Surface, TextRole, Tokens,
        tokens::{RADIUS_BLOCK, RADIUS_CONTROL},
        typography::{excerpt, figures, fixed, paragraph, text},
    },
    view_model::ShellModel,
};

const AVATAR: f32 = 28.0;
/// The two steps lie on one surface, and a finger does not hover.
const NO_HOVER: Color = Color::new(0, 0, 0, 0);
/// Between the picture of who sent it and the edges of its chip.
const BESIDE_AVATAR: f32 = 8.0;
const AFTER_NAME: f32 = 14.0;
/// Between the count and the buttons at its sides.
const BESIDE_COUNT: f32 = 4.0;
const LOADING: f32 = 200.0;
const PROBLEM: f32 = 340.0;
/// How close the button brings the picture.
const TWICE: f32 = 2.0;

/// Who sent the picture, and when.
pub(super) fn sent_by(tokens: &Tokens, viewer: &PictureViewer) -> Row {
    let when = msg::phone_picture_when(&viewer.day, &viewer.time);
    let words = Column::new()
        .flex_shrink(1.0)
        .min_width(0.0)
        .child(excerpt(TextRole::Control, tokens.text, &viewer.author))
        .child(excerpt(TextRole::Micro, tokens.text_secondary, &when).id("phone-viewer-when"));
    chip(tokens, TARGET, 0.0, GAP)
        .id("phone-viewer-from")
        .max_width(FILL)
        .flex_shrink(1.0)
        .padding_left(BESIDE_AVATAR)
        .padding_right(AFTER_NAME)
        .child(avatar(tokens, &viewer.avatar, AvatarLook::plain(AVATAR)))
        .child(words)
}

/// The way to the picture before, which of how many this is, and the way to
/// the next one. `spots` is where the keyboard finds the two.
pub(super) fn steps(
    tokens: &Tokens,
    model: &ShellModel,
    viewer: &PictureViewer,
    (before, after): (&ElementRef, &ElementRef),
    go: impl Fn(PictureStep) + Clone + Send + Sync + 'static,
) -> Row {
    let button = |glyph, id: &str, spot: &ElementRef, way: PictureStep| -> Button {
        let (go, model) = (go.clone(), model.clone());
        let button = icon_button(
            tokens,
            glyph,
            ICON,
            tokens.text,
            (TARGET, TARGET),
            RADIUS_CONTROL,
            NO_HOVER,
        );
        let button = button.id(id).ref_element(spot.clone());
        able(button, viewer.can_step(way), move |event: MouseEvent| {
            event.stop_propagation();
            model.pressed(&event);
            model.let_go(&event);
            go(way);
        })
    };
    let previous = button(
        Icon::Previous,
        "phone-viewer-previous",
        before,
        PictureStep::Previous,
    );
    let next = button(Icon::Next, "phone-viewer-next", after, PictureStep::Next);
    let count = msg::picture_count(viewer.place + 1, viewer.count);
    let count = figures(fixed(TextRole::Control, tokens.text, &count));
    chip(tokens, TARGET, 0.0, BESIDE_COUNT)
        .id("phone-viewer-steps")
        .child(previous.named(msg::control_previous_picture()))
        .child(count.id("phone-viewer-count"))
        .child(next.named(msg::control_next_picture()))
}

/// Brings the picture closer and back, for who does it with one finger. It is
/// a component of its own: two fingers change the sign on it and nothing else
/// of what lies there.
pub(super) struct ZoomButton;

#[derive(Clone)]
pub(super) struct ZoomButtonProps {
    pub(super) model: ShellModel,
    pub(super) zoom: Signal<f32>,
    /// There is a picture to bring closer.
    pub(super) is_able: bool,
    pub(super) spot: ElementRef,
}

/// It is told of another picture by another signal, which cannot be compared.
impl PartialEq for ZoomButtonProps {
    fn eq(&self, _: &Self) -> bool {
        false
    }
}

impl Component for ZoomButton {
    type Props = ZoomButtonProps;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let ZoomButtonProps {
            model,
            zoom,
            is_able,
            spot,
        } = ctx.props::<ZoomButtonProps>().clone();
        let (glyph, name) = if is_closer(zoom.get()) {
            (Icon::ZoomOut, msg::control_zoom_out())
        } else {
            (Icon::ZoomIn, msg::control_zoom_in())
        };
        let button = over_button(&tokens, tokens.text, glyph)
            .id("phone-viewer-zoom")
            .ref_element(spot);
        let button = able(button, is_able, move |event: MouseEvent| {
            event.stop_propagation();
            model.pressed(&event);
            model.let_go(&event);
            let is_closer = is_closer(zoom.get_untracked());
            zoom.set(if is_closer { 1.0 } else { TWICE });
        });
        button.named(name)
    }
}

/// Says how far a picture is that is on its way.
pub(super) fn loading(tokens: &Tokens, percent: u8) -> Column {
    let percent = percent.min(100);
    let done = msg::common_percent(percent);
    let words = Row::new()
        .width(FILL)
        .justify(Justify::SpaceBetween)
        .align_items(Alignment::Center)
        .child(text(TextRole::Control, tokens.text, msg::picture_loading()))
        .child(
            figures(fixed(TextRole::Control, tokens.text_secondary, &done))
                .id("phone-viewer-percent"),
        );
    let card = Column::new().id("phone-viewer-loading").width(LOADING);
    let surface = Surface {
        radius: RADIUS_BLOCK,
        ..tokens.overlay_chip
    };
    surfaced!(card, surface)
        .role(Role::Status)
        .called(&[msg::picture_loading(), &done].join(" "))
        .padding(12.0)
        .spacing(10.0)
        .child(words)
        .child(progress_line(tokens, percent))
}

/// Says why the picture is not there, over the button that helps. `room` is
/// the width there is.
pub(super) fn problem(
    tokens: &Tokens,
    (head, reason): (&str, &str),
    room: f32,
    way_on: Button,
) -> Column {
    let words = Column::new()
        .flex(1.0)
        .spacing(2.0)
        .child(paragraph(TextRole::Title, tokens.text, head))
        .child(paragraph(TextRole::Detail, tokens.text_secondary, reason));
    let said = Row::new()
        .width(FILL)
        .pointer_events_none()
        .spacing(14.0)
        .align_items(Alignment::Start)
        .child(icon(Icon::Warning, ICON, tokens.danger_icon))
        .child(words);
    // A finger beside the button is the picture's: it closes the viewer and
    // turns its pages from here too.
    let through = HitTestBehavior::ContentOnly;
    let card = Column::new()
        .width(FILL)
        .hit_test(through)
        .padding(20.0)
        .spacing(16.0)
        .child(said)
        .child(way_on);
    let ground = Glass {
        radius: RADIUS_BLOCK,
        ..tokens.menu.opaque()
    };
    let card = glass(&ground, card)
        .id("phone-viewer-problem")
        .width(FILL)
        .hit_test(through)
        .role(Role::Alert)
        .called(&[head, reason].join(". "));
    // Glass is as high as the place it is put in, and this place is as high as
    // what is on it.
    Column::new()
        .width(PROBLEM.min(room))
        .hit_test(through)
        .child(card)
}
