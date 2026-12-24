//! The menu of a picture under the right button: in the chat it opens the
//! picture or saves it, in the viewer it saves it.

use lurq::{
    app::ctx::Ctx,
    components::{Button, Column, Placement, Popup, Stack},
    core::ElementRef,
};

use super::{
    channel_list::{MENU_PADDING, MENU_ROW, menu_row},
    control::{Grouped, hangs},
    icon::Icon,
    menu_below,
    surface::{FILL, glass},
};
use crate::{commands::Command, model::Transfer, msg, theme::Tokens, view_model::ShellModel};

const WIDTH: f32 = 200.0;
/// How far under its picture the menu stands that a key opened.
const BELOW: f32 = 4.0;

/// The menu of the picture `attachment` of a message, whose save is at
/// `download`.
pub(crate) fn chat_picture_menu(
    tokens: &Tokens,
    model: &ShellModel,
    attachment: u64,
    download: Transfer,
) -> Stack {
    let open = menu_row(
        tokens,
        model,
        (
            "picture-menu-open",
            Icon::Fullscreen,
            msg::picture_menu_open(),
        ),
        Command::OpenPicture(attachment),
        false,
    );
    let rows = rows()
        .child(open)
        .child(save_row(tokens, model, attachment, download));
    menu(tokens, rows, 2)
}

/// The menu of the picture in the viewer.
pub(crate) fn viewer_picture_menu(
    tokens: &Tokens,
    model: &ShellModel,
    attachment: u64,
    download: Transfer,
) -> Stack {
    let rows = rows().child(save_row(tokens, model, attachment, download));
    menu(tokens, rows, 1)
}

/// `menu`, to stand where the right button was pressed. One that a key
/// opened stands under `anchor`, the picture, from its left edge.
pub(crate) fn picture_popup(
    ctx: &Ctx,
    tokens: &Tokens,
    model: &ShellModel,
    anchor: ElementRef,
    menu: Stack,
) -> Popup {
    let point = model.menu_point();
    // The offset would part it from the pointer too.
    let below = if point.is_some() { 0.0 } else { BELOW };
    hangs(
        ctx,
        model,
        anchor,
        model.picture_menu_signal(),
        menu_below(tokens, menu),
    )
    .placement(Placement::BottomStart)
    .offset(0.0, below)
    .at(point)
}

fn rows() -> Column {
    Column::new()
        .width(FILL)
        .padding(MENU_PADDING)
        .menu_arrows()
}

fn menu(tokens: &Tokens, rows: Column, count: u8) -> Stack {
    let height = MENU_PADDING * 2.0 + MENU_ROW * f32::from(count);
    glass(&tokens.menu, rows)
        .id("picture-menu")
        .width(WIDTH)
        .height(height)
}

/// Saves the file, again too; while it is being saved it stops that.
fn save_row(tokens: &Tokens, model: &ShellModel, attachment: u64, download: Transfer) -> Button {
    if let Transfer::Running(_) = download {
        menu_row(
            tokens,
            model,
            ("picture-menu-stop", Icon::Close, msg::picture_menu_stop()),
            Command::CancelDownload(attachment),
            false,
        )
    } else {
        menu_row(
            tokens,
            model,
            ("picture-menu-save", Icon::Download, msg::common_save()),
            Command::DownloadAttachment(attachment),
            false,
        )
    }
}
