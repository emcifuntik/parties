//! The text of a message, with its addresses as links.
//!
//! A text without an address is a [`paragraph`], as it always was. One with
//! an address is the same text in the same role, laid out by the toolkit's
//! styled text: it wraps, is selected and is copied as one text, and each
//! link in it is an element of its own, with the pointer of a link, a place
//! for the keyboard and a look of its own under both.
//!
//! The toolkit gives such a text to its `RichTextEditor`, and hands out the
//! element itself where a theme draws the editor in its own way
//! ([`RichTextEditorView::content`]). That is what [`linked`] takes: the
//! element, with nothing of an editor around it. The text goes in as text
//! with the ranges of its links and is not read as Markdown: what a member
//! wrote with `*` and `_` stays as written.
//!
//! A text is looked through when the list of messages is built, and the
//! element with the links is built when the message or the colours change:
//! neither in a frame.

use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use lurq::{
    app::{
        component::Component,
        ctx::Ctx,
        events::{MouseButton, MouseEvent},
        theme::{
            MarkdownFocusRing, MarkdownInlineStyle, MarkdownLinkState, MarkdownTextStyle, Theme,
        },
    },
    components::{
        Column, MarkdownLinkPresentation, ParagraphStyles, RichText, SpanStyle, StyledSpan,
        TextInputController,
    },
    core::Signal,
    layout::text_style::TextUnderline,
    node::{Element, border::BorderRadius, color::Color},
    ui::{RichTextController, RichTextEditor, RichTextEditorView},
};
use parties_proto::links::links;

use super::{
    channel_list::{MENU_ROW, menu_row},
    icon::Icon,
    surface::FILL,
    tokens,
};
use crate::{
    commands::Command,
    model::{Message, MessageId},
    msg,
    theme::{TextRole, Tokens, motion::FOCUS_RING, typography::paragraph},
    view_model::ShellModel,
};

/// A second press this soon after the first is the other half of a double
/// click: it selects a word and does not open the link again.
const DOUBLE_CLICK: Duration = Duration::from_millis(500);
/// The corners of the ring round a link that has the keyboard.
const LINK_RADIUS: f32 = 3.0;
/// The line under a link that is neither under the pointer nor has the
/// keyboard: there, so that nothing is laid out anew when it shows.
const HIDDEN: Color = Color::new(0, 0, 0, 0);

/// The text of `entry`, and whether it holds links, which are places for
/// the keyboard.
pub(crate) fn message_text(
    tokens: &Tokens,
    model: &ShellModel,
    entry: &Message,
) -> (Element, bool) {
    let found = links(&entry.text);
    if found.is_empty() {
        let plain = paragraph(TextRole::Body, tokens.text_body, &entry.text)
            .id(text_id(entry.id))
            .selectable(true)
            .selection_color(tokens.accent_line)
            .width(FILL);
        return (plain.into(), false);
    }
    let linked = Element::component_keyed::<LinkedText>(
        text_id(entry.id),
        LinkedProps {
            model: model.clone(),
            message: entry.id,
            text: entry.text.clone(),
            links: found,
        },
    );
    (linked, true)
}

fn text_id(message: MessageId) -> String {
    format!("message-text-{}", message.0)
}

/// Adds what the menu of `message` offers for the link it was opened on to
/// its rows, and to their height what that takes.
pub(crate) fn link_rows(
    tokens: &Tokens,
    model: &ShellModel,
    message: MessageId,
    (rows, height): (Column, &mut f32),
) -> Column {
    let Some(address) = model.menu_link(message) else {
        return rows;
    };
    *height += MENU_ROW * 2.0;
    rows.child(menu_row(
        tokens,
        model,
        (
            "message-menu-copy-link",
            Icon::Link,
            msg::message_menu_copy_link(),
        ),
        Command::CopyLink(address.clone()),
        false,
    ))
    .child(menu_row(
        tokens,
        model,
        (
            "message-menu-open-link",
            Icon::Globe,
            msg::message_menu_open_link(),
        ),
        Command::OpenLink(address),
        false,
    ))
}

#[derive(Clone, PartialEq)]
struct LinkedProps {
    model: ShellModel,
    message: MessageId,
    text: String,
    /// The bytes of its links ([`links`]).
    links: Vec<Range<usize>>,
}

/// A text with links.
struct LinkedText {
    /// Where the letters of the text are.
    letters: RichTextController,
    /// The link that was opened last, and when.
    opened: Arc<Mutex<Option<(String, Instant)>>>,
}

impl Component for LinkedText {
    type Props = LinkedProps;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            letters: RichTextController::new(),
            opened: Arc::default(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let props = ctx.props::<LinkedProps>().clone();
        let (model, opened) = (props.model.clone(), Arc::clone(&self.opened));
        linked(&tokens, &props, &self.letters, move |address| {
            let mut opened = opened.lock().unwrap_or_else(PoisonError::into_inner);
            let again = opened
                .as_ref()
                .is_some_and(|(last, at)| last == address && at.elapsed() < DOUBLE_CLICK);
            if !again {
                *opened = Some((address.to_owned(), Instant::now()));
                model.follow_link(address);
            }
        })
    }
}

