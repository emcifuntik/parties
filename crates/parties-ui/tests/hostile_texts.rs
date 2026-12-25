//! No text ends the client, whatever is in it: what a member writes, what a
//! server says, what is on the clipboard.
//!
//! The toolkit gives every text to cosmic-text, of which this workspace
//! builds a corrected copy (`vendor/cosmic-text`, why: the root
//! `Cargo.toml`). These tests are what the copy is held to, and the next
//! release of cosmic-text before the copy goes.

mod common;

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
    time::Instant,
};

use common::Harness;
use lurq::{
    app::{
        App, ClipboardReader, Tree,
        component::Component,
        ctx::Ctx,
        events::{ClipboardContent, ImeEvent, MouseButton},
    },
    components::{Column, Text, TextOverflow},
    core::Signal,
    layout::{quad::RichTextSpan, text_style::TextStyle},
    node::{Element, color::Color},
};
use parties_proto::limits::MAX_MESSAGE_CHARS_CEILING;
use parties_ui::{
    fixtures::{self, Pictures},
    model::{
        Attachment, ChatItem, FileKind, Member, Message, ReplyReference, ShellState, Transfer,
        Upload,
    },
    theme::{
        self, TextRole,
        typography::{paragraph, text, text_area},
    },
};

/// How many texts [`no_random_text_ends_the_client`] tries.
const TEXTS: u64 = 200;

const INK: Color = Color::new(0, 0, 0, 255);

/// The characters that end a paragraph by the rules of the directions
/// (class B) and are no line break of the toolkit, each with the space of
/// as many bytes that it is drawn as.
const SEPARATORS: [(&str, &str); 5] = [
    ("\u{1c}", " "),
    ("\u{1d}", " "),
    ("\u{1e}", " "),
    ("\u{85}", "\u{a0}"),
    ("\u{2029}", "\u{2005}"),
];

/// A separator between a part of one direction and one of the other, both
/// ways round, and the line breaks in their place.
fn turning_texts() -> Vec<String> {
    let breaks = ["\n", "\r", "\r\n", "\u{2028}", "\u{b}", "\u{c}"];
    let separators = SEPARATORS.into_iter().map(|(separator, _)| separator);
    separators
        .chain(breaks)
        .flat_map(|between| {
            [
                format!("\u{5d0}{between}abc"),
                format!("abc{between}\u{5d0}"),
            ]
        })
        .collect()
}

/// `words` at the deepest level of embedding there is.
fn deepest(words: &str) -> String {
    let mut text: String = "\u{202b}\u{202a}".repeat(62);
    text.push('\u{202b}');
    text + words
}

fn first_message(state: &mut ShellState) -> &mut Message {
    let messages = state.chat.items.iter_mut();
    let mut messages = messages.filter_map(|item| match item {
        ChatItem::Message(message) => Some(message),
        _ => None,
    });
    messages.next().expect("the chat has a message")
}

fn first_member(state: &mut ShellState) -> &mut Member {
    let groups = state.members.groups.iter_mut();
    let mut members = groups.flat_map(|group| &mut group.members);
    members.next().expect("the party has a member")
}

/// The chat with `words` in each place that shows a text of somebody else.
fn chat_of(words: &str) -> ShellState {
    let mut state = fixtures::glass_shell(&Pictures::none());
    state.chat.topic = words.to_owned();
    let member = first_member(&mut state);
    member.name = words.to_owned();
    member.status = words.to_owned();
    state.chat.uploads = vec![Upload::named(78, words, words, Transfer::Idle)];
    let message = first_message(&mut state);
    message.text = words.to_owned();
    message.author = words.to_owned();
    message.reply_to = Some(ReplyReference {
        message: None,
        author: words.to_owned(),
        avatar: message.avatar.clone(),
        excerpt: words.to_owned(),
    });
    message.attachments = vec![Attachment::File {
        id: 77,
        name: words.to_owned(),
        size: words.to_owned(),
        download: Transfer::Idle,
        kind: FileKind::of(words, ""),
        can_show: false,
    }];
    state
}

