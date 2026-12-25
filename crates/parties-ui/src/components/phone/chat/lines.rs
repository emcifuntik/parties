//! What stands between the messages and the composer: who is typing, what is
//! answered or edited, the files that wait to be sent, and over the end of
//! the messages the names of a mention.

use lurq::{
    app::events::MouseEvent,
    components::{Button, Column, Grid, Rect, Row, ScrollHorizontal, ScrollVertical, Stack},
    layout::{Alignment, grid::GridTrack, layout_kind::Justify},
    node::{Element, HitTestBehavior, border::Border, dimension::Dimension, padding::Padding},
    ui::PictureFit,
};

use crate::{
    commands::Command,
    components::{
        avatar::{AvatarLook, avatar},
        control::{Named, Role, Said, control},
        file_name::cut_name,
        icon::{Icon, icon},
        icon_button,
        mentions::pick_mention,
        message_facts::{file_icon, upload_detail},
        phone::{
            buttons::goes_on,
            frame::{Frame, GAP, ICON, MARGIN, TARGET},
            long_list::{indicator, no_bar},
            waits::turning_ring,
        },
        picture::picture as pictured,
        surface::{FILL, glass, surfaced},
    },
    model::{MentionPicker, MentionRow, Transfer, Upload},
    msg,
    theme::{
        Animated, Enter, Surface, TextRole, Tokens,
        tokens::{RADIUS_CHIP, RADIUS_CONTROL},
        typography::{excerpt, text},
    },
    view_model::{ComposerMode, ShellModel},
};

/// Height of the line that says who is typing.
const TYPING: f32 = 20.0;
/// Height of the row of the files.
const UPLOADS: f32 = 56.0;
/// The widest the card of a file gets, and what of its height it keeps.
const UPLOAD_WIDEST: f32 = 220.0;
/// The picture of a file, or of a member.
const PICTURE: f32 = 28.0;
/// The line under a file that fills as it goes out.
const PROGRESS: f32 = 2.0;
/// What the words of a file have to spare in their card.
const SPARE: f32 = 1.0;
/// Around the names of a mention.
const NAMES_PADDING: f32 = 4.0;

/// Who is typing. The first to go where the lines have no room.
pub(super) fn typing(tokens: &Tokens, line: &str) -> Row {
    Row::new()
        .key("typing")
        .width(FILL)
        .height(TYPING)
        .flex_shrink(1.0)
        .shrink_order(-2)
        .shrink_drop_below(TYPING)
        .padding_horizontal(GAP)
        .align_items(Alignment::Center)
        .entering(tokens.motion, Enter::Fade)
        .child(text(TextRole::Caption, tokens.text_muted, line).id("phone-typing"))
}

/// What the composer answers or edits, and the cross that gives it up.
/// Nothing for a new message.
pub(super) fn purpose(tokens: &Tokens, model: &ShellModel) -> Option<Row> {
    let (glyph, words, way_out) = match model.composer_mode() {
        ComposerMode::Writing => return None,
        ComposerMode::Replying(reply) => (
            Icon::Reply,
            msg::chat_replying_to(&reply.author),
            Command::CancelReply,
        ),
        ComposerMode::Editing => (
            Icon::Edit,
            msg::chat_editing().to_owned(),
            Command::CancelEdit,
        ),
    };
    let close = icon_button(
        tokens,
        Icon::Close,
        ICON,
        tokens.text_secondary,
        (TARGET, TARGET),
        RADIUS_CONTROL,
        tokens.row_hover.fill,
    )
    .id("phone-reply-cancel")
    .on_click(goes_on(model, way_out))
    .named(msg::common_cancel());
    let line = Row::new()
        .key("reply")
        .id("phone-reply")
        .width(FILL)
        .height(TARGET)
        .padding_left(MARGIN)
        .spacing(GAP)
        .align_items(Alignment::Center)
        .border_top(Border::inside(1.0, tokens.hairline))
        .entering(tokens.motion, Enter::Fade)
        .child(icon(glyph, 18.0, tokens.accent))
        .child(
            Row::new()
                .flex(1.0)
                .child(text(TextRole::Caption, tokens.text_secondary, &words)),
        )
        .child(close);
    Some(line)
}

