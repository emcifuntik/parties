//! Typography: the one place where font families, sizes and weights are
//! chosen.
//!
//! Components pick a semantic [`TextRole`] and never set a family, size,
//! weight, line height or letter spacing themselves. Each role is registered
//! in lurq's theme as a named typography style, so a text node only carries
//! the role name.
//!
//! The fonts are built into the program, so that a text is as wide on one
//! system as on another: Inter for titles and text, Geist Mono for codes
//! and fingerprints. Their files are in `fonts/` of this crate, with their
//! licences, under family names of their own ("Parties Inter"): a system may
//! have an Inter installed, and by that name the text engine would draw in
//! it (`fonts/rename.py`). Both are variable fonts whose weight axis has every weight of
//! the type scale. Inter covers Latin with its accents, Cyrillic and Greek;
//! Geist Mono has no Greek. [`install_fonts`] loads them and names them,
//! and is the only place that knows which fonts these are.
//!
//! What the fonts do not cover (Chinese, Japanese, Korean, emoji) is drawn
//! in the system's face for that script: the text engine loads the fonts of
//! the system too, and looks through them for a letter the named family
//! lacks. Nothing else depends on what the system has.

use super::motion;
use lurq::{
    app::{App, theme::TypographyStyle},
    components::{Text, TextInput, TextOverflow},
    core::Signal,
    layout::text_style::{FontFeature, FontWeight, GenericFamily, TextStyle},
    node::{CursorIcon, color::Color},
    ui::current_theme,
};

/// Family alias of titles.
pub const FAMILY_TITLE: &str = "parties-title";
/// Family alias of running text and controls.
pub const FAMILY_TEXT: &str = "parties-text";
/// Family alias of codes and fingerprints.
pub const FAMILY_CODE: &str = "parties-code";

/// The font of titles and text, and the family its file names, which no
/// system has.
const INTERFACE_FONT: &[u8] = include_bytes!("../../fonts/Inter.ttf");
const INTERFACE_FAMILY: &str = "Parties Inter";
/// The font of codes, and the family its file names, as unique.
const CODE_FONT: &[u8] = include_bytes!("../../fonts/GeistMono.ttf");
const CODE_FAMILY: &str = "Parties Geist Mono";

/// A semantic text role. The names follow the type scale of `design.pen`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextRole {
    /// The headline of the first run: "Your identity is a key".
    Hero,
    /// The title of a view that has no panel around it: "Your parties".
    Display,
    /// The title of a settings page.
    HeadingLarge,
    /// The title of the page in view: the channel name in the chat header.
    HeadingPage,
    /// The brand name in the title bar.
    Heading,
    /// A small title: the user's own name in the voice block.
    HeadingSmall,
    /// The name of the party at the top of the left panel.
    Title,
    /// The line under a display title.
    Lead,
    /// Running message text and the composer draft.
    Body,
    /// The author of a message.
    BodyStrong,
    /// Rows, menu items, names in lists.
    Label,
    /// A row that asks for attention (an unread channel), names in a system line.
    LabelStrong,
    /// Secondary 13 px text: a topic, a voice member, a placeholder.
    Detail,
    /// Button labels, group headers, counters.
    Control,
    /// State lines and sizes under a name.
    Caption,
    /// Small emphasised numbers and names: reaction counts, monograms.
    CaptionStrong,
    /// Timestamps.
    Micro,
    /// The "New messages" marker.
    MicroStrong,
    /// Codes and technical read-outs.
    Code,
    /// A code that is the content of its line: a fingerprint, a join code.
    CodeBody,
    /// A fingerprint a person is asked to compare.
    CodeLarge,
}

#[derive(Clone, Copy)]
enum Family {
    Title,
    Text,
    Code,
}

struct RoleSpec {
    name: &'static str,
    family: Family,
    size: f32,
    weight: u16,
    /// Height of one line, in logical pixels.
    line: f32,
    letter_spacing: f32,
}

const fn spec(
    name: &'static str,
    family: Family,
    size: f32,
    weight: u16,
    line: f32,
    letter_spacing: f32,
) -> RoleSpec {
    RoleSpec {
        name,
        family,
        size,
        weight,
        line,
        letter_spacing,
    }
}

/// The tables of sizes. A window has one of them for its whole life:
/// which one is said at the start ([`install`]), and no component asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeScale {
    /// For a window looked at from an arm's length and used with a mouse.
    Desktop,
    /// For a screen held in the hand and used with a finger.
    Phone,
}