struct Pasted(String);

impl ClipboardReader for Pasted {
    fn read_text(&self) -> Option<String> {
        Some(self.0.clone())
    }

    fn read(&self) -> Option<ClipboardContent> {
        Some(ClipboardContent::text(self.0.clone()))
    }
}

/// Ctrl and `letter`, or Cmd where that is the key.
fn shortcut(tree: &mut Tree, letter: &str) {
    let apple = cfg!(target_os = "macos");
    let (key, code) = (letter.to_owned(), format!("Key{}", letter.to_uppercase()));
    tree.key_down_with_meta(key.clone(), code.clone(), false, !apple, false, apple);
    tree.key_up_with_meta(key, code, false, !apple, false, apple);
}

#[test]
fn a_separator_between_two_directions_shows_wherever_somebody_else_writes() {
    for words in turning_texts() {
        let mut shell = Harness::with(chat_of(&words));
        let mut state = shell.model.snapshot();
        let message = format!("message-text-{}", first_message(&mut state).id.0);
        let member = format!("member-{}", first_member(&mut state).user.0);
        for place in [message.as_str(), "chat-topic", "attachment-77"] {
            let (.., width, height) = shell.bounds(place);
            assert!(width > 0.0 && height > 0.0, "{words:?} in {place}");
        }
        assert_eq!(shell.text(&message), words);
        assert_eq!(shell.text("chat-topic"), words);
        assert!(shell.exists(&member), "{words:?}");
        let drawn = common::audit::nodes(&shell.tree);
        let times = drawn
            .iter()
            .filter(|node| node.text.as_deref() == Some(&words));
        let times = times.count();
        assert!(times >= 8, "{words:?} is drawn {times} times");
    }
}

/// Letters of Hangul that Unicode does not join to a syllable, side by side:
/// an old vowel behind a consonant, and a vowel behind a syllable. What asks
/// the fonts for the syllable took them for a pair, and made a character of
/// them that is none.
#[test]
fn letters_of_hangul_that_make_no_syllable_show() {
    for words in [
        "\u{1112}\u{119e}",
        "\u{1112}\u{119e}\u{11ab}\u{ae00}",
        "\u{1110}\u{11a7}",
        "\u{ac00}\u{1161}",
        "\u{ac01}\u{11a8}",
        "\u{a960}\u{d7b0}\u{d7cb}",
    ] {
        let mut shell = Harness::with(chat_of(words));
        let mut state = shell.model.snapshot();
        let message = format!("message-text-{}", first_message(&mut state).id.0);
        let (.., width, height) = shell.bounds(&message);
        assert!(width > 0.0 && height > 0.0, "{words:?}");
        assert_eq!(shell.text(&message), words);
    }
}

#[test]
fn a_separator_typed_or_pasted_into_the_composer_stays_in_the_draft() {
    for words in turning_texts() {
        let empty = || {
            let mut shell = Harness::new();
            shell.model.draft_signal().set(String::new());
            shell.pass();
            shell
        };
        let mut shell = empty();
        shell.tree.ime(ImeEvent::Commit(words.clone()));
        shell.pass();
        assert_eq!(shell.model.snapshot().draft, words, "typed");

        let mut shell = empty();
        let clipboard: Arc<dyn ClipboardReader> = Arc::new(Pasted(words.clone()));
        shell.tree.set_clipboard_reader(Some(clipboard));
        shortcut(&mut shell.tree, "v");
        shell.pass();
        assert_eq!(shell.model.snapshot().draft, words, "pasted");
        for key in ["ArrowLeft", "ArrowUp", "ArrowRight", "Home", "x"] {
            shell.key(key);
        }
        assert_eq!(shell.model.snapshot().draft.len(), words.len() + 1);
    }
}

