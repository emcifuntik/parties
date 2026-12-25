//! The end of a chat, where the newest message is: whether the user has it
//! in view, what came since they had, and what takes them there.

/// The end of the chat on show.
///
/// The panel follows the newest message while the end is in view, and
/// stays where it is while the user reads further up. It says which of the
/// two it is ([`Command::ChatEndInView`](crate::Command)): what comes while
/// the end is out of view is not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChatEnd {
    /// The end is in view, as the panel said last. A chat opens at its
    /// end.
    pub in_view: bool,
    /// How many times something took the user to the end of this chat
    /// since it was opened, wherever they were: the panel goes there each
    /// time it changes.
    pub returns: u32,
}

impl Default for ChatEnd {
    fn default() -> Self {
        Self {
            in_view: true,
            returns: 0,
        }
    }
}

impl ChatEnd {
    /// The user goes to the end, from wherever they are.
    pub fn go_there(&mut self) {
        self.in_view = true;
        self.returns = self.returns.wrapping_add(1);
    }
}

/// The messages of others that came since the end of the chat was last in
/// view and are still there: what a member wrote, not what the party says
/// about itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unseen {
    #[default]
    Nothing,
    Count(u32),
    /// Something came. The engine's window of the chat does not reach it
    /// ([`Chat::has_newer`](super::Chat)), so nobody has counted it.
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn going_to_the_end_is_told_each_time() {
        let mut end = ChatEnd::default();
        assert!(end.in_view, "a chat opens at its end");
        end.in_view = false;
        end.go_there();
        assert!(end.in_view);
        let first = end;
        end.go_there();
        assert_ne!(end, first, "from the end too: the panel is told again");
    }
}