impl TextRole {
    pub const ALL: [TextRole; 21] = [
        TextRole::Hero,
        TextRole::Display,
        TextRole::HeadingLarge,
        TextRole::HeadingPage,
        TextRole::Heading,
        TextRole::HeadingSmall,
        TextRole::Title,
        TextRole::Lead,
        TextRole::Body,
        TextRole::BodyStrong,
        TextRole::Label,
        TextRole::LabelStrong,
        TextRole::Detail,
        TextRole::Control,
        TextRole::Caption,
        TextRole::CaptionStrong,
        TextRole::Micro,
        TextRole::MicroStrong,
        TextRole::Code,
        TextRole::CodeBody,
        TextRole::CodeLarge,
    ];

    /// The type scale. Where the design sets no line height it gets the
    /// font's own line box, which the design tool rounds to whole pixels
    /// (Hanken Grotesk: 14, 16, 17, 18 and 20 px for 11 to 15 px text), so
    /// the line heights here are those boxes. Message text asks for 1.45.
    #[rustfmt::skip]
    const fn spec(self) -> RoleSpec {
        match self {
            Self::Hero          => spec("ui-hero",           Family::Title, 38.0, 700, 48.0, 0.0),
            Self::Display       => spec("ui-display",        Family::Title, 30.0, 700, 36.0, 0.0),
            Self::HeadingLarge  => spec("ui-heading-large",  Family::Title, 24.0, 600, 30.0, 0.0),
            Self::HeadingPage   => spec("ui-heading-page",   Family::Title, 17.0, 600, 20.0, 0.0),
            Self::Heading       => spec("ui-heading",        Family::Title, 15.0, 700, 18.0, 0.0),
            Self::HeadingSmall  => spec("ui-heading-small",  Family::Title, 14.0, 600, 17.0, 0.0),
            Self::Title         => spec("ui-title",          Family::Text,  15.0, 600, 20.0, 0.0),
            Self::Lead          => spec("ui-lead",           Family::Text,  15.0, 400, 20.0, 0.0),
            Self::Body          => spec("ui-body",           Family::Text,  14.0, 400, 20.0, 0.0),
            Self::BodyStrong    => spec("ui-body-strong",    Family::Text,  14.0, 600, 18.0, 0.0),
            Self::Label         => spec("ui-label",          Family::Text,  13.0, 500, 17.0, 0.1),
            Self::LabelStrong   => spec("ui-label-strong",   Family::Text,  13.0, 600, 17.0, 0.1),
            Self::Detail        => spec("ui-detail",         Family::Text,  13.0, 400, 17.0, 0.1),
            Self::Control       => spec("ui-control",        Family::Text,  12.0, 500, 16.0, 0.1),
            Self::Caption       => spec("ui-caption",        Family::Text,  12.0, 400, 16.0, 0.1),
            Self::CaptionStrong => spec("ui-caption-strong", Family::Text,  12.0, 600, 16.0, 0.0),
            Self::Micro         => spec("ui-micro",          Family::Text,  11.0, 400, 14.0, 0.2),
            Self::MicroStrong   => spec("ui-micro-strong",   Family::Text,  11.0, 600, 14.0, 0.2),
            Self::Code          => spec("ui-code",           Family::Code,  12.0, 400, 16.0, 0.0),
            Self::CodeBody      => spec("ui-code-body",      Family::Code,  13.0, 400, 17.0, 0.0),
            Self::CodeLarge     => spec("ui-code-large",     Family::Code,  17.0, 500, 22.0, 1.0),
        }
    }

    /// The role on a phone: size, weight and height of a line. The family
    /// and the letter spacing are those of [`Self::spec`].
    const fn on_phone(self) -> (f32, u16, f32) {
        match self {
            Self::Hero => (30.0, 700, 36.0),
            Self::Display => (26.0, 600, 32.0),
            Self::HeadingLarge => (22.0, 600, 28.0),
            Self::HeadingPage => (20.0, 600, 24.0),
            Self::Heading | Self::HeadingSmall => (17.0, 600, 22.0),
            Self::Title => (16.0, 600, 22.0),
            Self::Lead | Self::Body => (16.0, 400, 22.0),
            Self::BodyStrong => (15.0, 600, 20.0),
            Self::Label => (16.0, 500, 22.0),
            Self::LabelStrong => (16.0, 600, 22.0),
            Self::Detail => (14.0, 400, 20.0),
            Self::Control => (14.0, 500, 20.0),
            Self::Caption => (13.0, 500, 16.0),
            Self::CaptionStrong => (13.0, 600, 16.0),
            Self::Micro => (12.0, 500, 16.0),
            Self::MicroStrong => (12.0, 600, 16.0),
            Self::Code => (14.0, 400, 20.0),
            Self::CodeBody => (15.0, 400, 20.0),
            Self::CodeLarge => (18.0, 600, 24.0),
        }
    }

