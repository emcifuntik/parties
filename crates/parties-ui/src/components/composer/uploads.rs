//! The files attached to the message being written, as the chips above the
//! field. They go on in rows as long as there is room, and scroll inside
//! the composer beyond [`MAX_ROWS`]: ten files leave room for the messages in
//! the smallest window.

use std::sync::atomic::{AtomicUsize, Ordering};

use lurq::{
    components::{Row, ScrollVertical},
    layout::{
        Alignment,
        layout_kind::{Justify, ScrollState},
    },
    node::padding::Padding,
    ui::PictureFit,
};

use super::super::{
    attachments::file_icon,
    control::{Grouped, Named},
    file_name::file_name,
    icon::{Icon, icon},
    icon_button,
    picture::picture as pictured,
    surface::{FILL, scrollbar, surfaced},
};
use crate::{
    commands::Command,
    model::{Transfer, Upload},
    msg,
    theme::{
        TextRole, Tokens,
        typography::{figures, fixed},
    },
    view_model::ShellModel,
};

/// The height of the chip of a file attached to the message being written.
const UPLOAD: f32 = 32.0;
/// The space between two chips, beside and under each other.
const CHIP_GAP: f32 = 8.0;
/// The rows of chips the composer grows by before they scroll.
const MAX_ROWS: usize = 3;
/// How high that many rows are.
const ROWS_HEIGHT: f32 = MAX_ROWS as f32 * (UPLOAD + CHIP_GAP) - CHIP_GAP;
/// The side of the picture of an attached image, which stands in the place
/// of the sign of a file, and the rounding of its corners.
const UPLOAD_PICTURE: f32 = 22.0;
const UPLOAD_PICTURE_RADIUS: f32 = 5.0;
/// The widest the chip of a file gets; a longer name is cut in its middle.
const UPLOAD_WIDEST: f32 = 320.0;

/// Where the chips are scrolled to, across the renders of the composer.
pub(super) struct UploadRows {
    scroll: ScrollState,
    /// How many chips there were: a file that comes to them is shown.
    seen: AtomicUsize,
}

impl UploadRows {
    pub(super) fn new() -> Self {
        Self {
            scroll: ScrollState::new(),
            seen: AtomicUsize::new(0),
        }
    }

    /// The chips of `uploads`. The arrows go from one cross to the next, as
    /// one stop of Tab, and the chip they come to is scrolled into view.
    pub(super) fn draw(
        &self,
        tokens: &Tokens,
        model: &ShellModel,
        uploads: &[Upload],
    ) -> ScrollVertical {
        if self.seen.swap(uploads.len(), Ordering::Relaxed) < uploads.len() {
            self.scroll.scroll_to_bottom_pending();
        }
        let mut chips = Row::new()
            .id("composer-uploads")
            .arrows()
            .width(FILL)
            .wrap()
            .spacing(CHIP_GAP);
        for upload in uploads {
            chips = chips.child(upload_chip(tokens, model, upload));
        }
        ScrollVertical::new(chips)
            .id("composer-uploads-scroll")
            .with_scroll_state(self.scroll.clone())
            .scrollbar(scrollbar(tokens))
            .width(FILL)
            .max_height(ROWS_HEIGHT)
    }
}

/// What stands at the start of the chip of an attached file: the small
/// copy of an image once there is one, and until then, and for every other
/// file, the sign of what the file is: the one the message list draws for
/// it too.
fn upload_sign(tokens: &Tokens, upload: &Upload) -> Row {
    let sign = Row::new()
        .id(format!("upload-{}-icon", upload.id))
        .class(upload.kind.slug())
        .align_items(Alignment::Center)
        .justify(Justify::Center);
    match &upload.picture {
        Some(picture) => sign
            .class("picture")
            .size(UPLOAD_PICTURE, UPLOAD_PICTURE)
            .rounded(UPLOAD_PICTURE_RADIUS)
            .clip()
            .child(
                pictured(picture)
                    .fit(PictureFit::Cover)
                    .size_px(UPLOAD_PICTURE, UPLOAD_PICTURE),
            ),
        None => sign.child(icon(file_icon(upload.kind), 14.0, tokens.text_secondary)),
    }
}

/// A file attached to the message being written: what it is, its name, how
/// far the party has it, and the cross that takes it off.
fn upload_chip(tokens: &Tokens, model: &ShellModel, upload: &Upload) -> Row {
    let detail = match upload.state {
        Transfer::Idle | Transfer::Done => upload.size.clone(),
        Transfer::Running(percent) => msg::common_percent(percent),
        Transfer::Failed => msg::chat_file_not_sent().to_owned(),
    };
    let detail_color = if upload.state == Transfer::Failed {
        tokens.danger_label
    } else {
        tokens.text_muted
    };
    let chip = surfaced!(
        Row::new()
            .id(format!("upload-{}", upload.id))
            .height(UPLOAD)
            .max_width(UPLOAD_WIDEST)
            .padding_custom(Padding::new().left(10.0).right(5.0))
            .spacing(8.0)
            .align_items(Alignment::Center),
        tokens.chip
    )
    .child(upload_sign(tokens, upload))
    .child(file_name(
        TextRole::Label,
        tokens.text,
        &upload.name,
        format!("upload-{}-name", upload.id),
    ))
    .child(
        figures(fixed(TextRole::Caption, detail_color, &detail))
            .id(format!("upload-{}-detail", upload.id)),
    )
    .child(
        icon_button(
            tokens,
            Icon::Close,
            11.0,
            tokens.text_muted,
            (22.0, 22.0),
            6.0,
            tokens.tile.fill,
        )
        .id(format!("upload-{}-remove", upload.id))
        .on_click(model.command(Command::RemoveUpload(upload.id)))
        .named(&msg::control_remove_upload(&upload.name)),
    );
    match upload.state {
        Transfer::Running(_) => chip.class("running"),
        Transfer::Failed => chip.class("failed"),
        Transfer::Idle | Transfer::Done => chip,
    }
}
