//! The chat panel: channel header, message list, composer.

use lurq::{
    app::{
        component::Component,
        ctx::Ctx,
        events::{MouseButton, MouseEvent},
    },
    components::{Button, Column, Placement, Rect, Row, Stack, Text},
    core::ElementRef,
    layout::{Alignment, layout_kind::ShrinkLimit},
    node::{Element, HitTestBehavior, border::Border, padding::Padding},
};

use super::{
    Arrivals,
    chat_drawer::{drawer_layer, lit, over},
    chat_scroll::ChatScroll,
    composer::Composer,
    control::{Grouped, Named, hangs},
    emoji_picker::{self, EmojiPickerView},
    icon::{Icon, icon},
    icon_button, menu_above, menu_below,
    message_list::{listed, message_list, message_menu, typing_line},
    picture_menu::{chat_picture_menu, picture_popup},
    surface::{FILL, surfaced},
    to_newest::{Messages, ToNewest, ToNewestProps},
    tokens,
};
use crate::{
    commands::Command,
    model::{ChannelId, Chat, ChatDrawer, EmojiTarget, MessageId},
    msg,
    theme::{TextRole, Tokens, tokens::RADIUS_CONTROL, typography::text},
    view_model::ShellModel,
};

/// Height of the channel header.
const HEADER: f32 = 52.0;
/// How far above its button the emoji picker hangs: over the edge of the
/// composer, and a gap.
const EMOJI_LIFT: f32 = 16.0;
/// Side of a header action button.
const ACTION: f32 = 32.0;
/// The least width the topic of a channel is shown at: narrower, it goes.
const TOPIC_LEAST: f32 = 160.0;

pub(crate) struct ChatPanel {
    model: ShellModel,
    /// Where the list of messages is.
    scroll: ChatScroll,
    /// The message the menu of a message hangs from.
    menu: ElementRef,
    /// The messages the channel was opened with: the ones that come
    /// later come in with a motion.
    arrivals: Arrivals<ChannelId, MessageId>,
}

impl Component for ChatPanel {
    type Props = ShellModel;

