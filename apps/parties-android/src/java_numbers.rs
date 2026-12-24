//! The numbers the library and its own Java agree on: the buttons of the
//! notification of a call (`CallService.java`), and the kinds and the channels
//! of the others (`Notices.java`). A number that changes here changes there.
//!
//! Nothing here calls Java, so it is tested without a phone.

use parties_phone::notices::{Channel, Kind};
use parties_phone::orders::Order;

/// What Java reads as no button.
pub const NO_BUTTON: i32 = 0;

/// The number of a button.
#[must_use]
pub const fn of_order(order: Order) -> i32 {
    match order {
        Order::Mute => 1,
        Order::Unmute => 2,
        Order::Leave => 3,
    }
}

/// The button Java names by its number.
#[must_use]
pub const fn order(number: i32) -> Option<Order> {
    match number {
        1 => Some(Order::Mute),
        2 => Some(Order::Unmute),
        3 => Some(Order::Leave),
        _ => None,
    }
}

/// The number Android tells the notifications of one party apart by. 1 is the
/// notification of a call.
#[must_use]
pub const fn of_kind(kind: Kind) -> i32 {
    match kind {
        Kind::Mention => 2,
        Kind::Joined => 3,
        Kind::Stream => 4,
    }
}

/// The number of a channel.
#[must_use]
pub const fn of_channel(channel: Channel) -> i32 {
    match channel {
        Channel::Mentions => 1,
        Channel::Room => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_numbers_of_java_are_the_buttons() {
        for (button, number) in [(Order::Mute, 1), (Order::Unmute, 2), (Order::Leave, 3)] {
            assert_eq!(of_order(button), number);
            assert_eq!(order(number), Some(button));
        }
        for number in [-1, NO_BUTTON, 4] {
            assert_eq!(order(number), None);
        }
    }

    #[test]
    fn the_numbers_of_java_are_the_kinds_and_the_channels() {
        let kinds = [Kind::Mention, Kind::Joined, Kind::Stream].map(of_kind);
        assert_eq!(kinds, [2, 3, 4]);
        let channels = [Channel::Mentions, Channel::Room].map(of_channel);
        assert_eq!(channels, [1, 2]);
    }
}