/// The files that go with the message, beside each other as far as they
/// need, and after them that more `are_coming`. They go after the line of who is
/// typing where there is no room.
pub(super) fn uploads(tokens: &Tokens, model: &ShellModel, are_coming: bool) -> Option<Column> {
    let uploads = model.uploads();
    if uploads.is_empty() && !are_coming {
        return None;
    }
    let mut cards = Row::new()
        .height(UPLOADS)
        .padding_horizontal(GAP)
        .spacing(GAP)
        .align_items(Alignment::Center);
    for upload in &uploads {
        cards = cards.child(upload_card(tokens, model, upload));
    }
    if are_coming {
        let card = coming_card(tokens);
        cards = cards.child(if uploads.is_empty() {
            // The whole line comes.
            card
        } else {
            card.entering(tokens.motion, Enter::Fade)
        });
    }
    let line = ScrollHorizontal::new(cards)
        .scrollbar(no_bar())
        .id("phone-uploads")
        .width(FILL)
        .height(UPLOADS);
    let line = Column::new()
        .key("uploads")
        .width(FILL)
        .height(UPLOADS)
        .flex_shrink(1.0)
        .shrink_order(-1)
        .shrink_drop_below(UPLOADS)
        .entering(tokens.motion, Enter::Fade)
        .child(line);
    Some(line)
}

fn upload_card(tokens: &Tokens, model: &ShellModel, upload: &Upload) -> Grid {
    let id = upload.id;
    let sign: Element = match &upload.picture {
        Some(picture) => Stack::new()
            .size(PICTURE, PICTURE)
            .rounded(RADIUS_CHIP)
            .clip()
            .child(
                pictured(picture)
                    .fit(PictureFit::Cover)
                    .size_px(PICTURE, PICTURE),
            )
            .into(),
        None => Row::new()
            .size(PICTURE, PICTURE)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .child(icon(file_icon(upload.kind), ICON, tokens.text_secondary))
            .into(),
    };
    let detail_color = if upload.state == Transfer::Failed {
        tokens.danger_label
    } else {
        tokens.text_muted
    };
    let detail = text(TextRole::Micro, detail_color, &upload_detail(upload));
    let words = Column::new()
        .flex_shrink(1.0)
        .child(Row::new().child(cut_name(TextRole::Caption, tokens.text, &upload.name)))
        .child(detail.id(format!("phone-upload-{id}-detail")));
    // The card is as wide as its words, and by the rounding of the toolkit a
    // hair less is left for them: that would cut a text that has its room.
    let words = Row::new()
        .flex_shrink(1.0)
        .child(words)
        .child(Rect::new(SPARE, 1.0).flex_shrink(1.0).shrink_order(-1));
    let remove = icon_button(
        tokens,
        Icon::Close,
        ICON,
        tokens.text_secondary,
        (TARGET, TARGET),
        RADIUS_CONTROL,
        tokens.row_hover.fill,
    )
    .id(format!("phone-upload-{id}-remove"))
    .on_click(goes_on(model, Command::RemoveUpload(id)))
    .named(&msg::control_remove_upload(&upload.name));
    let card = Row::new()
        .height(TARGET)
        .max_width(UPLOAD_WIDEST)
        .padding_custom(Padding::new().left(10.0))
        .spacing(GAP)
        .align_items(Alignment::Center)
        .child(sign)
        .child(words)
        .child(remove);
    let surface = Surface {
        radius: RADIUS_CONTROL,
        ..tokens.card
    };
    // One cell, as wide as the card: the line under it is a share of that.
    let place = Grid::new()
        .columns([GridTrack::Auto])
        .key(format!("upload-{id}"))
        .height(TARGET)
        .max_width(UPLOAD_WIDEST)
        .clip();
    let place = surfaced!(place, surface)
        .id(format!("phone-upload-{id}"))
        .child(card.grid_column(0).grid_row(0));
    let Transfer::Running(percent) = upload.state else {
        return place;
    };
    let done = Rect::new(Dimension::Pct(f32::from(percent.min(100))), PROGRESS);
    let line = Column::new()
        .grid_column(0)
        .grid_row(0)
        .size(FILL, TARGET)
        .justify(Justify::End)
        .pointer_events_none()
        .child(
            done.background(tokens.accent)
                .id(format!("phone-upload-{id}-progress")),
        );
    place.child(line)
}

