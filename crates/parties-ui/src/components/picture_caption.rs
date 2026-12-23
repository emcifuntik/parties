//! The line under a picture of a message: the sign of a picture, the name
//! of its file, and beside it the size of the file and what became of it.
//!
//! The line is as wide as the picture and the detail does not give way, so
//! a long detail can leave a long name too little to keep its extension
//! ([`file_name`](super::file_name)). Then the detail goes under the name.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::{Column, Row},
    layout::Alignment,
    node::Element,
};

use super::{file_name::file_name, icon::icon, message_facts::file_icon, tokens};
use crate::{
    model::FileKind,
    theme::{TextRole, typography::fixed},
};

const SIGN: f32 = 14.0;
const SPACING: f32 = 6.0;
/// The gap between the name and a detail under it, as on a file card.
const LINE_GAP: f32 = 1.0;
/// The most letters an extension has, and how many are kept of the ending
/// of a name that has none.
const EXTENSION_MOST: usize = 5;
const ENDING: usize = 4;

#[derive(Clone, PartialEq)]
pub(crate) struct PictureCaption {
    /// Of the attachment.
    pub(crate) id: u64,
    pub(crate) name: String,
    /// The size of the file and what became of it.
    pub(crate) detail: String,
    /// Of the picture.
    pub(crate) width: f32,
}

pub(crate) fn picture_caption(caption: PictureCaption) -> Element {
    Element::component::<CaptionView>(caption)
}

/// The shortest `name` may be cut to: its extension with the dot, and as
/// many letters of its beginning. The toolkit keeps as many letters before
/// the cut as after it, so a name with the room for this keeps its
/// extension. A name that is no longer than that is not cut.
fn shortest(name: &str) -> String {
    let letters: Vec<char> = name.chars().collect();
    let extension = letters
        .iter()
        .rposition(|letter| *letter == '.')
        .map(|dot| letters.len() - dot)
        .filter(|length| (2..=EXTENSION_MOST + 1).contains(length));
    let ending = extension.unwrap_or(ENDING);
    if letters.len() <= 2 * ending + 1 {
        return name.to_owned();
    }
    let kept = |letters: &[char]| letters.iter().collect::<String>();
    let (beginning, ending) = (&letters[..ending], &letters[letters.len() - ending..]);
    format!("{}\u{2026}{}", kept(beginning), kept(ending))
}

struct CaptionView;

impl Component for CaptionView {
    type Props = PictureCaption;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let PictureCaption {
            id,
            name,
            detail,
            width,
        } = ctx.props::<PictureCaption>().clone();
        let measured = |words: &str, role: TextRole| {
            let size = ctx.app_ref().measure_text(words, &role.style());
            size.width
        };
        let beside_detail = width - SIGN - 2.0 * SPACING - measured(&detail, TextRole::Caption);
        let one_line = beside_detail >= measured(&shortest(&name), TextRole::Control);

        let line = || {
            Row::new()
                .width(width)
                .spacing(SPACING)
                .align_items(Alignment::Center)
        };
        let caption = format!("attachment-{id}-caption");
        let named = line()
            .child(icon(file_icon(FileKind::Image), SIGN, tokens.text_muted))
            .child(file_name(
                TextRole::Control,
                tokens.text_secondary,
                &name,
                format!("attachment-{id}-name"),
            ));
        let detail = fixed(TextRole::Caption, tokens.text_muted, &detail)
            .id(format!("attachment-{id}-detail"));
        if one_line {
            Element::from(named.id(caption).child(detail))
        } else {
            Column::new()
                .id(caption)
                .width(width)
                .spacing(LINE_GAP)
                .child(named)
                .child(line().padding_left(SIGN + SPACING).child(detail))
                .into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shortest_cut_keeps_the_extension() {
        assert_eq!(shortest("Screenshot 14.23.55.jpeg"), "Scree\u{2026}.jpeg");
        assert_eq!(shortest("a-long-name-without-one"), "a-lo\u{2026}-one");
        // What follows the last dot is a word of the name.
        assert_eq!(shortest("release-2.0-candidate"), "rele\u{2026}date");
        assert_eq!(shortest("ends-with-a-dot."), "ends\u{2026}dot.");
        assert_eq!(shortest("a.png"), "a.png");
        assert_eq!(shortest(""), "");
    }
}
