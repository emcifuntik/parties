//! Who looks at the window, from what the system says of the application: it
//! is seen from [`AppState::Foreground`] until [`AppState::Background`], and
//! the user is at it only while it is [`AppState::Active`].

use parties_phone::orders::Attention;
use parties_ui::window::AppState;

/// What holds after `state` was said, where `before` held until then.
#[must_use]
pub const fn after(before: Attention, state: AppState) -> Attention {
    match state {
        AppState::Active => Attention::of(true, true),
        AppState::Foreground => Attention::of(true, false),
        // The control centre lies over a window that is seen. What comes late
        // does not bring back one that has left the screen.
        AppState::Inactive => Attention::of(before.shown, false),
        AppState::Background => Attention::of(false, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use AppState::{Active, Background, Foreground, Inactive};

    /// What the client is told, as (shown, attended), after each of `states`.
    fn told(states: &[AppState]) -> Vec<(bool, bool)> {
        let mut attention = Attention::default();
        let each = states.iter().map(|&state| {
            attention = after(attention, state);
            (attention.shown, attention.attended)
        });
        each.collect()
    }

    #[test]
    fn a_window_is_seen_from_the_foreground_to_the_background_and_attended_while_active() {
        assert_eq!(
            told(&[Active, Inactive, Background, Foreground, Active]),
            [
                (true, true),
                (true, false),
                (false, false),
                (true, false),
                (true, true),
            ]
        );
    }

    #[test]
    fn what_lies_over_the_window_for_a_moment_hides_nothing() {
        assert_eq!(told(&[Inactive, Active]), [(true, false), (true, true)]);
    }

    #[test]
    fn a_word_that_comes_late_shows_no_window_that_is_gone() {
        assert_eq!(told(&[Background, Inactive]), [(false, false); 2]);
    }
}