    /// The name of the role in lurq's theme.
    pub const fn name(self) -> &'static str {
        self.spec().name
    }

    /// Font size in logical pixels.
    pub const fn size(self) -> f32 {
        self.spec().size
    }

    /// Height of one line in logical pixels.
    pub const fn line(self) -> f32 {
        self.spec().line
    }

    /// The text style of the role in the table of the desktop.
    pub fn style(self) -> TextStyle {
        self.style_in(TypeScale::Desktop)
    }

    /// The text style of the role in the table `scale`.
    pub fn style_in(self, scale: TypeScale) -> TextStyle {
        let mut spec = self.spec();
        if scale == TypeScale::Phone {
            (spec.size, spec.weight, spec.line) = self.on_phone();
        }
        TextStyle {
            font_family: match spec.family {
                Family::Title => FAMILY_TITLE.into(),
                Family::Text => FAMILY_TEXT.into(),
                Family::Code => FAMILY_CODE.into(),
            },
            font_size: spec.size,
            line_height: spec.line / spec.size,
            weight: FontWeight::Numeric(spec.weight),
            letter_spacing: spec.letter_spacing,
            ..TextStyle::default()
        }
    }

    pub(crate) fn typography_style(self) -> TypographyStyle {
        TypographyStyle::extra(self.name())
    }
}

/// Loads the built-in fonts and registers every role in `app`'s theme, at the
/// sizes of `scale`. Call once for an application, before the first tree is
/// built: its windows share the fonts.
pub fn install(app: &mut App, scale: TypeScale) {
    install_fonts(app);
    let theme = app.theme();
    for role in TextRole::ALL {
        theme.set_typography_style(role.typography_style(), role.style_in(scale));
    }
    theme.set_default_text_style(TextRole::Body.style_in(scale));
}

/// Loads the built-in fonts into `app` and points the family aliases at
/// them. So are the generic families, and the one of a style that names
/// none: what the toolkit draws of its own is in the same fonts.
fn install_fonts(app: &mut App) {
    let unnamed = TextStyle::default().font_family;
    app.install_fonts(
        [INTERFACE_FONT.to_vec(), CODE_FONT.to_vec()],
        [
            (FAMILY_TITLE, INTERFACE_FAMILY),
            (FAMILY_TEXT, INTERFACE_FAMILY),
            (FAMILY_CODE, CODE_FAMILY),
            (&*unnamed, INTERFACE_FAMILY),
            (GenericFamily::SansSerif.keyword(), INTERFACE_FAMILY),
            (GenericFamily::Monospace.keyword(), CODE_FAMILY),
        ],
    );
}

/// A single line of text in `role`.
///
/// It never leaves the box it is in: in a row that has less room than
/// its children take it gives way and ends in an ellipsis, and so it does
/// in a column narrower than it. A line that must not give way (a number
/// beside a name, a short label) says so with [`fixed`]; a sentence is a
/// [`paragraph`], which wraps.
///
/// Two of them in one row give way in proportion to their widths, so
/// that a long name does not take a short one out of the row: the toolkit
/// shares what is missing by the shrink factor times the size, as CSS
/// does, and every text has the same factor.
pub fn text(role: TextRole, color: Color, content: &str) -> Text {
    Text::new(content)
        .variant(role.typography_style())
        .foreground(color)
        .transition(motion::tint())
        .nowrap()
        .text_overflow(TextOverflow::Elipsis)
        .flex_shrink(1.0)
}

/// The class of an [`excerpt`]: what audits the layout reads it.
pub const EXCERPT_CLASS: &str = "excerpt";

/// The start of a text that is shown whole somewhere else (the message a
/// reply answers, the note of a tile that its card spells out): one line
/// that ends in an ellipsis wherever its row ends, by design. It says so
/// with [`EXCERPT_CLASS`], so that an audit of the layout does not take it
/// for a label that lost its room.
pub fn excerpt(role: TextRole, color: Color, content: &str) -> Text {
    text(role, color, content).class(EXCERPT_CLASS)
}

/// A single line of text in `role` that keeps its whole width whatever
/// the row has: what stands beside it gives way.
pub fn fixed(role: TextRole, color: Color, content: &str) -> Text {
    Text::new(content)
        .variant(role.typography_style())
        .foreground(color)
        .transition(motion::tint())
        .nowrap()
}

