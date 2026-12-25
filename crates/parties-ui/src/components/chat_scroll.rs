//! Where the list of messages is scrolled, by itself: it follows the newest
//! message while the end is in view, and keeps what the user reads where it
//! is on the screen while they are further up.
//!
//! The toolkit keeps an offset from the top of the content, so whatever
//! happens above the messages on show would move them. After every layout
//! the list looks where the first message on show went ([`settle`]) and
//! scrolls by as much, in the frame that laid it out: older messages above,
//! rows that left at the top, a message that was edited or deleted, a
//! picture that got its size.
//!
//! [`settle`]: ChatScroll::settle

use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard, PoisonError},
};

use lurq::{
    app::ctx::Ctx,
    components::{Column, Row, ScrollVertical},
    core::{ElementRef, Signal},
    layout::layout_kind::ScrollState,
};

use crate::{
    commands::Command,
    model::{ChannelId, Chat, ChatItem, MessageId, Unseen},
};

/// How far above the end the end still counts as in view: less than a
/// message of one line is out of view then.
const END_NEAR: f32 = 24.0;
/// Places closer than this are the same place: what adding up the heights
/// of many rows gets wrong.
const SAME: f32 = 0.05;

pub(crate) struct ChatScroll {
    state: ScrollState,
    /// The area the messages are seen through.
    view: ElementRef,
    /// The rows in it, all of them.
    content: ElementRef,
    /// Changes when the list scrolled itself after a layout: the frame is
    /// laid out again then, and never shows the messages out of place.
    settled: Signal<u32>,
    /// The end was at least as far away as the list is high since it was
    /// last in view.
    far: Signal<bool>,
    laid: Mutex<Laid>,
}

/// The list as the last layout left it.
#[derive(Default)]
struct Laid {
    /// The chat it shows and how often the user was taken to its end
    /// ([`ChatEnd::returns`](crate::model::ChatEnd)).
    chat: Option<(ChannelId, u32)>,
    /// The messages the next layout has.
    rows: HashMap<MessageId, ElementRef>,
    /// The messages the last layout had, from the top, each with where it
    /// began in the content.
    tops: Vec<(MessageId, f32)>,
    /// How far the content was scrolled.
    place: f32,
    /// How far it could be.
    end: f32,
    /// The next layout shows the end, wherever the list was.
    opens: bool,
    /// Whether the end is in view, as the core has it.
    known: bool,
    /// Whether the end is in view, as the list said last.
    told: bool,
    /// The way to the newest message is offered: once it is, until the end
    /// is in view.
    offered: bool,
}

impl ChatScroll {
    pub(crate) fn new(ctx: &mut Ctx) -> Self {
        let state = ScrollState::new();
        // At the very end the toolkit follows by itself, in one layout.
        state.set_sticks_to_end(true);
        let (view, content) = (watched(), watched());
        Self {
            state,
            view,
            content,
            settled: ctx.signal(0),
            far: ctx.signal(false),
            laid: Mutex::default(),
        }
    }

    fn laid(&self) -> MutexGuard<'_, Laid> {
        self.laid.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the chat that is drawn now. Another chat opens at its end, and
    /// so does one whose end the user was taken to.
    pub(crate) fn show(&self, chat: &Chat) {
        // Read so that the panel is drawn anew when it changes.
        let _ = self.settled.get();
        let mut laid = self.laid();
        let showing = Some((chat.channel, chat.end.returns));
        let opens = laid.chat != showing;
        if opens {
            laid.chat = showing;
            laid.opens = true;
            laid.offered = false;
            self.state.scroll_to_bottom_pending();
        }
        if opens || laid.known != chat.end.in_view {
            laid.known = chat.end.in_view;
            laid.told = chat.end.in_view;
        }
        let at_end = chat.end.in_view && !chat.has_newer;
        let far = self.far.get();
        laid.offered =
            !at_end && (laid.offered || far || chat.has_newer || chat.unseen != Unseen::Nothing);
        let mut before = core::mem::take(&mut laid.rows);
        laid.rows = messages(chat)
            .map(|id| (id, before.remove(&id).unwrap_or_else(watched)))
            .collect();
    }

    /// Whether the way to the newest message is offered in the chat that is
    /// drawn now.
    pub(crate) fn offers_newest(&self) -> bool {
        self.laid().offered
    }

    /// The list, for what lies over it and takes its wheel.
    pub(crate) fn state(&self) -> ScrollState {
        self.state.clone()
    }

    /// The row of a message, whose place the list keeps.
    pub(crate) fn row(&self, message: MessageId, row: Row) -> Row {
        match self.laid().rows.get(&message) {
            Some(place) => row.ref_element(place.clone()),
            None => row,
        }
    }

    /// The area that scrolls the messages.
    pub(crate) fn area(&self, rows: Column) -> ScrollVertical {
        ScrollVertical::new(rows.ref_element(self.content.clone()))
            .with_scroll_state(self.state.clone())
            .ref_element(self.view.clone())
    }

