//! The composer at the bottom of the chat panel: attach, the draft, emoji,
//! send, and the list of names while a mention is being written.
//!
//! # Mentions
//!
//! Typing `@` opens a list of who can be mentioned; what is typed behind
//! the sign narrows it. The text and the caret are the toolkit's, so the
//! composer is what notices a mention: after an edit and after a key it
//! looks at the text before the caret ([`MentionQuery::at`]) and tells the
//! owner of the state when that changed, and only then. Typing that is no
//! mention sends nothing.
//!
//! While the list shows, the arrow keys move its choice, Enter and Tab
//! take it, and Escape closes it; the keys do nothing else then. A press
//! on a row takes that row, and leaves the keyboard in the text field.
//! The owner of the state puts the name into the text; the composer then
//! puts the caret behind it. The list goes when the keyboard leaves the
//! field.
//!
//! The list is a panel of the composer and not a lurq popup: its rows show
//! pictures, and the text field has to keep the keyboard.
//!
//! # The keyboard
//!
//! Enter sends, Shift+Enter starts a new line: the field grows with its
//! lines up to [`MAX_LINES`] and scrolls beyond. The keys are the
//! composer's only while the keyboard is in its field: the toolkit gives
//! a key to every handler of the window. Escape is not handled here at
//! all: the root of the window has the one handler for it, which leaves
//! the list of names, an edit or an answer in that order (`model::layer`).
//!
//! Wherever the user goes on typing, the caret is in the field: when the
//! chat comes on show, and whenever the view model sends the keyboard
//! here ([`ShellModel::composer_focus`]): after a message is sent, after
//! "Reply" and "Edit", after a name or an emoji is picked, after a file
//! is attached, in another channel, when a dialog closes. Never while a
//! dialog is open: the keyboard is the dialog's then.
//!
//! The text field is the view model's ([`ShellModel::composer_input`]),
//! so that the emoji picker can put an emoji where the caret is.

use std::sync::atomic::{AtomicU64, Ordering};

use lurq::{
    app::{
        component::Component,
        ctx::Ctx,
        events::{KeyboardEvent, MouseEvent, TextInputEvent},
    },
    components::{Button, Column, Row, Spacer, Stack, TextInputController, TextOverflow},
    layout::{Alignment, layout_kind::Justify},
    node::{Element, padding::Padding},
    ui::PictureFit,
};

use super::{
    avatar::{AvatarLook, avatar},
    control::{Named, Said, control, filled},
    file_name::file_name,
    icon::{Icon, icon},
    icon_button,
    message_list::file_icon,
    picture::picture as pictured,
    surface::{FILL, glass, surfaced},
    tokens,
};
use crate::{
    commands::Command,
    model::{MentionPicker, MentionQuery, MentionRow, Transfer, Upload},
    msg,
    theme::{
        Animated, TextRole, Tokens,
        tokens::RADIUS_CHIP,
        typography::{excerpt, figures, fixed, text, text_area},
    },
    view_model::{ComposerMode, ShellModel},
};

/// Height of the composer field while its text is one line.
const FIELD: f32 = 48.0;
/// The lines of text the field grows to before it scrolls.
const MAX_LINES: usize = 6;
/// Side of a button inside the field.
const BUTTON: f32 = 32.0;
/// The bar above the field that says what the composer answers or edits.
const MODE_BAR: f32 = 30.0;
/// A file attached to the message being written, and the space under the
/// row of them.
const UPLOAD: f32 = 32.0;
const UPLOAD_GAP: f32 = 8.0;
/// The side of the picture of an attached image, which stands in the place
/// of the sign of a file, and the rounding of its corners.
const UPLOAD_PICTURE: f32 = 22.0;
const UPLOAD_PICTURE_RADIUS: f32 = 5.0;
/// The widest the chip of a file gets; a longer name is cut in its middle.
const UPLOAD_WIDEST: f32 = 320.0;
/// The space around the composer: above it, at its sides, under it.
const MARGIN: (f32, f32, f32) = (2.0, 16.0, 16.0);
/// The mention list: its width, a row, the space around its rows, and how
/// far it stands above the composer.
const MENTIONS_WIDTH: f32 = 320.0;
const MENTION_ROW: f32 = 36.0;
const MENTIONS_PADDING: f32 = 6.0;
const MENTIONS_GAP: f32 = 4.0;

pub(crate) struct Composer {
    /// The text field: where its caret is, and the way to put it behind a
    /// mention that was taken from the list. The view model's.
    input: TextInputController,
    /// How often the keyboard had been sent to the composer when it last
    /// took it; `u64::MAX` before its first render, which takes it.
    focus_seen: AtomicU64,
}