/// The longest message there is, of nothing but separators or of what no
/// font has, freezes no window: it takes about as long as one of spaces. The
/// toolkit went through all of the text once for each of them, which was
/// some two hundred times as long. A page of such messages is in
/// `hostile_pages.rs`.
#[test]
fn a_message_of_nothing_to_draw_is_laid_out_as_fast_as_one_of_spaces() {
    let mut app = App::new();
    theme::install(&mut app);
    let style = TextRole::Body.style();
    // The fonts are read once.
    app.measure_text("\u{5d0} a\u{1}", &style);
    let characters = usize::try_from(MAX_MESSAGE_CHARS_CEILING).expect("a length");
    let time = |piece: &str| {
        let words = format!("\u{5d0}{}", piece.repeat(characters - 1));
        let begun = Instant::now();
        app.measure_text(&words, &style);
        begun.elapsed()
    };
    let spaces = time(" ");
    let separators = SEPARATORS.into_iter().map(|(separator, _)| separator);
    for piece in separators.chain(["\u{1}", "\u{10ffff}"]) {
        let hostile = time(piece);
        assert!(
            hostile < spaces * 20,
            "{piece:?}: {hostile:?}, spaces: {spaces:?}"
        );
    }
}

/// A row that is all at the deepest level: the levels end there, and what
/// put the parts of a row into their order looked for one beyond.
#[test]
fn a_text_at_the_deepest_level_of_embedding_wraps() {
    let words = deepest("abc def ghi jkl mno pqr stu vwx yz");
    let mut place = Place::new();
    for width in [30.0, 80.0, 1000.0] {
        place.show(&[&words], width);
        assert_eq!(place.text("plain"), words);
    }
}

/// The texts as every way of the toolkit draws them: wrapped, on one line,
/// cut, in several styles, and in a field.
struct Ways {
    typed: Signal<String>,
}

#[derive(Clone, PartialEq)]
struct WaysProps {
    /// The text, in parts of alternating styles.
    parts: Vec<String>,
    width: f32,
}

impl Component for Ways {
    type Props = WaysProps;

    fn create(ctx: &mut Ctx) -> Self {
        let whole = ctx.props::<WaysProps>().parts.concat();
        Self {
            typed: Signal::new(whole),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let props = ctx.props::<WaysProps>().clone();
        let whole = props.parts.concat();
        let styles: [TextStyle; 2] = [TextRole::Body.style(), TextRole::Code.style()];
        let spans = |parts: &[String]| {
            let parts = parts.iter().zip(styles.iter().cycle());
            let spans = parts.map(|(part, style)| RichTextSpan::new(part.as_str(), style.clone()));
            Text::rich(spans.collect::<Vec<_>>())
        };
        Column::new()
            .width(props.width)
            .child(
                paragraph(TextRole::Body, INK, &whole)
                    .selectable(true)
                    .id("plain"),
            )
            .child(text(TextRole::Label, INK, &whole).id("cut"))
            .child(
                text(TextRole::Label, INK, &whole)
                    .text_overflow(TextOverflow::ElipsisMiddle)
                    .id("cut-within"),
            )
            .child(spans(&props.parts).selectable(true).id("rich"))
            .child(
                spans(&props.parts)
                    .selectable(true)
                    .nowrap()
                    .id("rich-line"),
            )
            .child(text_area(TextRole::Body, INK, INK, self.typed.clone()).id("field"))
    }
}

/// A window of nothing but the texts.
struct Place {
    app: App,
    tree: Tree,
}

impl Place {
    fn new() -> Self {
        let mut app = App::new();
        theme::install(&mut app);
        Self {
            app,
            tree: Tree::new(),
        }
    }

    fn show(&mut self, parts: &[&str], width: f32) {
        let parts: Vec<String> = parts.iter().map(|part| (*part).to_owned()).collect();
        self.tree = Tree::new();
        self.tree.resize(1200, 900);
        let props = WaysProps { parts, width };
        self.tree.mount_root::<Ways>(&mut self.app, props);
        self.tree.pass_headless(&mut self.app);
    }

    fn text(&mut self, id: &str) -> String {
        let element = self.tree.get_element_by_id(id).expect("the text");
        element.text_content().unwrap_or_default().to_owned()
    }

