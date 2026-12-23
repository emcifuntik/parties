//! Typography: the one place where font families, sizes and weights are
//! chosen.
//!
//! Components pick a semantic [`TextRole`] and never set a family, size,
//! weight, line height or letter spacing themselves. Each role is registered
//! in lurq's theme as a named typography style, so a text node only carries
//! the role name.
//!
//! The design uses three typefaces: Bricolage Grotesque (titles), Hanken
//! Grotesk (text) and Geist Mono (codes). Their files are not in the
//! repository yet, so the three family names below are aliases: titles and
//! text of the platform's own interface family ([`interface_family`]),
//! codes of the platform's monospaced one. That is two families on screen.
//! To drop the real fonts in, load the files with `App::load_font` and
//! point the aliases at them in [`install`].
//!
//! # Why the aliases name a family
//!
//! The text engine takes a face only at exactly the weight it is asked for
//! (or a variable face whose axis covers it). The toolkit first finds the
//! nearest weight the *named* family has and asks for that; but the generic
//! `sans-serif` names a family Windows does not ship, so nothing was found,
//! the weight stayed as asked, and a role of weight 500, which Segoe UI
//! has no face for, was drawn glyph by glyph in whichever installed face
//! happens to have that weight: Latin in one, Cyrillic and Greek in an
//! East Asian face whose letters of those scripts are a full cell wide.
//! With a family that is installed, every role is drawn in it at the
//! nearest weight it has, in every script it covers, and a script it does
//! not cover (Chinese, Japanese, Korean, emoji) falls back to the system's
//! face for that script at a weight that face has.

use super::motion;
use lurq::{
    app::{App, theme::TypographyStyle},
    components::{Text, TextInput, TextOverflow},
    core::Signal,
    layout::text_style::{FontWeight, TextStyle},
    node::color::Color,
};

/// Family alias of titles (Bricolage Grotesque in the design).
pub const FAMILY_TITLE: &str = "parties-title";
/// Family alias of running text and controls (Hanken Grotesk in the design).
pub const FAMILY_TEXT: &str = "parties-text";
/// Family alias of codes and fingerprints (Geist Mono in the design).
pub const FAMILY_CODE: &str = "parties-code";

/// The generic family codes are drawn in until the real font is bundled:
/// the toolkit names the platform's monospaced font for it.
const FALLBACK_MONO: &str = "monospace";

/// The family titles and text are drawn in until the real fonts are
/// bundled: the platform's own interface family, by name.
///
/// On Windows that is Segoe UI Variable where the system has it (Windows
/// 11), whose weight axis has every weight of the type scale, and Segoe UI
/// before it, where a weight of 500 is drawn in the regular face. Both
/// cover Latin with its accents, Cyrillic and Greek. Elsewhere the generic
/// `sans-serif` stays: no other platform was looked at yet.
fn interface_family() -> &'static str {
    #[cfg(windows)]
    {
        if windows_has_font_file("SegUIVar.ttf") {
            "Segoe UI Variable"
        } else {
            "Segoe UI"
        }
    }
    #[cfg(not(windows))]
    {
        "sans-serif"
    }
}

/// Whether the fonts folder of Windows holds `file`. The toolkit does not
/// say which families it loaded, and a system font is a file there.
#[cfg(windows)]
fn windows_has_font_file(file: &str) -> bool {
    ["SystemRoot", "WINDIR"]
        .into_iter()
        .filter_map(std::env::var_os)
        .any(|root| {
            std::path::Path::new(&root)
                .join("Fonts")
                .join(file)
                .is_file()
        })
}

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

    /// The text style of the role. Text inputs take a style, not a role name.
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

/// Registers the family aliases and every role in `app`'s theme, at the
/// sizes of `scale`. Call once before the first tree is built.
pub fn install(app: &mut App, scale: TypeScale) {
    let interface = interface_family();
    app.register_font(FAMILY_TITLE, interface);
    app.register_font(FAMILY_TEXT, interface);
    app.register_font(FAMILY_CODE, FALLBACK_MONO);
    let theme = app.theme();
    for role in TextRole::ALL {
        theme.set_typography_style(role.typography_style(), role.style_in(scale));
    }
    theme.set_default_text_style(TextRole::Body.style_in(scale));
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

/// Text in `role` that wraps to the width it is given.
pub fn paragraph(role: TextRole, color: Color, content: &str) -> Text {
    Text::new(content)
        .variant(role.typography_style())
        .foreground(color)
        .transition(motion::tint())
}

/// A single-line text input whose text and placeholder use `role`.
pub fn text_input(
    role: TextRole,
    color: Color,
    placeholder: Color,
    value: Signal<String>,
) -> TextInput {
    let mut style = role.style();
    style.color = color;
    let mut placeholder_style = role.style();
    placeholder_style.color = placeholder;
    TextInput::styled(value, style)
        .placeholder_style(placeholder_style)
        .tab_index(0)
        .single_line()
}

/// A text input of several lines whose text and placeholder use `role`. It
/// wraps to its width and scrolls inside its height.
pub fn text_area(
    role: TextRole,
    color: Color,
    placeholder: Color,
    value: Signal<String>,
) -> TextInput {
    let mut style = role.style();
    style.color = color;
    let mut placeholder_style = role.style();
    placeholder_style.color = placeholder;
    TextInput::styled(value, style)
        .placeholder_style(placeholder_style)
        .tab_index(0)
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
