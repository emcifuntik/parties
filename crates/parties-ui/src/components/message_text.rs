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
//!
//! What it costs (on one machine, optimized, 100 messages of 4000 characters
//! with [`MAX_LINKS`] addresses each, against the same without one): a pass
//! of the window 4 to 5 ms instead of 0.5 ms, and 105 to 137 ms instead of
//! 8 ms when the colours change. With 64 links in each it was 6 ms and
//! 275 ms. What the bound does not take away is the price of the styled text
//! itself, which goes with its length.
//!
//! [`MAX_LINKS`]: parties_proto::links::MAX_LINKS

use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use lurq::{
    app::{
        App,
        component::Component,
        ctx::Ctx,
        events::{KeyboardEvent, MouseButton, MouseEvent},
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
    control::is_menu_key,
    icon::Icon,
    link_focus::{Around, LinkFocus},
    link_place::Letters,
    surface::FILL,
    tokens,
};
use crate::{
    commands::Command,
    model::{Message, MessageId},
    msg,
    theme::{TextRole, Tokens, motion::animated::FOCUS_RING, typography::paragraph},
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
    // The two ways to draw a text do not agree on the rows of line breaks at
    // its end, which only another client leaves there.
    let text = entry.text.trim_end_matches(['\n', '\r']);
    let found = links(text);
    if found.is_empty() {
        let plain = paragraph(TextRole::Body, tokens.text_body, text)
            .id(text_id(entry.id))
            .selectable(true)
            .selection_color(tokens.accent_line)
            .width(FILL);
        return (plain.into(), false);
    }
    model.list_is_built();
    let linked = Element::component_keyed::<LinkedText>(
        text_id(entry.id),
        LinkedProps {
            model: model.clone(),
            message: entry.id,
            text: text.to_owned(),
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
    /// Which of the links has the keyboard.
    focus: Arc<Mutex<LinkFocus>>,
    /// The text it was drawn with last.
    drawn: Mutex<String>,
    /// The link that was opened last, and when.
    opened: Arc<Mutex<Option<(String, Instant)>>>,
}

impl Component for LinkedText {
    type Props = LinkedProps;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            letters: RichTextController::new(),
            focus: Arc::default(),
            drawn: Mutex::default(),
            opened: Arc::default(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let props = ctx.props::<LinkedProps>().clone();
        let mut drawn = lock(&self.drawn);
        if *drawn != props.text {
            drawn.clone_from(&props.text);
            lock(&self.focus).forget();
        }
        let place = Place {
            props: props.clone(),
            letters: self.letters.input(),
            focus: Arc::clone(&self.focus),
            app: ctx.app_ref().clone(),
        };
        let (model, opened) = (props.model, Arc::clone(&self.opened));
        linked(&tokens, place, &self.letters, move |address| {
            let mut opened = lock(&opened);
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

fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A text with links in the window: what says which of them a press or a key
/// is about.
#[derive(Clone)]
struct Place {
    props: LinkedProps,
    letters: TextInputController,
    focus: Arc<Mutex<LinkFocus>>,
    /// Measures letters.
    app: App,
}

impl Place {
    /// The link at a point of the window.
    fn link_at(&self, (x, y): (f32, f32)) -> Option<usize> {
        let style = TextRole::Body.style();
        let (left, top, _, _) = self.letters.element_ref().rect();
        let letters = Letters {
            text: &self.props.text,
            links: &self.props.links,
            half_row: style.font_size * style.line_height / 2.0,
            caret: &|at| {
                let point = self.letters.caret_point(at).ok()?;
                Some((point.x, point.y + point.height / 2.0))
            },
            width: &|piece| self.app.measure_text(piece, &style).width,
        };
        letters.link_at((x - left, y - top))
    }

    /// Says to the menu that is about to open which link it is about.
    fn menu_about(&self, link: Option<usize>) {
        let LinkedProps {
            model,
            message,
            text,
            links,
        } = &self.props;
        let link = link.and_then(|link| links.get(link));
        model.press_on_link(*message, link.map(|link| text[link.clone()].to_owned()));
    }

    fn pressed(&self, event: &MouseEvent) {
        match event.button {
            MouseButton::Right => self.menu_about(self.link_at((event.x, event.y))),
            MouseButton::Left => lock(&self.focus).forget(),
            _ => {}
        }
    }

    fn key_down(&self, event: &KeyboardEvent) {
        let LinkedProps { model, links, .. } = &self.props;
        let around = Around {
            links: links.len(),
            in_menu: model.menu_of_link_is_open(self.props.message),
            list: model.list_built(),
        };
        let link = lock(&self.focus).key_down(event, around);
        if is_menu_key(event) && event.focus_within {
            self.menu_about(link);
        }
    }

    /// The keyboard comes to one of the links from outside the text.
    fn came(&self) {
        let model = &self.props.model;
        lock(&self.focus).came(model.pressed_by_key(), model.list_built());
    }
}

/// The text of `place` with its links, which `follow` is told of.
fn linked(
    tokens: &Tokens,
    place: Place,
    letters: &RichTextController,
    follow: impl Fn(&str) + Send + Sync + 'static,
) -> Element {
    let props = &place.props;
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
    let inks = *tokens;
    theme.set_renderer::<RichTextEditor>(Arc::new(move |view| only_text(&inks, &place, &view)));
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
fn only_text(tokens: &Tokens, place: &Place, view: &RichTextEditorView) -> Element {
    let mut style = TextRole::Body.style();
    style.color = tokens.text_body;
    let (pressed, down, came) = (place.clone(), place.clone(), place.clone());
    let (up, went) = (Arc::clone(&place.focus), Arc::clone(&place.focus));
    view.content()
        // The lines of a message are lines, with no room between them.
        .paragraphs(Signal::new(Vec::new()), ParagraphStyles::new())
        .document(true)
        // What is copied is the text.
        .rich_clipboard(false)
        .text_style(style)
        .selection_color(tokens.accent_line)
        .id(text_id(place.props.message))
        .width(FILL)
        .on_mouse_down(move |event: MouseEvent| pressed.pressed(&event))
        // Before the message, which opens its menu on the menu key.
        .keys_first(true)
        .on_key_down(move |event: KeyboardEvent| down.key_down(&event))
        .on_key_up(move |_: KeyboardEvent| lock(&up).key_up())
        .on_focus(move || came.came())
        .on_blur(move || lock(&went).went())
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
