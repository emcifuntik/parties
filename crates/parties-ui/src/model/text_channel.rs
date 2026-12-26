//! A text channel of a party, as its row in the list shows it.

use super::ChannelId;

#[derive(Clone, Debug, PartialEq)]
pub struct TextChannel {
    pub id: ChannelId,
    pub name: String,
    pub unread: bool,
    /// How many unread messages of the channel mention the user. The list
    /// shows the number in place of the dot.
    pub mentions: u32,
}

impl TextChannel {
    /// The most a row of the list counts: beyond it the row says "99+".
    pub const MAX_COUNTED_MENTIONS: u32 = 99;

    /// What the row says about its unread mentions: "3", "99+"; `None`
    /// when there are none.
    pub fn mention_badge(&self) -> Option<String> {
        Self::badge_of(self.mentions)
    }

    /// The same for the mentions of several channels, counted together.
    pub fn badge_of(mentions: u32) -> Option<String> {
        (mentions > 0).then(|| counted(mentions))
    }
}

/// `count` as a badge says it: "3", and "99+" past
/// [`TextChannel::MAX_COUNTED_MENTIONS`].
pub(crate) fn counted(count: u32) -> String {
    if count > TextChannel::MAX_COUNTED_MENTIONS {
        format!("{}+", TextChannel::MAX_COUNTED_MENTIONS)
    } else {
        count.to_string()
    }
}