/// Tells the owner of the state which mention is being written at `caret`
/// in `text`, when that is not what it holds already.
fn follow_mention(model: &ShellModel, text: &str, caret: usize) {
    let query = MentionQuery::at(text, caret);
    let held = model.mention_now();
    match (&query, &held) {
        (None, None) => return,
        (Some(query), Some(held)) => {
            if *query == held.query {
                return;
            }
            // What found nobody finds nobody when more is typed behind
            // it, and a list that was closed stays closed for its
            // mention: nothing to ask again.
            if held.rows.is_empty()
                && query.start == held.query.start
                && query.text.starts_with(&held.query.text)
            {
                return;
            }
        }
        _ => {}
    }
    model.dispatch(Command::SetMentionQuery(query));
}

/// Tells the owner of the state which mention is being written where the
/// caret of `input` stands now: after a key was released, after a press in
/// the text.
fn follow_caret(model: &ShellModel, input: &TextInputController) {
    // A field that is not on show, or in the middle of an input method's
    // composition, says nothing about its caret.
    let Ok(selection) = input.selection() else {
        return;
    };
    let text = model.draft_signal().get_untracked();
    // A selection is not a place a mention is written at.
    let caret = if selection.anchor.is_some() {
        usize::MAX
    } else {
        selection.caret
    };
    follow_mention(model, &text, caret);
}

/// Takes a row of the mention list, the chosen one or the one at `place`,
/// and puts the caret behind the name.
fn pick_mention(model: &ShellModel, input: &TextInputController, place: Option<usize>) {
    let Some(picker) = model.mention_now() else {
        return;
    };
    let Some(row) = picker.rows.get(place.unwrap_or(picker.selected)) else {
        return;
    };
    let draft = model.draft_signal().get_untracked();
    let (_, caret) = picker.query.complete(&draft, &row.name);
    model.dispatch(Command::PickMention(place));
    // The text is the new one by now. A field that is not on show, or in
    // the middle of an input method's composition, keeps its caret.
    let _ = input.select(caret, caret);
}

impl Component for Composer {
    type Props = ShellModel;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            input: ctx.props::<ShellModel>().composer_input(),
            focus_seen: AtomicU64::new(u64::MAX),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();

        // The keyboard comes here when the chat comes on show and when it
        // is sent here, unless a dialog has it: then it comes when the
        // dialog has closed.
        let asked = model.composer_focus();
        if !model.dialog_open() && self.focus_seen.swap(asked, Ordering::Relaxed) != asked {
            self.input.focus(ctx);
        }

        let side_button = |glyph: Icon| {
            icon_button(
                &tokens,
                glyph,
                18.0,
                tokens.text_secondary,
                (BUTTON, BUTTON),
                RADIUS_CHIP,
                tokens.tile.fill,
            )
        };
        let mode = model.composer_mode();
        let uploads = model.uploads();
        let mention = model.mention().filter(|picker| !picker.rows.is_empty());
        let can_send = uploads.iter().all(|upload| upload.state == Transfer::Done);
        let attach = model.clone();
        let files = model.clone();
        let keys = model.clone();
        let edited = model.clone();
        let released = model.clone();
        let pressed = model.clone();
        let left = model.clone();
        let (key_input, edit_input, release_input, press_input) = (
            self.input.clone(),
            self.input.clone(),
            self.input.clone(),
            self.input.clone(),
        );
        let emoji = model.clone();
        let draft = text_area(
            TextRole::Body,
            tokens.text,
            tokens.text_muted,
            model.draft_signal(),
        )
        .id("composer-input")
        .called(msg::chat_write_message())
        .rows(1, MAX_LINES)
        .controller(self.input.clone())
        .placeholder(msg::chat_write_message())
        .caret_color(tokens.accent)
        .selection_color(tokens.accent_line)
        .flex(1.0)
        .on_input(move |event: TextInputEvent| {
            // The edit has not been applied yet. It happens at the caret,
            // so what stands behind the caret stays: the caret will be
            // that far from the end of the new text. A key that deletes
            // forward is off by what it deleted; its release, which reads
            // the caret itself, puts that right.
            let Ok(selection) = edit_input.selection() else {
                return;
            };
            let behind = event
                .old_value()
                .len()
                .saturating_sub(selection.range().end);
            let text = event.new_value();
            follow_mention(&edited, text, text.len().saturating_sub(behind));
        })
        // The key has done what it does: the caret is where it left it.
        .on_key_up(move |_: KeyboardEvent| follow_caret(&released, &release_input))
        // A press in the text puts the caret somewhere else.
        .on_click(move |_: MouseEvent| follow_caret(&pressed, &press_input))
        // The keyboard went elsewhere: the keys are no longer the list's.
        .on_blur(move || {
            if left.mention_now().is_some() {
                left.dispatch(Command::SetMentionQuery(None));
            }
        })
        .on_key_down(move |event: KeyboardEvent| {
            // A key typed somewhere else is not the composer's.
            if !key_input.element_ref().focus_signal().get_untracked() {
                return;
            }
            // While the list of names shows, these keys are the list's.
            // Escape closes it by the rule of the layers.
            let listed = keys
                .mention_now()
                .is_some_and(|picker| !picker.rows.is_empty());
            if listed && !event.composing {
                let taken = match event.key.as_str() {
                    "ArrowDown" => {
                        keys.dispatch(Command::MoveMention(1));
                        true
                    }
                    "ArrowUp" => {
                        keys.dispatch(Command::MoveMention(-1));
                        true
                    }
                    "Enter" | "Tab" => {
                        pick_mention(&keys, &key_input, None);
                        true
                    }
                    _ => false,
                };
                if taken {
                    event.prevent_default();
                    return;
                }
            }
            // Enter sends. With Shift it is the field's: a new line. The
            // Enter that ends an input method's composition is neither.
            if event.key == "Enter" && !event.shift && !event.composing {
                event.prevent_default();
                keys.dispatch(Command::SendDraft);
            }
        });