/// The text of `props` with its links, which `follow` is told of.
fn linked(
    tokens: &Tokens,
    props: &LinkedProps,
    letters: &RichTextController,
    follow: impl Fn(&str) + Send + Sync + 'static,
) -> Element {
    let spans = props
        .links
        .iter()
        .map(|link| {
            let address = &props.text[link.clone()];
            StyledSpan::new(link.clone(), SpanStyle::new().link(address))
        })
        .collect();
    let text = RichText::new(props.text.as_str(), spans, Vec::new());
    let look = link_look(tokens);
    // A theme of its own, for this one drawing: it says how the editor is
    // drawn, and has no looks for it (a room around the text, a frame).
    let theme = Theme::bare();
    let (inks, shown, input) = (*tokens, props.clone(), letters.input());
    theme.set_renderer::<RichTextEditor>(Arc::new(move |view| {
        only_text(&inks, &shown, &input, &view)
    }));
    RichTextEditor::controlled(text, |_| {})
        .read_only(true)
        .toolbar(false)
        .footer(false)
        .rows(1, usize::MAX)
        .controller(letters)
        .link_presentation(move |_| look.clone())
        .on_link_click(follow)
        .build(&theme)
}

/// The text of an editor, and nothing of the editor: in the role of a
/// message, as high as its rows, to be read and selected.
fn only_text(
    tokens: &Tokens,
    props: &LinkedProps,
    letters: &TextInputController,
    view: &RichTextEditorView,
) -> Element {
    let mut style = TextRole::Body.style();
    style.color = tokens.text_body;
    let (model, message) = (props.model.clone(), props.message);
    let letters = letters.clone();
    let (text, links) = (props.text.clone(), props.links.clone());
    view.content()
        // The lines of a message are lines, with no room between them.
        .paragraphs(Signal::new(Vec::new()), ParagraphStyles::new())
        .document(true)
        // What is copied is the text.
        .rich_clipboard(false)
        .text_style(style)
        .selection_color(tokens.accent_line)
        .id(text_id(props.message))
        .width(FILL)
        .on_mouse_down(move |event: MouseEvent| {
            if event.button == MouseButton::Right {
                let at = letter_at(&letters, &text, (event.x, event.y));
                let link = at.and_then(|at| links.iter().find(|link| link.contains(&at)));
                model.press_on_link(message, link.map(|link| text[link.clone()].to_owned()));
            }
        })
        .into()
}

/// A link: in the tint of the accent, with a line under it while the
/// pointer or the keyboard is on it.
fn link_look(tokens: &Tokens) -> MarkdownLinkPresentation {
    let color = tokens.accent_text;
    let text = MarkdownTextStyle {
        color: Some(color.into()),
        underline: Some(TextUnderline::new().color(HIDDEN)),
        ..MarkdownTextStyle::default()
    };
    let lit = MarkdownLinkState::new().underline_color(color);
    let ring = MarkdownFocusRing {
        radius: LINK_RADIUS,
        ..MarkdownFocusRing::new(FOCUS_RING.0, tokens.focus_ring)
    };
    MarkdownLinkPresentation::link()
        .style(MarkdownInlineStyle { text })
        .hovered(lit.clone())
        .focused(lit)
        .focus_ring(Some(ring))
        .radius(BorderRadius::all(LINK_RADIUS))
}

/// The letter of `text` at a point of the window, by its byte: `None`
/// beside the text.
fn letter_at(letters: &TextInputController, text: &str, (x, y): (f32, f32)) -> Option<usize> {
    let (left, top, width, _) = letters.element_ref().rect();
    let (x, y) = (x - left, y - top);
    let style = TextRole::Body.style();
    let half_row = style.font_size * style.line_height / 2.0;
    // The caret before a letter: how far along its row, and the middle of
    // the row. The caret is not as high as the row is.
    let caret = |at: usize| {
        let point = letters.caret_point(at).ok()?;
        Some((point.x, point.y + point.height / 2.0))
    };
    let on_row = |middle: f32| (middle - half_row..middle + half_row).contains(&y);
    let mut bounds: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
    bounds.push(text.len());
    // The rows go down with the text: those above the point are left out,
    // but for the last letter of them, whose end is on the row.
    let above =
        bounds.partition_point(|at| caret(*at).is_some_and(|(_, middle)| middle + half_row <= y));
    for pair in bounds[above.saturating_sub(1)..].windows(2) {
        let ((begin, row), (end, next)) = (caret(pair[0])?, caret(pair[1])?);
        if row - half_row > y {
            break;
        }
        let hit = if row == next {
            // The end is on the left in a word that is read from the right.
            on_row(row) && (begin.min(end)..begin.max(end)).contains(&x)
        } else {
            // The row ends within or behind this letter.
            (on_row(row) && (begin..width).contains(&x))
                || (on_row(next) && (0.0..end).contains(&x))
        };
        if hit {
            return Some(pair[0]);
        }
    }
    None
}
