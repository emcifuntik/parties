//! A window with one sentence in it and nothing else: what a client that
//! could not start shows, where a system has nothing else to say it with.

use lurq::{
    app::{App, Tree, component::Component, ctx::Ctx, winit_shell::WinitWindow},
    components::Column,
    layout::{layout_kind::Justify, text_style::TextAlign},
    node::Element,
};

use super::{Form, open_complete, tree};
use crate::{
    components::{surface::FILL, tokens},
    theme::typography::{TextRole, paragraph},
};

/// Around the sentence, and so beside the notch and the corners of a phone.
const MARGIN: f32 = 32.0;

/// The sentence in the middle of the window.
struct Message;

impl Component for Message {
    type Props = String;

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let words = ctx.props::<String>().clone();
        Column::new()
            .size(FILL, FILL)
            .justify(Justify::Center)
            .padding(MARGIN)
            .background(tokens.backdrop.base)
            .child(
                paragraph(TextRole::Body, tokens.text, &words)
                    .id("message")
                    .width(FILL)
                    .text_align(TextAlign::Center),
            )
    }
}

/// The window of [`run_message`], complete and not opened.
fn mounted(form: Form, words: &str) -> (App, Tree) {
    let mut app = form.app();
    let mut tree = tree();
    tree.mount_root::<Message>(&mut app, words.to_owned());
    open_complete(&mut tree, &mut app, Some(form.size()));
    (app, tree)
}

/// Opens a window that says `words`, and runs until it is closed.
pub fn run_message(form: Form, words: &str) {
    let (app, tree) = mounted(form, words);
    form.framed(WinitWindow::new(app, tree)).run();
}

#[cfg(test)]
mod tests {
    use lurq::layout::quad::QuadContent;

    use super::*;

    #[test]
    fn the_sentence_is_whole_in_the_window_of_a_phone() {
        let words = "Parties could not start, and this is the whole of what it says of that.";
        let (_app, tree) = mounted(Form::Phone, words);
        let (width, height) = Form::Phone.size();
        let quads = tree.painted_quads();
        let says = |text: &str| text.contains("could not start");
        let painted: Vec<_> = quads
            .iter()
            .filter(|quad| matches!(&quad.content, QuadContent::Text { text, .. } if says(text)))
            .collect();
        assert_eq!(painted.len(), 1);
        let place = painted[0];
        assert!(place.x >= MARGIN && place.x + place.width <= width as f32 - MARGIN);
        assert!(place.y > 0.0 && place.y + place.height < height as f32);
    }
}
