//! The messages of a channel, of which only those near the view are built.
//!
//! The list stands at its end and stays there while messages come; once the
//! user went up it stands still, and a round button leads back. Said here is
//! when to go to the end, what came while nobody looked, and where to go when
//! rows over the view changed. What of it is so says [`super::part`], and
//! which place shows the same as before [`super::place`].

use std::{
    collections::HashSet,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use lurq::{
    app::{ctx::Ctx, events::ScrollEvent},
    components::{Button, Column, Stack, VirtualizedList},
    core::Signal,
    layout::{
        Alignment,
        layout_kind::{Justify, KeyboardDismissal, ScrollState},
        text_style::TextAlign,
    },
    node::{Element, HitTestBehavior},
};

use super::{
    message::{ChatLine, ChatLineProps},
    part::{Change, Item, Listed, Part, key_of},
    place::{Heights, Held},
};
use crate::{
    commands::Command,
    components::{
        control::{Grouped, Named},
        icon::Icon,
        phone::{
            buttons::icon_target,
            frame::{GAP, TARGET},
            long_list::indicator,
            navigation::Navigation,
            rows::{DOT, dot},
        },
        surface::FILL,
    },
    model::{ChannelId, MessageId},
    msg,
    theme::{Surface, TextRole, Tokens, typography::paragraph},
    view_model::set_if_changed,
};

/// A list this near its end is at its end: what the toolkit holds there.
const AT_END: f32 = 2.0;

/// What the lines and the list say to each other.
pub(super) struct Shared {
    pub(super) heights: Heights,
    /// The messages that came at the end while it was looked at.
    fresh: Mutex<HashSet<MessageId>>,
    /// Goes up with every tap on something that leads to a message.
    leads: Signal<u64>,
}

impl Shared {
    fn fresh(&self) -> MutexGuard<'_, HashSet<MessageId>> {
        self.fresh.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `message` just came: yes to the first who asks.
    pub(super) fn came(&self, message: MessageId) -> bool {
        self.fresh().remove(&message)
    }

    /// Has the message that is lit brought into view, also a second time.
    pub(super) fn leads(&self) {
        self.leads.update(|times| *times += 1);
    }
}

/// Clones of one are the same.
impl PartialEq for Shared {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

/// Where the list stands.
struct Stand {
    scroll: ScrollState,
    /// So far from its end that the way back is offered.
    is_away: Signal<bool>,
    /// Messages came at the end since the user left it.
    has_news: Signal<bool>,
    last: Mutex<LastStand>,
    /// The line that keeps its place, until all over it is laid out.
    held: Mutex<Option<Held>>,
}

/// The place after the last layout.
#[derive(Clone, Copy)]
struct LastStand {
    at_end: bool,
    y: f32,
}

impl Stand {
    fn last(&self) -> MutexGuard<'_, LastStand> {
        self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn held(&self) -> MutexGuard<'_, Option<Held>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn goes_to_end(&self) {
        *self.held() = None;
        self.scroll.scroll_to_bottom_pending();
    }

    /// Keeps the line that is held where it was, by what is known of the
    /// lines over it by now.
    fn holds(&self, heights: &Heights, items: &[Item]) {
        let mut held = self.held();
        let y = self.scroll.scroll_y();
        let place = held.as_mut().and_then(|held| held.place(heights, items, y));
        match place {
            Some(y) => self.scroll.set_scroll_pending(0.0, y),
            None => *held = None,
        }
    }

    /// Looks at the list after a layout. Whether there has to be another one
    /// before it stands.
    fn is_laid_out(&self) -> bool {
        if self.slipped() {
            self.goes_to_end();
            return true;
        }
        let y = self.scroll.scroll_y();
        self.held().as_mut().map(|held| held.landed(y)).is_some()
    }

    /// Whether it was at its end after the last layout and nobody has moved
    /// it away since.
    fn is_at_end(&self) -> bool {
        let last = *self.last();
        let y = self.scroll.scroll_y();
        last.at_end && (last.y == y || self.under(y) <= AT_END)
    }

    /// What is under the view that begins at `y`.
    fn under(&self, y: f32) -> f32 {
        let scroll = &self.scroll;
        (scroll.content_height() - scroll.viewport_height() - y).max(0.0)
    }

    /// The view goes to `y`.
    fn moves(&self, y: f32) {
        let under = self.under(y);
        set_if_changed(&self.is_away, under > TARGET);
        if under <= AT_END {
            set_if_changed(&self.has_news, false);
        }
    }

    /// Whether it has to go to its end: it was there and nobody scrolled, but
    /// the keyboard took from its height, or it was shorter than its place
    /// and is no longer. A list that could scroll before is held at its end
    /// by the toolkit.
    fn slipped(&self) -> bool {
        if self.scroll.viewport_height() <= 0.0 {
            return false;
        }
        let y = self.scroll.scroll_y();
        let at_end = self.under(y) <= AT_END;
        let mut last = self.last();
        if last.at_end && !at_end && last.y == y {
            return true;
        }
        *last = LastStand { at_end, y };
        drop(last);
        self.moves(y);
        false
    }
}

/// The list of one channel. Another channel has another one.
pub(super) struct Messages {
    stand: Arc<Stand>,
    shared: Arc<Shared>,
    /// What the list was drawn with last.
    drawn: Mutex<Part>,
    /// Goes up when the list has to be laid out again.
    again: Signal<u32>,
}

impl Messages {
    pub(super) fn new(ctx: &mut Ctx) -> Self {
        let scroll = ScrollState::new();
        scroll.set_sticks_to_end(true);
        scroll.set_keyboard_dismissal(KeyboardDismissal::OnDrag);
        scroll.scroll_to_bottom_pending();
        Self {
            stand: Arc::new(Stand {
                scroll,
                is_away: ctx.signal(false),
                has_news: ctx.signal(false),
                last: Mutex::new(LastStand {
                    at_end: true,
                    y: 0.0,
                }),
                held: Mutex::default(),
            }),
            shared: Arc::new(Shared {
                heights: Heights::default(),
                fresh: Mutex::default(),
                leads: ctx.signal(0),
            }),
            drawn: Mutex::new(Part::none()),
            again: ctx.signal(0),
        }
    }

    /// The messages from the end up, over the whole of its place.
    pub(super) fn list(
        &self,
        ctx: &mut Ctx,
        tokens: &Tokens,
        navigation: &Navigation,
        channel: ChannelId,
        chat: Listed,
        is_lost: bool,
    ) -> Column {
        self.again.get();
        let (lit, has_older) = (chat.highlighted, chat.has_older);
        let items = self.follow(Part::of(chat), lit);
        let first = items.get(1).filter(|_| !has_older);
        let first = first.map(|item| item.key.clone());
        let stand = Arc::clone(&self.stand);
        let (navigation, shared) = (navigation.clone(), Arc::clone(&self.shared));
        let counted = Arc::clone(&shared);
        let list = VirtualizedList::new_shared(ctx, items)
            .with_scroll_state(self.stand.scroll.clone())
            .scrollbar(indicator(tokens))
            .estimate_height(move |item: &Item| counted.heights.of(item))
            .reveal_key(lit.map(key_of))
            .reveal_request(self.shared.leads.get())
            .on_scroll(move |event: ScrollEvent| {
                // The handler runs before the view moves.
                stand.moves(stand.scroll.scroll_y() - event.delta_y);
            })
            .width(FILL)
            .max_height(FILL)
            .mount_keyed::<ChatLine, _, _, _>(
                |item: &Item| item.key.clone(),
                move |item: &Item| ChatLineProps {
                    navigation: navigation.clone(),
                    channel,
                    key: item.key.clone(),
                    line: item.line.clone(),
                    is_first: first.as_ref() == Some(&item.key),
                    is_lost,
                    shared: Arc::clone(&shared),
                },
            );
        // A chat that is shorter than its place stands at the lower edge.
        Column::new()
            .id("phone-messages")
            .size(FILL, FILL)
            .justify(Justify::End)
            .arrows()
            .child(list)
    }

    /// Goes where what became of the chat asks for. Gives the lines to draw.
    fn follow(&self, now: Part, lit: Option<MessageId>) -> Arc<Vec<Item>> {
        let (stand, heights) = (&self.stand, &self.shared.heights);
        let mut drawn = self.drawn.lock().unwrap_or_else(PoisonError::into_inner);
        let change = Change::of(&drawn, &now);
        let before = std::mem::replace(&mut *drawn, now).items;
        let items = Arc::clone(&drawn.items);
        drop(drawn);
        let at_end = stand.is_at_end();
        match change {
            Change::None if before == items => {}
            Change::None if at_end => stand.goes_to_end(),
            Change::Newer { messages, is_own } if is_own || at_end => {
                *self.shared.fresh() = messages.into_iter().collect();
                stand.goes_to_end();
            }
            // What is lit is brought into view by the list.
            Change::Another if lit.is_none() => stand.goes_to_end(),
            Change::Another => *stand.held() = None,
            Change::None | Change::Newer { .. } => {
                if change != Change::None {
                    set_if_changed(&stand.has_news, true);
                }
                let mut held = stand.held();
                let on_its_way = held.as_ref().and_then(Held::on_its_way);
                let y = on_its_way.unwrap_or_else(|| stand.scroll.scroll_y());
                if let Some(next) = heights.held(&before, &items, y) {
                    *held = Some(next);
                }
            }
        }
        heights.follow(&items);
        stand.holds(heights, &items);
        items
    }

    /// The button that leads to the newest message, where that is far, and
    /// everywhere in an older part of the chat, which `has_newer` ones: its
    /// end looks like that of the chat, and nothing that comes shows there.
    pub(super) fn to_newest(
        &self,
        tokens: &Tokens,
        navigation: &Navigation,
        channel: ChannelId,
        has_newer: bool,
    ) -> Option<Element> {
        let (is_away, has_news) = (self.stand.is_away.get(), self.stand.has_news.get());
        if !is_away && !has_newer {
            return None;
        }
        let stand = Arc::clone(&self.stand);
        let again = self.again.clone();
        let look = Surface {
            radius: TARGET / 2.0,
            ..tokens.overlay_panel
        };
        let button = icon_target(tokens, (look, tokens.text), Icon::ArrowDown)
            .id("phone-to-newest")
            .on_click(navigation.on_press(move |navigation| {
                stand.goes_to_end();
                again.update(|times| *times += 1);
                // A part of the chat that is long ago makes place for its
                // end; at its end this changes nothing.
                navigation.model().dispatch(Command::SelectChannel(channel));
            }));
        Some(over_the_end(tokens, button, has_news))
    }

    pub(super) fn after_layout(&self) {
        if self.stand.is_laid_out() {
            self.again.update(|times| *times = times.wrapping_add(1));
        }
    }
}

/// `button` at the right end of the lower edge of the messages, with a dot
/// while there is something new.
fn over_the_end(tokens: &Tokens, button: Button, has_news: bool) -> Element {
    let mut place = Stack::new()
        .size(TARGET, TARGET)
        .child(button.named(msg::phone_to_newest()));
    if has_news {
        let news = Stack::new()
            .absolute(TARGET - DOT, 0.0, DOT, DOT)
            .pointer_events_none()
            .child(dot(tokens.accent).id("phone-news"));
        place = place.child(news);
    }
    Column::new()
        .key("to-newest")
        .absolute(0.0, 0.0, FILL, FILL)
        .hit_test(HitTestBehavior::ContentOnly)
        .padding(GAP)
        .align_items(Alignment::End)
        .justify(Justify::End)
        .child(place)
        .into()
}

/// What stands in place of the messages while they are on their way.
pub(super) fn on_their_way(tokens: &Tokens) -> Column {
    Column::new()
        .size(FILL, FILL)
        .padding(20.0)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .child(
            paragraph(TextRole::Body, tokens.text_muted, msg::phone_chat_loading())
                .id("phone-chat-loading")
                .text_align(TextAlign::Center),
        )
}

/// What stands in place of the messages of a channel nobody wrote in.
pub(super) fn nobody_wrote(tokens: &Tokens, may_write: bool) -> Column {
    let line = |role, color, words| {
        paragraph(role, color, words)
            .width(FILL)
            .text_align(TextAlign::Center)
    };
    let title = line(TextRole::Heading, tokens.text, msg::phone_chat_empty());
    let mut words = Column::new()
        .size(FILL, FILL)
        .padding(20.0)
        .spacing(4.0)
        .justify(Justify::End)
        .child(title.id("phone-chat-empty"));
    if may_write {
        let hint = line(
            TextRole::Body,
            tokens.text_muted,
            msg::phone_chat_empty_hint(),
        );
        words = words.child(hint.id("phone-chat-empty-hint"));
    }
    words
}
