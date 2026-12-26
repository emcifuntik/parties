//! What the dialog about a key shows, read from the elements a person sees.

use lurq::{app::events::MouseButton, node::ElementRef};

use super::Harness;

/// The words of the dialog about a key, and its controls.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShownKey {
    pub title: String,
    pub line: String,
    /// Under the line of a wait.
    pub note: Option<String>,
    /// Under the fields for a PIN.
    pub row: Option<String>,
    /// The three points of a problem.
    pub points: Vec<String>,
    /// The labels of the buttons from left to right, and whether each can
    /// be pressed.
    pub buttons: Vec<(String, bool)>,
}

/// The texts in `element`, in order.
fn texts(element: ElementRef<'_>) -> Vec<String> {
    if element.tag_name() == "Text" {
        return element
            .text_content()
            .map(str::to_owned)
            .into_iter()
            .collect();
    }
    element.children().into_iter().flat_map(texts).collect()
}

/// The texts in the element with `id`; none where there is no such one.
fn texts_of(shell: &mut Harness, id: &str) -> Vec<String> {
    shell
        .tree
        .get_element_by_id(id)
        .map(texts)
        .unwrap_or_default()
}

/// What the dialog about a key shows, or `None` when it is not open.
pub fn shown(shell: &mut Harness) -> Option<ShownKey> {
    shell.pass();
    if !shell.exists("key-dialog") {
        return None;
    }
    let mut one = |id: &str| texts_of(shell, id).into_iter().next();
    let title = one("key-dialog-title").expect("every dialog has a title");
    let line = one("key-dialog-line").unwrap_or_default();
    let note = one("key-dialog-note");
    let pin = one("key-pin-attempts");
    let row = pin.or_else(|| one("key-new-pin-rule"));
    let points = texts_of(shell, "key-dialog-points");
    let mut buttons: Vec<(f32, String, bool)> = Vec::new();
    for id in [
        "key-dialog-alternative",
        "key-dialog-cancel",
        "key-dialog-accept",
    ] {
        if shell.exists(id) {
            let label = texts_of(shell, id).concat();
            buttons.push((shell.bounds(id).0, label, !shell.has_class(id, "inert")));
        }
    }
    buttons.sort_by(|a, b| a.0.total_cmp(&b.0));
    Some(ShownKey {
        title,
        line,
        note,
        row,
        points,
        buttons: buttons
            .into_iter()
            .map(|(_, label, enabled)| (label, enabled))
            .collect(),
    })
}

/// A press on the scrim beside the dialog.
pub fn press_beside(shell: &mut Harness) {
    let (x, y) = (40.0, 500.0);
    shell.tree.mouse_move(x, y);
    shell.tree.mouse_down(x, y, MouseButton::Left);
    shell.tree.mouse_up(x, y, MouseButton::Left);
    shell.pass();
}

/// Types `text` into whatever has the keyboard.
pub fn type_text(shell: &mut Harness, text: &str) {
    for letter in text.chars() {
        shell.key(&letter.to_string());
    }
}