        let send = model.clone();
        let field = surfaced!(
            Row::new()
                .id("composer")
                .width(FILL)
                // One line high, and higher with every line of the text.
                .min_height(FIELD)
                .padding_vertical((FIELD - BUTTON) / 2.0)
                .padding_horizontal(8.0)
                .spacing(6.0)
                .align_items(Alignment::Center),
            tokens.composer
        )
        .child(
            side_button(Icon::Attach)
                .id("composer-attach")
                .on_click(attach.command(Command::AttachFile))
                .named(msg::control_attach_file()),
        )
        .child(Row::new().flex(1.0).padding_left(2.0).child(draft))
        .child(
            side_button(Icon::Emoji)
                .id("composer-emoji")
                .ref_element(model.emoji_anchor())
                // A press here leaves the caret where it is: the emoji
                // goes there.
                .on_click(move |event: MouseEvent| {
                    event.stop_propagation();
                    emoji.pressed(&event);
                    emoji.toggle_emoji_picker();
                })
                .named(msg::control_emoji()),
        )
        .child(
            filled(&tokens)
                .id("composer-send")
                .size(BUTTON, BUTTON)
                .align_items(Alignment::Center)
                .justify(Justify::Center)
                .rounded(tokens.send.radius)
                .on_click(move |event: MouseEvent| {
                    send.pressed(&event);
                    send.dispatch(Command::SendDraft);
                })
                .child(icon(Icon::Send, 16.0, tokens.on_accent))
                // A file still on its way holds the message back.
                .opacity(if can_send { 1.0 } else { 0.45 })
                .class(if can_send { "ready" } else { "inert" })
                .named(msg::control_send()),
        );

        let (top, side, bottom) = MARGIN;
        let column = Column::new().width(FILL).padding_custom(
            Padding::new()
                .top(top)
                .right(side)
                .bottom(bottom)
                .left(side),
        );
        // The files of the message stand between the bar and the field.
        let field: Element = if uploads.is_empty() {
            field.into()
        } else {
            let mut row = Row::new()
                .id("composer-uploads")
                .width(FILL)
                .height(UPLOAD)
                .spacing(8.0);
            for upload in &uploads {
                row = row.child(upload_chip(&tokens, &files, upload));
            }
            Column::new()
                .width(FILL)
                .spacing(UPLOAD_GAP)
                .child(row)
                .child(field)
                .into()
        };
        let column = match &mode {
            ComposerMode::Writing => column.child(field),
            ComposerMode::Replying(reply) => column
                .child(mode_bar(
                    &tokens,
                    &model,
                    Icon::Reply,
                    (&msg::chat_replying_to(&reply.author), &reply.excerpt),
                    Command::CancelReply,
                ))
                .child(field),
            ComposerMode::Editing => column
                .child(mode_bar(
                    &tokens,
                    &model,
                    Icon::Edit,
                    (msg::chat_editing(), ""),
                    Command::CancelEdit,
                ))
                .child(field),
        };
        // The list of names stands above the composer, over the messages:
        // it takes no room of its own, so nothing moves when it shows.
        let stack = Stack::new().width(FILL).overflow_visible().child(column);
        match mention {
            Some(picker) => stack.child(mention_list(&tokens, &model, &self.input, &picker)),
            None => stack,
        }
    }
}

