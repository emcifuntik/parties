//! What comes up from the lower edge: one sheet at a time, over the page,
//! the strip and the tabs.
//!
//! A sheet is open while the state it shows is there, and for no other
//! reason. The toolkit puts one away by itself (a tap beside it, a finger
//! that drags it down); that sends the way out of its layer, so the state
//! follows.

use std::sync::{Mutex, PoisonError};

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Column, Sheet, SheetDetent, SheetNode, SheetProps, SheetStyle},
    core::Signal,
    node::Element,
};

use super::{
    buttons::wide_button,
    frame::{Frame, GAP},
};
use crate::{
    commands::Command,
    components::{surface::FILL, tokens},
    model::{Confirm, Dialog, Layer, Prompt},
    msg,
    theme::{Animated, Enter, Exit, TextRole, Tokens, tokens::RADIUS_SHEET, typography::paragraph},
    view_model::ShellModel,
};

const MAX_WIDTH: f32 = 560.0;
/// Space above the content of a sheet, and between its parts and at its
/// sides.
const TOP: f32 = 24.0;
const SPACE: f32 = 16.0;
/// The mark that says a sheet can be dragged: its size, and its distance
/// from the upper edge.
const GRABBER: (f32, f32) = (40.0, 4.0);
const GRABBER_TOP: f32 = 8.0;

pub(super) struct Sheets {
    /// What the toolkit opens and closes the sheet by.
    open: Signal<bool>,
    /// The question asked now, and the last one: the sheet still shows it
    /// on its way out.
    asked: Mutex<Asked>,
}

#[derive(Default)]
struct Asked {
    now: Option<Confirm>,
    last: Option<Confirm>,
    /// Whether the last question came by a key.
    by_key: bool,
}

impl Component for Sheets {
    type Props = ShellModel;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            open: Signal::new(false),
            asked: Mutex::default(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let frame = Frame::of(ctx);
        let question = match model.prompt() {
            Some(Prompt::Confirm(question)) => Some(question),
            _ => None,
        };
        // With less motion the toolkit's own way out would be none: it takes
        // the sheet away at once. One that is no longer mounted leaves as
        // every layer does, by its exit.
        if tokens.motion.is_reduced() && question.is_none() {
            self.follow(None, false);
            return Element::new();
        }
        let (last, by_key) = self.follow(question, model.pressed_by_key());
        let content = last.map_or_else(Element::new, |confirm| {
            asks(&tokens, &frame, &model, &confirm).into()
        });
        let motion = tokens.motion;
        let props = SheetProps::new(self.open.clone())
            .detents([SheetDetent::Content])
            .style(style(&tokens))
            .dress(move |part, column| match part {
                SheetNode::Backdrop | SheetNode::Panel => column
                    .entering(motion, Enter::Sheet)
                    .leaving(motion, Exit::Sheet),
                SheetNode::Grabber => column,
            })
            // The toolkit rings what it gives the focus to, also after a
            // press of the mouse: only a key asks for that.
            .takes_focus(by_key)
            // Escape is the shell's: it leaves one layer and not two.
            .dismiss_on_escape(false)
            .on_dismiss(move || {
                model.leave(&model.snapshot(), Layer::Dialog(Dialog::Prompt));
            });
        Sheet::mount(ctx, props, content)
    }
}

impl Sheets {
    /// Opens the sheet when `question` came and closes it when it went; the
    /// question to draw, and whether it came by a key as `by_key` says now.
    /// Between the two the signal is the toolkit's.
    fn follow(&self, question: Option<Confirm>, by_key: bool) -> (Option<Confirm>, bool) {
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        if asked.now != question {
            self.open.set(question.is_some());
            if question.is_some() {
                asked.last.clone_from(&question);
                asked.by_key = by_key;
            }
            asked.now = question;
        }
        (asked.last.clone(), asked.by_key)
    }
}

fn style(tokens: &Tokens) -> SheetStyle {
    SheetStyle {
        background: tokens.menu.opaque().fill_bottom,
        glass: None,
        corner_radius: RADIUS_SHEET,
        backdrop: tokens.scrim,
        dim: 1.0,
        grabber: true,
        grabber_color: tokens.text_muted,
        grabber_width: GRABBER.0,
        grabber_height: GRABBER.1,
        grabber_top: GRABBER_TOP,
        max_width: MAX_WIDTH,
        duration: tokens.motion.carried(),
        ..SheetStyle::default()
    }
}

/// A question before something that cannot be taken back.
fn asks(tokens: &Tokens, frame: &Frame, model: &ShellModel, confirm: &Confirm) -> Column {
    let accept = (tokens.control_danger, tokens.danger_label);
    let cancel = (tokens.control, tokens.text);
    let buttons = Column::new()
        .width(FILL)
        .spacing(GAP)
        .child(
            wide_button(tokens, accept, &confirm.accept)
                .id("phone-question-accept")
                .on_click(model.command(Command::AcceptPrompt)),
        )
        .child(
            wide_button(tokens, cancel, msg::common_cancel())
                .id("phone-question-cancel")
                // The first stop, though it is the last button: Enter must not
                // be what takes something away.
                .tab_index(1)
                .on_click(model.command(Command::CancelPrompt)),
        );
    Column::new()
        .id("phone-question")
        .width(FILL)
        .padding_top(TOP)
        .padding_horizontal(SPACE)
        // The toolkit keeps every sheet clear of the lower edge itself.
        .padding_bottom((SPACE - frame.bottom).max(0.0))
        .spacing(SPACE)
        .child(
            paragraph(TextRole::HeadingLarge, tokens.text, &confirm.title)
                .id("phone-question-title")
                .width(FILL),
        )
        .child(
            paragraph(TextRole::Body, tokens.text_secondary, &confirm.body)
                .id("phone-question-body")
                .width(FILL),
        )
        .child(buttons)
}