    fn bounds(&mut self, id: &str) -> [f32; 4] {
        let element = self.tree.get_element_by_id_mut(id).expect("the text");
        let bounds = element.bounds().expect("laid out");
        [bounds.x, bounds.y, bounds.width, bounds.height]
    }

    /// What is selected after the pointer went from one place in the
    /// element to another. Both are parts of its width and its height.
    fn selected(&mut self, id: &str, from: (f32, f32), to: (f32, f32)) -> Option<String> {
        let [x, y, width, height] = self.bounds(id);
        let at = |(along, down): (f32, f32)| (x + width * along, y + height * down);
        let ((x, y), (to_x, to_y)) = (at(from), at(to));
        self.tree.mouse_move(x, y);
        self.tree.mouse_down(x, y, MouseButton::Left);
        self.tree.mouse_move(to_x, to_y);
        self.tree.mouse_up(to_x, to_y, MouseButton::Left);
        self.tree.pass_headless(&mut self.app);
        self.tree.selected_text()
    }
}

/// A separator is drawn as a space, and what is selected behind it is what
/// is seen there: the same as with the space in its place.
#[test]
fn a_separator_is_as_wide_as_a_space_and_moves_no_place_in_the_text() {
    let mut place = Place::new();
    for (separator, space) in SEPARATORS {
        let parts = |between: &str| {
            let first = format!("\u{e9}t{between}\u{e9}");
            [
                first,
                format!("t\u{e9}{between}{between}\u{e8}s"),
                " loin".to_owned(),
            ]
        };
        let mut seen = |between: &str| {
            let parts = parts(between);
            place.show(&parts.each_ref().map(String::as_str), 900.0);
            ["plain", "rich", "rich-line"].map(|id| {
                let size = place.bounds(id);
                let steps = (0..=20).map(|step| step as f32 / 20.0);
                let selected = steps.map(|along| place.selected(id, (along, 0.5), (1.0, 0.5)));
                (size, selected.collect::<Vec<_>>())
            })
        };
        let (as_sent, with_spaces) = (seen(separator), seen(space));
        for ((size, texts), (space_size, space_texts)) in as_sent.iter().zip(&with_spaces) {
            assert_eq!(size, space_size, "{separator:?}");
            let whole = texts[0].as_deref().expect("all of it is selected");
            assert_eq!(whole, parts(separator).concat());
            let spaced = texts
                .iter()
                .map(|text| Some(text.as_ref()?.replace(separator, space)));
            assert_eq!(&spaced.collect::<Vec<_>>(), space_texts, "{separator:?}");
        }
    }
}

/// The same numbers every time.
struct Dice(u64);

impl Dice {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 33).expect("31 bits") % below
    }

    fn part(&mut self) -> f32 {
        self.next(100) as f32 / 100.0
    }
}

