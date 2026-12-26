//! The field a message is written into, with the buttons at its sides.
//!
//! The keyboard of a phone has one key at its end, and that starts a line;
//! sending is the button's. A keyboard that is connected has the keys of a
//! desktop: its Enter sends, and Shift with it starts a line. The two are
//! told apart by whether the keyboard of the device is up.
//!
//! What is pressed here leaves the keyboard where it is: the user goes on
//! writing.

use std::sync::{Mutex, PoisonError};

use lurq::{
    app::{
        component::Component,
        ctx::Ctx,
        events::{KeyboardEvent, MouseEvent, TextInputEvent},
        window::Haptic,
    },
    components::{Row, TextInput, TextInputController},
    layout::Alignment,
    node::Element,
};

use crate::{
    commands::Command,
    components::{
        control::{INERT, Named, Off, Said},
        icon::{Icon, icon},
        icon_button,
        mentions::{follow_caret, follow_mention, pick_mention},
        phone::{
            buttons::{able, goes_on},
            frame::{Frame, GAP, ICON, MARGIN, TARGET},
            navigation::Navigation,
        },
        surface::{FILL, surfaced},
        tokens,
    },
    model::{Chat, MessageId, Transfer},
    msg,
    theme::{
        Surface, TextRole, Tokens,
        tokens::{RADIUS_CONTROL, RADIUS_MENU},
        typography::{paragraph, text_area},
    },
    view_model::ComposerMode,
};

/// Height of the box around one line, and in a low window.
const BOX: f32 = 52.0;
const BOX_LOW: f32 = TARGET;
/// Space above and under the text in the box.
const OVER_TEXT: f32 = 11.0;
/// Space between a button and the edge of the box.
const SIDE: f32 = 4.0;
/// How much of the button to send shows while there is nothing to send.
const NOTHING_TO_SEND: f32 = 0.45;

#[derive(Clone, PartialEq)]
pub(super) struct ComposerProps {
    pub(super) navigation: Navigation,
    /// The name of the channel.
    pub(super) channel: String,
    /// The party is lost: what is written stays, and nothing goes out.
    pub(super) is_lost: bool,
    /// Files the user chose are on their way, to this chat or another one.
    pub(super) are_files_coming: bool,
}

pub(super) struct Composer {
    /// The field: where its caret is. The view model's.
    input: TextInputController,
    /// What the composer was for when it was drawn last.
    last: Mutex<Option<Purpose>>,
}

/// What the composer is for.
#[derive(Clone, Copy, PartialEq)]
enum Purpose {
    New,
    Answer(MessageId),
    Edit,
}

impl Purpose {
    const fn of(mode: &ComposerMode) -> Self {
        match mode {
            ComposerMode::Writing => Self::New,
            ComposerMode::Replying(reply) => Self::Answer(reply.message),
            ComposerMode::Editing => Self::Edit,
        }
    }
}

impl Component for Composer {
    type Props = ComposerProps;

    fn create(ctx: &mut Ctx) -> Self {
        let model = ctx.props::<ComposerProps>().navigation.model().clone();
        Self {
            input: model.composer_input(),
            last: Mutex::new(None),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let frame = Frame::of(ctx);
        let window = ctx.window();
        let props = ctx.props::<ComposerProps>().clone();
        let model = props.navigation.model().clone();
        let mode = model.composer_mode();
        self.follow(ctx, Purpose::of(&mode));

        let uploads = model.uploads();
        // Files wait for the message after the one that is edited.
        let is_editing = mode == ComposerMode::Editing;
        let files = !is_editing && !uploads.is_empty();
        let has_words = model
            .draft_signal()
            .with(|draft: &String| !draft.trim().is_empty());
        let are_here = is_editing || uploads.iter().all(|file| file.state == Transfer::Done);
        let can_send = (has_words || files) && are_here;

        let button = |glyph, color| {
            icon_button(
                &tokens,
                glyph,
                ICON,
                color,
                (TARGET, TARGET),
                RADIUS_CONTROL,
                tokens.row_hover.fill,
            )
        };
        // A file is attached where the platform lets the user choose one, one
        // choice after the other, whatever chat that is for.
        let attach = model.picks_files().then(|| {
            let attach = button(Icon::Attach, tokens.text_secondary).id("phone-attach");
            let can_add = uploads.len() < Chat::MAX_UPLOADS && !props.are_files_coming;
            able(attach, can_add, goes_on(&model, Command::AttachFile))
                .named(msg::control_attach_file())
        });
        let send = surfaced!(
            button(Icon::Send, tokens.on_accent).id("phone-send"),
            Surface {
                radius: RADIUS_CONTROL,
                ..tokens.send
            }
        );
        let send = if can_send {
            let send_draft = goes_on(&model, Command::SendDraft);
            send.on_click(move |event: MouseEvent| {
                window.haptic(Haptic::Light);
                send_draft(event);
            })
        } else {
            send.class("inert").opacity(NOTHING_TO_SEND).off()
        };

        let is_focused = self.input.element_ref().focus_signal().get();
        let border = if is_focused {
            tokens.accent_line
        } else {
            tokens.composer.border
        };
        let (least, over) = if frame.low && frame.keyboard_up {
            (BOX_LOW, 0.0)
        } else {
            (BOX, (BOX - TARGET) / 2.0)
        };
        let place = Row::new()
            .id("phone-composer")
            .width(FILL)
            // Higher with every line of the text.
            .min_height(least)
            .padding_vertical(over)
            .padding_right(SIDE)
            .padding_left(if attach.is_some() { SIDE } else { MARGIN })
            .spacing(GAP)
            .align_items(Alignment::End);
        let mut place = surfaced!(
            place,
            Surface {
                border,
                radius: RADIUS_MENU,
                ..tokens.composer
            }
        );
        if let Some(attach) = attach {
            place = place.child(attach);
        }
        let place = place
            .child(self.field(&tokens, &frame, &props).key("words"))
            .child(send.named(msg::control_send()));
        if props.is_lost {
            place.class("dim").opacity(INERT).inert(true)
        } else {
            place.opacity(1.0)
        }
    }
}

impl Composer {
    /// Sends the keyboard into the field once an answer or an edit began.
    fn follow(&self, ctx: &Ctx, now: Purpose) {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let before = last.replace(now);
        if now != Purpose::New && before.is_some_and(|before| before != now) {
            self.input.focus(ctx);
        }
    }