    /// Puts the list where it belongs after a layout, and says so when the
    /// end came into view or left it.
    pub(crate) fn settle(&self) -> Option<Command> {
        let mut laid = self.laid();
        let (channel, _) = laid.chat?;
        let now = self.state.scroll_y();
        let end = (self.state.content_height() - self.state.viewport_height()).max(0.0);
        let above = self.content.bounds().y;
        let mut tops: Vec<(MessageId, f32)> = laid
            .rows
            .iter()
            .map(|(id, row)| (*id, row.bounds().y - above))
            .collect();
        tops.sort_by(|a, b| a.1.total_cmp(&b.1));

        // Where the user had the list, and where a wheel was taking it. A
        // content that got shorter than the list was scrolled cut that off.
        let cut = laid.place > end && end - now <= SAME;
        let (had, going) = if cut {
            (laid.place, laid.place)
        } else {
            (now, self.state.scroll_target().1)
        };
        let place = if laid.opens {
            end
        } else if laid.end - going <= END_NEAR {
            let same_end = (laid.end - end).abs() <= SAME;
            if same_end { now } else { end }
        } else {
            match shift(&laid.tops, &tops, (had, self.state.viewport_height())) {
                Some(by) => (had + by).clamp(0.0, end),
                // Another stretch of the chat: nothing of it was read yet.
                None => end,
            }
        };
        if (place - now).abs() > SAME {
            self.state.set_scroll(0.0, place);
            self.settled.update(|times| *times = times.wrapping_add(1));
        }
        (laid.tops, laid.place, laid.end) = (tops, place, end);
        laid.opens = false;

        let in_view = end - place <= END_NEAR;
        let far =
            !in_view && (self.far.get_untracked() || end - place >= self.state.viewport_height());
        if self.far.get_untracked() != far {
            self.far.set(far);
        }
        (in_view != laid.told).then(|| {
            laid.told = in_view;
            Command::ChatEndInView { channel, in_view }
        })
    }
}

/// An element whose place is looked at after a layout, before the frame is
/// painted: the toolkit lays the frame out again for what changes then only
/// where something is watched.
fn watched() -> ElementRef {
    let element = ElementRef::new();
    element.observe_rect_before_paint(|_| {});
    element
}

fn messages(chat: &Chat) -> impl Iterator<Item = MessageId> {
    chat.items.iter().filter_map(|item| match item {
        ChatItem::Message(entry) => Some(entry.id),
        _ => None,
    })
}

/// How far down the content what the user reads went from one layout to the
/// next: the first message that began in view, or the one under it that is
/// still there, or else the one above. A list scrolled to `place` shows
/// `height` of its content. `None` when none of the messages is left.
fn shift(
    before: &[(MessageId, f32)],
    after: &[(MessageId, f32)],
    (place, height): (f32, f32),
) -> Option<f32> {
    if before.is_empty() {
        return Some(0.0);
    }
    let begins = before.partition_point(|(_, top)| *top < place - SAME);
    // A message higher than the view has no other that begins in it.
    let read = match before.get(begins) {
        Some((_, top)) if *top < place + height => begins,
        _ => begins.saturating_sub(1),
    };
    let after: HashMap<MessageId, f32> = after.iter().copied().collect();
    let (above, from) = before.split_at(read);
    from.iter()
        .chain(above.iter().rev())
        .find_map(|(id, top)| after.get(id).map(|now| now - top))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(tops: &[(u64, f32)]) -> Vec<(MessageId, f32)> {
        tops.iter()
            .map(|(id, top)| (MessageId(*id), *top))
            .collect()
    }

    #[test]
    fn what_is_read_is_the_first_message_that_begins_in_view() {
        let before = rows(&[(1, 0.0), (2, 100.0), (3, 200.0), (4, 300.0)]);
        // The second began above the view and got higher: the third is what
        // stays where it is.
        let after = rows(&[(1, 0.0), (2, 100.0), (3, 260.0), (4, 360.0)]);
        assert_eq!(shift(&before, &after, (150.0, 200.0)), Some(60.0));
    }

    #[test]
    fn a_message_higher_than_the_view_is_what_is_read() {
        let before = rows(&[(1, 0.0), (2, 100.0), (3, 900.0)]);
        let after = rows(&[(1, 50.0), (2, 150.0), (3, 990.0)]);
        assert_eq!(shift(&before, &after, (300.0, 200.0)), Some(50.0));
    }

    #[test]
    fn a_message_that_is_gone_leaves_its_place_to_the_one_under_it() {
        let before = rows(&[(1, 0.0), (2, 100.0), (3, 200.0)]);
        let gone = rows(&[(1, 0.0), (3, 100.0)]);
        assert_eq!(shift(&before, &gone, (90.0, 200.0)), Some(-100.0));
        // The last one gone, the one above holds the place.
        let last = rows(&[(1, 30.0)]);
        assert_eq!(shift(&before, &last, (190.0, 200.0)), Some(30.0));
        assert_eq!(shift(&before, &rows(&[(9, 0.0)]), (90.0, 200.0)), None);
    }
}