    fn create(ctx: &mut Ctx) -> Self {
        Self {
            model: ctx.props::<ShellModel>().clone(),
            scroll: ChatScroll::new(ctx),
            menu: ElementRef::new(),
            arrivals: Arrivals::new(),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let tokens = tokens(ctx);
        let model = ctx.props::<ShellModel>().clone();
        let chat = model.chat();
        let emoji = model.emoji_target();

        self.scroll.show(&chat);

        let mut column = Column::new()
            .id("chat")
            .width(FILL)
            .height(FILL)
            .child(header(&tokens, &model, &chat, model.members_panel_open()))
            .child(
                Stack::new()
                    .id("chat-messages")
                    .width(FILL)
                    .flex(1.0)
                    .child(message_list(
                        &tokens,
                        &model,
                        &chat,
                        (&self.scroll, &self.menu, &model.picture_origin()),
                        &self.arrivals.opened_with(chat.channel, || listed(&chat)),
                        match emoji {
                            Some(EmojiTarget::Reaction(message)) => Some(message),
                            _ => None,
                        },
                    ))
                    .child(self.to_newest(ctx, &chat)),
            );
        if let Some(line) = chat.typing_line() {
            column = column.child(typing_line(&tokens, &line));
        }
        // The menu of a message hangs under it, from its left edge.
        if let Some(entry) = chat.menu.and_then(|id| chat.message(id)) {
            column = column.child(
                hangs(
                    ctx,
                    &model,
                    self.menu.clone(),
                    model.message_menu_signal(),
                    menu_below(&tokens, message_menu(&tokens, &model, &chat, entry)),
                )
                .placement(Placement::BottomStart)
                .offset(48.0, 4.0),
            );
        }
        // The menu of a picture; the one in the viewer is the viewer's.
        if let Some(menu) = model
            .picture_menu()
            .filter(|_| !model.picture_viewer_open())
            .and_then(|id| chat.picture(id))
            .map(|picture| chat_picture_menu(&tokens, &model, picture.id(), picture.download()))
        {
            let (_, origin) = model.picture_origin();
            column = column.child(picture_popup(ctx, &tokens, &model, origin, menu));
        }
        // The emoji picker: above the emoji button of the composer for
        // the message being written, under the message for a reaction.
        if let Some(target) = emoji {
            let (width, height) = emoji_picker::SIZE;
            let opening = model.emoji_opening();
            let picker = Stack::new()
                .id(format!("emoji-popup-{opening}"))
                .size(width, height)
                .child(ctx.mount_keyed::<EmojiPickerView>(
                    &format!("emoji-picker-{opening}"),
                    model.clone(),
                ));
            let popup = match target {
                EmojiTarget::Draft => hangs(
                    ctx,
                    &model,
                    model.emoji_anchor(),
                    model.emoji_open_signal(),
                    menu_above(&tokens, picker),
                )
                .placement(Placement::TopEnd)
                .offset(0.0, EMOJI_LIFT),
                EmojiTarget::Reaction(_) => hangs(
                    ctx,
                    &model,
                    self.menu.clone(),
                    model.emoji_open_signal(),
                    menu_below(&tokens, picker),
                )
                .placement(Placement::BottomStart)
                .offset(48.0, 4.0),
            };
            column = column.child(popup);
        }
        // A list of the header lies over the messages and the composer.
        let layer = chat
            .drawer
            .as_ref()
            .map(|drawer| drawer_layer(&tokens, &model, drawer, HEADER));
        // The composer is the same one whatever stands above it: a line
        // that says who is typing, a menu or the picker come and go, and
        // the text being written keeps its caret and the keyboard.
        over(
            column.child(ctx.mount_keyed::<Composer>("composer", model.clone())),
            layer,
        )
    }

    fn after_layout(&self) {
        if let Some(command) = self.scroll.settle() {
            self.model.dispatch(command);
        }
    }
}

impl ChatPanel {
    /// The button to the newest message, over the messages.
    fn to_newest(&self, ctx: &mut Ctx, chat: &Chat) -> Stack {
        let props = ToNewestProps {
            model: self.model.clone(),
            shown: self.scroll.offers_newest().then_some(chat.unseen),
            messages: Messages(self.scroll.state()),
        };
        Stack::new()
            .absolute(0.0, 0.0, FILL, FILL)
            .hit_test(HitTestBehavior::ContentOnly)
            .child(ctx.mount_keyed::<ToNewest>(&format!("to-newest-{}", chat.channel.0), props))
    }
}

fn header(tokens: &Tokens, model: &ShellModel, chat: &Chat, members_open: bool) -> Row {
    let action = |glyph: Icon| {
        icon_button(
            tokens,
            glyph,
            18.0,
            tokens.text_secondary,
            (ACTION, ACTION),
            RADIUS_CONTROL,
            tokens.row_hover.fill,
        )
    };
    let members = if members_open {
        surfaced!(
            icon_button(
                tokens,
                Icon::Members,
                18.0,
                tokens.text,
                (ACTION, ACTION),
                RADIUS_CONTROL,
                tokens.tile_on.fill,
            ),
            tokens.tile_on
        )
        .class("on")
    } else {
        action(Icon::Members)
    };

    Row::new()
        .id("chat-header")
        .width(FILL)
        .height(HEADER)
        .padding_custom(Padding::new().right(10.0).left(18.0))
        .spacing(10.0)
        .align_items(Alignment::Center)
        .border_bottom(Border::inside(1.0, tokens.hairline))
        // What names the channel takes what the buttons leave, and gives
        // way inside its own row: the buttons stand at the right edge
        // whatever went. (A row that had to give way has nothing left to
        // grow: a space between the name and the buttons would not open
        // again once the topic was gone.)
        .child(
            Row::new()
                .flex(1.0)
                .spacing(10.0)
                .align_items(Alignment::Center)
                .child(icon(Icon::Hash, 18.0, tokens.text_muted))
                .child(header_title(tokens, "chat-title", &chat.name))
                .child(header_topic(tokens, "chat-topic", &chat.topic)),
        )
        .child(
            Row::new()
                .spacing(4.0)
                .align_items(Alignment::Center)
                .arrows()
                .child(
                    header_list(
                        tokens,
                        model,
                        action(Icon::Pin),
                        matches!(chat.drawer, Some(ChatDrawer::Pinned(_))),
                    )
                    .id("chat-pinned")
                    .on_click(model.command(Command::TogglePinned))
                    .named(msg::control_pinned()),
                )
                .child(
                    header_list(
                        tokens,
                        model,
                        action(Icon::Search),
                        matches!(chat.drawer, Some(ChatDrawer::Search(_))),
                    )
                    .id("chat-search")
                    .on_click(model.command(Command::ToggleSearch))
                    .named(msg::control_search()),
                )
                .child(
                    members
                        .id("chat-members")
                        .on_click(model.command(Command::ToggleMembersPanel))
                        .named(msg::control_members()),
                ),
        )
}

/// The name in the header of a channel or a room. It keeps to its whole
/// width while the topic beside it gives way, and is cut only once the
/// topic has gone: a topic held at its least width stands while anything
/// else of its line can still trim (lurq 0.82), and the name's first floor
/// is its whole width, so nothing of it is counted as able to trim.
pub(crate) fn header_title(tokens: &Tokens, id: &str, name: &str) -> Text {
    text(TextRole::HeadingPage, tokens.text, name)
        .shrink_limit(ShrinkLimit::ContentFirst)
        .id(id)
}

/// The topic in the header of a channel or a room, behind the line that
/// parts it from the name. It gives way before the name does, and ends in
/// an ellipsis; where the header has room for a few words of it at most,
/// it goes with its line: a topic nobody can read says nothing.
pub(crate) fn header_topic(tokens: &Tokens, id: &str, topic: &str) -> Row {
    Row::new()
        .spacing(10.0)
        .align_items(Alignment::Center)
        .flex_shrink(1.0)
        .shrink_order(-1)
        .shrink_drop_below(TOPIC_LEAST)
        .child(Rect::new(1.0, 16.0).background(tokens.divider))
        .child(text(TextRole::Detail, tokens.text_muted, topic).id(id))
}

/// A header button that opens a list: lit while its list is open.
fn header_list(tokens: &Tokens, model: &ShellModel, button: Button, open: bool) -> Button {
    let toggles = model.press_on_chat_drawer();
    let button = button.on_mouse_down(move |event: MouseEvent| {
        if event.button == MouseButton::Left {
            toggles();
        }
    });
    if open { lit(tokens, button) } else { button }
}
