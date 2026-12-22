//! The name of a file where there is less room than the name is long: the
//! file card and the caption of a picture in a message, the chip of a file
//! in the composer.
//!
//! A long name is cut in its middle, with an ellipsis where the cut is, so
//! that its ending stays: the ending says what the file is (`.png`) and
//! tells apart files that are numbered (`report-final-2.pdf`). The toolkit
//! measures the name and cuts it to the room its row has left: half of the
//! letters that fit are the beginning's, half the ending's. It knows
//! nothing of extensions, so a place leaves the name room for a dozen
//! letters, and what stands beside it does not give way
//! ([`fixed`](crate::theme::typography::fixed)).
//!
//! A pointer that rests on a name that was cut is told all of it.

use lurq::{
    app::{component::Component, ctx::Ctx},
    components::TextOverflow,
    core::ElementRef,
    node::{Element, border::Border, border::BorderPlacement, color::Color},
    ui::{Tooltip, TooltipPart},
};

use super::tokens;
use crate::theme::{TextRole, Tokens, tokens::RADIUS_CHIP, typography::excerpt};

/// The widest the whole name gets before it wraps.
const TOOLTIP_WIDTH: f32 = 360.0;

/// The name of a file as one line of text in `role`, known by `id`: a child
/// of the row its place has for it, as wide as the name where there is room
/// and cut in its middle where there is less.
pub(crate) fn file_name(role: TextRole, color: Color, name: &str, id: String) -> Element {
    Element::component::<FileName>(FileNameProps {
        role,
        color,
        name: name.to_owned(),
        id,
    })
}

#[derive(Clone, PartialEq)]
struct FileNameProps {
    role: TextRole,
    color: Color,
    name: String,
    id: String,
}

/// A name and the tooltip that says all of it.
struct FileName {
    /// The text of the name: the toolkit says of it whether it was cut.
    shown: ElementRef,
}

impl Component for FileName {
    type Props = FileNameProps;

    fn create(_ctx: &mut Ctx) -> Self {
        Self {
            shown: ElementRef::new(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let props = ctx.props::<FileNameProps>().clone();
        // Cut by design, as an excerpt is: the tooltip has the rest.
        let shown = excerpt(props.role, props.color, &props.name)
            .text_overflow(TextOverflow::ElipsisMiddle)
            .id(props.id.clone())
            .ref_element(self.shown.clone());
        whole_name(&tokens, &props.name)
            .id(format!("{}-whole", props.id))
            .when_cut(&self.shown)
            .mount(ctx, shown)
    }
}

/// The tooltip that says `name`, in the look of a menu.
fn whole_name(tokens: &Tokens, name: &str) -> Tooltip {
    let (menu, color) = (tokens.menu.opaque(), tokens.text);
    Tooltip::new(name)
        .max_width(TOOLTIP_WIDTH)
        .style(TooltipPart::Panel, move |panel| {
            panel
                .background(menu.fill_top)
                .foreground(color)
                .border(Border::new(1.0, menu.border_top, BorderPlacement::Inside))
                .radius(RADIUS_CHIP)
        })
        .style(TooltipPart::Label, |label| {
            label.typography(TextRole::Caption.typography_style())
        })
}
