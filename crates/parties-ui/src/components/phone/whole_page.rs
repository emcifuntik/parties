//! How a page of the whole window is laid out: the way back, what it is about,
//! its panel, and the buttons at the lower edge, which stay over the keyboard.

use std::sync::{Mutex, PoisonError};

use lurq::{
    app::ctx::Ctx,
    components::{Column, Row, ScrollVertical, Stack},
    core::ElementRef,
    layout::{Alignment, text_style::TextAlign},
    node::{Element, padding::Padding},
};

use super::{
    buttons::{WIDE, icon_target},
    frame::{Frame, GAP, MARGIN},
    long_list::indicator,
    navigation::Navigation,
    panel::{panel, panels},
    whole::Whole,
};
use crate::{
    components::{control::Named, icon::Icon, surface::FILL},
    msg,
    theme::{TextRole, Tokens, typography::paragraph},
};

/// The widest a page gets in a window turned sideways.
const LOW_WIDTH: f32 = 480.0;
/// Space at the sides of the title and of the line under it.
const SIDE: f32 = 20.0;
/// Space inside the panel, and between two things in it.
const PADDING: f32 = 16.0;
pub(super) const SPACING: f32 = 12.0;
/// The least the content has over the foot in a window turned sideways: with
/// less the foot scrolls with it.
const LEAST_CONTENT: f32 = 200.0;
/// Height of a line in the foot.
const LINE: f32 = 18.0;

/// What stands on a page of the whole window.
pub(super) struct Page<'a> {
    pub(super) whole: Whole,
    pub(super) title: &'a str,
    /// Space over the title on a page without a way back.
    pub(super) over_title: f32,
    /// Under the title, unless it says all there is to say.
    pub(super) hint: &'a str,
    /// What is under them, as wide as the page.
    pub(super) content: Column,
    /// The line over the buttons, which goes while the keyboard is up.
    pub(super) line: Option<&'a str>,
    /// At the lower edge, each as high as a wide button.
    pub(super) foot: Vec<Element>,
}

/// The width a page has in `frame`.
pub(super) fn width(frame: &Frame) -> f32 {
    let room = frame.width - frame.left - frame.right;
    if frame.low { room.min(LOW_WIDTH) } else { room }
}

/// The one panel of a page, around `content`.
pub(super) fn one_panel(tokens: &Tokens, content: Column) -> Column {
    panels().child(framed(panel(tokens, inside(content))))
}

/// `content` with the space there is inside a panel.
pub(super) fn inside(content: Column) -> Column {
    content.width(FILL).padding(PADDING)
}

fn framed(panel: Stack) -> Stack {
    panel.id("phone-whole-panel")
}

/// Height of a foot of `buttons`.
pub(super) fn foot_height(frame: &Frame, buttons: usize, has_line: bool) -> f32 {
    let line = if has_line { LINE + GAP } else { 0.0 };
    GAP + line + buttons as f32 * (WIDE + GAP) - GAP + frame.under_foot()
}

impl Page<'_> {
    pub(super) fn show(self, tokens: &Tokens, frame: &Frame, navigation: &Navigation) -> Element {
        let line = self.line.filter(|_| !frame.keyboard_up);
        let foot_height = foot_height(frame, self.foot.len(), line.is_some());
        let has_head = self.whole.leads_back();
        let head_height = if has_head { frame.head() } else { 0.0 };
        let left_over = frame.height - frame.top - head_height - foot_height;
        let foot_scrolls = frame.low && left_over < LEAST_CONTENT;

        let mut foot = Column::new()
            .key("foot")
            .id("phone-whole-foot")
            .width(FILL)
            .spacing(GAP)
            .padding_custom(
                Padding::new()
                    .top(GAP)
                    .right(MARGIN)
                    .bottom(frame.under_foot())
                    .left(MARGIN),
            );
        if let Some(line) = line {
            foot = foot.child(
                paragraph(TextRole::Detail, tokens.text_muted, line)
                    .id("phone-whole-line")
                    .width(FILL)
                    .text_align(TextAlign::Center),
            );
        }
        for button in self.foot {
            foot = foot.child(button);
        }

        let over_title = if has_head { 0.0 } else { self.over_title };
        let title = paragraph(TextRole::Display, tokens.text, self.title)
            .id("phone-whole-title")
            .width(FILL);
        let mut words = Column::new()
            .width(FILL)
            .spacing(8.0)
            .padding_custom(
                Padding::new()
                    .top(over_title)
                    .right(SIDE)
                    .bottom(12.0)
                    .left(SIDE),
            )
            .child(title);
        if !self.hint.is_empty() {
            words = words.child(
                paragraph(TextRole::Body, tokens.text_secondary, self.hint)
                    .id("phone-whole-hint")
                    .width(FILL),
            );
        }
        let mut content = Column::new().width(FILL).child(words).child(self.content);
        let mut page = Column::new()
            .width(width(frame))
            .height(FILL)
            .padding_top(frame.top);
        if has_head {
            page = page.child(head(tokens, frame, navigation, self.whole));
        }
        let foot = if foot_scrolls {
            content = content.child(foot);
            None
        } else {
            Some(foot)
        };
        page = page.child(
            ScrollVertical::new(content)
                .key("scrolls")
                .id("phone-whole-scrolls")
                .scrollbar(indicator(tokens))
                .width(FILL)
                .flex(1.0),
        );
        if let Some(foot) = foot {
            page = page.child(foot);
        }
        Column::new()
            .size(FILL, FILL)
            .padding_left(frame.left)
            .padding_right(frame.right)
            .align_items(Alignment::Center)
            .child(page)
            .into()
    }
}

/// The way back, alone in its row.
fn head(tokens: &Tokens, frame: &Frame, navigation: &Navigation, whole: Whole) -> Row {
    let button = icon_target(tokens, (tokens.control, tokens.text), Icon::Previous)
        .id("phone-whole-back")
        .on_click(navigation.on_press(move |navigation| {
            // It may be another page by now, of a core that answered late.
            if Whole::of(navigation.model()) == Some(whole) {
                navigation.leave_whole(whole);
            }
        }));
    Row::new()
        .key("head")
        .width(FILL)
        .height(frame.head())
        .padding_horizontal(MARGIN)
        .align_items(Alignment::Center)
        .child(button.named(msg::common_back()))
}

/// Keeps the field that is written into in sight: the keyboard comes up over
/// it, and the window is turned.
#[derive(Default)]
pub(super) struct InSight(Mutex<Option<Frame>>);

impl InSight {
    /// Called by every render of the page, whose fields are `fields`.
    pub(super) fn follow(&self, ctx: &Ctx, frame: Frame, fields: &[&ElementRef]) {
        let before = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(frame);
        if before == Some(frame) {
            return;
        }
        for field in fields {
            if field.focused() {
                ctx.scroll_into_view(field);
            }
        }
    }
}