    fn field(&self, tokens: &Tokens, frame: &Frame, props: &ComposerProps) -> TextInput {
        let model = props.navigation.model();
        let (edited, released, pressed, left) =
            (model.clone(), model.clone(), model.clone(), model.clone());
        let (at_edit, at_release, at_press) =
            (self.input.clone(), self.input.clone(), self.input.clone());
        text_area(
            TextRole::Body,
            tokens.text,
            tokens.text_muted,
            model.draft_signal(),
        )
        .id("phone-composer-input")
        .called(msg::chat_write_message())
        .placeholder(&msg::phone_write_in(&props.channel))
        .rows(1, frame.lines_to_write())
        .controller(self.input.clone())
        .caret_color(tokens.accent)
        .selection_color(tokens.accent_line)
        .padding_vertical(OVER_TEXT)
        .flex(1.0)
        .on_input(move |event: TextInputEvent| {
            // The edit is not applied yet: what stands behind the caret
            // stays, so the caret will be that far from the new end.
            let Ok(selection) = at_edit.selection() else {
                return;
            };
            let old = event.old_value().len();
            let behind = old.saturating_sub(selection.range().end);
            let text = event.new_value();
            follow_mention(&edited, text, text.len().saturating_sub(behind));
        })
        .on_key_up(move |_: KeyboardEvent| follow_caret(&released, &at_release))
        .on_click(move |_: MouseEvent| follow_caret(&pressed, &at_press))
        .on_blur(move || {
            if left.mention_now().is_some() {
                left.dispatch(Command::SetMentionQuery(None));
            }
        })
        .on_key_down(self.keys(&props.navigation))
    }

    /// The keys of a connected keyboard.
    fn keys(&self, navigation: &Navigation) -> impl Fn(KeyboardEvent) + Send + Sync + 'static {
        let (navigation, input) = (navigation.clone(), self.input.clone());
        move |event: KeyboardEvent| {
            // The toolkit gives a key to every handler of the window.
            let is_here = input.element_ref().focus_signal().get_untracked();
            // On the keyboard of the device Return is a new line, whatever
            // else is on show.
            if !is_here || event.composing || navigation.is_keyboard_up() {
                return;
            }
            let model = navigation.model();
            let has_names = model
                .mention_now()
                .is_some_and(|picker| !picker.rows.is_empty());
            match event.key.as_str() {
                "ArrowDown" if has_names => model.dispatch(Command::MoveMention(1)),
                "ArrowUp" if has_names => model.dispatch(Command::MoveMention(-1)),
                "Enter" | "Tab" if has_names => pick_mention(model, &input, None),
                "Enter" if !event.shift => model.dispatch(Command::SendDraft),
                _ => return,
            }
            event.prevent_default();
        }
    }
}

/// What stands in the place of the composer where the user may only read.
pub(super) fn may_not_write(tokens: &Tokens) -> Row {
    let place = Row::new()
        .id("phone-may-not-write")
        .width(FILL)
        .min_height(BOX)
        .padding(14.0)
        .spacing(10.0)
        .align_items(Alignment::Center);
    let surface = Surface {
        radius: RADIUS_MENU,
        ..tokens.composer
    };
    surfaced!(place, surface)
        .child(icon(Icon::Lock, 18.0, tokens.text_muted))
        .child(
            paragraph(
                TextRole::Detail,
                tokens.text_muted,
                msg::phone_may_not_write(),
            )
            .flex(1.0),
        )
}