/// The bar above the field: what the composer answers or edits, and the
/// cross that gives it up.
fn mode_bar(
    tokens: &Tokens,
    model: &ShellModel,
    glyph: Icon,
    (label, quote): (&str, &str),
    way_out: Command,
) -> Row {
    Row::new()
        .id("composer-mode")
        .width(FILL)
        .height(MODE_BAR)
        .padding_custom(Padding::new().left(12.0).right(4.0))
        .spacing(8.0)
        .align_items(Alignment::Center)
        .child(icon(glyph, 14.0, tokens.text_muted))
        .child(
            text(TextRole::CaptionStrong, tokens.text_secondary, label).id("composer-mode-label"),
        )
        .child(
            // The start of the message above, which has all of it.
            excerpt(TextRole::Caption, tokens.text_muted, quote).flex(1.0),
        )
        .child(Spacer::new().width(4.0))
        .child(
            icon_button(
                tokens,
                Icon::Close,
                12.0,
                tokens.text_muted,
                (22.0, 22.0),
                6.0,
                tokens.tile.fill,
            )
            .id("composer-mode-cancel")
            .on_click(model.command(way_out))
            .named(msg::common_cancel()),
        )
}

/// The list of names, on the glass of a menu, with its bottom edge a
/// little above the composer.
fn mention_list(
    tokens: &Tokens,
    model: &ShellModel,
    input: &TextInputController,
    picker: &MentionPicker,
) -> Stack {
    let mut rows = Column::new()
        .width(FILL)
        .height(FILL)
        .padding(MENTIONS_PADDING);
    for (index, row) in picker.rows.iter().enumerate() {
        rows = rows.child(mention_row(
            tokens,
            model,
            input,
            (index, row),
            index == picker.selected,
        ));
    }
    let height = picker.rows.len() as f32 * MENTION_ROW + MENTIONS_PADDING * 2.0;
    let holds = model.clone();
    glass(&tokens.menu, rows)
        .id("mention-list")
        .absolute(
            MARGIN.1,
            -(height + MENTIONS_GAP - MARGIN.0),
            MENTIONS_WIDTH,
            height,
        )
        // A press on the list leaves the keyboard where it is: in the
        // text field, whose mention the list is for.
        .focusable(false)
        // A press inside the list is not a press on what lies under it.
        // A message there heard it and let go of the keyboard.
        .on_mouse_down(move |_: MouseEvent| holds.hold_on())
        .on_click(|event: MouseEvent| event.stop_propagation())
}

/// One name of the list: who it is, and beside the name what tells two of
/// the same name apart. The chosen row is lit.
fn mention_row(
    tokens: &Tokens,
    model: &ShellModel,
    input: &TextInputController,
    (index, row): (usize, &MentionRow),
    chosen: bool,
) -> Button {
    let hover = tokens.row_hover.fill;
    let (model, input) = (model.clone(), input.clone());
    let picture: Element = match &row.avatar {
        Some(picture) => avatar(tokens, picture, AvatarLook::plain(24.0)).into(),
        None => Row::new()
            .size(24.0, 24.0)
            .align_items(Alignment::Center)
            .justify(Justify::Center)
            .child(icon(Icon::Members, 16.0, tokens.text_secondary))
            .into(),
    };
    let entry = control(tokens)
        .id(format!("mention-row-{index}"))
        .class("mention-row")
        .width(FILL)
        .height(MENTION_ROW)
        .padding_horizontal(8.0)
        .spacing(10.0)
        .rounded(tokens.row_hover.radius)
        .align_items(Alignment::Center)
        // The arrows go through the names from the field, and Enter takes
        // the one that is lit: the caret never leaves it.
        .tab_stop(false)
        .selectable(chosen, tokens.row_selected, hover)
        .on_click(move |event: MouseEvent| {
            event.stop_propagation();
            pick_mention(&model, &input, Some(index));
        })
        .child(picture)
        .child(
            text(TextRole::Label, tokens.text, &row.name).id(format!("mention-row-{index}-name")),
        )
        .child(
            text(TextRole::Caption, tokens.text_muted, &row.detail)
                .text_overflow(TextOverflow::Elipsis)
                .flex(1.0),
        );
    if chosen { entry.class("chosen") } else { entry }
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