/// `line` with figures that are all of one width: for a number that changes
/// where it stands (a latency, the percent of a slider, a time that runs),
/// so that what is beside it does not move with every new value. They are
/// the tabular figures of the interface's own font. The font of the codes
/// is for codes.
pub fn figures(line: Text) -> Text {
    line.font_features([FontFeature::enable(*b"tnum")])
}

/// Text in `role` that wraps to the width it is given.
pub fn paragraph(role: TextRole, color: Color, content: &str) -> Text {
    Text::new(content)
        .variant(role.typography_style())
        .foreground(color)
        .transition(motion::tint())
}

/// What a text input draws in: the style of `role` in `ink`. An input takes a
/// whole style and not the name of a role, so the role is looked up here, in
/// the theme of what is being rendered: a field has the size of the texts
/// around it, on every scale. Outside a render there is no application whose
/// scale it could be, and the desktop's table is used.
fn input_style(role: TextRole, ink: Color) -> TextStyle {
    let installed = current_theme()
        .typography()
        .try_get(role.typography_style());
    TextStyle {
        color: ink,
        ..installed.unwrap_or_else(|| role.style())
    }
}

/// `content` as `build` makes it ([`text`], [`paragraph`]), where there is
/// any. A text of nothing is a line high all the same, and pushes what
/// stands over it out of the middle of its row.
pub fn if_any(
    build: fn(TextRole, Color, &str) -> Text,
    role: TextRole,
    color: Color,
    content: &str,
) -> Option<Text> {
    (!content.is_empty()).then(|| build(role, color, content))
}

/// A single-line text input whose text and placeholder use `role`. The
/// pointer is the bar of a text all over it, as a press anywhere in it puts
/// the caret there: over the placeholder and the rest of a line too.
pub fn text_input(
    role: TextRole,
    color: Color,
    placeholder: Color,
    value: Signal<String>,
) -> TextInput {
    TextInput::styled(value, input_style(role, color))
        .placeholder_style(input_style(role, placeholder))
        .tab_index(0)
        .cursor(CursorIcon::Text)
        .single_line()
}

/// A text input of several lines whose text and placeholder use `role`. It
/// wraps to its width and scrolls inside its height. The pointer over it is
/// that of [`text_input`].
pub fn text_area(
    role: TextRole,
    color: Color,
    placeholder: Color,
    value: Signal<String>,
) -> TextInput {
    TextInput::styled(value, input_style(role, color))
        .placeholder_style(input_style(role, placeholder))
        .tab_index(0)
        .cursor(CursorIcon::Text)
        .multiline()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_names_are_unique() {
        let mut names: Vec<_> = TextRole::ALL.iter().map(|role| role.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), TextRole::ALL.len());
    }

    #[test]
    fn install_registers_every_role() {
        let mut app = App::new();
        install(&mut app, TypeScale::Desktop);
        for role in TextRole::ALL {
            let style = app.theme().typography_style(role.typography_style());
            assert_eq!(style.font_size, role.size());
        }
    }

    #[test]
    fn a_phone_gets_its_own_sizes_under_the_same_names() {
        let mut app = App::new();
        install(&mut app, TypeScale::Phone);
        let drawn = |role: TextRole| {
            let style = app.theme().typography_style(role.typography_style());
            let line = (style.font_size * style.line_height).round();
            (style.font_size, style.weight, line, style.letter_spacing)
        };
        let weight = FontWeight::Numeric;
        assert_eq!(drawn(TextRole::Display), (26.0, weight(600), 32.0, 0.0));
        assert_eq!(drawn(TextRole::HeadingPage), (20.0, weight(600), 24.0, 0.0));
        assert_eq!(drawn(TextRole::Body), (16.0, weight(400), 22.0, 0.0));
        assert_eq!(drawn(TextRole::Micro), (12.0, weight(500), 16.0, 0.2));
        assert_eq!(drawn(TextRole::CodeLarge), (18.0, weight(600), 24.0, 1.0));
        // Nothing on a phone is smaller than its smallest role.
        for role in TextRole::ALL {
            assert!(drawn(role).0 >= 12.0, "{role:?}");
            assert_eq!(
                role.style_in(TypeScale::Phone).font_family,
                role.style().font_family
            );
        }
        // And the desktop keeps its own.
        assert_eq!(TextRole::Body.style().font_size, 14.0);
        assert_eq!(TextRole::Micro.style().font_size, 11.0);
    }

    #[test]
    fn the_three_families_stay_separate() {
        assert_eq!(&*TextRole::Heading.style().font_family, FAMILY_TITLE);
        assert_eq!(&*TextRole::Body.style().font_family, FAMILY_TEXT);
        assert_eq!(&*TextRole::Code.style().font_family, FAMILY_CODE);
    }
}