/// What the rules of directions, of graphemes, of line breaks and of fonts
/// treat in a way of its own.
const MEAN: &[&str] = &[
    // Letters of both directions, with room to break a row, and figures.
    "a",
    "some words ",
    "\u{5d0}\u{5d1}",
    "\u{5d2} \u{5d3} ",
    "\u{645}\u{631}\u{62d}",
    "\u{644}\u{627}",
    "\u{1e900}",
    "1",
    "23",
    "\u{661}\u{662}",
    "\u{6f1}",
    "\u{5199}",
    "\u{915}\u{94d}\u{937}",
    "\u{e33}",
    // Letters of Hangul, today's and old ones, and syllables with and without
    // a final consonant.
    "\u{1112}",
    "\u{1161}",
    "\u{119e}",
    "\u{11ab}",
    "\u{a960}",
    "\u{d7b0}",
    "\u{d7cb}",
    "\u{ac00}",
    "\u{ae00}",
    " ",
    "  ",
    // What ends a paragraph or a segment, and other controls.
    "\n",
    "\r",
    "\r\n",
    "\n\r",
    "\u{1c}",
    "\u{1d}",
    "\u{1e}",
    "\u{85}",
    "\u{2029}",
    "\u{2028}",
    "\t",
    "\u{b}",
    "\u{c}",
    "\u{1f}",
    "\u{0}",
    "\u{1}",
    "\u{7f}",
    "\u{9f}",
    // Embeddings, overrides, isolates and marks.
    "\u{202a}",
    "\u{202b}",
    "\u{202c}",
    "\u{202d}",
    "\u{202e}",
    "\u{2066}",
    "\u{2067}",
    "\u{2068}",
    "\u{2069}",
    "\u{200e}",
    "\u{200f}",
    "\u{61c}",
    // Combining and prepended marks, joiners, and what is drawn as nothing.
    "\u{301}",
    "\u{64b}",
    "\u{20dd}",
    "\u{600}",
    "\u{d4e}",
    "\u{110bd}",
    "\u{200c}",
    "\u{200d}",
    "\u{200b}",
    "\u{ad}",
    "\u{feff}",
    "\u{fe0f}",
    "\u{3164}",
    "\u{e0067}",
    // A letter with more marks than one cluster keeps for each of its glyphs.
    concat!(
        "e",
        "\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}",
        "\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}",
        "\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}",
    ),
    // Brackets that pair, what fonts join, emoji, and code points of nobody.
    "(",
    ")",
    "[",
    "]",
    "\u{2329}",
    "\u{232a}",
    "\u{27e8}",
    "->",
    "!=",
    "ffi",
    "\u{1f468}",
    "\u{1f3fd}",
    "\u{1f1fa}",
    "\u{1f1e6}",
    "\u{fffc}",
    "\u{fffd}",
    "\u{e000}",
    "\u{10ffff}",
];

fn mean_text(dice: &mut Dice) -> String {
    let mut text = String::new();
    if dice.next(12) == 0 {
        text = deepest("");
    }
    for _ in 0..1 + dice.next(24) {
        text.push_str(MEAN[dice.next(MEAN.len())]);
    }
    text
}

/// `text` in up to four parts, some of them empty.
fn cut<'a>(text: &'a str, dice: &mut Dice) -> Vec<&'a str> {
    let mut parts = Vec::new();
    let mut rest = text;
    for _ in 0..dice.next(4) {
        let place = dice.next(rest.len() + 1);
        let (part, after) = rest.split_at(rest.floor_char_boundary(place));
        parts.push(part);
        rest = after;
    }
    parts.push(rest);
    parts
}

/// Shows `parts`, selects in them and edits them, as a person would.
fn use_text(place: &mut Place, parts: &[&str], width: f32, dice: &mut Dice) {
    place.show(parts, width);
    let whole = parts.concat();
    assert_eq!(place.text("plain"), whole);
    for id in ["plain", "rich", "rich-line", "field"] {
        let from = (dice.part(), dice.part());
        let selected = place.selected(id, from, (dice.part(), dice.part()));
        assert!(
            selected.is_none_or(|selected| whole.contains(&selected)),
            "selected in {id}"
        );
    }
    for key in [
        "ArrowLeft",
        "ArrowRight",
        "ArrowUp",
        "ArrowDown",
        "End",
        "Backspace",
        "b",
        "Delete",
    ] {
        let name = key.to_owned();
        place
            .tree
            .key_down(name.clone(), name.clone(), dice.next(3) == 0, false, false);
        place.tree.key_up(name.clone(), name, false, false, false);
        place.tree.pass_headless(&mut place.app);
    }
}

#[test]
fn no_random_text_ends_the_client() {
    let mut place = Place::new();
    for seed in 1..=TEXTS {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let text = mean_text(&mut dice);
        let parts = cut(&text, &mut dice);
        let width = [20.0, 60.0, 200.0, 900.0][dice.next(4)];
        let used = AssertUnwindSafe(|| use_text(&mut place, &parts, width, &mut dice));
        assert!(
            catch_unwind(used).is_ok(),
            "seed {seed}: {parts:?} at {width}"
        );
    }
}
