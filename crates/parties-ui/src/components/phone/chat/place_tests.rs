//! Which place shows the same after rows came and went.

use super::*;
use crate::{
    components::phone::chat::part::{Listed, Part},
    model::{ChatItem, MessageId, SystemLine},
};

/// Every row is this high once it was laid out.
const ROW: f32 = 50.0;

fn line(id: u64) -> ChatItem {
    ChatItem::System(SystemLine {
        id: MessageId(id),
        parts: Vec::new(),
        time: String::new(),
    })
}

/// The lines with these numbers, under the one that every list begins with.
fn rows(ids: impl IntoIterator<Item = u64>) -> Vec<Item> {
    let part = Part::of(Listed {
        items: ids.into_iter().map(line).collect(),
        has_older: true,
        has_newer: false,
        is_loading: false,
        highlighted: None,
    });
    part.items.to_vec()
}

fn laid_out(items: &[Item]) -> Heights {
    let heights = Heights::default();
    heights.follow(items);
    for item in items {
        heights.laid_out(&item.key, ROW);
    }
    heights
}

/// Where the view that began at `y` is sent first.
fn sent(heights: &Heights, before: &[Item], now: &[Item], y: f32) -> Option<f32> {
    let mut held = heights.held(before, now, y)?;
    held.place(heights, now, y)
}

#[test]
fn the_first_row_in_view_is_held_with_what_is_cut_of_it() {
    let before = rows(10..20);
    let heights = laid_out(&before);
    // The view begins within 12, the fourth of all.
    let y = 3.0 * ROW + 7.0;
    let held = |now: &[Item]| sent(&heights, &before, now, y);
    assert_eq!(held(&rows(11..20)), Some(y - ROW));
    assert_eq!(held(&rows([10, 12, 13])), Some(y - ROW));
    // One that was never laid out is as high as it is guessed to be.
    let more = rows(9..20);
    assert_eq!(held(&more), Some(y + more[1].line.guessed_height()));
    // What comes and goes under it moves nothing.
    assert_eq!(held(&rows(10..25)), None);
    assert_eq!(held(&rows(10..13)), None);
    assert_eq!(held(&before), None);
}

#[test]
fn the_next_row_is_held_when_the_first_in_view_goes() {
    let before = rows(10..20);
    let heights = laid_out(&before);
    let y = 3.0 * ROW + 7.0;
    let held = |ids: &[u64]| sent(&heights, &before, &rows(ids.iter().copied()), y);
    assert_eq!(held(&[10, 11, 13, 14]), Some(y - ROW));
    // Or the one over it, when all under it go.
    assert_eq!(held(&[10, 11]), Some(y));
    assert_eq!(held(&[11]), Some(y - ROW));
    assert_eq!(held(&[]), None);
}

#[test]
fn the_row_over_all_the_others_holds_nothing() {
    let before = rows(10..20);
    let heights = laid_out(&before);
    let now = rows([8, 9].into_iter().chain(10..20));
    let came = 2.0 * now[1].line.guessed_height();
    assert_eq!(sent(&heights, &before, &now, 0.0), Some(came));
}

#[test]
fn the_view_goes_on_until_all_over_it_is_laid_out() {
    let before = rows(10..20);
    let heights = laid_out(&before);
    let now = rows(9..20);
    let guess = now[1].line.guessed_height();
    let mut held = heights.held(&before, &now, 200.0).unwrap();
    heights.follow(&now);
    assert_eq!(held.place(&heights, &now, 200.0), Some(200.0 + guess));
    // The tree may be built twice before it is laid out.
    assert_eq!(held.place(&heights, &now, 200.0), Some(200.0 + guess));
    assert_eq!(held.on_its_way(), Some(200.0 + guess));
    held.landed(200.0 + guess);
    assert_eq!(held.on_its_way(), None);
    heights.laid_out("message-9", ROW);
    let place = held.place(&heights, &now, 200.0 + guess);
    assert_eq!(place, Some(200.0 + ROW));
    held.landed(200.0 + ROW);
    assert_eq!(held.place(&heights, &now, 200.0 + ROW), None);
}

#[test]
fn a_view_that_the_user_moved_meanwhile_is_left_alone() {
    let before = rows(10..20);
    let heights = laid_out(&before);
    let now = rows(9..20);
    let mut held = heights.held(&before, &now, 200.0).unwrap();
    let place = held.place(&heights, &now, 200.0).unwrap();
    held.landed(place);
    heights.follow(&now);
    heights.laid_out("message-9", ROW);
    assert_eq!(held.place(&heights, &now, place - 30.0), None);
}

#[test]
fn a_guess_stands_until_the_row_is_laid_out() {
    let items = rows([10]);
    let heights = Heights::default();
    let guess = items[1].line.guessed_height();
    assert_eq!(heights.of(&items[1]), guess);
    heights.laid_out("message-10", ROW);
    assert_eq!(heights.of(&items[1]), guess, "it is no row of the list");
    heights.follow(&items);
    heights.laid_out("message-10", ROW);
    assert_eq!(heights.of(&items[1]), ROW);
    assert_eq!(
        heights.top(&items, "message-10"),
        Some(heights.of(&items[0]))
    );
    assert_eq!(heights.top(&items, "message-11"), None);
    // A row that left and comes back is a new one.
    heights.follow(&[]);
    assert_eq!(heights.of(&items[1]), guess);
}