/// Says that files the user chose are not here yet. Neither how far they are is
/// known, nor can they be stopped.
fn coming_card(tokens: &Tokens) -> Row {
    let (says, hint) = (msg::phone_files_coming(), msg::phone_files_coming_hint());
    let ring = Row::new()
        .size(PICTURE, PICTURE)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .child(turning_ring(tokens, ICON));
    let words = Column::new()
        .child(text(TextRole::Caption, tokens.text, says))
        .child(text(TextRole::Micro, tokens.text_secondary, hint));
    let surface = Surface {
        radius: RADIUS_CONTROL,
        ..tokens.card
    };
    surfaced!(Row::new().key("coming").height(TARGET), surface)
        .id("phone-uploads-coming")
        .padding_custom(Padding::new().left(10.0).right(14.0))
        .spacing(GAP)
        .align_items(Alignment::Center)
        .role(Role::Status)
        .called(&msg::common_list_next(says, hint))
        .child(ring)
        .child(words)
}

/// The names of the mention that is being written, over the end of the
/// messages. A few are seen; the rest scrolls.
pub(super) fn names(
    tokens: &Tokens,
    frame: &Frame,
    model: &ShellModel,
    picker: &MentionPicker,
) -> Column {
    let mut rows = Column::new().width(FILL).padding(NAMES_PADDING);
    for (index, row) in picker.rows.iter().enumerate() {
        let is_chosen = index == picker.selected;
        rows = rows.child(name_row(tokens, model, (index, row), is_chosen));
    }
    let seen = picker.rows.len().min(frame.names_seen());
    let height = seen as f32 * TARGET + 2.0 * NAMES_PADDING;
    let list = ScrollVertical::new(rows)
        .scrollbar(indicator(tokens))
        .width(FILL)
        .height(height);
    let menu = glass(&tokens.menu, list)
        .id("phone-mentions")
        .width(FILL)
        .height(height)
        .entering(tokens.motion, Enter::MenuAbove)
        // A tap between two names is none on the messages.
        .on_click(|event: MouseEvent| event.stop_propagation());
    Column::new()
        .key("mentions")
        .absolute(0.0, 0.0, FILL, FILL)
        .hit_test(HitTestBehavior::ContentOnly)
        .padding_horizontal(GAP)
        .justify(Justify::End)
        .child(menu)
}

fn name_row(
    tokens: &Tokens,
    model: &ShellModel,
    (index, row): (usize, &MentionRow),
    is_chosen: bool,
) -> Button {
    let picture: Element = match &row.avatar {
        Some(picture) => avatar(tokens, picture, AvatarLook::plain(PICTURE)).into(),
        None => Row::new()
            .size(PICTURE, PICTURE)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .child(icon(Icon::Members, ICON, tokens.text_secondary))
            .into(),
    };
    let (model, input) = (model.clone(), model.composer_input());
    control(tokens)
        .id(format!("phone-mention-{index}"))
        .width(FILL)
        .height(TARGET)
        .padding_horizontal(GAP)
        .spacing(10.0)
        .align_items(Alignment::Center)
        .rounded(RADIUS_CONTROL)
        // The arrows of a keyboard go through the names from the field.
        .tab_stop(false)
        .selectable(is_chosen, tokens.row_selected, tokens.row_hover.fill)
        .on_click(move |event: MouseEvent| {
            event.stop_propagation();
            model.pressed(&event);
            pick_mention(&model, &input, Some(index));
        })
        .child(picture)
        .child(text(TextRole::Label, tokens.text, &row.name))
        .child(excerpt(TextRole::Caption, tokens.text_muted, &row.detail).flex(1.0))
}
