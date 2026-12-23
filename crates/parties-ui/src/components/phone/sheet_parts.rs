//! What the sheets are made of: their margins, the party they are about, and
//! groups of rows.

use lurq::{
    app::events::MouseEvent,
    components::{Button, Column, Rect, Row},
    layout::Alignment,
    node::color::Color,
};

use super::{
    frame::{Frame, ICON, MARGIN},
    rows::{first, party_tile, row},
};
use crate::{
    commands::Command,
    components::{
        icon::{Icon, icon},
        surface::{FILL, surfaced},
    },
    model::{PartyIcon, Picture},
    theme::{
        Surface, TextRole, Tokens,
        tokens::RADIUS_BLOCK,
        typography::{fixed, text},
    },
    view_model::ShellModel,
};

/// Space above the content of a sheet, and between its parts and at its
/// sides.
pub(super) const TOP: f32 = 24.0;
pub(super) const SPACE: f32 = 16.0;
/// Height of a row of a group, and of the line between two of them.
pub(super) const GROUP_ROW: f32 = 52.0;
pub(super) const RULE: f32 = 1.0;

/// The content of a sheet, empty yet.
pub(super) fn sheet(frame: &Frame) -> Column {
    Column::new()
        .width(FILL)
        .padding_top(TOP)
        .padding_horizontal(SPACE)
        // The toolkit keeps every sheet clear of the lower edge itself.
        .padding_bottom((SPACE - frame.bottom).max(0.0))
        .spacing(SPACE)
}

/// The party a sheet is about.
pub(super) fn about_party(
    tokens: &Tokens,
    sign: PartyIcon,
    picture: Option<&Picture>,
    name: &str,
) -> Row {
    Row::new()
        .width(FILL)
        .spacing(MARGIN)
        .align_items(Alignment::Center)
        .child(party_tile(tokens, sign, picture, false))
        .child(first(
            text(TextRole::HeadingLarge, tokens.text, name).id("phone-sheet-title"),
        ))
}

/// The ground of a group of rows.
pub(super) fn group(tokens: &Tokens) -> Column {
    surfaced!(
        Column::new().width(FILL),
        Surface {
            radius: RADIUS_BLOCK,
            ..tokens.control
        }
    )
}

/// The line under a row of a group that is not its last.
pub(super) fn rule(tokens: &Tokens) -> Row {
    Row::new()
        .width(FILL)
        .padding_horizontal(SPACE)
        .child(Rect::new(FILL, RULE).background(tokens.hairline))
}

/// [`group`] around `rows`, with the lines between them.
pub(super) fn grouped(tokens: &Tokens, rows: impl IntoIterator<Item = Button>) -> Column {
    rows.into_iter()
        .enumerate()
        .fold(group(tokens), |group, (index, row)| {
            let group = if index == 0 {
                group
            } else {
                group.child(rule(tokens))
            };
            group.child(row)
        })
}

/// A row of a group that says `label` in `color`, after its sign if it has
/// one.
pub(super) fn group_row(
    tokens: &Tokens,
    sign: Option<(Icon, Color)>,
    color: Color,
    label: &str,
) -> Button {
    let mut row = row(tokens, GROUP_ROW)
        .padding_horizontal(SPACE)
        .rounded(RADIUS_BLOCK);
    if let Some((glyph, color)) = sign {
        row = row.child(icon(glyph, ICON, color));
    }
    row.child(first(text(TextRole::Label, color, label)))
}

/// The end of a row that leads further, after the `value` it has now.
pub(super) fn leads_on(tokens: &Tokens, row: Button, value: Option<&str>) -> Button {
    let row = match value {
        Some(value) => row.child(fixed(TextRole::Control, tokens.text_muted, value)),
        None => row,
    };
    row.child(icon(Icon::Next, SPACE, tokens.text_muted))
}

/// The handler of a row of a menu: the menu goes, and what was chosen comes.
pub(super) fn chosen(
    model: &ShellModel,
    command: Command,
) -> impl Fn(MouseEvent) + Send + Sync + 'static {
    let (close, model) = (model.command(Command::CloseMenus), model.clone());
    move |event: MouseEvent| {
        close(event);
        model.dispatch(command.clone());
    }
}
